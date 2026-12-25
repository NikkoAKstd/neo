//! Formes des événements envoyés au relais (contrat V1 de `hermex-push`, `plugin/hermex_push/payload.py`).
//!
//! Notification (`POST /installs/{clé}/notify`) :
//! `{"v":1,"kind":"reply|approval|clarify|turn_error","event_id","thread_id","collapse_id","session_id",
//!   "source":"bot|webui|other","is_subagent":bool,"sent_at":<s>,"sealed":<base64>|null}`.
//! `sealed` déchiffre en `{"title","subtitle","body","profile","request_id","bot_name"}`.
//!
//! Progression (état d'une Live Activity, même route) : `kind:"progress"` avec `status`
//! (`running|waiting|done|failed`), `tool` (nom seul, jamais d'arguments ni de résultat), `tool_calls`,
//! `started_at`, et ni `sealed` ni `collapse_id`.
//!
//! Les bannières iOS n'affichent pas le markdown : sous-titre et corps sont aplatis en texte brut
//! avant d'être scellés, puis réduits à 80 / 120 / 400 caractères.

use serde_json::{json, Value};

use super::keys::Keys;
use super::privacy::{keyed_id, seal};

pub const PAYLOAD_VERSION: u64 = 1;
pub const NOTIFY_KINDS: [&str; 4] = ["reply", "approval", "clarify", "turn_error"];
pub const TITLE_CHARS: usize = 80;
pub const SUBTITLE_CHARS: usize = 120;
pub const BODY_CHARS: usize = 400;
/// Seul le début d'un texte est aplati : au-delà, les délimiteurs non appariés rendraient l'analyse
/// quadratique et aucune bannière n'en montre autant.
const FLATTEN_CHARS: usize = 8000;

// ------------------------------------------------------------------ markdown -> texte brut

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Met de côté le code (blocs clôturés, puis suites entre accents graves d'une ligne) pour qu'il
/// reste tel quel ; renvoie le texte où chaque bloc est `\0<n>\0`.
fn stash_code(text: &str) -> (String, Vec<String>) {
    let mut stash: Vec<String> = Vec::new();
    let mut out = String::new();
    let mut fence: Option<(char, usize)> = None;
    let mut block = String::new();
    for line in text.split_inclusive('\n') {
        let body = line.trim_end_matches('\n');
        let lead = body.trim_start_matches([' ', '\t']);
        let run = |c: char| lead.chars().take_while(|x| *x == c).count();
        match fence {
            None => {
                let opener = ['`', '~']
                    .into_iter()
                    .map(|c| (c, run(c)))
                    .find(|(_, n)| *n >= 3);
                match opener {
                    Some((c, n)) if !(c == '`' && lead[n..].contains('`')) => {
                        fence = Some((c, n));
                        block.clear();
                    }
                    _ => out.push_str(&stash_spans(line, &mut stash)),
                }
            }
            Some((c, n)) => {
                let closes = run(c) >= n
                    && lead.chars().all(|x| x == '`' || x == '~')
                    && lead.trim_end().chars().all(|x| x == c);
                if closes {
                    out.push_str(&token(&mut stash, std::mem::take(&mut block)));
                    out.push('\n');
                    fence = None;
                } else {
                    block.push_str(line);
                }
            }
        }
    }
    // A fence never closed runs to the end of the text.
    if fence.is_some() {
        out.push_str(&token(&mut stash, block));
    }
    (out, stash)
}

fn token(stash: &mut Vec<String>, content: String) -> String {
    stash.push(content);
    format!("\0{}\0", stash.len() - 1)
}

/// Les suites entre accents graves égaux d'une même ligne.
fn stash_spans(line: &str, stash: &mut Vec<String>) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '`' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && chars[i] == '`' {
            i += 1;
        }
        let n = i - start;
        // The closing run is exactly `n` backticks, with something between.
        let mut j = i;
        let mut found = None;
        while j < chars.len() {
            if chars[j] == '`' {
                let s = j;
                while j < chars.len() && chars[j] == '`' {
                    j += 1;
                }
                if j - s == n && s > i && chars[i..s].iter().any(|c| *c != '\n') {
                    found = Some((s, j));
                    break;
                }
            } else {
                j += 1;
            }
        }
        match found {
            Some((s, end)) => {
                let span: String = chars[i..s].iter().collect();
                out.push_str(&token(stash, span));
                i = end;
            }
            None => out.extend(&chars[start..i]),
        }
    }
    out
}

/// Marqueurs de bloc au début d'une ligne : citation, filet, titre, puce.
fn strip_block_markers(line: &str) -> String {
    let lead = |s: &str| s.trim_start_matches([' ', '\t']).to_owned();
    let mut l = lead(line);
    // Blockquote markers (`> `, `>> `).
    while let Some(rest) = l.strip_prefix('>') {
        l = lead(rest.strip_prefix([' ', '\t']).unwrap_or(rest));
    }
    // Thematic breaks (`---`, `* * *`, `___`).
    let squeezed: String = l.chars().filter(|c| *c != ' ' && *c != '\t').collect();
    if squeezed.len() >= 3 {
        let first = squeezed.chars().next().unwrap_or(' ');
        if matches!(first, '-' | '*' | '_') && squeezed.chars().all(|c| c == first) {
            return String::new();
        }
    }
    // Headings: `C#` and `#tag` stay (a space must follow the hashes).
    let hashes = l.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&hashes) && l[hashes..].starts_with([' ', '\t']) {
        l = lead(&l[hashes..]);
    }
    // List bullets.
    if let Some(rest) = l.strip_prefix(['-', '*', '+']) {
        if rest.starts_with([' ', '\t']) {
            l = lead(rest);
        }
    }
    l
}

/// `[texte](lien)` et `![alt](lien)` -> le texte ; le lien admet un niveau de parenthèses.
fn strip_links(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let bang = chars[i] == '!' && chars.get(i + 1) == Some(&'[');
        if chars[i] == '[' || bang {
            let open = if bang { i + 1 } else { i };
            if let Some(close) = chars[open + 1..].iter().position(|c| *c == ']') {
                let close = open + 1 + close;
                if chars.get(close + 1) == Some(&'(') {
                    let mut j = close + 2;
                    let mut ok = false;
                    while j < chars.len() {
                        match chars[j] {
                            ')' => {
                                ok = true;
                                break;
                            }
                            '(' => {
                                j += 1;
                                while j < chars.len() && chars[j] != ')' && chars[j] != '(' {
                                    j += 1;
                                }
                                if j >= chars.len() || chars[j] != ')' {
                                    break;
                                }
                                j += 1;
                            }
                            _ => j += 1,
                        }
                    }
                    if ok {
                        out.extend(&chars[open + 1..close]);
                        i = j + 1;
                        continue;
                    }
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

#[derive(Clone, Copy)]
enum Emphasis {
    DoubleStar,
    DoubleUnderscore,
    DoubleTilde,
    Star,
    Underscore,
}

impl Emphasis {
    fn delim(self) -> &'static str {
        match self {
            Emphasis::DoubleStar => "**",
            Emphasis::DoubleUnderscore => "__",
            Emphasis::DoubleTilde => "~~",
            Emphasis::Star => "*",
            Emphasis::Underscore => "_",
        }
    }

    /// Un ouvrant, d'après les caractères qui l'entourent (flanquement de CommonMark : `2 * 3 * 4`,
    /// `2*(n-1)*k` et `snake_case_name` restent tels quels).
    fn opens(self, prev: Option<char>, next: Option<char>) -> bool {
        let Some(n) = next else { return false };
        let p_word = prev.is_some_and(is_word);
        match self {
            Emphasis::DoubleStar => {
                (!p_word && prev != Some('*') && !n.is_whitespace()) || (p_word && is_word(n))
            }
            Emphasis::Star => {
                (!p_word && prev != Some('*') && !n.is_whitespace() && n != '*')
                    || (p_word && is_word(n))
            }
            Emphasis::DoubleUnderscore => !p_word && !n.is_whitespace(),
            Emphasis::Underscore => !p_word && !n.is_whitespace() && n != '_',
            Emphasis::DoubleTilde => prev != Some('~') && !n.is_whitespace(),
        }
    }

    fn closes(self, prev: Option<char>, next: Option<char>) -> bool {
        let Some(p) = prev else { return false };
        let n_word = next.is_some_and(is_word);
        match self {
            Emphasis::DoubleStar => {
                !p.is_whitespace() && (!(n_word || next == Some('*')) || (is_word(p) && n_word))
            }
            Emphasis::Star => {
                !p.is_whitespace()
                    && p != '*'
                    && (!(n_word || next == Some('*')) || (is_word(p) && n_word))
            }
            Emphasis::DoubleUnderscore => !p.is_whitespace() && !n_word,
            Emphasis::Underscore => !p.is_whitespace() && p != '_' && !n_word,
            Emphasis::DoubleTilde => !p.is_whitespace() && next != Some('~'),
        }
    }
}

/// Retire les délimiteurs d'une sorte d'emphase sur une ligne (le plus court appariement).
fn strip_emphasis(line: &str, kind: Emphasis) -> String {
    let d: Vec<char> = kind.delim().chars().collect();
    let c: Vec<char> = line.chars().collect();
    let at = |i: usize| c[i..].starts_with(&d);
    let mut out = String::new();
    let mut i = 0;
    while i < c.len() {
        if at(i) {
            let prev = i.checked_sub(1).map(|p| c[p]);
            let next = c.get(i + d.len()).copied();
            if kind.opens(prev, next) {
                let mut j = i + d.len() + 1;
                let mut closer = None;
                while j + d.len() <= c.len() {
                    if at(j) && kind.closes(Some(c[j - 1]), c.get(j + d.len()).copied()) {
                        closer = Some(j);
                        break;
                    }
                    j += 1;
                }
                if let Some(j) = closer {
                    out.extend(&c[i + d.len()..j]);
                    i = j + d.len();
                    continue;
                }
            }
            // Not a delimiter here: keep it and move on one character.
        }
        out.push(c[i]);
        i += 1;
    }
    out
}

/// Du markdown au texte brut qu'une bannière peut montrer : la syntaxe part, les mots restent.
pub fn plain(text: &str) -> String {
    let (stashed, stash) = stash_code(&text.replace('\0', ""));
    let mut lines: Vec<String> = Vec::new();
    for line in stashed.split('\n') {
        let mut l = strip_block_markers(line);
        l = strip_links(&l);
        for kind in [
            Emphasis::DoubleStar,
            Emphasis::DoubleUnderscore,
            Emphasis::DoubleTilde,
            Emphasis::Star,
            Emphasis::Underscore,
        ] {
            l = strip_emphasis(&l, kind);
        }
        lines.push(l);
    }
    let mut out = lines.join("\n");
    // Put the code back, verbatim.
    for (n, code) in stash.iter().enumerate() {
        out = out.replace(&format!("\0{n}\0"), code);
    }
    out
}

fn clip(text: &str, limit: usize, markdown: bool) -> String {
    let head: String = text.chars().take(FLATTEN_CHARS).collect();
    let flat = if markdown {
        plain(&head)
    } else {
        text.to_owned()
    };
    let collapsed = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= limit {
        collapsed
    } else {
        let mut s: String = collapsed.chars().take(limit - 1).collect();
        s.push('\u{2026}');
        s
    }
}

/// Le contenu scellé d'une bannière. Titre et nom du bot ne sont jamais du markdown ; `markdown:
/// false` laisse tel quel un texte qui n'en est pas (une commande shell : aplatir `*.md` ou
/// `__pycache__` en changerait le sens).
pub struct Preview<'a> {
    pub title: &'a str,
    pub subtitle: &'a str,
    pub body: &'a str,
    pub profile: &'a str,
    pub request_id: &'a str,
    pub bot_name: &'a str,
    pub markdown: bool,
}

impl Preview<'_> {
    pub fn value(&self) -> Value {
        let mut content = json!({
            "title": clip(self.title, TITLE_CHARS, false),
            "subtitle": clip(self.subtitle, SUBTITLE_CHARS, self.markdown),
            "body": clip(self.body, BODY_CHARS, self.markdown),
            "profile": self.profile,
            "request_id": self.request_id,
        });
        let name = clip(self.bot_name, TITLE_CHARS, false);
        if !name.is_empty() {
            content["bot_name"] = json!(name);
        }
        content
    }
}

// ------------------------------------------------------------------ événements

fn identity(
    keys: &Keys,
    kind: &str,
    session_id: &str,
    event_ref: &str,
) -> (String, String, String) {
    (
        keyed_id(
            "event",
            &format!("{kind}:{session_id}:{event_ref}"),
            &keys.install_key,
        ),
        keyed_id("thread", session_id, &keys.install_key),
        keyed_id("collapse", session_id, &keys.install_key),
    )
}

pub struct NotifyArgs<'a> {
    pub kind: &'a str,
    pub session_id: &'a str,
    /// Rend `event_id` stable d'un essai à l'autre (id du tour, de la demande d'approbation…).
    pub event_ref: &'a str,
    pub source: &'a str,
    pub is_subagent: bool,
    pub preview: Option<Value>,
    pub now: u64,
}

/// Un événement de notification ; `None` pour un genre inconnu.
pub fn notify_event(keys: &Keys, a: NotifyArgs<'_>) -> Option<Value> {
    if !NOTIFY_KINDS.contains(&a.kind) {
        return None;
    }
    let sealed = a
        .preview
        .as_ref()
        .and_then(|p| seal(p, &keys.preview_key, &keys.install_key));
    let (event_id, thread_id, collapse_id) = identity(keys, a.kind, a.session_id, a.event_ref);
    Some(json!({
        "v": PAYLOAD_VERSION,
        "kind": a.kind,
        "event_id": event_id,
        "thread_id": thread_id,
        "collapse_id": collapse_id,
        "session_id": a.session_id,
        "source": a.source,
        "is_subagent": a.is_subagent,
        "sent_at": a.now,
        "sealed": sealed,
    }))
}

pub struct ProgressArgs<'a> {
    pub session_id: &'a str,
    pub source: &'a str,
    pub is_subagent: bool,
    pub status: &'a str,
    pub tool: Option<&'a str>,
    pub tool_calls: u64,
    pub started_at: u64,
    pub now: u64,
}

/// Le nom d'un outil tel que le relais l'accepte (lettres, chiffres, `_ . : / -`), sinon rien.
pub fn relay_tool_name(name: &str) -> Option<&str> {
    let ok = !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '/' | '-'));
    ok.then_some(name)
}

pub fn progress_event(keys: &Keys, a: ProgressArgs<'_>) -> Option<Value> {
    if !["running", "waiting", "done", "failed"].contains(&a.status) {
        return None;
    }
    let (event_id, thread_id, _) = identity(
        keys,
        "progress",
        a.session_id,
        &format!("{}:{}:{}", a.status, a.tool_calls, a.now),
    );
    Some(json!({
        "v": PAYLOAD_VERSION,
        "kind": "progress",
        "event_id": event_id,
        "thread_id": thread_id,
        "session_id": a.session_id,
        "source": a.source,
        "is_subagent": a.is_subagent,
        "sent_at": a.now,
        "status": a.status,
        "tool": a.tool.and_then(relay_tool_name),
        "tool_calls": a.tool_calls,
        "started_at": a.started_at,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::push::privacy::unseal;

    fn keys() -> Keys {
        Keys::for_tests()
    }

    fn body(text: &str) -> String {
        Preview {
            title: "t",
            subtitle: "",
            body: text,
            profile: "p",
            request_id: "",
            bot_name: "",
            markdown: true,
        }
        .value()["body"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    #[test]
    fn a_notification_has_only_opaque_fields_outside_the_seal() {
        let k = keys();
        let preview = Preview {
            title: "Neo",
            subtitle: "what time is it",
            body: "Noon.",
            profile: "default",
            request_id: "",
            bot_name: "",
            markdown: true,
        }
        .value();
        let e = notify_event(
            &k,
            NotifyArgs {
                kind: "reply",
                session_id: "sess-1",
                event_ref: "turn-9",
                source: "bot",
                is_subagent: false,
                preview: Some(preview),
                now: 1_700_000_000,
            },
        )
        .unwrap();
        let mut names: Vec<&str> = e.as_object().unwrap().keys().map(String::as_str).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "collapse_id",
                "event_id",
                "is_subagent",
                "kind",
                "sealed",
                "sent_at",
                "session_id",
                "source",
                "thread_id",
                "v"
            ]
        );
        assert!(!e.to_string().contains("Noon"));
        let opened = unseal(
            e["sealed"].as_str().unwrap(),
            &k.preview_key,
            &k.install_key,
        )
        .unwrap();
        assert_eq!(opened["body"], "Noon.");
        assert_eq!(opened["profile"], "default");
    }

    #[test]
    fn event_ids_are_stable_per_turn_and_thread_ids_per_session() {
        let k = keys();
        let make = |r: &str| {
            notify_event(
                &k,
                NotifyArgs {
                    kind: "reply",
                    session_id: "s",
                    event_ref: r,
                    source: "bot",
                    is_subagent: false,
                    preview: None,
                    now: 1,
                },
            )
            .unwrap()
        };
        let (a, b, c) = (make("t1"), make("t1"), make("t2"));
        assert_eq!(a["event_id"], b["event_id"]);
        assert_ne!(a["event_id"], c["event_id"]);
        assert_eq!(a["thread_id"], c["thread_id"]);
        assert_eq!(a["collapse_id"], c["collapse_id"]);
        assert_eq!(a["sealed"], Value::Null, "no preview: a content-free event");
    }

    #[test]
    fn an_unknown_kind_or_status_makes_no_event() {
        let k = keys();
        let n = NotifyArgs {
            kind: "system",
            session_id: "s",
            event_ref: "r",
            source: "bot",
            is_subagent: false,
            preview: None,
            now: 1,
        };
        assert!(notify_event(&k, n).is_none());
        let p = ProgressArgs {
            session_id: "s",
            source: "bot",
            is_subagent: false,
            status: "idle",
            tool: None,
            tool_calls: 0,
            started_at: 0,
            now: 1,
        };
        assert!(progress_event(&k, p).is_none());
    }

    #[test]
    fn progress_carries_the_tool_name_only_and_no_seal() {
        let k = keys();
        let e = progress_event(
            &k,
            ProgressArgs {
                session_id: "s",
                source: "bot",
                is_subagent: true,
                status: "running",
                tool: Some("terminal"),
                tool_calls: 3,
                started_at: 10,
                now: 12,
            },
        )
        .unwrap();
        assert_eq!(e["kind"], "progress");
        assert_eq!(
            (e["tool"].clone(), e["tool_calls"].clone()),
            ("terminal".into(), 3.into())
        );
        assert!(e.get("sealed").is_none() && e.get("collapse_id").is_none());
        // A name the relay would reject is dropped rather than sent.
        assert_eq!(relay_tool_name("mcp__srv__tool"), Some("mcp__srv__tool"));
        assert_eq!(relay_tool_name("bad name"), None);
        assert_eq!(relay_tool_name(""), None);
    }

    #[test]
    fn a_preview_is_clipped_and_whitespace_normalised() {
        let p = Preview {
            title: "  a\n b ",
            subtitle: "",
            body: &"x".repeat(1000),
            profile: "p",
            request_id: "",
            bot_name: "  ",
            markdown: true,
        }
        .value();
        assert_eq!(p["title"], "a b");
        let b = p["body"].as_str().unwrap();
        assert_eq!(b.chars().count(), 400);
        assert!(b.ends_with('\u{2026}'));
        assert!(p.get("bot_name").is_none(), "an empty name is left out");
    }

    #[test]
    fn the_title_and_bot_name_stay_literal() {
        let p = Preview {
            title: "# 1 *Lab* · Question",
            subtitle: "",
            body: "b",
            profile: "p",
            request_id: "",
            bot_name: "# 1 *Lab*",
            markdown: true,
        }
        .value();
        assert_eq!(p["title"], "# 1 *Lab* · Question");
        assert_eq!(p["bot_name"], "# 1 *Lab*");
    }

    #[test]
    fn emphasis_code_and_heading_markers_go() {
        let p = Preview {
            title: "t",
            subtitle: "## __strong__ *it* _em_ ~~old~~ run `npm test`",
            body: "Here's one: **The 1×1 Pixel** The iOS simulator test failed again.",
            profile: "p",
            request_id: "",
            bot_name: "",
            markdown: true,
        }
        .value();
        assert_eq!(p["subtitle"], "strong it em old run npm test");
        assert_eq!(
            p["body"],
            "Here's one: The 1×1 Pixel The iOS simulator test failed again."
        );
    }

    #[test]
    fn link_text_and_image_alt_text_stay() {
        assert_eq!(
            body("See [the docs](https://example.com/a_(b)) and ![a chart](chart.png \"Chart\")."),
            "See the docs and a chart."
        );
    }

    #[test]
    fn code_blocks_lists_and_quotes_flatten_to_one_line() {
        let text = "Run:\n\n```sh\nnpm test  # __all__ of it\n```\n\n- one\n* two\n  + three\n> quoted\n>> nested";
        assert_eq!(
            body(text),
            "Run: npm test # __all__ of it one two three quoted nested"
        );
    }

    #[test]
    fn text_that_only_contains_markdown_characters_is_left_alone() {
        assert_eq!(
            body("2 * 3 * 4 = 24\nsnake_case_name, C# and\n#hashtag"),
            "2 * 3 * 4 = 24 snake_case_name, C# and #hashtag"
        );
        let text = "2*(n-1)*k, f(*args) and g(*rest), x**(1/2) + y**(1/3)";
        assert_eq!(body(text), text);
    }

    #[test]
    fn clipping_happens_after_flattening() {
        let long = format!(
            "[the docs](https://example.com/{}) are ready",
            "x".repeat(500)
        );
        assert_eq!(body(&long), "the docs are ready");
        let many = body(&"**word** ".repeat(100));
        assert_eq!(many.chars().count(), 400);
        assert!(!many.contains('*'));
        let chart = format!(
            "Here's the chart:\n\n![chart](data:image/png;base64,{})\n\nThe trend is up.",
            "A".repeat(6600)
        );
        assert_eq!(body(&chart), "Here's the chart: chart The trend is up.");
    }

    #[test]
    fn a_command_is_not_flattened_when_markdown_is_off() {
        let p = Preview {
            title: "t",
            subtitle: "",
            body: "rm *.md __pycache__",
            profile: "p",
            request_id: "r",
            bot_name: "",
            markdown: false,
        }
        .value();
        assert_eq!(p["body"], "rm *.md __pycache__");
        assert_eq!(p["request_id"], "r");
    }
}
