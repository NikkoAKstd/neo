//! Le Markdown des réponses, mis en forme au fil de l'eau pour un terminal : titres, gras, code, listes, citations et
//! tableaux alignés. N'est branché que si stdout est un terminal en couleurs : un pipe reçoit toujours le texte brut.
//!
//! Rien n'est perdu ni réécrit : seules les marques comprises (`**`, `` ` ``, `#`…) deviennent du style, et les blocs de
//! code gardent leurs lignes telles quelles, donc copiables.

use unicode_width::UnicodeWidthStr;

use crate::ui::Style;

/// Une ligne de tableau est retenue jusqu'à la fin du tableau ; au-delà, il sort tel quel.
const MAX_TABLE_ROWS: usize = 200;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Line {
    /// Début de ligne : `held` attend de savoir ce que c'est.
    Head,
    Text,
    Heading,
    /// Une ligne d'un bloc de code, déjà reconnue comme telle.
    Code,
}

pub struct Markdown {
    st: Style,
    /// Largeur du terminal : un tableau plus large sort tel quel.
    width: usize,
    line: Line,
    /// Caractères retenus : le début d'une ligne, ou des `*` dont la suite décide.
    held: String,
    /// La clôture attendue (`` ``` `` ou plus) dans un bloc de code.
    fence: Option<String>,
    bold: bool,
    code: bool,
    prev: char,
    table: Vec<String>,
}

impl Markdown {
    pub fn new(st: Style, width: usize) -> Markdown {
        Markdown {
            st,
            width,
            line: Line::Head,
            held: String::new(),
            fence: None,
            bold: false,
            code: false,
            prev: ' ',
            table: Vec::new(),
        }
    }

    /// Un morceau de réponse, tel qu'il s'affiche. Peut être vide : la fin de la marque n'est pas encore là.
    pub fn push(&mut self, text: &str) -> String {
        let mut out = String::new();
        for c in text.chars().filter(|c| *c != '\r') {
            self.step(c, &mut out);
        }
        out
    }

    /// La réponse s'arrête ici : ce qui était retenu sort, et le style revient à la normale.
    pub fn finish(&mut self) -> String {
        let mut out = String::new();
        let held = std::mem::take(&mut self.held);
        if self.line == Line::Head && is_row(&held) && !self.table.is_empty() {
            self.table.push(held);
            self.end_table(&mut out);
            // La dernière ligne n'avait pas de retour : l'appelant ferme la ligne lui-même.
            out.truncate(out.trim_end_matches('\n').len());
        } else {
            self.end_table(&mut out);
            if self.fence.is_some() {
                out.push_str(&if held.trim_start().starts_with("```") {
                    self.st.dim(&held)
                } else {
                    held
                });
            } else if self.line == Line::Head {
                out.push_str(&self.whole_line(&held));
            } else {
                out.push_str(&held);
            }
        }
        if self.styled() {
            out.push_str("\x1b[0m");
        }
        *self = Markdown::new(self.st, self.width);
        out
    }

    fn styled(&self) -> bool {
        self.bold || self.code || self.line == Line::Heading
    }

    fn step(&mut self, c: char, out: &mut String) {
        match self.line {
            Line::Head if c == '\n' => {
                let held = std::mem::take(&mut self.held);
                self.head_line(&held, out);
            }
            Line::Head => {
                self.held.push(c);
                self.head(out);
            }
            Line::Code => {
                out.push(c);
                if c == '\n' {
                    self.line = Line::Head;
                }
            }
            Line::Text | Line::Heading => self.inline(c, out),
        }
    }

    /// Une ligne entière restée en attente jusqu'à son retour.
    fn head_line(&mut self, held: &str, out: &mut String) {
        if let Some(close) = &self.fence {
            if held.trim() == close {
                self.fence = None;
                out.push_str(&self.st.dim(held));
            } else {
                out.push_str(held);
            }
        } else if is_row(held) {
            self.table.push(held.to_owned());
            if self.table.len() >= MAX_TABLE_ROWS {
                self.end_table(out);
            }
            return;
        } else {
            self.end_table(out);
            if let Some(ticks) = opening_fence(held) {
                self.fence = Some(ticks);
                out.push_str(&self.st.dim(held));
            } else {
                out.push_str(&self.whole_line(held));
            }
        }
        out.push('\n');
    }

    /// Une ligne complète qui n'a pas eu besoin d'être mise en forme plus tôt (vide, filet, début de marque seul).
    fn whole_line(&self, s: &str) -> String {
        let t = s.trim();
        if t.len() >= 3 && ['-', '*', '_'].iter().any(|m| t.chars().all(|c| c == *m)) {
            let rule = if self.st.ascii { "-" } else { "─" };
            return self.st.dim(&rule.repeat(self.width.clamp(3, 40)));
        }
        s.to_owned()
    }

    /// `held` en dit-il assez pour savoir ce qu'est la ligne ? Sinon, on attend le caractère suivant.
    fn head(&mut self, out: &mut String) {
        let body = self.held.trim_start().to_owned();
        let indent = self.held[..self.held.len() - body.len()].to_owned();
        if body.is_empty() {
            return;
        }
        if let Some(close) = &self.fence {
            if close.starts_with(body.trim_end()) {
                return;
            }
            out.push_str(&std::mem::take(&mut self.held));
            self.line = Line::Code;
            return;
        }
        let first = body.chars().next().unwrap_or(' ');
        let run = body.chars().take_while(|c| *c == first).count();
        let next = body.chars().nth(run);
        match first {
            // Tableau et bloc de code : toute la ligne.
            '|' => return,
            '`' if next.is_none() || run >= 3 => return,
            '#' if run <= 6 => match next {
                None => return,
                Some(' ') => {
                    self.end_table(out);
                    self.held.clear();
                    self.line = Line::Heading;
                    out.push_str(&self.sgr());
                    return;
                }
                Some(_) => {}
            },
            '-' | '*' | '_' if next.is_none() => return,
            '-' | '*' | '+' if run == 1 && next == Some(' ') => {
                self.end_table(out);
                self.held.clear();
                self.line = Line::Text;
                let dot = if self.st.ascii { "-" } else { "•" };
                out.push_str(&format!("{indent}{} ", self.st.hot(dot)));
                return;
            }
            '+' if next.is_none() => return,
            '>' if next.is_none() => return,
            '>' => {
                self.end_table(out);
                self.held.clear();
                self.line = Line::Text;
                let bar = if self.st.ascii { "|" } else { "▎" };
                out.push_str(&format!("{indent}{} ", self.st.dim(bar)));
                for c in body.chars().skip(1).skip_while(|c| *c == ' ') {
                    self.inline(c, out);
                }
                return;
            }
            _ => {}
        }
        // Du texte ordinaire : ce qui était retenu suit le même chemin que la suite.
        self.end_table(out);
        self.line = Line::Text;
        let held = std::mem::take(&mut self.held);
        for c in held.chars() {
            self.inline(c, out);
        }
    }

    /// Le corps d'une ligne : gras et code, caractère par caractère.
    fn inline(&mut self, c: char, out: &mut String) {
        // Une ou deux étoiles attendent leur suite.
        if !self.held.is_empty() {
            let stars = std::mem::take(&mut self.held);
            if stars == "*" && c == '*' {
                if self.bold && !self.prev.is_whitespace() {
                    self.bold = false;
                    self.restyle(out);
                    self.prev = '*';
                } else {
                    self.held = "**".into();
                }
                return;
            }
            if stars == "**" && !c.is_whitespace() && c != '*' {
                self.bold = true;
                self.restyle(out);
            } else {
                out.push_str(&stars);
                self.prev = '*';
            }
        }
        match c {
            '\n' => {
                if self.styled() {
                    out.push_str("\x1b[0m");
                }
                self.bold = false;
                self.code = false;
                self.line = Line::Head;
                out.push('\n');
            }
            '`' => {
                self.code = !self.code;
                self.restyle(out);
            }
            '*' if !self.code => {
                self.held.push('*');
                return;
            }
            c => out.push(c),
        }
        self.prev = c;
    }

    /// Le style courant, posé après une remise à zéro.
    fn restyle(&self, out: &mut String) {
        out.push_str("\x1b[0m");
        out.push_str(&self.sgr());
    }

    fn sgr(&self) -> String {
        let mut s = String::new();
        if self.line == Line::Heading {
            s.push_str(&open(self.st.accent("\0")));
        }
        if self.bold {
            s.push_str("\x1b[1m");
        }
        if self.code {
            s.push_str(&open(self.st.hot("\0")));
        }
        s
    }

    /// Le tableau retenu : aligné s'il tient dans le terminal, tel quel sinon (ou si ce n'en est pas un).
    fn end_table(&mut self, out: &mut String) {
        let raw = std::mem::take(&mut self.table);
        if raw.is_empty() {
            return;
        }
        match table(&raw, self.st, self.width) {
            Some(t) => out.push_str(&t),
            None => {
                for r in raw {
                    out.push_str(&r);
                    out.push('\n');
                }
            }
        }
    }
}

/// Le code d'ouverture d'un style de `ui::Style` (tout ce qui précède le texte).
fn open(styled: String) -> String {
    styled.split('\0').next().unwrap_or_default().to_owned()
}

fn is_row(line: &str) -> bool {
    let t = line.trim();
    t.len() > 1 && t.starts_with('|')
}

/// Les accents graves qui ouvrent un bloc de code (`` ```rust ``).
fn opening_fence(line: &str) -> Option<String> {
    let t = line.trim_start();
    let n = t.chars().take_while(|c| *c == '`').count();
    (n >= 3 && !t[n..].contains('`')).then(|| "`".repeat(n))
}

fn cells(row: &str) -> Vec<String> {
    let t = row.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let t = t.strip_suffix('|').unwrap_or(t);
    let mut out = vec![String::new()];
    let mut escaped = false;
    for c in t.chars() {
        match c {
            '|' if !escaped => out.push(String::new()),
            '|' => {
                // `\|` : une barre dans la cellule.
                if let Some(last) = out.last_mut() {
                    last.pop();
                    last.push('|');
                }
            }
            c => {
                if let Some(last) = out.last_mut() {
                    last.push(c);
                }
            }
        }
        escaped = c == '\\' && !escaped;
    }
    out.iter().map(|c| c.trim().to_owned()).collect()
}

/// Une cellule mise en forme, et sa largeur à l'écran.
fn cell(text: &str, st: Style) -> (String, usize) {
    let mut md = Markdown::new(st, 0);
    md.line = Line::Text;
    let mut shown = md.push(text);
    shown.push_str(&md.finish());
    let mut plain = String::new();
    let mut esc = false;
    for c in shown.chars() {
        match c {
            '\x1b' => esc = true,
            'm' if esc => esc = false,
            _ if esc => {}
            c => plain.push(c),
        }
    }
    (shown, plain.width())
}

fn table(raw: &[String], st: Style, width: usize) -> Option<String> {
    let rule = cells(raw.get(1)?);
    let is_rule = |c: &String| c.contains('-') && c.chars().all(|x| x == '-' || x == ':');
    if !rule.iter().all(is_rule) {
        return None;
    }
    let rows: Vec<Vec<(String, usize)>> = std::iter::once(&raw[0])
        .chain(&raw[2..])
        .map(|r| cells(r).iter().map(|c| cell(c, st)).collect())
        .collect();
    let cols = rows.iter().map(Vec::len).max()?;
    let mut wide = vec![1usize; cols];
    for r in &rows {
        for (w, (_, n)) in wide.iter_mut().zip(r) {
            *w = (*w).max(*n);
        }
    }
    if wide.iter().sum::<usize>() + 3 * (cols - 1) > width {
        return None;
    }
    let (bar, dash, cross) = if st.ascii {
        ("|", "-", "-+-")
    } else {
        ("│", "─", "─┼─")
    };
    let mut out = String::new();
    for (i, r) in rows.iter().enumerate() {
        for (c, w) in wide.iter().enumerate() {
            if c > 0 {
                out.push_str(&format!(" {} ", st.dim(bar)));
            }
            let (text, n) = r.get(c).map_or(("", 0), |(t, n)| (t.as_str(), *n));
            let pad = " ".repeat(w - n);
            let right = rule
                .get(c)
                .is_some_and(|x| x.ends_with(':') && !x.starts_with(':'));
            let text = if i == 0 && !text.is_empty() {
                st.bold(text)
            } else {
                text.to_owned()
            };
            if right {
                out.push_str(&pad);
                out.push_str(&text);
            } else {
                out.push_str(&text);
                if c + 1 < cols {
                    out.push_str(&pad);
                }
            }
        }
        out.push('\n');
        if i == 0 {
            let line: Vec<String> = wide.iter().map(|w| dash.repeat(*w)).collect();
            out.push_str(&st.dim(&line.join(cross)));
            out.push('\n');
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Le texte à l'écran, styles compris sous une forme lisible, quel que soit le découpage du flux.
    fn show(src: &str) -> String {
        let run = |size: usize| {
            let mut md = Markdown::new(Style::fixed(true), 80);
            let chars: Vec<char> = src.chars().collect();
            let mut out = String::new();
            for c in chars.chunks(size) {
                out.push_str(&md.push(&c.iter().collect::<String>()));
            }
            out + &md.finish()
        };
        let whole = run(10_000);
        for size in [1, 2, 3, 7] {
            assert_eq!(run(size), whole, "same screen in chunks of {size}");
        }
        whole
    }

    fn plain(src: &str) -> String {
        let mut out = String::new();
        let mut esc = false;
        for c in show(src).chars() {
            match c {
                '\x1b' => esc = true,
                'm' if esc => esc = false,
                _ if esc => {}
                c => out.push(c),
            }
        }
        out
    }

    #[test]
    fn prose_goes_through_untouched() {
        for s in [
            "Bonjour, ça va ?\nOui.\n",
            "2 * 3 * 4 = 24",
            "a ** b, snake_case, #hashtag, -5 degrés",
            "C:\\x\\y et 100 %",
            "*seul",
            "fin **",
            "-",
            "",
        ] {
            assert_eq!(show(s), s, "{s:?}");
        }
    }

    #[test]
    fn bold_code_headings_lists_and_quotes_lose_their_marks() {
        assert_eq!(show("un **mot** fort"), "un \x1b[0m\x1b[1mmot\x1b[0m fort");
        assert_eq!(plain("`a * b ** c` et **x `y` z**"), "a * b ** c et x y z");
        assert_eq!(plain("## Titre\ntexte"), "Titre\ntexte");
        assert_eq!(
            plain("- un\n  * deux\n1. trois\n"),
            "• un\n  • deux\n1. trois\n"
        );
        assert_eq!(
            plain("> cité\n**début** de ligne"),
            "▎ cité\ndébut de ligne"
        );
        assert!(plain("a\n\n---\n\nb").contains("────"));
    }

    #[test]
    fn style_never_leaks_past_a_line_or_the_end() {
        for s in [
            "**ouvert\nsuite",
            "`ouvert\nsuite",
            "# titre\nsuite",
            "**ouvert",
        ] {
            let out = show(s);
            let last = out.rfind("\x1b[0m").unwrap();
            assert!(!out[last + 4..].contains('\x1b'), "{out:?}");
            assert!(out.contains("\x1b[0m\nsuite") || s == "**ouvert", "{out:?}");
        }
    }

    #[test]
    fn code_blocks_keep_every_character() {
        let src = "```rust\nlet x = a ** b; // `ici`\n# pas un titre\n- ni une liste\n| ni | un tableau |\n```\nfin\n";
        assert_eq!(plain(src), src);
        // Une clôture plus longue garde les ``` de l'intérieur.
        let nested = "````md\n```\n**x**\n```\n````\n**y**";
        assert_eq!(plain(nested), "````md\n```\n**x**\n```\n````\ny");
        // Interrompu au milieu d'un bloc.
        assert_eq!(plain("```\nfoo"), "```\nfoo");
    }

    #[test]
    fn tables_are_aligned_when_they_fit() {
        let src = "| Nom | Prix |\n|---|---:|\n| **été** | 5 |\n| b \\| c | 120 |\n\nfin";
        assert_eq!(
            plain(src),
            "Nom   │ Prix\n──────┼─────\nété   │    5\nb | c │  120\n\nfin"
        );
        // Sans retour final, et trop large pour le terminal.
        assert!(plain("| a | b |\n|--|--|\n| 1 | 2 |").ends_with("1 │ 2"));
        let big = format!("| {} | b |\n|---|---|\n", "x".repeat(90));
        assert_eq!(plain(&big), big);
        assert_eq!(plain("| pas un tableau\nsuite"), "| pas un tableau\nsuite");
    }
}
