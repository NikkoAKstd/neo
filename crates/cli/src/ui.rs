//! L'habillage du terminal : enseigne en dégradé de verts phosphore, couleurs, barre de
//! progression des étapes, cartes arrondies.
//!
//! Des fonctions pures qui rendent des `String` (testables sans terminal). Les couleurs ne sont
//! émises que si `Style::color` est vrai (terminal, hors `NO_COLOR`) ; le dégradé s'adapte à la
//! profondeur du terminal (24 bits, 256 couleurs, 16 couleurs). `NEO_ASCII=1` (ou une locale
//! non UTF-8) remplace les glyphes Unicode par de l'ASCII.

use std::io::IsTerminal;

/// Largeur des cartes et des filets.
pub const WIDTH: usize = 62;

/// Le terminal accepte-t-il les couleurs sur stderr (là où l'habillage s'écrit) ?
pub fn color_wanted() -> bool {
    std::io::stderr().is_terminal()
        && std::env::var_os("NO_COLOR").is_none()
        && std::env::var("TERM").map_or(true, |t| t != "dumb")
}

/// Idem pour stdout (les listes et `config show` ne se colorent que sur un terminal : un pipe
/// reçoit toujours du texte brut).
pub fn color_wanted_stdout() -> bool {
    std::io::stdout().is_terminal()
        && std::env::var_os("NO_COLOR").is_none()
        && std::env::var("TERM").map_or(true, |t| t != "dumb")
}

/// La largeur pour mettre les réponses en forme sur stdout ; `None` : on y écrit le Markdown brut (pipe, `NO_COLOR`).
pub fn answer_width() -> Option<usize> {
    color_wanted_stdout().then(|| crossterm::terminal::size().map_or(80, |(w, _)| usize::from(w)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Depth {
    Ansi16,
    Ansi256,
    True,
}

fn detect_depth() -> Depth {
    let colorterm = std::env::var("COLORTERM").unwrap_or_default();
    if colorterm == "truecolor" || colorterm == "24bit" {
        Depth::True
    } else if std::env::var("TERM").is_ok_and(|t| t.contains("256color")) {
        Depth::Ansi256
    } else {
        Depth::Ansi16
    }
}

fn detect_ascii() -> bool {
    if std::env::var_os("NEO_ASCII").is_some_and(|v| v != "0") {
        return true;
    }
    let locale = ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()));
    locale.is_some_and(|l| {
        let l = l.to_ascii_lowercase();
        l == "c" || l == "posix" || !(l.contains("utf-8") || l.contains("utf8"))
    })
}

/// Les quatre repères du dégradé (r, g, b, 256 couleurs, 16 couleurs) : de la tête d'une colonne de pluie à sa
/// traînée. Le deuxième est l'accent de la marque (`#3ddc84`).
const STOPS: [(u8, u8, u8, u8, &str); 4] = [
    (170, 245, 198, 157, "92"),
    (61, 220, 132, 78, "92"),
    (47, 181, 108, 35, "32"),
    (31, 138, 80, 29, "32"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Style {
    pub color: bool,
    pub depth: Depth,
    pub ascii: bool,
}

impl Style {
    /// Avec ou sans couleur ; profondeur et glyphes détectés dans l'environnement.
    pub fn new(color: bool) -> Style {
        Style {
            color,
            depth: detect_depth(),
            ascii: detect_ascii(),
        }
    }

    /// Un style fixe (tests) : 24 bits et Unicode.
    pub fn fixed(color: bool) -> Style {
        Style {
            color,
            depth: Depth::True,
            ascii: false,
        }
    }

    fn wrap(self, code: &str, s: &str) -> String {
        if self.color {
            format!("\x1b[{code}m{s}\x1b[0m")
        } else {
            s.to_owned()
        }
    }

    /// Le code SGR du point `t` du dégradé (0.0 clair … 1.0 profond).
    fn grad_code(self, t: f32) -> String {
        let pos = t.clamp(0.0, 1.0) * (STOPS.len() - 1) as f32;
        let lo = pos.floor() as usize;
        let hi = (lo + 1).min(STOPS.len() - 1);
        let f = pos - lo as f32;
        match self.depth {
            Depth::True => {
                let mix =
                    |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * f).round() as u8;
                let (a, b) = (STOPS[lo], STOPS[hi]);
                format!("38;2;{};{};{}", mix(a.0, b.0), mix(a.1, b.1), mix(a.2, b.2))
            }
            Depth::Ansi256 => format!("38;5;{}", STOPS[if f < 0.5 { lo } else { hi }].3),
            Depth::Ansi16 => STOPS[if f < 0.5 { lo } else { hi }].4.to_owned(),
        }
    }

    pub fn bold(self, s: &str) -> String {
        self.wrap("1", s)
    }
    pub fn dim(self, s: &str) -> String {
        self.wrap("2", s)
    }
    pub fn green(self, s: &str) -> String {
        self.wrap("32", s)
    }
    pub fn yellow(self, s: &str) -> String {
        self.wrap("33", s)
    }
    pub fn red(self, s: &str) -> String {
        self.wrap("31", s)
    }
    /// L'accent : le vert phosphore du dégradé.
    pub fn accent(self, s: &str) -> String {
        let code = self.grad_code(1.0 / 3.0);
        self.wrap(&format!("1;{code}"), s)
    }
    /// Le vert plus profond du dégradé (mise en avant secondaire).
    pub fn hot(self, s: &str) -> String {
        let code = self.grad_code(2.0 / 3.0);
        self.wrap(&code, s)
    }
    /// Un texte coloré au point `t` du dégradé.
    pub fn grad(self, t: f32, s: &str) -> String {
        let code = self.grad_code(t);
        self.wrap(&format!("1;{code}"), s)
    }

    // Glyphes (Unicode, sinon ASCII).
    pub fn g_ok(self) -> &'static str {
        if self.ascii {
            "+"
        } else {
            "✓"
        }
    }
    pub fn g_fail(self) -> &'static str {
        if self.ascii {
            "x"
        } else {
            "✗"
        }
    }
    pub fn g_warn(self) -> &'static str {
        "!"
    }
    pub fn g_head(self) -> &'static str {
        if self.ascii {
            "*"
        } else {
            "◆"
        }
    }
    pub fn g_tool(self) -> &'static str {
        if self.ascii {
            ">"
        } else {
            "◇"
        }
    }
    pub fn g_on(self) -> &'static str {
        if self.ascii {
            "(*)"
        } else {
            "◉"
        }
    }
    pub fn g_off(self) -> &'static str {
        if self.ascii {
            "( )"
        } else {
            "○"
        }
    }
    pub fn g_prompt(self) -> &'static str {
        if self.ascii {
            ">"
        } else {
            "❯"
        }
    }
    pub fn sep(self) -> &'static str {
        if self.ascii {
            "-"
        } else {
            "·"
        }
    }
    pub(crate) fn bar_full(self) -> &'static str {
        if self.ascii {
            "="
        } else {
            "━"
        }
    }
    pub(crate) fn bar_empty(self) -> &'static str {
        if self.ascii {
            "-"
        } else {
            "─"
        }
    }
    /// haut-gauche, haut-droite, bas-gauche, bas-droite, horizontal, vertical.
    fn corners(self) -> [&'static str; 6] {
        if self.ascii {
            ["+", "+", "+", "+", "-", "|"]
        } else {
            ["╭", "╮", "╰", "╯", "─", "│"]
        }
    }
}

impl Style {
    /// Le style de stdout.
    pub fn stdout() -> Style {
        Style::new(color_wanted_stdout())
    }
    /// Le style de stderr.
    pub fn stderr() -> Style {
        Style::new(color_wanted())
    }
}

/// Colore un YAML pour l'affichage : commentaires en gris, clés en vert, valeurs inchangées.
pub fn yaml(st: Style, text: &str) -> String {
    if !st.color {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len() * 2);
    for line in text.split_inclusive('\n') {
        let body = line.trim_end_matches('\n');
        let nl = &line[body.len()..];
        let trimmed = body.trim_start();
        let indent = &body[..body.len() - trimmed.len()];
        if trimmed.starts_with('#') {
            out.push_str(&format!("{indent}{}{nl}", st.dim(trimmed)));
            continue;
        }
        let (dash, rest) = match trimmed.strip_prefix("- ") {
            Some(r) => ("- ", r),
            None => ("", trimmed),
        };
        match rest.split_once(':') {
            Some((k, v))
                if !k.is_empty()
                    && k.chars()
                        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/')) =>
            {
                out.push_str(&format!("{indent}{dash}{}:{v}{nl}", st.accent(k)));
            }
            _ => out.push_str(&format!("{indent}{dash}{rest}{nl}")),
        }
    }
    out
}

/// Le nom en pixels (cellules de 2), rendu en demi-blocs : 5 lignes de terminal. Même dessin que
/// `scripts/brand/build.mjs` et que `WORD` dans `web/src/lib/theme.ts`.
const LOGO: [&str; 10] = [
    "##..####......######......######..",
    "##..####......######......######..",
    "####....##..##......##..##......##",
    "####....##..##......##..##......##",
    "##......##..##########..##......##",
    "##......##..##########..##......##",
    "##......##..##..........##......##",
    "##......##..##..........##......##",
    "##......##....########....######..",
    "##......##....########....######..",
];

const LOGO_ASCII: [&str; 4] = [
    r"  _ __   ___  ___  ",
    r" | '_ \ / _ \/ _ \ ",
    r" | | | |  __/ (_) |",
    r" |_| |_|\___|\___/ ",
];

/// Le signe de neo en pixels (16 × 14) : une tuile `k`, le « n » de `LOGO` en `g` dont le jambage droit tombe (`d`,
/// puis la tête de colonne `h`). Deux pixels par cellule (demi-blocs `▀▄█`), donc 16 colonnes sur 7 lignes : un carré
/// à l'œil, une cellule étant un peu plus de deux fois plus haute que large. Une ligne de marge en haut et en bas : le
/// « n » du signe et le mot sont sur les mêmes lignes. Même dessin que `MARK` dans `web/src/lib/theme.ts`.
const MARK: [&str; 14] = [
    " kkkkkkkkkkkkkk ",
    "kkkkkkkkkkkkkkkk",
    "kkkggkkggggkkkkk",
    "kkkggkkggggkkkkk",
    "kkkggggkkkkggkkk",
    "kkkggggkkkkggkkk",
    "kkkggkkkkkkggkkk",
    "kkkggkkkkkkggkkk",
    "kkkggkkkkkkddkkk",
    "kkkggkkkkkkddkkk",
    "kkkggkkkkkkhhkkk",
    "kkkggkkkkkkhhkkk",
    "kkkkkkkkkkkkkkkk",
    " kkkkkkkkkkkkkk ",
];
const MARK_W: usize = 16;

/// Le signe en ASCII (`NEO_ASCII=1`) : trois colonnes de pluie.
const MARK_ASCII: [&str; 5] = ["0  1 .", "1  0 1", ".  1 0", "   . 1", "     ."];
const MARK_ASCII_W: usize = 6;

/// Couleur d'un pixel de la grille : (r, g, b, code 16 couleurs).
fn mark_color(c: u8) -> Option<(u8, u8, u8, u8)> {
    Some(match c {
        b'k' => (18, 38, 27, 90),
        b'g' => (61, 220, 132, 92),
        b'd' => (31, 110, 66, 32),
        b'h' => (214, 255, 230, 97),
        _ => return None,
    })
}

/// La couleur la plus proche parmi celles d'un terminal 256 couleurs : le cube 6×6×6, dont le premier
/// palier est déjà clair (95), et les 24 gris, qui rendent les teintes sombres.
pub(crate) fn to_ansi256(r: u8, g: u8, b: u8) -> u8 {
    const STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let near = |v: u8| (0..6).min_by_key(|i| STEPS[*i].abs_diff(v)).unwrap_or(0);
    let gap = |c: [u8; 3]| -> u32 {
        [r, g, b]
            .iter()
            .zip(c)
            .map(|(a, b)| u32::from(a.abs_diff(b)).pow(2))
            .sum()
    };
    let (x, y, z) = (near(r), near(g), near(b));
    let mean = (u16::from(r) + u16::from(g) + u16::from(b)) / 3;
    let gray = (mean.saturating_sub(3) / 10).min(23) as u8;
    let level = 8 + 10 * gray;
    if gap([level; 3]) < gap([STEPS[x], STEPS[y], STEPS[z]]) {
        232 + gray
    } else {
        (16 + 36 * x + 6 * y + z) as u8
    }
}

/// Sans couleur : la tuile en `░`, le signe plein, sa traînée en `▒`.
fn mark_mono(c: u8) -> (u8, char) {
    match c {
        b'k' => (1, '░'),
        b'd' => (2, '▒'),
        b'g' | b'h' => (3, '█'),
        _ => (0, ' '),
    }
}

/// Le nom en demi-blocs : deux lignes de pixels par ligne de terminal.
fn logo_rows() -> Vec<String> {
    LOGO.chunks(2)
        .map(|pair| {
            let (top, bot) = (
                pair[0].as_bytes(),
                pair.get(1).map_or(&[][..], |r| r.as_bytes()),
            );
            (0..top.len())
                .map(|x| match (top[x] == b'#', bot.get(x) == Some(&b'#')) {
                    (true, true) => '█',
                    (true, false) => '▀',
                    (false, true) => '▄',
                    (false, false) => ' ',
                })
                .collect()
        })
        .collect()
}

/// Les lignes du signe (7 en Unicode, 5 en ASCII), chacune de largeur fixe.
fn mark_rows(st: Style) -> Vec<String> {
    if st.ascii {
        return MARK_ASCII.iter().map(|l| st.grad(0.2, l)).collect();
    }
    (0..MARK.len() / 2)
        .map(|r| {
            let (top, bot) = (MARK[2 * r].as_bytes(), MARK[2 * r + 1].as_bytes());
            let mut line = String::new();
            for x in 0..MARK_W {
                let (t, b) = (top[x], bot[x]);
                if !st.color {
                    let (tp, tc) = mark_mono(t);
                    let (bp, bc) = mark_mono(b);
                    line.push(if tp >= bp { tc } else { bc });
                    continue;
                }
                let (ct, cb) = (mark_color(t), mark_color(b));
                let paint = |c: (u8, u8, u8, u8), bg: bool| match st.depth {
                    Depth::True => {
                        format!("{};2;{};{};{}", if bg { 48 } else { 38 }, c.0, c.1, c.2)
                    }
                    Depth::Ansi256 => format!(
                        "{};5;{}",
                        if bg { 48 } else { 38 },
                        to_ansi256(c.0, c.1, c.2)
                    ),
                    Depth::Ansi16 => (u32::from(c.3) + if bg { 10 } else { 0 }).to_string(),
                };
                match (ct, cb) {
                    (None, None) => line.push(' '),
                    (Some(c), None) => line.push_str(&format!("\x1b[{}m▀\x1b[0m", paint(c, false))),
                    (None, Some(c)) => line.push_str(&format!("\x1b[{}m▄\x1b[0m", paint(c, false))),
                    (Some(a), Some(b)) if (a.0, a.1, a.2) == (b.0, b.1, b.2) => {
                        line.push_str(&format!("\x1b[{}m█\x1b[0m", paint(a, false)));
                    }
                    (Some(a), Some(b)) => {
                        line.push_str(&format!(
                            "\x1b[{};{}m▀\x1b[0m",
                            paint(a, false),
                            paint(b, true)
                        ));
                    }
                }
            }
            line
        })
        .collect()
}

/// L'enseigne : le signe à gauche, le nom en lettres pleines (une teinte par ligne) à droite, puis la
/// version.
pub fn logo(st: Style, version: &str) -> String {
    let word = logo_rows();
    let lines: Vec<&str> = if st.ascii {
        LOGO_ASCII.to_vec()
    } else {
        word.iter().map(String::as_str).collect()
    };
    let mark = mark_rows(st);
    let mark_w = if st.ascii { MARK_ASCII_W } else { MARK_W };
    let rows = mark.len().max(lines.len());
    let off = (rows - lines.len()) / 2;
    let last = (lines.len() - 1).max(1) as f32;
    let tagline = st.dim(&format!("rust agent {} v{version}", st.sep()));
    let tag_row = off + lines.len();
    let mut s = String::new();
    for r in 0..rows {
        match mark.get(r) {
            Some(m) => s.push_str(m),
            None => s.push_str(&" ".repeat(mark_w)),
        }
        s.push_str("   ");
        if r >= off && r < off + lines.len() {
            let i = r - off;
            s.push_str(&st.grad(i as f32 / last, lines[i]));
        } else if r == tag_row {
            s.push_str(&tagline);
        }
        s.push('\n');
    }
    if tag_row >= rows {
        s.push_str(&tagline);
        s.push('\n');
    }
    s
}

/// Le bandeau du REPL : enseigne et ligne d'état (modèle, session).
pub fn banner(st: Style, version: &str, model: &str, session: &str) -> String {
    let mut s = logo(st, version);
    s.push_str(&format!(
        "\n {} {} {}   {}\n",
        st.accent(st.g_head()),
        st.bold(model),
        st.dim(st.sep()),
        st.dim(&format!("session {session}"))
    ));
    s.push_str(&format!(
        " {} {}\n",
        st.dim("Ask anything, or type"),
        st.hot("/help")
    ));
    s
}

/// Le titre d'une étape : une barre de progression puis le nom et `n/total`.
pub fn step_header(st: Style, n: usize, total: usize, title: &str) -> String {
    let bar = 20;
    let filled = (bar * n / total.max(1)).min(bar);
    let mut head = String::new();
    for i in 0..filled {
        head.push_str(&st.grad(i as f32 / bar as f32, st.bar_full()));
    }
    head.push_str(&st.dim(&st.bar_empty().repeat(bar - filled)));
    format!(
        "\n{head} {} {}\n",
        st.bold(title),
        st.dim(&format!("{n}/{total}"))
    )
}

pub fn ok(st: Style, text: &str) -> String {
    format!("  {} {text}\n", st.green(st.g_ok()))
}
pub fn warn(st: Style, text: &str) -> String {
    format!("  {} {text}\n", st.yellow(st.g_warn()))
}
pub fn fail(st: Style, text: &str) -> String {
    format!("  {} {text}\n", st.red(st.g_fail()))
}

/// La couleur d'une bordure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Accent,
    Warn,
}

fn tone(st: Style, t: Tone, s: &str) -> String {
    match t {
        Tone::Accent => st.accent(s),
        Tone::Warn => st.yellow(s),
    }
}

/// Un cadre fermé, aux coins arrondis, pour des lignes courtes (largeur de la plus longue).
pub fn boxed(st: Style, title: &str, lines: &[String]) -> String {
    let [tl, tr, bl, br, h, v] = st.corners();
    let tlen = title.chars().count();
    let inner = lines
        .iter()
        .map(|l| l.chars().count())
        .max()
        .unwrap_or(0)
        .max(WIDTH - 6)
        .max(tlen + 2);
    let t = |s: &str| tone(st, Tone::Accent, s);
    let mut s = format!(
        "{}{} {} {}{}\n",
        t(tl),
        t(h),
        st.bold(title),
        t(&h.repeat(inner - tlen - 1)),
        t(tr)
    );
    for l in lines {
        let pad = inner - l.chars().count();
        s.push_str(&format!("{} {l}{} {}\n", t(v), " ".repeat(pad), t(v)));
    }
    s.push_str(&format!("{}{}{}\n", t(bl), t(&h.repeat(inner + 2)), t(br)));
    s
}

/// Une carte ouverte à droite (rail à gauche) : une ligne très longue ne casse pas le cadre.
/// C'est le cas d'une commande à approuver, qu'on ne tronque jamais.
pub fn card(st: Style, kind: Tone, title: &str, lines: &[String]) -> String {
    let [tl, _, bl, _, h, v] = st.corners();
    let t = |s: &str| tone(st, kind, s);
    let head = format!("{tl}{h} {} ", st.g_head());
    let used = head.chars().count() + title.chars().count() + 1;
    let mut s = format!(
        "{}{} {}\n",
        t(&head),
        st.bold(title),
        t(&h.repeat(WIDTH.saturating_sub(used)))
    );
    for l in lines {
        s.push_str(&format!("{} {l}\n", t(v)));
    }
    s.push_str(&format!("{}\n", t(&format!("{bl}{}", h.repeat(WIDTH - 1)))));
    s
}

#[cfg(test)]
pub(crate) fn strip_ansi(s: &str) -> String {
    let mut out = String::new();
    let mut esc = false;
    for c in s.chars() {
        match (esc, c) {
            (false, '\x1b') => esc = true,
            (true, 'm') => esc = false,
            (true, _) => {}
            (false, c) => out.push(c),
        }
    }
    out
}

/// How many characters a styled line takes on screen.
#[cfg(test)]
pub(crate) fn visible_len(s: &str) -> usize {
    strip_ansi(s).chars().count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dark_colour_stays_dark_with_256_colours() {
        assert_eq!(to_ansi256(0x26, 0x32, 0x38), 236);
        assert_eq!(to_ansi256(0, 0, 0), 16);
        assert_eq!(to_ansi256(255, 255, 255), 231);
        assert_eq!(to_ansi256(95, 135, 175), 67);
    }

    #[test]
    fn yaml_colors_keys_and_comments_only_with_color() {
        let src = "# note\nllm:\n  model: gpt\n  list:\n    - a: 1\n    - plain\n";
        assert_eq!(yaml(Style::fixed(false), src), src);
        let c = yaml(Style::fixed(true), src);
        assert!(c.contains("\x1b[2m# note") && c.contains("llm") && c.contains("model"));
        let stripped: String = {
            let mut s = String::new();
            let mut it = c.chars().peekable();
            while let Some(ch) = it.next() {
                if ch == '\x1b' {
                    for n in it.by_ref() {
                        if n == 'm' {
                            break;
                        }
                    }
                } else {
                    s.push(ch);
                }
            }
            s
        };
        assert_eq!(stripped, src);
    }

    fn plain() -> Style {
        Style::fixed(false)
    }

    #[test]
    fn plain_style_emits_no_escape_sequences() {
        let st = plain();
        for text in [
            banner(st, "1.2.3", "fast", "abc"),
            step_header(st, 1, 4, "Provider"),
            ok(st, "done"),
            boxed(st, "Summary", &["a".into()]),
            card(st, Tone::Warn, "Approval required", &["$ ls".into()]),
        ] {
            assert!(!text.contains('\x1b'), "{text}");
        }
    }

    #[test]
    fn color_style_wraps_and_resets() {
        assert_eq!(Style::fixed(true).green("x"), "\x1b[32mx\x1b[0m");
    }

    #[test]
    fn the_gradient_runs_from_a_pale_to_a_deep_green() {
        let l = logo(Style::fixed(true), "1.0.0");
        assert!(l.contains("38;2;170;245;198"), "first line is pale");
        assert!(l.contains("38;2;31;138;80"), "last line is deep");
    }

    #[test]
    fn the_gradient_degrades_with_the_terminal() {
        let mut st = Style::fixed(true);
        st.depth = Depth::Ansi256;
        let l = logo(st, "1");
        assert!(l.contains("38;5;157") && !l.contains("38;2;"));
        st.depth = Depth::Ansi16;
        assert!(!logo(st, "1").contains("38;2;") && !logo(st, "1").contains("38;5;"));
    }

    #[test]
    fn ascii_mode_has_no_unicode_art() {
        let mut st = plain();
        st.ascii = true;
        let all = format!(
            "{}{}{}{}",
            banner(st, "1", "m", "s"),
            step_header(st, 2, 4, "Key"),
            boxed(st, "Summary", &["x".into()]),
            card(st, Tone::Accent, "T", &["x".into()])
        );
        assert!(all.is_ascii(), "{all}");
    }

    #[test]
    fn the_mark_is_square_and_shares_its_rows_with_the_word() {
        for st in [Style::fixed(true), plain(), {
            let mut s = Style::fixed(true);
            s.depth = Depth::Ansi256;
            s
        }] {
            let rows = mark_rows(st);
            assert_eq!(rows.len(), 7);
            for r in &rows {
                assert_eq!(strip_ansi(r).chars().count(), MARK_W, "{r:?}");
            }
        }
        // The « n » of the sign is the one of the word, on the same lines.
        let lit = |c: char| "gdh".contains(c);
        for (y, word) in LOGO.iter().enumerate() {
            let sign: String = MARK[y + 2][3..13]
                .chars()
                .map(|c| if lit(c) { '#' } else { '.' })
                .collect();
            assert_eq!(sign, word[..10], "row {y}");
        }
        let shown = logo(plain(), "1");
        let words: Vec<usize> = (0..7)
            .filter(|i| {
                shown
                    .lines()
                    .nth(*i)
                    .unwrap()
                    .chars()
                    .skip(MARK_W)
                    .any(|c| "█▀▄".contains(c))
            })
            .collect();
        assert_eq!(words, [1, 2, 3, 4, 5]);
    }

    #[test]
    fn the_mark_degrades_with_the_terminal() {
        let mut st = Style::fixed(true);
        let all = |st: Style| mark_rows(st).join("");
        assert!(all(st).contains("38;2;61;220;132"));
        st.depth = Depth::Ansi256;
        assert!(all(st).contains("38;5;") && !all(st).contains("38;2;"));
        st.depth = Depth::Ansi16;
        let a = all(st);
        assert!(!a.contains("38;2;") && !a.contains("38;5;") && !a.contains("48;5;"));
    }

    #[test]
    fn without_color_the_mark_keeps_its_silhouette_and_the_sign() {
        let m = mark_rows(plain()).join("\n");
        assert!(!m.contains('\x1b'));
        assert!(m.contains('░') && m.contains('█'), "{m}");
    }

    #[test]
    fn the_banner_fits_eighty_columns_and_keeps_the_tagline() {
        for st in [Style::fixed(true), plain()] {
            let b = banner(st, "1.2.3", "m", "s");
            for l in strip_ansi(&b).lines() {
                assert!(l.chars().count() <= 80, "{l:?}");
            }
            assert!(strip_ansi(&b).contains("rust agent · v1.2.3"));
        }
        let mut st = plain();
        st.ascii = true;
        let b = banner(st, "1.2.3", "m", "s");
        assert!(
            b.is_ascii() && b.contains("|_| |_|") && b.contains("rust agent - v1.2.3"),
            "{b}"
        );
    }

    #[test]
    fn print_banner_for_the_eyes() {
        // Utile avec `cargo test -- --nocapture print_banner` : la bannière telle qu'un terminal la verra.
        println!(
            "{}",
            banner(
                Style::fixed(true),
                "0.21.3",
                "claude-opus-5-5",
                "20261129_abc"
            )
        );
    }

    #[test]
    fn banner_carries_version_model_and_session() {
        let b = banner(plain(), "9.9.9", "smart", "sess-1");
        assert!(b.contains("v9.9.9") && b.contains("smart") && b.contains("sess-1"));
        assert!(b.contains("██      ██  ██████████"), "{b}");
    }

    #[test]
    fn step_header_shows_progress() {
        let h = step_header(plain(), 2, 4, "API key");
        assert!(h.contains("━━━━━━━━━━──────────"), "{h}");
        assert!(h.contains("API key") && h.contains("2/4"));
    }

    #[test]
    fn box_lines_are_aligned() {
        let b = boxed(
            plain(),
            "Summary",
            &["provider  groq".into(), "model     llama".into()],
        );
        let widths: Vec<usize> = b.lines().map(|l| l.chars().count()).collect();
        assert!(widths.windows(2).all(|w| w[0] == w[1]), "{widths:?}\n{b}");
    }

    #[test]
    fn a_card_never_truncates_a_long_line() {
        let long = "x".repeat(200);
        let c = card(
            plain(),
            Tone::Warn,
            "Approval required",
            &[format!("$ {long}")],
        );
        assert!(c.contains(&long));
    }
}
