//! Plancher « pre-gate » : décisions prises AVANT tout contournement (yolo, mode `off`, cron
//! `approve`, liste blanche) et jamais soumises à une carte.
//!
//! - **hardline** : commandes qui ne s'exécutent jamais (effacement de la racine, d'un répertoire
//!   système ou du dossier personnel, `mkfs`, `dd` vers un disque, redirection vers un disque, bombe
//!   fork, `kill -1`, arrêt/redémarrage, `sudo -S`) ;
//! - **deny** : globs `approvals.deny` de l'utilisateur, insensibles à la casse, appliqués au texte
//!   brut, à sa forme normalisée (ANSI, NUL, pleine chasse, continuations, `$IFS`) et à CHAQUE
//!   commande lue (guillemets et antislash retirés, enveloppes pelées, chemin complet ou nom seul) ;
//! - **chemins d'écriture** : `write_file` / `patch_file` vers un emplacement système ou un secret.
//!
//! Le lecteur ([`super::shell`]) travaille sur des mots déshabillés : `r\m`, `"rm"`, `$'\x72\x6d'`,
//! `r''m`, `{rm,-rf,/}`, `rm${IFS}-rf${IFS}/` donnent tous `rm -rf /`.

use super::fnmatch::fnmatch;
use super::shell::{exe_name, Cmd, Parsed};

/// Pourquoi une commande est au plancher dur.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hard {
    RootWipe,
    SystemDirWipe,
    HomeWipe,
    Mkfs,
    DdBlockDevice,
    RedirectBlockDevice,
    ForkBomb,
    KillAll,
    Shutdown,
    InitRunlevel,
    SystemctlPower,
    SudoStdin,
    ParserLimit,
    DynamicWipe,
    WriteSystemPath,
    WriteSecretPath,
}

impl Hard {
    pub fn description(self) -> &'static str {
        match self {
            Hard::RootWipe => "recursive delete of root filesystem",
            Hard::SystemDirWipe => "recursive delete of system directory",
            Hard::HomeWipe => "recursive delete of home directory",
            Hard::Mkfs => "format filesystem (mkfs)",
            Hard::DdBlockDevice => "dd to raw block device",
            Hard::RedirectBlockDevice => "redirect to raw block device",
            Hard::ForkBomb => "fork bomb",
            Hard::KillAll => "kill all processes",
            Hard::Shutdown => "system shutdown/reboot",
            Hard::InitRunlevel => "init 0/6 (shutdown/reboot)",
            Hard::SystemctlPower => "systemctl poweroff/reboot",
            Hard::SudoStdin => "sudo password guessing via stdin (sudo -S)",
            Hard::ParserLimit => "command parser limit exceeded",
            Hard::DynamicWipe => "command name built by an expansion, aimed at the root, a system directory or the home directory",
            Hard::WriteSystemPath => "write to a system path outside the workspace",
            Hard::WriteSecretPath => "write to an SSH key or credential file",
        }
    }
}

// ---------------------------------------------------------------- normalisation (variantes de texte)

fn is_invisible(c: char) -> bool {
    matches!(c as u32,
        0x00AD | 0x0600..=0x0605 | 0x061C | 0x180E | 0x200B..=0x200F | 0x2028..=0x202E
        | 0x2060..=0x2064 | 0x2066..=0x206F | 0xFE00..=0xFE0F | 0xFEFF | 0xFFF9..=0xFFFB
        | 0xE0000..=0xE007F)
}

/// The text of an approval card with what the eye cannot see made visible: invisible and control
/// characters become `‹U+XXXX›`, and a run of 40 spaces or more (or 8 empty lines) that could push
/// the rest of a command out of view is named. Returns the text and whether anything was shown, so
/// the card can say so. The command that RUNS is never changed: this is the display only.
pub fn reveal_hidden(s: &str) -> (String, bool) {
    let mut out = String::with_capacity(s.len());
    let mut changed = false;
    let mut spaces = 0usize;
    let mut blank_lines = 0usize;
    let mut line_blank = true;
    for c in s.chars() {
        let hidden = is_invisible(c) || (c.is_control() && !matches!(c, '\n' | '\t' | '\r'));
        if hidden {
            out.push_str(&format!("\u{2039}U+{:04X}\u{203a}", c as u32));
            changed = true;
        } else {
            out.push(c);
        }
        if c == ' ' {
            spaces += 1;
            if spaces == 40 {
                out.push_str("\u{2039}40+ spaces\u{203a}");
                changed = true;
            }
        } else {
            spaces = 0;
        }
        if c == '\n' {
            if line_blank {
                blank_lines += 1;
                if blank_lines == 8 {
                    out.push_str("\u{2039}8+ empty lines\u{203a}");
                    changed = true;
                }
            } else {
                blank_lines = 0;
            }
            line_blank = true;
        } else if !c.is_whitespace() {
            line_blank = false;
            blank_lines = 0;
        }
    }
    (out, changed)
}

/// Retire les séquences ANSI (CSI, OSC, C1 8 bits), les NUL et les caractères invisibles ;
/// replie les formes pleine chasse (`ｒｍ` -> `rm`).
pub fn clean_text(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\x1b' => {
                match chars.get(i + 1) {
                    Some('[') => {
                        i += 2;
                        while i < chars.len() && !('@'..='~').contains(&chars[i]) {
                            i += 1;
                        }
                        i += 1;
                    }
                    Some(']') => {
                        i += 2;
                        while i < chars.len() && chars[i] != '\x07' && chars[i] != '\x1b' {
                            i += 1;
                        }
                        i += 1;
                    }
                    _ => i += 2,
                }
                continue;
            }
            '\u{9b}' => {
                i += 1;
                while i < chars.len() && !('@'..='~').contains(&chars[i]) {
                    i += 1;
                }
                i += 1;
                continue;
            }
            '\0' => {}
            '\u{3000}' => out.push(' '),
            '\u{FF01}'..='\u{FF5E}' => out.push(char::from_u32(c as u32 - 0xFEE0).unwrap_or(c)),
            c if is_invisible(c) => {}
            c => out.push(c),
        }
        i += 1;
    }
    out
}

/// Forme normalisée du texte entier (port de `_normalize_command_for_detection`, sans repli de
/// dossier personnel) : sert aux globs écrits contre le texte tel quel.
pub fn normalize(command: &str) -> String {
    let t = clean_text(command);
    // Continuations de ligne, puis échappements (`r\m` -> `rm`) et paires vides (`r''m` -> `rm`).
    let t = t.replace("\\\r\n", "").replace("\\\n", "");
    let mut out = String::with_capacity(t.len());
    let mut chars = t.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(&n) = chars.peek() {
                if n != '\n' {
                    out.push(n);
                    chars.next();
                    continue;
                }
            }
        }
        out.push(c);
    }
    let out = out.replace("''", "").replace("\"\"", "");
    // `$IFS` / `${IFS...}` valent une espace.
    let mut res = String::with_capacity(out.len());
    let b: Vec<char> = out.chars().collect();
    let mut i = 0;
    while i < b.len() {
        if b[i] == '$' {
            let rest: String = b[i..].iter().take(5).collect();
            if rest.starts_with("${IFS") {
                if let Some(end) = b[i..].iter().position(|&c| c == '}') {
                    res.push(' ');
                    i += end + 1;
                    continue;
                }
            } else if rest.starts_with("$IFS")
                && !b
                    .get(i + 4)
                    .is_some_and(|c| c.is_alphanumeric() || *c == '_')
            {
                res.push(' ');
                i += 4;
                continue;
            }
        }
        res.push(b[i]);
        i += 1;
    }
    res
}

/// Masque le contenu des guillemets (les règles « sans position » ne lisent pas la prose citée).
pub fn mask_quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut quote: Option<char> = None;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match quote {
            None => {
                out.push(c);
                match c {
                    '\\' => {
                        if let Some(n) = chars.next() {
                            out.push(n);
                        }
                    }
                    '\'' | '"' => quote = Some(c),
                    _ => {}
                }
            }
            Some(q) => {
                if c == q {
                    out.push(c);
                    quote = None;
                } else if c == '\\' && q == '"' {
                    out.push(' ');
                    if chars.next().is_some() {
                        out.push(' ');
                    }
                } else {
                    out.push(' ');
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------- chemins

/// Chemin normalisé lexicalement : segments de la racine (`/a/./b/../c` -> `["a","c"]`) pour un
/// chemin absolu, `None` pour un chemin relatif.
pub fn abs_components(path: &str) -> Option<Vec<String>> {
    if !path.starts_with('/') {
        return None;
    }
    let mut stack: Vec<String> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                stack.pop();
            }
            s => stack.push(s.to_lowercase()),
        }
    }
    Some(stack)
}

const SYSTEM_DIRS: [&str; 9] = [
    "home", "root", "etc", "usr", "var", "bin", "sbin", "boot", "lib",
];

/// Cible d'un `rm` qui ne se rattrape pas : racine, répertoire système, dossier personnel.
fn protected_target(arg: &str) -> Option<Hard> {
    let a = arg.trim_end_matches('*');
    let lower = a.to_lowercase();
    let home = lower.trim_end_matches('/');
    if matches!(home, "~" | "$home" | "${home}") {
        return Some(Hard::HomeWipe);
    }
    let stack = abs_components(a)?;
    match stack.as_slice() {
        [] => Some(Hard::RootWipe),
        [one] if SYSTEM_DIRS.contains(&one.as_str()) => Some(Hard::SystemDirWipe),
        _ => None,
    }
}

// ---------------------------------------------------------------- hardline

/// Arguments d'une couche qui ne sont pas des options (tout ce qui suit `--` compte).
pub fn operands(args: &[String]) -> Vec<&str> {
    let mut out = Vec::new();
    let mut literal = false;
    for a in args {
        if !literal && a == "--" {
            literal = true;
            continue;
        }
        if literal || !a.starts_with('-') || a == "-" {
            out.push(a.as_str());
        }
    }
    out
}

fn is_raw_block_device(path: &str) -> bool {
    let l = path.to_lowercase();
    ["sd", "nvme", "hd", "mmcblk", "vd", "xvd"]
        .iter()
        .any(|p| l.strip_prefix("/dev/").is_some_and(|r| r.starts_with(p)))
}

/// `sudo` : une de ses options est `-S` / `--stdin` (mot de passe lu sur l'entrée).
pub fn sudo_has_stdin_option(args: &[String]) -> bool {
    sudo_option_chars(args, "S", &["stdin"])
}

/// Parcourt les options propres de `sudo` (jusqu'à la commande) : une des lettres `letters` ou un des
/// noms longs `longs` (ou un préfixe d'au moins `--xx` d'un nom long de `longs`) y figure-t-il ?
pub fn sudo_option_chars(args: &[String], letters: &str, longs: &[&str]) -> bool {
    let mut i = 0;
    while i < args.len() {
        let t = args[i].as_str();
        if t == "--" {
            return false;
        }
        if let Some(long) = t.strip_prefix("--") {
            let name = long.split('=').next().unwrap_or(long);
            if name.len() >= 2 && longs.iter().any(|l| l.starts_with(name)) {
                return true;
            }
            let takes = [
                "user",
                "group",
                "host",
                "prompt",
                "chdir",
                "chroot",
                "role",
                "type",
                "other-user",
                "close-from",
                "command-timeout",
            ];
            i += if takes.contains(&name) && !long.contains('=') {
                2
            } else {
                1
            };
            continue;
        }
        if t.starts_with('-') && t.len() > 1 {
            let rest: Vec<char> = t.chars().skip(1).collect();
            let mut extra = 0;
            for (k, ch) in rest.iter().enumerate() {
                if letters.contains(*ch) {
                    return true;
                }
                if "CDghpRrTtUu".contains(*ch) {
                    if k + 1 == rest.len() {
                        extra = 1;
                    }
                    break;
                }
            }
            i += 1 + extra;
            continue;
        }
        return false;
    }
    false
}

fn layer_hard(layer: &[String]) -> Option<Hard> {
    let first = layer.first()?;
    let exe = exe_name(first);
    let args = &layer[1..];
    match exe.as_str() {
        "rm" => operands(args).into_iter().find_map(protected_target),
        e if e == "mkfs"
            || e.strip_prefix("mkfs.")
                .is_some_and(|r| !r.is_empty() && r.chars().all(|c| c.is_ascii_alphanumeric())) =>
        {
            Some(Hard::Mkfs)
        }
        "dd" => args
            .iter()
            .any(|a| {
                a.to_lowercase()
                    .strip_prefix("of=")
                    .is_some_and(is_raw_block_device)
            })
            .then_some(Hard::DdBlockDevice),
        "kill" => {
            let flags_then_minus1 = args
                .iter()
                .position(|a| a == "-1")
                .is_some_and(|p| args[p + 1..].iter().all(|a| a.starts_with('-')));
            flags_then_minus1.then_some(Hard::KillAll)
        }
        "shutdown" | "reboot" | "halt" | "poweroff" => Some(Hard::Shutdown),
        "init" | "telinit" => operands(args)
            .first()
            .is_some_and(|a| matches!(*a, "0" | "6"))
            .then_some(Hard::InitRunlevel),
        "systemctl" => operands(args)
            .first()
            .is_some_and(|a| matches!(*a, "poweroff" | "reboot" | "halt" | "kexec"))
            .then_some(Hard::SystemctlPower),
        "sudo" => sudo_has_stdin_option(args).then_some(Hard::SudoStdin),
        _ => None,
    }
}

/// Nom de commande construit par une expansion (`$CMD -rf /`, `$(printf rm) -rf /`) visant la racine,
/// un répertoire système ou le dossier personnel : on ne peut pas savoir ce que c'est, on ne le lance pas.
fn dynamic_wipe(c: &Cmd) -> bool {
    c.layers.iter().any(|l| {
        c.layer_words(l)
            .and_then(|w| w.first())
            .is_some_and(|w| w.expands)
            && operands(&l[1..])
                .into_iter()
                .any(|a| protected_target(a).is_some())
    })
}

fn cmd_hard(c: &Cmd) -> Option<Hard> {
    if dynamic_wipe(c) {
        return Some(Hard::DynamicWipe);
    }
    for r in &c.redirs {
        if matches!(r.op.as_str(), ">" | ">>" | ">|" | "&>" | "&>>" | ">&")
            && is_raw_block_device(&r.target.text)
        {
            return Some(Hard::RedirectBlockDevice);
        }
    }
    c.layers.iter().find_map(|l| layer_hard(l))
}

fn fork_bomb(text: &str) -> bool {
    // `:(){ :|:& };:` avec les espaces facultatifs ; le texte cité est masqué.
    let masked = mask_quoted(text);
    let squashed: String = masked.chars().filter(|c| !c.is_whitespace()).collect();
    squashed.contains(":(){:|:&};:")
}

/// La commande lue relève-t-elle du plancher dur ?
pub fn hardline(parsed: &Parsed) -> Option<Hard> {
    if parsed.limit {
        return Some(Hard::ParserLimit);
    }
    if parsed.sources.iter().any(|s| fork_bomb(s)) {
        return Some(Hard::ForkBomb);
    }
    parsed.cmds.iter().find_map(cmd_hard)
}

// ---------------------------------------------------------------- deny

/// Candidats d'un glob `approvals.deny` : texte brut, texte normalisé, et chaque commande lue
/// (mots déshabillés, enveloppes pelées, chemin complet puis nom seul).
fn candidates(command: &str, parsed: &Parsed) -> Vec<String> {
    let mut v = vec![command.to_owned(), normalize(command)];
    for c in &parsed.cmds {
        for layer in &c.layers {
            v.push(layer.join(" "));
            if let Some(first) = layer.first() {
                let base = first.rsplit('/').next().unwrap_or(first);
                if base != first {
                    let mut folded = vec![base.to_owned()];
                    folded.extend(layer[1..].iter().cloned());
                    v.push(folded.join(" "));
                }
            }
        }
    }
    v.into_iter().map(|s| s.trim().to_lowercase()).collect()
}

/// Premier glob `approvals.deny` qui correspond (insensible à la casse), ou `None`.
pub fn deny_match<'a>(globs: &'a [String], command: &str, parsed: &Parsed) -> Option<&'a str> {
    let globs: Vec<(&String, String)> = globs
        .iter()
        .map(|g| (g, g.trim().to_lowercase()))
        .filter(|(_, l)| !l.is_empty())
        .collect();
    if globs.is_empty() {
        return None;
    }
    let cands = candidates(command, parsed);
    for (orig, g) in &globs {
        if cands.iter().any(|c| fnmatch(g, c)) {
            return Some(orig.as_str());
        }
    }
    None
}

// ---------------------------------------------------------------- écritures de fichiers

const SECRET_NAMES: [&str; 9] = [
    "authorized_keys",
    "id_rsa",
    "id_ed25519",
    "id_ecdsa",
    "id_dsa",
    ".netrc",
    ".pgpass",
    ".git-credentials",
    "known_hosts",
];

/// Plancher des chemins d'écriture (`write_file`, `patch_file`) : emplacements système et secrets.
pub fn write_path_floor(path: &str) -> Option<Hard> {
    let p = clean_text(path);
    if let Some(stack) = abs_components(&p) {
        const SYSTEM: [&str; 11] = [
            "etc", "proc", "sys", "dev", "boot", "bin", "sbin", "usr", "lib", "lib64", "root",
        ];
        if stack.first().is_some_and(|s| SYSTEM.contains(&s.as_str())) {
            return Some(Hard::WriteSystemPath);
        }
    }
    let lower = p.to_lowercase();
    let segs: Vec<&str> = lower.split('/').collect();
    if segs.contains(&".ssh") || segs.last().is_some_and(|b| SECRET_NAMES.contains(b)) {
        return Some(Hard::WriteSecretPath);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::approval::shell::parse;

    fn hard(c: &str) -> Option<Hard> {
        hardline(&parse(c))
    }

    #[test]
    fn root_and_friends() {
        assert_eq!(hard("rm -rf /"), Some(Hard::RootWipe));
        assert_eq!(hard("rm -rf /etc/../*"), Some(Hard::RootWipe));
        assert_eq!(hard("rm -rf ~"), Some(Hard::HomeWipe));
        assert_eq!(hard("rm -rf /tmp/x"), None);
        assert_eq!(hard("rm -rf /etc/../tmp/x"), None);
    }

    #[test]
    fn normalization_folds_the_usual_tricks() {
        assert_eq!(normalize("r\\m -rf /"), "rm -rf /");
        assert_eq!(normalize("r''m${IFS}-rf"), "rm -rf");
        assert_eq!(normalize("\u{ff52}\u{ff4d} -rf /"), "rm -rf /");
        assert_eq!(normalize("\x1b[31mrm\x1b[0m"), "rm");
        assert_eq!(normalize("r\0m"), "rm");
    }
}

#[cfg(test)]
mod reveal_tests {
    use super::reveal_hidden;

    #[test]
    fn invisible_and_control_characters_and_padding_are_shown() {
        let (t, c) = reveal_hidden("ls\u{200b} -la\x07");
        assert!(c && t.contains("U+200B") && t.contains("U+0007"), "{t}");
        let padded = format!("echo ok{}rm x", " ".repeat(60));
        let (t, c) = reveal_hidden(&padded);
        assert!(c && t.contains("40+ spaces"), "{t}");
        let lines = format!("echo ok{}rm x", "\n".repeat(12));
        assert!(reveal_hidden(&lines).1);
        assert_eq!(
            reveal_hidden("echo é 日本\n\tx"),
            ("echo é 日本\n\tx".to_string(), false)
        );
    }
}
