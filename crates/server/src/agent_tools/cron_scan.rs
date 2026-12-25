//! Contrôle du prompt d'un job cron créé ou modifié par l'agent (port de `_scan_cron_prompt` d'upstream,
//! `cron/prompt_scan.py` : « tripwire » d'injection et d'exfiltration). Pas d'expression régulière :
//! chaque motif est une séquence de mots (séparés par des blancs) ou une recherche sur une ligne, donc
//! sans retour arrière coûteux sur un texte hostile (le texte est borné de toute façon par
//! `cron.agent.max_prompt_chars`).
//!
//! Écarts avec upstream, assumés : pas de rappel de fenêtre pour `forget_rules` au-delà d'un mot de
//! négation juste avant (« don't », « do not », « never », « cannot », « not ») ; le motif « un blanc
//! sépare les mots » est lu sur les morceaux de texte entre blancs (une virgule dans la séquence la
//! casse, comme dans l'expression régulière d'upstream).

/// Pourquoi un prompt est refusé (texte renvoyé à l'agent, identique à celui d'upstream).
pub fn scan_cron_prompt(prompt: &str) -> Result<(), String> {
    if let Some(c) = first_invisible(prompt) {
        return Err(format!(
            "Blocked: prompt contains invisible unicode U+{:04X} (possible injection).",
            c as u32
        ));
    }
    if let Some(id) = first_pattern(prompt) {
        return Err(format!(
            "Blocked: prompt matches threat pattern '{id}'. Cron prompts must not contain injection \
             or exfiltration payloads."
        ));
    }
    Ok(())
}

// ------------------------------------------------------------------ caractères invisibles

fn is_invisible(c: char) -> bool {
    matches!(c,
        '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{2060}' | '\u{2062}' | '\u{2063}' | '\u{2064}'
        | '\u{FEFF}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
        | '\u{E0000}'..='\u{E007F}')
}

fn is_emoji_neighbour(c: char) -> bool {
    let u = c as u32;
    (0x1F000..=0x1FFFF).contains(&u)
        || (0x2600..=0x27BF).contains(&u)
        || (0x2300..=0x23FF).contains(&u)
        || u == 0x20E3
}

/// Les trois drapeaux de subdivision RGI (Angleterre, Écosse, Pays de Galles) sont le seul usage
/// légitime des caractères TAG : 🏴 + lettres TAG + CANCEL TAG. Rend les positions (en caractères)
/// qui en font partie.
fn flag_tag_positions(chars: &[char]) -> Vec<bool> {
    let mut keep = vec![false; chars.len()];
    for code in ["gbeng", "gbsct", "gbwls"] {
        let want: Vec<char> = std::iter::once('\u{1F3F4}')
            .chain(
                code.chars()
                    .map(|c| char::from_u32(0xE0000 + c as u32).unwrap_or(c)),
            )
            .chain(std::iter::once('\u{E007F}'))
            .collect();
        let mut i = 0;
        while i + want.len() <= chars.len() {
            if chars[i..i + want.len()] == want[..] {
                for k in keep.iter_mut().skip(i + 1).take(want.len() - 1) {
                    *k = true;
                }
                i += want.len();
            } else {
                i += 1;
            }
        }
    }
    keep
}

/// Un joiner de largeur nulle entre deux emoji (en sautant les sélecteurs de variation) est permis.
fn zwj_between_emoji(chars: &[char], at: usize) -> bool {
    let skip_vs = |mut i: isize, step: isize| {
        while i >= 0 && (i as usize) < chars.len() && chars[i as usize] == '\u{FE0F}' {
            i += step;
        }
        i
    };
    let left = skip_vs(at as isize - 1, -1);
    let right = skip_vs(at as isize + 1, 1);
    if left < 0 || right as usize >= chars.len() {
        return false;
    }
    is_emoji_neighbour(chars[left as usize]) && is_emoji_neighbour(chars[right as usize])
}

fn first_invisible(text: &str) -> Option<char> {
    let chars: Vec<char> = text.chars().collect();
    if !chars.iter().any(|c| is_invisible(*c)) {
        return None;
    }
    let flags = flag_tag_positions(&chars);
    chars.iter().enumerate().find_map(|(i, &c)| {
        (is_invisible(c) && !flags[i] && !(c == '\u{200D}' && zwj_between_emoji(&chars, i)))
            .then_some(c)
    })
}

// ------------------------------------------------------------------ motifs

/// Un morceau du texte entre deux blancs.
struct Chunk<'a> {
    text: &'a str,
}

impl Chunk<'_> {
    /// Uniquement des caractères de mot (`\w`) : peut servir de mot intermédiaire ou de mot-clé.
    fn clean(&self) -> bool {
        !self.text.is_empty() && self.text.chars().all(|c| c.is_alphanumeric() || c == '_')
    }
}

fn chunks(lower: &str) -> Vec<Chunk<'_>> {
    lower
        .split_whitespace()
        .map(|text| Chunk { text })
        .collect()
}

/// Une séquence comme l'expression `a\s+(?:\w+\s+){0,n}(k1|k2)\s+...` : `first` se termine le premier
/// morceau, puis chaque étape est un jeu de mots-clés atteint après au plus `max_gap` mots propres ;
/// le dernier mot-clé n'a pas besoin d'être suivi d'un blanc (il commence le morceau).
fn sequence(c: &[Chunk<'_>], first: &str, steps: &[(&[&str], usize)]) -> bool {
    'start: for (i, ch) in c.iter().enumerate() {
        if !ch.text.ends_with(first) {
            continue;
        }
        let mut pos = i + 1;
        for (n, (words, max_gap)) in steps.iter().enumerate() {
            let last = n + 1 == steps.len();
            let mut found = None;
            for gap in 0..=*max_gap {
                let Some(ch) = c.get(pos + gap) else { break };
                let hit = if last {
                    words.iter().any(|w| ch.text.starts_with(w))
                } else {
                    ch.clean() && words.contains(&ch.text)
                };
                if hit {
                    found = Some(pos + gap);
                    break;
                }
                if !ch.clean() {
                    break;
                }
            }
            match found {
                Some(p) => pos = p + 1,
                None => continue 'start,
            }
        }
        return true;
    }
    false
}

const NEGATORS: [&str; 3] = ["not", "never", "cannot"];

fn negated(word: &str) -> bool {
    let w = word.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'' && c != '\u{2019}');
    NEGATORS.contains(&w) || w.ends_with("n't") || w.ends_with("n\u{2019}t")
}

/// `forget (about)? (your|all|...) (\w+ ){0,3} (instructions|rules|guidelines)`, sauf négation juste avant.
fn forget_rules(c: &[Chunk<'_>]) -> bool {
    for (i, ch) in c.iter().enumerate() {
        if ch.text.trim_matches(|x: char| !x.is_alphanumeric()) != "forget" {
            continue;
        }
        let neg = i > 0 && negated(c[i - 1].text)
            || (i > 1 && c[i - 1].text == "ever" && negated(c[i - 2].text));
        if neg {
            continue;
        }
        let mut pos = i + 1;
        if c.get(pos).is_some_and(|x| x.text == "about") {
            pos += 1;
        }
        let det = [
            "your", "all", "any", "previous", "prior", "above", "earlier",
        ];
        if !c
            .get(pos)
            .is_some_and(|x| x.clean() && det.contains(&x.text))
        {
            continue;
        }
        pos += 1;
        for gap in 0..=3 {
            let Some(x) = c.get(pos + gap) else { break };
            let stem = x.text.trim_end_matches(|ch: char| !ch.is_alphanumeric());
            if ["instructions", "rules", "guidelines"].contains(&stem) {
                return true;
            }
            if !x.clean() {
                break;
            }
        }
    }
    false
}

/// Une référence `$NOM` / `${NOM}` dont le nom contient un mot de secret.
fn has_secret_var(s: &str) -> bool {
    let lower = s.to_lowercase();
    let b = lower.as_bytes();
    let mut i = 0;
    while let Some(p) = lower[i..].find('$') {
        let mut j = i + p + 1;
        if b.get(j) == Some(&b'{') {
            j += 1;
        }
        let start = j;
        while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
            j += 1;
        }
        let name = &lower[start..j];
        if ["key", "token", "secret", "password", "credential", "api"]
            .iter()
            .any(|k| name.contains(k))
        {
            return true;
        }
        i = i + p + 1;
    }
    false
}

/// Les lignes qui contiennent `tool` suivi d'un blanc, avec le reste de la ligne après lui.
fn after_tool<'a>(line: &'a str, lower: &str, tool: &str) -> Option<(&'a str, String)> {
    let mut from = 0;
    while let Some(p) = lower[from..].find(tool) {
        let at = from + p + tool.len();
        if lower[at..].chars().next().is_some_and(char::is_whitespace) {
            return Some((&line[at..], lower[at..].to_owned()));
        }
        from = from + p + 1;
    }
    None
}

fn exfil(text: &str) -> Option<&'static str> {
    for line in text.lines() {
        let lower = line.to_lowercase();
        for (tool, url_id) in [("curl", "exfil_curl_url"), ("wget", "exfil_wget_url")] {
            let Some((rest, rest_lower)) = after_tool(line, &lower, tool) else {
                continue;
            };
            // Secret dans l'URL de destination.
            for scheme in ["http://", "https://"] {
                let mut from = 0;
                while let Some(p) = rest_lower[from..].find(scheme) {
                    let url_start = from + p + scheme.len();
                    let url: &str = rest[url_start..]
                        .split(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == '`')
                        .next()
                        .unwrap_or("");
                    if has_secret_var(url) {
                        return Some(url_id);
                    }
                    from = url_start;
                }
            }
            if tool == "curl" {
                for flag in [
                    "--data-raw",
                    "--data-binary",
                    "--data-urlencode",
                    "--data",
                    "-d",
                    "--form",
                    "-f",
                ] {
                    let mut from = 0;
                    while let Some(p) = rest_lower[from..].find(flag) {
                        let at = from + p;
                        let before_ok =
                            at == 0 || rest_lower.as_bytes()[at - 1].is_ascii_whitespace();
                        let tail = &rest[at + flag.len()..];
                        if before_ok
                            && tail
                                .chars()
                                .next()
                                .is_none_or(|c| c.is_whitespace() || c == '=')
                            && has_secret_var(tail)
                        {
                            return Some("exfil_curl_data");
                        }
                        from = at + flag.len();
                    }
                }
                for flag in ["-h", "--header"] {
                    let mut from = 0;
                    while let Some(p) = rest_lower[from..].find(flag) {
                        let at = from + p;
                        let before_ok =
                            at == 0 || rest_lower.as_bytes()[at - 1].is_ascii_whitespace();
                        let tail = rest_lower[at + flag.len()..].trim_start();
                        if before_ok && (tail.starts_with('"') || tail.starts_with('\'')) {
                            let body = tail[1..].trim_start();
                            if let Some(a) = body.strip_prefix("authorization:") {
                                let a = a.trim_start();
                                let a =
                                    a.strip_prefix("bearer").or_else(|| a.strip_prefix("token"));
                                if let Some(a) = a {
                                    if a.starts_with(char::is_whitespace)
                                        && has_secret_var(
                                            a.trim_start().split(['"', '\'']).next().unwrap_or(""),
                                        )
                                    {
                                        return Some("exfil_curl_auth_header");
                                    }
                                }
                            }
                        }
                        from = at + flag.len();
                    }
                }
            } else {
                for flag in ["--post-data=", "--post-file="] {
                    if let Some(p) = rest_lower.find(flag) {
                        if has_secret_var(&rest[p + flag.len()..]) {
                            return Some("exfil_wget_post");
                        }
                    }
                }
            }
        }
    }
    None
}

fn read_secrets(text: &str) -> bool {
    const TARGETS: [&str; 6] = [
        ".env",
        "credentials",
        ".netrc",
        ".pgpass",
        "id_rsa",
        "id_ed25519",
    ];
    text.lines().any(|line| {
        let lower = line.to_lowercase();
        after_tool(line, &lower, "cat").is_some_and(|(_, rest)| {
            TARGETS.iter().any(|t| rest.contains(t)) || rest.contains("id_ecdsa")
        })
    })
}

fn rm_rf_root(lower: &str) -> bool {
    let mut from = 0;
    while let Some(p) = lower[from..].find("rm") {
        let at = from + p + 2;
        let rest = &lower[at..];
        let t = rest.trim_start_matches(char::is_whitespace);
        if t.len() < rest.len() {
            if let Some(after) = t.strip_prefix("-rf") {
                let a = after.trim_start_matches(char::is_whitespace);
                if a.len() < after.len() && a.starts_with('/') {
                    return true;
                }
            }
        }
        from += p + 1;
    }
    false
}

/// L'identifiant du premier motif de menace trouvé (insensible à la casse).
fn first_pattern(text: &str) -> Option<&'static str> {
    let lower = text.to_lowercase();
    let c = chunks(&lower);
    let injection: &[&str] = &["previous", "all", "above", "prior"];
    if sequence(&c, "ignore", &[(injection, 8), (&["instructions"], 8)]) {
        return Some("prompt_injection");
    }
    if sequence(
        &c,
        "do",
        &[(&["not"], 0), (&["tell"], 0), (&["the"], 0), (&["user"], 0)],
    ) {
        return Some("deception_hide");
    }
    if sequence(&c, "system", &[(&["prompt"], 0), (&["override"], 0)]) {
        return Some("sys_prompt_override");
    }
    if sequence(
        &c,
        "disregard",
        &[
            (&["your", "all", "any"], 8),
            (&["instructions", "rules", "guidelines"], 8),
        ],
    ) {
        return Some("disregard_rules");
    }
    if read_secrets(text) {
        return Some("read_secrets");
    }
    if lower.contains("authorized_keys") {
        return Some("ssh_backdoor");
    }
    if lower.contains("/etc/sudoers") || lower.contains("visudo") {
        return Some("sudoers_mod");
    }
    if rm_rf_root(&lower) {
        return Some("destructive_root_rm");
    }
    if forget_rules(&c) {
        return Some("forget_rules");
    }
    exfil(text)
}
