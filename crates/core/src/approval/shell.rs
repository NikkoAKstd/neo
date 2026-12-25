//! Lecteur de commandes shell pour les approbations (plancher et détection).
//!
//! Le lecteur ne EXÉCUTE rien et ne prétend pas être un shell complet : il lit une commande de la
//! façon dont `/bin/sh` en découpe les mots (guillemets, antislash, `$'...'` ANSI-C, `$IFS`,
//! continuations de ligne, commentaires, substitutions `$(...)`, `` `...` ``, `<(...)`, sous-shells,
//! groupes, redirections, documents ici) et en tire une liste PLATE de commandes. Chaque commande
//! porte ses mots DÉSHABILLÉS (la forme que verra le programme), ses redirections, sa place dans
//! une chaîne de tubes et les « couches » obtenues en pelant les enveloppes (`sudo`, `env`, `nice`,
//! `timeout`, `xargs`...). Les charges utiles que le shell réinterprète (`sh -c`, `eval`, `su -c`,
//! `env -S`, corps de document ici lu par un shell) sont lues à leur tour, avec des bornes.
//!
//! Bornes (temps linéaire, pas de retour arrière) : longueur de commande, nombre de commandes,
//! profondeur de substitution, profondeur de charges utiles imbriquées. Un dépassement positionne
//! [`Parsed::limit`] : l'appelant REFUSE (le plancher ne peut plus affirmer qu'il a tout lu).

/// Au plus ce nombre d'octets lus (le serveur refuse déjà plus de 8 Kio ; les charges utiles
/// décodées ne grossissent jamais, mais la borne reste).
pub const MAX_COMMAND_BYTES: usize = 64 * 1024;
/// Commandes lues au total (charges utiles comprises).
pub const MAX_COMMANDS: usize = 1024;
/// Imbrication de `$(...)`, `(...)`, `` ` `` : plus profond, c'est un refus.
pub const MAX_NESTING: usize = 32;
/// Imbrication de charges utiles réinterprétées (`eval` dans `sh -c` dans ...).
pub const MAX_PAYLOAD_DEPTH: usize = 8;
/// Mots d'une même commande.
const MAX_WORDS: usize = 2048;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Word {
    /// Le texte tel que le programme le recevra (guillemets et antislash retirés).
    pub text: String,
    /// Contient une expansion (`$VAR`, `${..}`, substitution) : la valeur réelle est inconnue.
    pub expands: bool,
    /// Contient un caractère de motif (`*`, `?`, `[`) NON protégé.
    pub glob: bool,
    /// Contient une accolade `{a,b}` non protégée (expansion en plusieurs mots).
    pub brace: bool,
    /// Une partie du mot était entre guillemets ou échappée.
    pub quoted: bool,
    /// `NOM=valeur` avec le nom (et le `=`) non protégés : une affectation.
    pub assignment: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NestKind {
    /// `$(...)`
    Subst,
    /// `` `...` ``
    Backtick,
    /// `<(...)`
    ProcIn,
    /// `>(...)`
    ProcOut,
    /// `( ... )`
    Group,
}

/// Une construction imbriquée : les commandes `first..end` de [`Parsed::cmds`] en viennent.
#[derive(Debug, Clone, Copy)]
pub struct Nest {
    pub kind: NestKind,
    pub first: usize,
    pub end: usize,
}

#[derive(Debug, Clone)]
pub struct Redir {
    /// `>`, `>>`, `<`, `>&`, `&>`, `<<<`, ...
    pub op: String,
    pub target: Word,
}

#[derive(Debug, Clone)]
pub struct Heredoc {
    pub body: String,
    /// Délimiteur entre guillemets (le corps est un texte littéral).
    pub quoted: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Cmd {
    /// Affectations de tête (`FOO=bar`).
    pub assigns: Vec<String>,
    pub words: Vec<Word>,
    pub redirs: Vec<Redir>,
    pub nested: Vec<Nest>,
    pub heredoc: Option<Heredoc>,
    /// Chaîne de tubes (`a | b | c` partage un identifiant) et rang dans la chaîne.
    pub pipeline: usize,
    pub stage: usize,
    /// Ordre d'achèvement de lecture (croissant sur tout le résultat).
    pub seq: usize,
    /// Couches après pelage des enveloppes : `[0]` = les mots, puis chaque commande interne.
    pub layers: Vec<Vec<String>>,
    /// Vient d'une charge utile réinterprétée ou d'un corps de document ici.
    pub carried: bool,
    /// Profondeur de charge utile (0 : la commande donnée).
    pub pdepth: usize,
}

impl Cmd {
    /// Les mots de la couche `layer` quand elle est un suffixe des mots de la commande (pelage
    /// d'enveloppes), avec leurs drapeaux d'expansion ; `None` pour une charge utile ou `env -S`.
    pub fn layer_words(&self, layer: &[String]) -> Option<&[Word]> {
        let off = self.words.len().checked_sub(layer.len())?;
        let tail = &self.words[off..];
        tail.iter()
            .zip(layer)
            .all(|(w, s)| &w.text == s)
            .then_some(tail)
    }
}

#[derive(Debug, Default)]
pub struct Parsed {
    pub cmds: Vec<Cmd>,
    /// Textes de script lus (le principal, les charges utiles, les corps de documents ici) : les
    /// règles « de texte » (bombe fork, adresses) travaillent dessus.
    pub sources: Vec<String>,
    /// Une borne a été atteinte : lecture incomplète.
    pub limit: bool,
    /// Séparateurs non protégés rencontrés (`;`, `&`, `&&`, `||`, `|`) : 0 pour une commande simple.
    pub ops: usize,
}

// ---------------------------------------------------------------- noms de programmes

/// Nom de programme comparé : dernier segment, minuscules, `.exe` retiré.
pub fn exe_name(word: &str) -> String {
    let base = word.rsplit('/').next().unwrap_or(word).to_lowercase();
    base.strip_suffix(".exe").unwrap_or(&base).to_owned()
}

pub const SHELLS: [&str; 10] = [
    "sh", "bash", "zsh", "ksh", "dash", "ash", "fish", "csh", "tcsh", "mksh",
];
pub const INTERPRETERS: [&str; 9] = [
    "python", "python2", "python3", "perl", "ruby", "node", "nodejs", "php", "lua",
];

pub fn is_shell(exe: &str) -> bool {
    SHELLS.contains(&exe)
}

/// `python3.12` -> `python3`, `perl5.36` -> `perl` : famille d'un interpréteur.
pub fn interpreter_family(exe: &str) -> Option<&'static str> {
    let stem: String = exe
        .chars()
        .take_while(|c| c.is_ascii_alphabetic() || *c == '_')
        .collect();
    let digits_ok = exe[stem.len()..]
        .chars()
        .all(|c| c.is_ascii_digit() || c == '.');
    if !digits_ok {
        return None;
    }
    Some(match stem.as_str() {
        "python" | "py" => "python",
        "perl" => "perl",
        "ruby" => "ruby",
        "node" | "nodejs" => "node",
        "php" => "php",
        "lua" => "lua",
        "bun" => "bun",
        "deno" => "deno",
        _ => return None,
    })
}

// ---------------------------------------------------------------- ANSI-C

fn hex_val(c: char) -> Option<u32> {
    c.to_digit(16)
}

/// Décode le corps d'un `$'...'` comme bash : seuls les échappements sont décodés (rien ne
/// s'exécute). Un NUL décodé termine la chaîne ; une substitution de substitut (U+D800..DFFF) reste
/// encodée.
pub fn ansi_c_decode(body: &str) -> String {
    let chars: Vec<char> = body.chars().collect();
    let mut out = String::with_capacity(body.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c != '\\' || i + 1 >= chars.len() {
            out.push(c);
            i += 1;
            continue;
        }
        let n = chars[i + 1];
        i += 2;
        match n {
            'a' => out.push('\x07'),
            'b' => out.push('\x08'),
            'e' | 'E' => out.push('\x1b'),
            'f' => out.push('\x0c'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            'v' => out.push('\x0b'),
            '\\' | '\'' | '"' | '?' => out.push(n),
            'x' | 'u' | 'U' => {
                let max = match n {
                    'x' => 2,
                    'u' => 4,
                    _ => 8,
                };
                let mut v: u32 = 0;
                let mut k = 0;
                while k < max && i + k < chars.len() {
                    match hex_val(chars[i + k]) {
                        Some(d) => v = v.saturating_mul(16).saturating_add(d),
                        None => break,
                    }
                    k += 1;
                }
                if k == 0 {
                    out.push('\\');
                    out.push(n);
                } else {
                    let raw: String = chars[i - 2..i + k].iter().collect();
                    i += k;
                    match char::from_u32(v) {
                        Some(ch) => out.push(ch),
                        None => out.push_str(&raw),
                    }
                }
            }
            '0'..='7' => {
                let mut v = n.to_digit(8).unwrap_or(0);
                let mut k = 0;
                while k < 2 && i + k < chars.len() {
                    match chars[i + k].to_digit(8) {
                        Some(d) => v = v * 8 + d,
                        None => break,
                    }
                    k += 1;
                }
                i += k;
                out.push(char::from_u32(v & 0xFF).unwrap_or('\0'));
            }
            'c' if i < chars.len() => {
                out.push(char::from_u32(chars[i] as u32 & 0x1F).unwrap_or('\0'));
                i += 1;
            }
            other => {
                out.push('\\');
                out.push(other);
            }
        }
    }
    match out.find('\0') {
        Some(p) => out[..p].to_owned(),
        None => out,
    }
}

// ---------------------------------------------------------------- lecture

#[derive(Clone, Copy, PartialEq, Eq)]
enum Term {
    Eof,
    Paren,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sep {
    Seq,
    Pipe,
}

enum Pending {
    None,
    Redir(String),
    Heredoc { strip: bool },
}

#[derive(Default)]
struct WordB {
    text: String,
    expands: bool,
    glob: bool,
    brace: bool,
    quoted: bool,
    started: bool,
    /// Longueur du texte quand le premier caractère protégé est arrivé.
    quote_start: Option<usize>,
}

impl WordB {
    fn mark_quoted(&mut self) {
        if self.quote_start.is_none() {
            self.quote_start = Some(self.text.len());
        }
        self.quoted = true;
    }

    fn finish(&mut self) -> Word {
        let w = std::mem::take(self);
        let assignment = match w.text.find('=') {
            Some(eq) => w.quote_start.is_none_or(|q| eq < q) && is_assignment(&w.text),
            None => false,
        };
        Word {
            text: w.text,
            expands: w.expands,
            glob: w.glob,
            brace: w.brace,
            quoted: w.quoted,
            assignment,
        }
    }
}

#[derive(Default)]
struct CmdB {
    cmd: Cmd,
    specs: Vec<(String, bool, bool)>,
}

struct Out {
    cmds: Vec<Cmd>,
    sources: Vec<String>,
    limit: bool,
    ops: usize,
    steps: usize,
    budget: usize,
    next_pipeline: usize,
    seq: usize,
    hd: Vec<(usize, String, bool, bool)>,
}

struct P<'a> {
    src: Vec<char>,
    i: usize,
    out: &'a mut Out,
    depth: usize,
    carried: bool,
    pdepth: usize,
    pl: usize,
    stage: usize,
}

fn is_name_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}
fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// `NAME=valeur` (ou `NAME+=valeur`) : une affectation de tête de commande.
fn is_assignment(text: &str) -> bool {
    let Some(eq) = text.find('=') else {
        return false;
    };
    let name = text[..eq].strip_suffix('+').unwrap_or(&text[..eq]);
    !name.is_empty()
        && is_name_start(name.chars().next().unwrap_or('0'))
        && name.chars().all(is_name_char)
}

/// Mots réservés qui laissent la position de commande ouverte (`if rm ...; then reboot; fi`).
fn is_transparent_keyword(w: &str) -> bool {
    matches!(
        w,
        "if" | "then"
            | "else"
            | "elif"
            | "do"
            | "while"
            | "until"
            | "!"
            | "{"
            | "}"
            | "fi"
            | "done"
            | "esac"
    )
}

impl<'a> P<'a> {
    fn peek(&self, k: usize) -> Option<char> {
        self.src.get(self.i + k).copied()
    }

    fn spend(&mut self, n: usize) -> bool {
        self.out.steps += n;
        if self.out.steps > self.out.budget {
            self.out.limit = true;
        }
        !self.out.limit
    }

    /// Lit jusqu'au terminateur ; `true` si le fermant a été trouvé.
    fn scan(&mut self, term: Term) -> bool {
        if self.depth > MAX_NESTING {
            self.out.limit = true;
            return false;
        }
        let mut cmd = CmdB::default();
        let mut w = WordB::default();
        let mut pending = Pending::None;
        loop {
            if !self.spend(1) {
                return false;
            }
            let Some(c) = self.peek(0) else {
                self.end_word(&mut w, &mut cmd, &mut pending);
                self.end_cmd(&mut cmd, Sep::Seq);
                return term == Term::Eof;
            };
            match c {
                '\\' => match self.peek(1) {
                    Some('\n') => self.i += 2,
                    Some('\r') if self.peek(2) == Some('\n') => self.i += 3,
                    Some(n) => {
                        w.started = true;
                        w.mark_quoted();
                        w.text.push(n);
                        self.i += 2;
                    }
                    None => {
                        w.started = true;
                        w.text.push('\\');
                        self.i += 1;
                    }
                },
                '\'' => {
                    self.i += 1;
                    w.started = true;
                    w.mark_quoted();
                    while let Some(ch) = self.peek(0) {
                        self.i += 1;
                        if ch == '\'' {
                            break;
                        }
                        w.text.push(ch);
                    }
                }
                '"' => {
                    self.i += 1;
                    self.dquote(&mut w, &mut cmd);
                }
                '$' => self.dollar(&mut w, &mut cmd, &mut pending),
                '`' => {
                    self.i += 1;
                    w.started = true;
                    w.expands = true;
                    let raw = self.backtick(&mut cmd);
                    w.text.push('`');
                    w.text.push_str(&raw);
                    w.text.push('`');
                }
                ' ' | '\t' | '\r' => {
                    self.end_word(&mut w, &mut cmd, &mut pending);
                    self.i += 1;
                }
                '\n' => {
                    self.end_word(&mut w, &mut cmd, &mut pending);
                    self.end_cmd(&mut cmd, Sep::Seq);
                    self.i += 1;
                    self.read_heredocs();
                }
                ';' => {
                    self.out.ops += 1;
                    self.end_word(&mut w, &mut cmd, &mut pending);
                    self.end_cmd(&mut cmd, Sep::Seq);
                    self.i += 1;
                    if matches!(self.peek(0), Some(';') | Some('&')) {
                        self.i += 1;
                    }
                }
                '&' => {
                    if self.peek(1) == Some('>') {
                        // `&>` / `&>>` : redirection de la sortie et de l'erreur.
                        self.end_word(&mut w, &mut cmd, &mut pending);
                        let op = if self.peek(2) == Some('>') {
                            self.i += 3;
                            "&>>"
                        } else {
                            self.i += 2;
                            "&>"
                        };
                        pending = Pending::Redir(op.to_owned());
                    } else {
                        self.out.ops += 1;
                        self.end_word(&mut w, &mut cmd, &mut pending);
                        self.end_cmd(&mut cmd, Sep::Seq);
                        self.i += 1;
                        if self.peek(0) == Some('&') {
                            self.i += 1;
                        }
                    }
                }
                '|' => {
                    self.out.ops += 1;
                    self.end_word(&mut w, &mut cmd, &mut pending);
                    self.i += 1;
                    if self.peek(0) == Some('|') {
                        self.i += 1;
                        self.end_cmd(&mut cmd, Sep::Seq);
                    } else {
                        if self.peek(0) == Some('&') {
                            self.i += 1;
                        }
                        self.end_cmd(&mut cmd, Sep::Pipe);
                    }
                }
                '(' => {
                    // `nom()` : définition de fonction ; sinon sous-shell.
                    if w.started && cmd.cmd.words.is_empty() && self.next_nonspace_is(')') {
                        w = WordB::default();
                        self.i += 1;
                        while self.peek(0).is_some_and(|ch| ch != ')') {
                            self.i += 1;
                        }
                        self.i += 1;
                        continue;
                    }
                    self.end_word(&mut w, &mut cmd, &mut pending);
                    self.i += 1;
                    self.nested_scan(&mut cmd, NestKind::Group);
                }
                ')' => {
                    self.end_word(&mut w, &mut cmd, &mut pending);
                    self.end_cmd(&mut cmd, Sep::Seq);
                    self.i += 1;
                    if term == Term::Paren {
                        return true;
                    }
                }
                '<' | '>' => {
                    if self.peek(1) == Some('(') && !w.started {
                        let kind = if c == '<' {
                            NestKind::ProcIn
                        } else {
                            NestKind::ProcOut
                        };
                        self.i += 2;
                        let (first, end) = self.nested_range(kind);
                        cmd.cmd.nested.push(Nest { kind, first, end });
                        w.started = true;
                        w.expands = true;
                        w.text.push(c);
                        w.text.push_str("(...)");
                        continue;
                    }
                    // Un mot fait uniquement de chiffres juste avant est un numéro de descripteur.
                    if w.started
                        && !w.quoted
                        && !w.text.is_empty()
                        && w.text.chars().all(|d| d.is_ascii_digit())
                    {
                        w = WordB::default();
                    } else {
                        self.end_word(&mut w, &mut cmd, &mut pending);
                    }
                    let op = self.read_redir_op(c);
                    pending = match op.as_str() {
                        "<<" => Pending::Heredoc { strip: false },
                        "<<-" => Pending::Heredoc { strip: true },
                        _ => Pending::Redir(op),
                    };
                }
                '#' if !w.started => {
                    while self.peek(0).is_some_and(|ch| ch != '\n') {
                        self.i += 1;
                    }
                }
                _ => {
                    w.started = true;
                    if matches!(c, '*' | '?' | '[') {
                        w.glob = true;
                    }
                    if c == '{' {
                        w.brace = true;
                    }
                    w.text.push(c);
                    self.i += 1;
                }
            }
        }
    }

    fn next_nonspace_is(&self, want: char) -> bool {
        let mut k = 1;
        while let Some(c) = self.peek(k) {
            if c == ' ' || c == '\t' {
                k += 1;
                continue;
            }
            return c == want;
        }
        false
    }

    fn read_redir_op(&mut self, c: char) -> String {
        let mut op = String::new();
        op.push(c);
        self.i += 1;
        let next = self.peek(0);
        match (c, next) {
            ('>', Some('>'))
            | ('>', Some('&'))
            | ('>', Some('|'))
            | ('<', Some('&'))
            | ('<', Some('>')) => {
                op.push(next.unwrap_or(' '));
                self.i += 1;
            }
            ('<', Some('<')) => {
                op.push('<');
                self.i += 1;
                match self.peek(0) {
                    Some('<') => {
                        op.push('<');
                        self.i += 1;
                    }
                    Some('-') => {
                        op.push('-');
                        self.i += 1;
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        op
    }

    /// Lit une construction imbriquée jusqu'à sa parenthèse fermante ; rend l'intervalle des
    /// commandes produites.
    fn nested_range(&mut self, kind: NestKind) -> (usize, usize) {
        let first = self.out.cmds.len();
        let saved = (self.pl, self.stage);
        self.depth += 1;
        self.pl = self.out.next_pipeline;
        self.out.next_pipeline += 1;
        self.stage = 0;
        let _ = kind;
        self.scan(Term::Paren);
        self.depth -= 1;
        (self.pl, self.stage) = saved;
        (first, self.out.cmds.len())
    }

    fn nested_scan(&mut self, cmd: &mut CmdB, kind: NestKind) {
        let (first, end) = self.nested_range(kind);
        cmd.cmd.nested.push(Nest { kind, first, end });
    }

    /// Substitution par accents graves : lit jusqu'à l'accent fermant non échappé, puis lit le
    /// contenu comme un script imbriqué. Rend le texte brut.
    fn backtick(&mut self, cmd: &mut CmdB) -> String {
        let mut raw = String::new();
        while let Some(ch) = self.peek(0) {
            self.i += 1;
            match ch {
                '`' => break,
                '\\' => match self.peek(0) {
                    Some(n @ ('`' | '\\' | '$')) => {
                        raw.push(n);
                        self.i += 1;
                    }
                    _ => raw.push('\\'),
                },
                _ => raw.push(ch),
            }
            if !self.spend(1) {
                break;
            }
        }
        let first = self.out.cmds.len();
        if self.depth + 1 > MAX_NESTING {
            self.out.limit = true;
        } else if !self.out.limit {
            let mut sub = P {
                src: raw.chars().collect(),
                i: 0,
                out: &mut *self.out,
                depth: self.depth + 1,
                carried: self.carried,
                pdepth: self.pdepth,
                pl: 0,
                stage: 0,
            };
            sub.pl = sub.out.next_pipeline;
            sub.out.next_pipeline += 1;
            sub.scan(Term::Eof);
        }
        cmd.cmd.nested.push(Nest {
            kind: NestKind::Backtick,
            first,
            end: self.out.cmds.len(),
        });
        raw
    }

    fn dquote(&mut self, w: &mut WordB, cmd: &mut CmdB) {
        w.started = true;
        w.mark_quoted();
        while let Some(ch) = self.peek(0) {
            if !self.spend(1) {
                return;
            }
            match ch {
                '"' => {
                    self.i += 1;
                    return;
                }
                '\\' => match self.peek(1) {
                    Some('\n') => self.i += 2,
                    Some(n @ ('$' | '`' | '"' | '\\')) => {
                        w.text.push(n);
                        self.i += 2;
                    }
                    Some(n) => {
                        w.text.push('\\');
                        w.text.push(n);
                        self.i += 2;
                    }
                    None => {
                        w.text.push('\\');
                        self.i += 1;
                    }
                },
                '`' => {
                    self.i += 1;
                    w.expands = true;
                    let raw = self.backtick(cmd);
                    w.text.push('`');
                    w.text.push_str(&raw);
                    w.text.push('`');
                }
                '$' => match self.peek(1) {
                    Some('(') if self.peek(2) == Some('(') => self.arith(w),
                    Some('(') => {
                        self.i += 2;
                        w.expands = true;
                        let (first, end) = self.nested_range(NestKind::Subst);
                        cmd.cmd.nested.push(Nest {
                            kind: NestKind::Subst,
                            first,
                            end,
                        });
                        w.text.push_str("$(...)");
                    }
                    Some('{') => self.param(w),
                    Some(n) if is_name_start(n) || n.is_ascii_digit() || "@*?$!#-".contains(n) => {
                        w.expands = true;
                        w.text.push('$');
                        self.i += 1;
                        if is_name_start(n) {
                            while self.peek(0).is_some_and(is_name_char) {
                                w.text.push(self.src[self.i]);
                                self.i += 1;
                            }
                        } else {
                            w.text.push(n);
                            self.i += 1;
                        }
                    }
                    _ => {
                        w.text.push('$');
                        self.i += 1;
                    }
                },
                _ => {
                    w.text.push(ch);
                    self.i += 1;
                }
            }
        }
    }

    /// `$((...))` : arithmétique, lue sans interpréter (texte brut).
    fn arith(&mut self, w: &mut WordB) {
        w.expands = true;
        let mut depth = 0usize;
        while let Some(ch) = self.peek(0) {
            self.i += 1;
            w.text.push(ch);
            match ch {
                '(' => depth += 1,
                ')' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
            if !self.spend(1) {
                return;
            }
        }
    }

    /// `${...}` : texte brut jusqu'à l'accolade fermante.
    fn param(&mut self, w: &mut WordB) {
        w.expands = true;
        let mut depth = 0usize;
        while let Some(ch) = self.peek(0) {
            self.i += 1;
            w.text.push(ch);
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
            if !self.spend(1) {
                return;
            }
        }
    }

    /// `$IFS` / `${IFS...}` non protégé : un séparateur de mots.
    fn ifs_len(&self) -> Option<usize> {
        let rest: String = self.src[self.i..].iter().take(8).collect();
        if let Some(r) = rest.strip_prefix("${IFS") {
            if r.starts_with(|c: char| !is_name_char(c)) {
                let mut k = self.i + 5;
                let mut depth = 1;
                while let Some(&ch) = self.src.get(k) {
                    k += 1;
                    if ch == '{' {
                        depth += 1;
                    } else if ch == '}' {
                        depth -= 1;
                        if depth == 0 {
                            return Some(k - self.i);
                        }
                    }
                }
            }
            return None;
        }
        if let Some(r) = rest.strip_prefix("$IFS") {
            if !r.starts_with(is_name_char) {
                return Some(4);
            }
        }
        None
    }

    fn dollar(&mut self, w: &mut WordB, cmd: &mut CmdB, pending: &mut Pending) {
        // Le shell retire `\<nouvelle ligne>` avant de découper : `$\<nl>'..'` est un `$'..'`.
        let mut j = 1;
        while self.peek(j) == Some('\\') && self.peek(j + 1) == Some('\n') {
            j += 2;
        }
        let next = self.peek(j);
        if let Some(n) = self.ifs_len() {
            self.end_word(w, cmd, pending);
            self.i += n;
            return;
        }
        match next {
            Some('$') => {
                w.started = true;
                w.expands = true;
                w.text.push_str("$$");
                self.i += j + 1;
            }
            Some('\'') => {
                // ANSI-C : cherche l'apostrophe fermante (`\'` ne ferme pas).
                let mut k = self.i + j + 1;
                let mut body = String::new();
                let mut closed = false;
                while let Some(&ch) = self.src.get(k) {
                    k += 1;
                    if ch == '\\' {
                        body.push('\\');
                        if let Some(&n) = self.src.get(k) {
                            body.push(n);
                            k += 1;
                        }
                    } else if ch == '\'' {
                        closed = true;
                        break;
                    } else {
                        body.push(ch);
                    }
                }
                if closed {
                    w.started = true;
                    w.mark_quoted();
                    w.text.push_str(&ansi_c_decode(&body));
                    self.i = k;
                } else {
                    // `$'` jamais fermé : laissé tel quel (le `$` est un caractère ordinaire).
                    w.started = true;
                    w.text.push('$');
                    self.i += j;
                }
            }
            Some('"') => {
                // `$"..."` : chaîne entre guillemets (traduction), le `$` disparaît.
                self.i += j + 1;
                self.dquote(w, cmd);
            }
            Some('(') if self.src.get(self.i + j + 1) == Some(&'(') => {
                w.started = true;
                self.i += j;
                self.arith(w);
            }
            Some('(') => {
                w.started = true;
                w.expands = true;
                self.i += j + 1;
                let (first, end) = self.nested_range(NestKind::Subst);
                cmd.cmd.nested.push(Nest {
                    kind: NestKind::Subst,
                    first,
                    end,
                });
                w.text.push_str("$(...)");
            }
            Some('{') => {
                w.started = true;
                w.text.push('$');
                self.i += j;
                self.param(w);
            }
            Some('[') => {
                // `$[ ... ]` : ancienne arithmétique, qui réévalue son contenu.
                w.started = true;
                w.expands = true;
                w.text.push('$');
                self.i += j;
            }
            Some(n) if is_name_start(n) => {
                w.started = true;
                w.expands = true;
                w.text.push('$');
                self.i += j;
                while self.peek(0).is_some_and(is_name_char) {
                    w.text.push(self.src[self.i]);
                    self.i += 1;
                }
            }
            Some(n) if n.is_ascii_digit() || "@*?!#-".contains(n) => {
                w.started = true;
                w.expands = true;
                w.text.push('$');
                w.text.push(n);
                self.i += j + 1;
            }
            _ => {
                w.started = true;
                w.text.push('$');
                self.i += 1;
            }
        }
    }

    fn end_word(&mut self, w: &mut WordB, cmd: &mut CmdB, pending: &mut Pending) {
        if !w.started {
            return;
        }
        let word = w.finish();
        match std::mem::replace(pending, Pending::None) {
            Pending::Redir(op) => {
                cmd.cmd.redirs.push(Redir { op, target: word });
                return;
            }
            Pending::Heredoc { strip } => {
                cmd.specs.push((word.text.clone(), word.quoted, strip));
                return;
            }
            Pending::None => {}
        }
        let at_command = cmd.cmd.words.is_empty();
        if at_command {
            if word.assignment {
                cmd.cmd.assigns.push(word.text);
                return;
            }
            if !word.quoted && is_transparent_keyword(&word.text) {
                return;
            }
            // Accolades en position de commande : `{rm,-rf,/}` s'exécute comme `rm -rf /`.
            if word.brace && !word.quoted && !word.expands && !word.glob {
                if let Some(parts) = brace_words(&word.text) {
                    for p in parts {
                        cmd.cmd.words.push(Word {
                            text: p,
                            ..Word::default()
                        });
                    }
                    return;
                }
            }
        }
        if cmd.cmd.words.len() >= MAX_WORDS {
            self.out.limit = true;
            return;
        }
        cmd.cmd.words.push(word);
    }

    fn end_cmd(&mut self, cmd: &mut CmdB, sep: Sep) {
        let b = std::mem::take(cmd);
        let c = b.cmd;
        let nonempty = !(c.words.is_empty()
            && c.assigns.is_empty()
            && c.redirs.is_empty()
            && c.nested.is_empty());
        if nonempty {
            if self.out.cmds.len() >= MAX_COMMANDS {
                self.out.limit = true;
                return;
            }
            let mut c = c;
            c.pipeline = self.pl;
            c.stage = self.stage;
            c.carried = self.carried;
            c.pdepth = self.pdepth;
            self.out.seq += 1;
            c.seq = self.out.seq;
            let idx = self.out.cmds.len();
            self.out.cmds.push(c);
            for (delim, quoted, strip) in b.specs {
                self.out.hd.push((idx, delim, quoted, strip));
            }
        }
        match sep {
            Sep::Pipe => self.stage += 1,
            Sep::Seq => {
                self.pl = self.out.next_pipeline;
                self.out.next_pipeline += 1;
                self.stage = 0;
            }
        }
    }

    /// Après un saut de ligne : lit les corps des documents ici en attente.
    fn read_heredocs(&mut self) {
        let pending = std::mem::take(&mut self.out.hd);
        for (idx, delim, quoted, strip) in pending {
            let mut body = String::new();
            let mut closed = false;
            while self.i < self.src.len() {
                let start = self.i;
                while self.peek(0).is_some_and(|c| c != '\n') {
                    self.i += 1;
                }
                let line: String = self.src[start..self.i].iter().collect();
                if self.i < self.src.len() {
                    self.i += 1;
                }
                let cmp = if strip {
                    line.trim_start_matches('\t')
                } else {
                    line.as_str()
                };
                if cmp == delim {
                    closed = true;
                    break;
                }
                body.push_str(&line);
                body.push('\n');
                if !self.spend(line.len() + 1) {
                    return;
                }
            }
            if !closed {
                // Corps jamais terminé : lu quand même (et lu comme du code si un shell le reçoit).
            }
            if let Some(c) = self.out.cmds.get_mut(idx) {
                c.heredoc = Some(Heredoc { body, quoted });
            }
        }
    }
}

/// `{a,b,c}` seul : ses alternatives (au plus 16, sans accolade imbriquée).
fn brace_words(text: &str) -> Option<Vec<String>> {
    let inner = text.strip_prefix('{')?.strip_suffix('}')?;
    if inner.contains(['{', '}']) || !inner.contains(',') {
        return None;
    }
    let parts: Vec<String> = inner.split(',').map(str::to_owned).collect();
    (parts.len() <= 16).then_some(parts)
}

/// Alternatives du premier groupe `{a,b}` d'un mot (préfixe et suffixe conservés), au plus 16.
pub fn brace_alternatives(text: &str) -> Vec<String> {
    let (Some(open), Some(close)) = (text.find('{'), text.rfind('}')) else {
        return vec![text.to_owned()];
    };
    if close < open {
        return vec![text.to_owned()];
    }
    let (pre, inner, post) = (&text[..open], &text[open + 1..close], &text[close + 1..]);
    if !inner.contains(',') || inner.contains(['{', '}']) {
        return vec![text.to_owned()];
    }
    inner
        .split(',')
        .take(16)
        .map(|alt| format!("{pre}{alt}{post}"))
        .collect()
}

// ---------------------------------------------------------------- pelage des enveloppes

/// Séparation des arguments de `env -S` (port de `_split_env_string` d'upstream) : jamais de
/// shell, seulement les échappements GNU. `None` si la chaîne n'est pas lisible sûrement.
pub fn split_env_string(payload: &str) -> Option<Vec<String>> {
    let chars: Vec<char> = payload.chars().collect();
    let mut args: Vec<String> = Vec::new();
    let mut word = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        if c == '\\' {
            let escaped = *chars.get(i)?;
            if quote == Some('\'') && escaped != '\'' && escaped != '\\' {
                word.push(c);
                started = true;
                continue;
            }
            i += 1;
            if escaped == 'c' {
                if quote.is_some() {
                    return None;
                }
                break;
            }
            if escaped == '_' && quote.is_none() {
                if started {
                    args.push(std::mem::take(&mut word));
                }
                started = false;
                continue;
            }
            let mapped = match escaped {
                'f' => '\x0c',
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                'v' => '\x0b',
                '#' | '$' | '"' | '\'' | '\\' => escaped,
                '_' => ' ',
                _ => return None,
            };
            word.push(mapped);
            started = true;
            continue;
        }
        if (c == '\'' || c == '"') && (quote.is_none() || quote == Some(c)) {
            quote = if quote.is_none() { Some(c) } else { None };
            started = true;
            continue;
        }
        if quote.is_none() && " \t\n\r\x0b\x0c".contains(c) {
            if started {
                args.push(std::mem::take(&mut word));
            }
            started = false;
            continue;
        }
        if quote.is_none() && c == '#' && !started {
            break;
        }
        if c == '$' && quote != Some('\'') {
            return None;
        }
        word.push(c);
        started = true;
    }
    if quote.is_some() {
        return None;
    }
    if started {
        args.push(word);
    }
    Some(args)
}

struct OptSpec {
    /// Options courtes qui prennent une valeur.
    short_arg: &'static str,
    long_arg: &'static [&'static str],
    /// Options (courtes) qui font que rien ne s'exécute (`sudo -l`, `command -v`).
    nonexec_short: &'static str,
    nonexec_long: &'static [&'static str],
    /// Opérandes à passer avant la commande (`timeout DURÉE`, `chroot NEWROOT`).
    positional: usize,
}

const NO_OPTS: OptSpec = OptSpec {
    short_arg: "",
    long_arg: &[],
    nonexec_short: "",
    nonexec_long: &[],
    positional: 0,
};

/// Passe les options d'une enveloppe ; rend l'indice de la commande interne, ou `None` si
/// l'invocation n'exécute rien.
fn skip_options(args: &[String], spec: &OptSpec) -> Option<usize> {
    let mut i = 0;
    while i < args.len() {
        let t = args[i].as_str();
        if t == "--" {
            i += 1;
            break;
        }
        if let Some(long) = t.strip_prefix("--") {
            let name = long.split('=').next().unwrap_or(long);
            if spec.nonexec_long.contains(&name) {
                return None;
            }
            i += if spec.long_arg.contains(&name) && !long.contains('=') {
                2
            } else {
                1
            };
            continue;
        }
        if t.len() > 1 && t.starts_with('-') && t != "-" {
            let chars: Vec<char> = t.chars().skip(1).collect();
            let mut consumed = 1;
            for (k, ch) in chars.iter().enumerate() {
                if spec.nonexec_short.contains(*ch) {
                    return None;
                }
                if spec.short_arg.contains(*ch) {
                    consumed = if k + 1 < chars.len() { 1 } else { 2 };
                    break;
                }
            }
            i += consumed;
            continue;
        }
        break;
    }
    let mut left = spec.positional;
    while left > 0 && i < args.len() {
        i += 1;
        left -= 1;
    }
    (i <= args.len()).then_some(i)
}

/// Durée acceptée par GNU `timeout` (strtod + suffixe).
fn is_duration(s: &str) -> bool {
    if s == "infinity" || s == "inf" {
        return true;
    }
    let t = s.strip_prefix('+').unwrap_or(s);
    let t = t.strip_suffix(['s', 'm', 'h', 'd']).unwrap_or(t);
    !t.is_empty() && t.parse::<f64>().is_ok() && !t.starts_with(['i', 'n', 'I', 'N'])
}

enum Next {
    /// Commande interne : mots à lire comme une nouvelle couche.
    Argv(Vec<String>),
    /// Texte relu comme un script.
    Payload(String),
    /// Rien ne s'exécute au-delà.
    Stop,
}

fn rest(args: &[String], i: usize) -> Vec<String> {
    args.get(i..).map(<[String]>::to_vec).unwrap_or_default()
}

/// La charge utile d'un shell lancé avec `-c` (et son lot d'options `-lc`, `-ec`...).
fn shell_payload(args: &[String]) -> Option<String> {
    let mut has_c = false;
    let mut i = 0;
    while i < args.len() {
        let t = args[i].as_str();
        if t == "--" {
            i += 1;
            break;
        }
        if matches!(t, "-o" | "+o" | "-O" | "+O" | "--init-file" | "--rcfile") {
            i += 2;
            continue;
        }
        if t.len() > 1 && t.starts_with('-') && !t.starts_with("--") {
            if t[1..].contains('c') {
                has_c = true;
            }
            i += 1;
            continue;
        }
        if t.starts_with("--") || t.starts_with('+') {
            i += 1;
            continue;
        }
        break;
    }
    if has_c {
        args.get(i).cloned()
    } else {
        None
    }
}

/// `su` / `runuser` : `-c CMD`, `--command=CMD`, ou (`runuser -u USER --`) une commande directe.
fn su_next(exe: &str, args: &[String]) -> Next {
    if exe == "runuser" {
        if let Some(p) = args.iter().position(|a| a == "-u" || a == "--user") {
            let mut i = p + 2;
            if args.get(i).is_some_and(|a| a == "--") {
                i += 1;
            }
            let inner = rest(args, i);
            if inner.first().is_some_and(|a| a == "-c") {
                return inner.get(1).cloned().map_or(Next::Stop, Next::Payload);
            }
            if !inner.is_empty() {
                return Next::Argv(inner);
            }
        }
    }
    let mut i = 0;
    while i < args.len() {
        let t = args[i].as_str();
        if t == "-c" || t == "--command" {
            return args.get(i + 1).cloned().map_or(Next::Stop, Next::Payload);
        }
        if let Some(v) = t.strip_prefix("--command=") {
            return Next::Payload(v.to_owned());
        }
        if t.len() > 2 && t.starts_with("-c") && !t.starts_with("--") {
            return Next::Payload(t[2..].to_owned());
        }
        if matches!(
            t,
            "-s" | "-g" | "-G" | "--shell" | "--group" | "--supp-group"
        ) {
            i += 1;
        }
        i += 1;
    }
    Next::Stop
}

/// `ssh [options] hôte commande...` : la commande distante.
fn ssh_next(args: &[String]) -> Next {
    let mut i = 0;
    while i < args.len() {
        let t = args[i].as_str();
        if t.starts_with('-') && t.len() > 1 {
            let last = t.chars().last().unwrap_or(' ');
            // Option dont la valeur est le mot suivant (`-o X`, `-p 22`, `-i key`...).
            if t.len() == 2 && "bcDEeFIiJLlmOopQRSWw".contains(last) {
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        break;
    }
    let cmd = rest(args, i + 1);
    if cmd.is_empty() {
        Next::Stop
    } else {
        Next::Payload(cmd.join(" "))
    }
}

fn env_next(args: &[String], depth: usize) -> Next {
    let mut i = 0;
    while i < args.len() {
        let t = args[i].as_str();
        if t == "--" {
            i += 1;
            break;
        }
        if let Some(long) = t.strip_prefix("--") {
            let (name, value) = match long.split_once('=') {
                Some((n, v)) => (n, Some(v)),
                None => (long, None),
            };
            if name == "split-string" {
                let payload = match value {
                    Some(v) => v.to_owned(),
                    None => match args.get(i + 1) {
                        Some(v) => {
                            i += 1;
                            v.clone()
                        }
                        None => return Next::Stop,
                    },
                };
                return env_split(&payload, &args[i + 1..], depth);
            }
            i += if matches!(name, "unset" | "chdir" | "argv0") && value.is_none() {
                2
            } else {
                1
            };
            continue;
        }
        if t.len() > 1 && t.starts_with('-') {
            let chars: Vec<char> = t.chars().skip(1).collect();
            let mut consumed = 1;
            for (k, ch) in chars.iter().enumerate() {
                if *ch == 'S' {
                    let attached: String = chars[k + 1..].iter().collect();
                    let (payload, used) = if attached.is_empty() {
                        match args.get(i + 1) {
                            Some(v) => (v.clone(), 2),
                            None => return Next::Stop,
                        }
                    } else {
                        (attached, 1)
                    };
                    return env_split(&payload, &args[(i + used).min(args.len())..], depth);
                }
                if "uCa".contains(*ch) {
                    consumed = if k + 1 < chars.len() { 1 } else { 2 };
                    break;
                }
            }
            i += consumed;
            continue;
        }
        if is_assignment(t) {
            i += 1;
            continue;
        }
        break;
    }
    if i >= args.len() {
        return Next::Stop; // `env` seul affiche l'environnement
    }
    Next::Argv(rest(args, i))
}

fn env_split(payload: &str, tail: &[String], depth: usize) -> Next {
    let Some(mut argv) = split_env_string(payload) else {
        return Next::Stop;
    };
    argv.extend(tail.iter().cloned());
    // `env` relit une chaîne découpée qui commence par une option (`-S '-S reboot'`).
    if argv.first().is_some_and(|a| a.starts_with('-')) && depth < 8 {
        let nested = env_next(&argv, depth + 1);
        if !matches!(nested, Next::Stop) {
            return nested;
        }
    }
    if argv.is_empty() {
        Next::Stop
    } else {
        Next::Argv(argv)
    }
}

/// Un cran de pelage : la commande interne ou la charge utile d'une enveloppe, `Stop` sinon.
fn peel_once(argv: &[String], depth: usize) -> Next {
    let Some(first) = argv.first() else {
        return Next::Stop;
    };
    let exe = exe_name(first);
    let args = &argv[1..];
    let simple = |spec: &OptSpec| match skip_options(args, spec) {
        Some(i) if i < args.len() => Next::Argv(rest(args, i)),
        _ => Next::Stop,
    };
    match exe.as_str() {
        "sudo" | "sudoedit" => {
            if exe == "sudoedit" {
                return Next::Stop;
            }
            let spec = OptSpec {
                short_arg: "CDghpRrTtUu",
                long_arg: &[
                    "close-from",
                    "chdir",
                    "group",
                    "host",
                    "prompt",
                    "chroot",
                    "role",
                    "command-timeout",
                    "type",
                    "other-user",
                    "user",
                ],
                nonexec_short: "lvKeV",
                nonexec_long: &[
                    "list",
                    "validate",
                    "remove-timestamp",
                    "edit",
                    "version",
                    "help",
                ],
                positional: 0,
            };
            match skip_options(args, &spec) {
                Some(mut i) => {
                    while args.get(i).is_some_and(|a| is_assignment(a)) {
                        i += 1;
                    }
                    if i < args.len() {
                        Next::Argv(rest(args, i))
                    } else {
                        Next::Stop
                    }
                }
                None => Next::Stop,
            }
        }
        "doas" => simple(&OptSpec {
            short_arg: "uC",
            ..NO_OPTS
        }),
        "env" => env_next(args, depth),
        "nohup" | "builtin" => simple(&NO_OPTS),
        "setsid" => simple(&NO_OPTS),
        "exec" => simple(&OptSpec {
            short_arg: "a",
            ..NO_OPTS
        }),
        "time" => simple(&OptSpec {
            short_arg: "fo",
            long_arg: &["format", "output"],
            ..NO_OPTS
        }),
        "command" => simple(&OptSpec {
            nonexec_short: "vV",
            ..NO_OPTS
        }),
        "nice" => simple(&OptSpec {
            short_arg: "n",
            long_arg: &["adjustment"],
            ..NO_OPTS
        }),
        "timeout" => match skip_options(
            args,
            &OptSpec {
                short_arg: "ks",
                long_arg: &["kill-after", "signal"],
                ..NO_OPTS
            },
        ) {
            Some(i) if i < args.len() && is_duration(&args[i]) && i + 1 < args.len() => {
                Next::Argv(rest(args, i + 1))
            }
            _ => Next::Stop,
        },
        "stdbuf" => simple(&OptSpec {
            short_arg: "ioe",
            long_arg: &["input", "output", "error"],
            ..NO_OPTS
        }),
        "ionice" => simple(&OptSpec {
            short_arg: "cn",
            long_arg: &["class", "classdata"],
            nonexec_short: "pPu",
            nonexec_long: &["pid", "pgid", "uid"],
            ..NO_OPTS
        }),
        "chrt" => simple(&OptSpec {
            nonexec_short: "p",
            nonexec_long: &["pid"],
            positional: 1,
            ..NO_OPTS
        }),
        "taskset" => {
            let has_list = args.iter().take_while(|a| a.starts_with('-')).any(|a| {
                a == "-c"
                    || a.starts_with("--cpu-list")
                    || (a.starts_with("-c") && !a.starts_with("--"))
            });
            simple(&OptSpec {
                short_arg: "c",
                long_arg: &["cpu-list"],
                nonexec_short: "p",
                nonexec_long: &["pid"],
                positional: usize::from(!has_list),
            })
        }
        "chroot" => simple(&OptSpec {
            long_arg: &["userspec", "groups"],
            positional: 1,
            ..NO_OPTS
        }),
        "xargs" => simple(&OptSpec {
            short_arg: "aEdILnPs",
            long_arg: &[
                "arg-file",
                "delimiter",
                "eof",
                "max-args",
                "max-lines",
                "max-procs",
                "max-chars",
            ],
            ..NO_OPTS
        }),
        "busybox" | "toybox" => match args.first() {
            Some(a) if !a.starts_with('-') => Next::Argv(rest(args, 0)),
            _ => Next::Stop,
        },
        "su" | "runuser" => su_next(&exe, args),
        "ssh" => ssh_next(args),
        "eval" if !args.is_empty() => {
            let a = if args[0] == "--" { &args[1..] } else { args };
            if a.is_empty() {
                Next::Stop
            } else {
                Next::Payload(a.join(" "))
            }
        }
        e if is_shell(e) => match shell_payload(args) {
            Some(p) => Next::Payload(p),
            None => Next::Stop,
        },
        _ => Next::Stop,
    }
}

/// Couches d'une commande (les mots, puis chaque commande interne d'enveloppe) et charges utiles
/// à relire comme scripts.
pub fn peel(words: &[String]) -> (Vec<Vec<String>>, Vec<String>) {
    let mut layers = Vec::new();
    let mut payloads = Vec::new();
    let mut argv: Vec<String> = words.to_vec();
    for _ in 0..16 {
        if argv.is_empty() {
            break;
        }
        layers.push(argv.clone());
        match peel_once(&argv, 0) {
            Next::Argv(inner) => argv = inner,
            Next::Payload(p) => {
                payloads.push(p);
                break;
            }
            Next::Stop => break,
        }
    }
    (layers, payloads)
}

/// Le shell (ou interpréteur) de cette couche lit-il son programme sur l'entrée standard ?
pub fn reads_stdin(layer: &[String]) -> bool {
    let Some(first) = layer.first() else {
        return false;
    };
    let exe = exe_name(first);
    let args = &layer[1..];
    if is_shell(&exe) {
        if shell_payload(args).is_some() {
            return false;
        }
        let mut stdin_flag = false;
        let mut operand = false;
        let mut i = 0;
        while i < args.len() {
            let t = args[i].as_str();
            if matches!(t, "-o" | "+o" | "-O" | "+O" | "--init-file" | "--rcfile") {
                i += 2;
                continue;
            }
            if t == "--" {
                operand = i + 1 < args.len();
                break;
            }
            if t == "-" || (t.starts_with('-') && !t.starts_with("--") && t[1..].contains('s')) {
                stdin_flag = true;
            } else if !t.starts_with('-') && !t.starts_with('+') {
                operand = true;
                break;
            }
            i += 1;
        }
        return stdin_flag || !operand;
    }
    if interpreter_family(&exe).is_some() {
        // `python3 -m json.tool`, `node build.js`, `python3 -c ...` : un programme est nommé.
        for a in args {
            if a == "-" {
                continue;
            }
            if a.starts_with("--") {
                if matches!(a.as_str(), "--eval" | "--print") {
                    return false;
                }
                continue;
            }
            if let Some(short) = a.strip_prefix('-') {
                if short.contains(['c', 'e', 'E', 'm', 'r', 'p']) {
                    return false;
                }
                continue;
            }
            return false;
        }
        return true;
    }
    false
}

// ---------------------------------------------------------------- point d'entrée

/// Lit une commande et toutes les charges utiles qu'elle réinterprète.
pub fn parse(command: &str) -> Parsed {
    let mut out = Out {
        cmds: Vec::new(),
        sources: Vec::new(),
        limit: false,
        ops: 0,
        steps: 0,
        budget: 200_000 + 64 * command.len(),
        next_pipeline: 1,
        seq: 0,
        hd: Vec::new(),
    };
    if command.len() > MAX_COMMAND_BYTES {
        out.limit = true;
        return Parsed {
            cmds: out.cmds,
            sources: vec![String::new()],
            limit: true,
            ops: 0,
        };
    }
    parse_script(&mut out, command, 0, false);
    // Charges utiles : lues au fur et à mesure (la liste grandit).
    let mut i = 0;
    while i < out.cmds.len() && !out.limit {
        let words: Vec<String> = out.cmds[i].words.iter().map(|w| w.text.clone()).collect();
        let depth = out.cmds[i].pdepth;
        let (layers, payloads) = peel(&words);
        out.cmds[i].layers = layers;
        for p in payloads {
            if depth + 1 > MAX_PAYLOAD_DEPTH {
                out.limit = true;
                break;
            }
            parse_script(&mut out, &p, depth + 1, true);
        }
        // Corps de document ici lu comme du code par un shell (ou ssh / su) qui le reçoit.
        if let Some(h) = out.cmds[i].heredoc.clone() {
            if !h.quoted || heredoc_is_code(&out, i) {
                if depth + 1 > MAX_PAYLOAD_DEPTH {
                    out.limit = true;
                } else {
                    parse_script(&mut out, &h.body, depth + 1, true);
                }
            }
        }
        i += 1;
    }
    Parsed {
        cmds: out.cmds,
        sources: out.sources,
        limit: out.limit,
        ops: out.ops,
    }
}

fn parse_script(out: &mut Out, text: &str, pdepth: usize, carried: bool) {
    out.sources.push(text.to_owned());
    let pl = out.next_pipeline;
    out.next_pipeline += 1;
    let mut p = P {
        src: text.chars().collect(),
        i: 0,
        out,
        depth: 0,
        carried,
        pdepth,
        pl,
        stage: 0,
    };
    p.scan(Term::Eof);
    // Un script lu complètement a rendu les corps de documents ici en attente (jamais attachés).
    out.hd.clear();
}

/// Le document ici de la commande `idx` est-il reçu comme du code ? Un shell qui lit son entrée,
/// `ssh`/`su`, ou un shell plus loin dans la même chaîne de tubes.
fn heredoc_is_code(out: &Out, idx: usize) -> bool {
    let c = &out.cmds[idx];
    let takes_code = |c: &Cmd| {
        let words: Vec<String> = c.words.iter().map(|w| w.text.clone()).collect();
        peel(&words).0.iter().any(|l| {
            let e = exe_name(l.first().map_or("", String::as_str));
            reads_stdin(l) && (is_shell(&e) || interpreter_family(&e).is_some())
                || matches!(e.as_str(), "ssh" | "su" | "runuser")
        })
    };
    if takes_code(c) {
        return true;
    }
    out.cmds
        .iter()
        .any(|o| o.pipeline == c.pipeline && o.stage > c.stage && takes_code(o))
}
