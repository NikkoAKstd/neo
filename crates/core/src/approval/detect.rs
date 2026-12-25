//! Détection de commandes dangereuses (mode `smart`, liste blanche) : motifs d'upstream
//! (`tools/approval_detection.py`, `DANGEROUS_PATTERNS`) réécrits sur les COMMANDES LUES par
//! [`super::shell`] plutôt que sur des expressions régulières à retour arrière : le texte cité
//! reste une donnée, les enveloppes sont pelées, et le coût est linéaire.
//!
//! Une commande sans motif n'est PAS « prouvée sûre » : c'est « sans motif connu ». Le mode `smart`
//! l'accepte sans carte, la carte reste pour tout ce qui a un motif.

use std::collections::HashMap;
use std::sync::OnceLock;

use regex::Regex;

use super::floor::{abs_components, clean_text, operands, sudo_option_chars};
use super::fnmatch::fnmatch;
use super::shell::{
    brace_alternatives, exe_name, interpreter_family, is_shell, reads_stdin, Cmd, NestKind, Parsed,
    Word,
};

// ---------------------------------------------------------------- aides

fn flags(args: &[String]) -> impl Iterator<Item = &str> {
    args.iter()
        .map(String::as_str)
        .take_while(|a| *a != "--")
        .filter(|a| a.starts_with('-') && a.len() > 1)
}

/// Une option courte (un seul tiret) contient la lettre `c` (sensible à la casse).
fn bundle_has(args: &[String], c: char) -> bool {
    flags(args).any(|f| !f.starts_with("--") && f[1..].contains(c))
}

fn has_long(args: &[String], name: &str) -> bool {
    flags(args).any(|f| f == format!("--{name}") || f.starts_with(&format!("--{name}=")))
}

fn exe_of(layer: &[String]) -> String {
    layer.first().map(|f| exe_name(f)).unwrap_or_default()
}

fn layer_words<'a>(c: &'a Cmd, layer: &[String]) -> Option<&'a [Word]> {
    c.layer_words(layer)
}

// ---------------------------------------------------------------- cibles d'écriture sensibles

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    /// `/etc/...`, `/private/etc/...`
    System,
    /// `~/.ssh`, scripts de démarrage du shell, fichiers d'identifiants
    Home,
    /// `.env`, `.env.*`, `config.yaml` de projet
    Project,
}

const RC_FILES: [&str; 15] = [
    ".bashrc",
    ".bash_profile",
    ".bash_login",
    ".bash_logout",
    ".bash_aliases",
    ".profile",
    ".zshrc",
    ".zprofile",
    ".zshenv",
    ".zlogin",
    ".zlogout",
    ".cshrc",
    ".tcshrc",
    ".kshrc",
    ".inputrc",
];
const CRED_FILES: [&str; 4] = [".netrc", ".pgpass", ".npmrc", ".pypirc"];

/// Replie les spellings du dossier personnel en `~/`.
fn fold_home(path: &str) -> String {
    let p = clean_text(path).to_lowercase();
    for (pre, dir) in [
        ("$neo_home/", ".neo"),
        ("${neo_home}/", ".neo"),
        ("$hermes_home/", ".hermes"),
        ("${hermes_home}/", ".hermes"),
    ] {
        if let Some(r) = p.strip_prefix(pre) {
            return format!("~/{dir}/{r}");
        }
    }
    for pre in ["$home/", "${home}/"] {
        if let Some(r) = p.strip_prefix(pre) {
            return format!("~/{r}");
        }
    }
    if let Some(r) = p.strip_prefix("/home/") {
        if let Some((_, rest)) = r.split_once('/') {
            return format!("~/{rest}");
        }
    }
    if let Some(r) = p.strip_prefix("/root/") {
        return format!("~/{r}");
    }
    p
}

fn write_target(path: &str) -> Option<Target> {
    let p = fold_home(path);
    if p.starts_with("/etc/")
        || [
            "/private/etc/",
            "/private/var/",
            "/private/tmp/",
            "/private/home/",
        ]
        .iter()
        .any(|x| p.starts_with(x))
    {
        return Some(Target::System);
    }
    if let Some(rest) = p.strip_prefix("~/") {
        let first = rest.split('/').next().unwrap_or("");
        if first == ".ssh" || RC_FILES.contains(&first) || CRED_FILES.contains(&first) {
            return Some(Target::Home);
        }
        // Dossiers d'un agent (celui-ci, son ancien nom, l'agent upstream) : leur `.env` et leur
        // `config.yaml` sont des secrets/politiques.
        if [".neo", ".hermes-rust", ".hermes"].contains(&first)
            && rest
                .rsplit('/')
                .next()
                .is_some_and(|b| b == ".env" || b == "config.yaml")
        {
            return Some(Target::Home);
        }
    }
    let base = p.rsplit('/').next().unwrap_or(&p);
    if base == ".env" || base.starts_with(".env.") || base == "config.yaml" {
        return Some(Target::Project);
    }
    None
}

// ---------------------------------------------------------------- règles de texte

fn re(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).expect("regex statique valide"))
}

/// Règles qui lisent le texte (les motifs n'ont aucun retour arrière : moteur `regex`).
fn text_rule(src: &str) -> Option<&'static str> {
    static SQL_DROP: OnceLock<Regex> = OnceLock::new();
    static SQL_TRUNC: OnceLock<Regex> = OnceLock::new();
    static IMDS: OnceLock<Regex> = OnceLock::new();
    let l = src.to_lowercase();
    if re(&SQL_DROP, r"\bdrop\s+(table|database)\b").is_match(&l) {
        return Some("SQL DROP");
    }
    if re(&SQL_TRUNC, r"\btruncate\s+(table\s+)?\w").is_match(&l) {
        return Some("SQL TRUNCATE");
    }
    if sql_delete_without_where(&l) {
        return Some("SQL DELETE without WHERE");
    }
    if re(
        &IMDS,
        r"(^|[^\d.])(169\.254\.169\.254|100\.100\.100\.200)([^\d.]|$)|(^|[^\w.-])metadata\.google\.internal([^\w.-]|$)|fd00:ec2::254",
    )
    .is_match(&l)
    {
        return Some("cloud metadata endpoint access (instance credentials)");
    }
    None
}

/// `DELETE FROM x` sans `WHERE` dans la même instruction. La fin de l'instruction est `;`, `&&`,
/// `||`, `|`, `>` ou `<` ; les commentaires SQL (`--`, `#`, `/* */`), les chaînes `'...'` et les
/// chaînes entre dollars (`$$...$$`, `$tag$...$tag$`) ne comptent pas comme un `WHERE`.
fn sql_delete_without_where(l: &str) -> bool {
    static DEL: OnceLock<Regex> = OnceLock::new();
    let del = re(&DEL, r"\bdelete\s+from\b");
    for m in del.find_iter(l) {
        if !has_where(&l[m.end()..]) {
            return true;
        }
    }
    false
}

fn has_where(tail: &str) -> bool {
    let c: Vec<char> = tail.chars().collect();
    let mut i = 0;
    while i < c.len() {
        match c[i] {
            ';' | '>' | '<' => return false,
            '|' => return false,
            '&' if c.get(i + 1) == Some(&'&') => return false,
            '#' => {
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
            }
            '-' if c.get(i + 1) == Some(&'-') => {
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
            }
            '/' if c.get(i + 1) == Some(&'*') => {
                i += 2;
                while i < c.len() && !(c[i] == '*' && c.get(i + 1) == Some(&'/')) {
                    i += 1;
                }
                i += 2;
            }
            '\'' => {
                i += 1;
                while i < c.len() && c[i] != '\'' {
                    i += 1;
                }
                i += 1;
            }
            '$' => {
                // `$tag$ ... $tag$`
                let mut k = i + 1;
                while k < c.len() && (c[k].is_alphanumeric() || c[k] == '_') {
                    k += 1;
                }
                if c.get(k) == Some(&'$') {
                    let tag: String = c[i..=k].iter().collect();
                    let rest: String = c[k + 1..].iter().collect();
                    match rest.find(&tag) {
                        Some(p) => i = k + 1 + rest[..p].chars().count() + tag.chars().count(),
                        None => return false,
                    }
                } else {
                    i += 1;
                }
            }
            ch if ch.is_alphabetic() => {
                let start = i;
                while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_') {
                    i += 1;
                }
                let w: String = c[start..i].iter().collect();
                if w == "where" {
                    return true;
                }
            }
            _ => i += 1,
        }
    }
    false
}

fn invisible_unicode(src: &str) -> bool {
    let chars: Vec<char> = src.chars().collect();
    let emoji = |c: char| matches!(c as u32, 0x1F000..=0x1FAFF | 0x2190..=0x21FF | 0x2300..=0x23FF | 0x2600..=0x27BF | 0x2B00..=0x2BFF | 0xFE0F);
    chars.iter().enumerate().any(|(i, &c)| {
        match c as u32 {
            0x200D => {
                // Joint de séquence d'emoji : entre deux emoji, c'est légitime.
                let prev = i
                    .checked_sub(1)
                    .and_then(|k| chars.get(k))
                    .is_some_and(|&p| emoji(p));
                let next = chars.get(i + 1).is_some_and(|&n| emoji(n));
                !(prev && next)
            }
            0x200B
            | 0x200C
            | 0x200E
            | 0x200F
            | 0x180E
            | 0xFEFF
            | 0x202A..=0x202E
            | 0x2060..=0x2064
            | 0x2066..=0x2069
            | 0xE0000..=0xE007F => true,
            _ => false,
        }
    })
}

// ---------------------------------------------------------------- récupération / exécution distante

fn is_fetch(layer: &[String]) -> bool {
    matches!(exe_of(layer).as_str(), "curl" | "wget")
}

fn cmd_fetches(c: &Cmd) -> bool {
    c.layers.iter().any(|l| is_fetch(l))
}

/// Une commande de l'intervalle `first..end` récupère-t-elle du contenu distant ?
fn range_fetches(p: &Parsed, first: usize, end: usize) -> bool {
    p.cmds[first.min(p.cmds.len())..end.min(p.cmds.len())]
        .iter()
        .any(cmd_fetches)
}

fn is_stdin_sink(c: &Cmd) -> bool {
    if c.heredoc.is_some() {
        return false;
    }
    let stdin_replaced = c.redirs.iter().any(|r| r.op == "<" || r.op == "<<<");
    c.layers.iter().any(|l| {
        let e = exe_of(l);
        // Un shell reste un puits même avec `< fichier` (prudence d'upstream) ; un interpréteur non.
        (is_shell(&e) || (interpreter_family(&e).is_some() && !stdin_replaced)) && reads_stdin(l)
    })
}

/// Fichiers qu'une commande `curl`/`wget` enregistre (noms tels qu'écrits).
fn saved_files(c: &Cmd) -> Vec<String> {
    let mut out = Vec::new();
    for l in c.layers.iter().filter(|l| is_fetch(l)) {
        let exe = exe_of(l);
        let args = &l[1..];
        let mut url_name: Option<String> = None;
        let mut named = false;
        let mut remote_name = false;
        let mut i = 0;
        while i < args.len() {
            let t = args[i].as_str();
            if t.starts_with("http://") || t.starts_with("https://") || t.starts_with("ftp://") {
                let path = t.split(['?', '#']).next().unwrap_or(t);
                if let Some(b) = path
                    .rsplit('/')
                    .next()
                    .filter(|b| !b.is_empty() && !b.contains(':'))
                {
                    url_name = Some(b.to_owned());
                }
            }
            if let Some(v) = t
                .strip_prefix("--output=")
                .or_else(|| t.strip_prefix("--output-document="))
            {
                named = true;
                out.push(v.to_owned());
            } else if t == "--output" || t == "--output-document" {
                named = true;
                if let Some(v) = args.get(i + 1) {
                    out.push(v.clone());
                    i += 1;
                }
            } else if t == "--remote-name" {
                remote_name = true;
            } else if t.starts_with('-') && !t.starts_with("--") && t.len() > 1 {
                let chars: Vec<char> = t.chars().skip(1).collect();
                for (k, ch) in chars.iter().enumerate() {
                    if (exe == "curl" && *ch == 'o') || (exe == "wget" && *ch == 'O') {
                        named = true;
                        let attached: String = chars[k + 1..].iter().collect();
                        if attached.is_empty() {
                            if let Some(v) = args.get(i + 1) {
                                out.push(v.clone());
                                i += 1;
                            }
                        } else {
                            out.push(attached);
                        }
                        break;
                    }
                    if exe == "curl" && *ch == 'O' {
                        remote_name = true;
                    }
                    if "mwcuXHdFeEAxyTrCKtUQ".contains(*ch) && exe == "curl" && *ch != 'o' {
                        // Option à valeur : le mot suivant n'est pas un nom de fichier de sortie.
                        if k + 1 == chars.len() {
                            i += 1;
                        }
                        break;
                    }
                }
            }
            i += 1;
        }
        if exe == "wget" && !named {
            remote_name = true;
        }
        if remote_name {
            out.extend(url_name);
        }
    }
    for r in &c.redirs {
        if matches!(r.op.as_str(), ">" | ">>" | ">|") && !r.target.text.starts_with("/dev/") {
            out.push(r.target.text.clone());
        }
    }
    out.retain(|f| f != "-" && !f.is_empty());
    out
}

fn strip_dot(f: &str) -> &str {
    f.strip_prefix("./").unwrap_or(f)
}

/// La couche exécute-t-elle l'un des fichiers `files` ?
fn layer_runs_file(layer: &[String], files: &[String]) -> bool {
    let Some(first) = layer.first() else {
        return false;
    };
    let exe = exe_name(first);
    // Le fichier lui-même, nommé avec un chemin (un nom nu se résout par PATH).
    if first.contains('/') && files.iter().any(|f| strip_dot(f) == strip_dot(first)) {
        return true;
    }
    let args = &layer[1..];
    let runs = is_shell(&exe)
        || interpreter_family(&exe).is_some()
        || matches!(exe.as_str(), "source" | ".");
    if !runs {
        return false;
    }
    let family = interpreter_family(&exe);
    // Modes qui nomment le fichier sans l'exécuter.
    if (is_shell(&exe) && bundle_has(args, 'n') && !bundle_has(args, 'c'))
        || (family == Some("node") && (has_long(args, "check") || args.iter().any(|a| a == "-c")))
        || (family == Some("ruby") && bundle_has(args, 'c'))
        || (family == Some("php") && args.iter().any(|a| a == "-l"))
    {
        return false;
    }
    operands(args)
        .iter()
        .any(|a| files.iter().any(|f| strip_dot(f) == strip_dot(a)))
}

/// Premier mot `cat FICHIER` d'un intervalle de commandes qui lit un des fichiers.
fn range_cats(p: &Parsed, first: usize, end: usize, files: &[String]) -> bool {
    p.cmds[first.min(p.cmds.len())..end.min(p.cmds.len())]
        .iter()
        .any(|c| {
            c.layers.iter().any(|l| {
                exe_of(l) == "cat"
                    && operands(&l[1..])
                        .iter()
                        .any(|a| files.iter().any(|f| strip_dot(f) == strip_dot(a)))
            })
        })
}

fn fetch_rules(p: &Parsed) -> Option<&'static str> {
    // Chaînes de tubes : un contenu distant ou décodé qui arrive sur l'entrée d'un shell.
    let mut by_pipeline: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, c) in p.cmds.iter().enumerate() {
        by_pipeline.entry(c.pipeline).or_default().push(i);
    }
    // Fichiers téléchargés (pour « télécharger puis exécuter »).
    let downloads: Vec<(usize, Vec<String>)> = p
        .cmds
        .iter()
        .enumerate()
        .filter(|(_, c)| cmd_fetches(c))
        .map(|(i, c)| (i, saved_files(c)))
        .filter(|(_, f)| !f.is_empty())
        .collect();
    for idxs in by_pipeline.values() {
        for &si in idxs {
            let sink = &p.cmds[si];
            let procout_sink = sink.nested.iter().any(|n| {
                n.kind == NestKind::ProcOut
                    && p.cmds[n.first.min(p.cmds.len())..n.end.min(p.cmds.len())]
                        .iter()
                        .any(is_stdin_sink)
                    || n.kind == NestKind::Group
                        && p.cmds[n.first.min(p.cmds.len())..n.end.min(p.cmds.len())]
                            .iter()
                            .any(is_stdin_sink)
            });
            if !(is_stdin_sink(sink) || procout_sink) {
                continue;
            }
            for &ei in idxs {
                let earlier = &p.cmds[ei];
                if earlier.stage >= sink.stage {
                    continue;
                }
                if cmd_fetches(earlier) {
                    return Some("pipe remote content to shell");
                }
                if decodes_to_text(earlier) {
                    return Some("pipe decoded content to shell (possible command obfuscation)");
                }
                for (_, files) in &downloads {
                    if earlier.layers.iter().any(|l| {
                        exe_of(l) == "cat"
                            && operands(&l[1..])
                                .iter()
                                .any(|a| files.iter().any(|f| strip_dot(f) == strip_dot(a)))
                    }) {
                        return Some("execute a just-downloaded file");
                    }
                }
            }
        }
    }
    for c in &p.cmds {
        let runs_code = c.layers.iter().any(|l| {
            let e = exe_of(l);
            (is_shell(&e) && (!bundle_has(&l[1..], 'n') || bundle_has(&l[1..], 'c')))
                || matches!(e.as_str(), "source" | "." | "eval")
        });
        if !runs_code {
            continue;
        }
        for n in &c.nested {
            match n.kind {
                NestKind::ProcIn if range_fetches(p, n.first, n.end) => {
                    return Some("execute remote script via process substitution");
                }
                NestKind::Subst | NestKind::Backtick if range_fetches(p, n.first, n.end) => {
                    return Some("execute remote content via command substitution");
                }
                NestKind::ProcIn | NestKind::Subst | NestKind::Backtick => {
                    for (_, files) in &downloads {
                        if range_cats(p, n.first, n.end, files) {
                            return Some("execute a just-downloaded file");
                        }
                    }
                }
                _ => {}
            }
        }
    }
    // Télécharger puis exécuter.
    for (di, files) in &downloads {
        let seq = p.cmds[*di].seq;
        for c in p.cmds.iter().filter(|c| c.seq > seq) {
            if c.layers.iter().any(|l| layer_runs_file(l, files)) {
                return Some("execute a just-downloaded file");
            }
        }
    }
    None
}

/// `base64 -d`, `xxd -r`, `openssl ... -d`, `echo | tr` : un décodeur de contenu.
fn decodes_to_text(c: &Cmd) -> bool {
    c.layers.iter().any(|l| {
        let args = &l[1..];
        match exe_of(l).as_str() {
            "base64" | "base32" | "base16" => {
                bundle_has(args, 'd') || bundle_has(args, 'D') || has_long(args, "decode")
            }
            "xxd" => bundle_has(args, 'r'),
            "openssl" => args.iter().any(|a| a == "base64" || a == "enc") && bundle_has(args, 'd'),
            "tr" => true,
            _ => false,
        }
    })
}

// ---------------------------------------------------------------- identifiants (exfiltration)

fn secret_file(arg: &str) -> bool {
    let l = clean_text(arg).to_lowercase();
    let f = fold_home(&l);
    let base = f.rsplit('/').next().unwrap_or(&f);
    f.starts_with("~/.ssh")
        || f.contains("/.ssh/")
        || ["id_rsa", "id_ed25519", "id_ecdsa", "id_dsa"].contains(&base)
        || base == ".env"
        || base.starts_with(".env.")
        || f.starts_with("/etc/shadow")
        || f.starts_with("/etc/passwd")
        || (f.starts_with("~/")
            && (CRED_FILES.contains(&base)
                || [
                    ".aws/credentials",
                    ".git-credentials",
                    ".config/gh/hosts.yml",
                    ".docker/config.json",
                    ".kube/config",
                ]
                .iter()
                .any(|s| f.ends_with(s))))
}

fn secret_var(arg: &str) -> bool {
    static VAR: OnceLock<Regex> = OnceLock::new();
    re(
        &VAR,
        r"\$\{?\w*(key|token|secret|passwd|password|credential)\w*\}?",
    )
    .is_match(&arg.to_lowercase())
}

/// Options de `curl`/`wget` dont la valeur est envoyée au serveur ; `Some(valeur)` pour chacune.
fn upload_values(args: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let t = args[i].as_str();
        let long = [
            "--data",
            "--data-binary",
            "--data-raw",
            "--data-urlencode",
            "--data-ascii",
            "--form",
            "--form-string",
            "--upload-file",
            "--json",
            "--post-data",
            "--post-file",
            "--body-data",
            "--body-file",
        ];
        if let Some(name) = long
            .iter()
            .find(|n| t == **n || t.starts_with(&format!("{n}=")))
        {
            if let Some(v) = t.strip_prefix(&format!("{name}=")) {
                out.push(v.to_owned());
            } else if let Some(v) = args.get(i + 1) {
                out.push(v.clone());
                i += 1;
            }
        } else if t.starts_with('-') && !t.starts_with("--") && t.len() > 1 {
            let chars: Vec<char> = t.chars().skip(1).collect();
            if let Some(k) = chars.iter().position(|c| matches!(c, 'd' | 'F' | 'T')) {
                let attached: String = chars[k + 1..].iter().collect();
                if attached.is_empty() {
                    if let Some(v) = args.get(i + 1) {
                        out.push(v.clone());
                        i += 1;
                    }
                } else {
                    out.push(attached);
                }
            }
        }
        i += 1;
    }
    out
}

fn exfil_rules(p: &Parsed) -> Option<&'static str> {
    for c in &p.cmds {
        for l in c.layers.iter().filter(|l| is_fetch(l)) {
            let vals = upload_values(&l[1..]);
            let touches = |v: &str| {
                secret_var(v)
                    || secret_file(v.trim_start_matches('@'))
                    || v.split('=')
                        .next_back()
                        .is_some_and(|x| secret_file(x.trim_start_matches('@')))
            };
            if vals.iter().any(|v| touches(v)) {
                return Some(
                    "upload a secret or credential file via curl/wget (possible exfiltration)",
                );
            }
            // `cat ~/.ssh/id_rsa | curl -d @- ...` : un fichier secret lu plus tôt dans la chaîne.
            if !vals.is_empty()
                && p.cmds.iter().any(|e| {
                    e.pipeline == c.pipeline
                        && e.stage < c.stage
                        && e.layers
                            .iter()
                            .any(|el| el.iter().skip(1).any(|a| secret_file(a)))
                })
            {
                return Some(
                    "pipe a credential file into a curl/wget upload (possible exfiltration)",
                );
            }
        }
    }
    None
}

// ---------------------------------------------------------------- git, paquets, conteneurs

/// Sous-commande de git (options globales passées) et ses arguments.
fn git_sub(args: &[String]) -> Option<(String, &[String])> {
    let mut i = 0;
    while i < args.len() {
        let t = args[i].as_str();
        if matches!(
            t,
            "-C" | "-c"
                | "--git-dir"
                | "--work-tree"
                | "--namespace"
                | "--super-prefix"
                | "--config-env"
                | "--exec-path"
                | "--attr-source"
        ) {
            i += 2;
        } else if t.starts_with("--")
            && !t.contains('=')
            && args.get(i + 1).is_some_and(|v| {
                !v.starts_with('-') && !matches!(v.as_str(), "push" | "reset" | "clean" | "branch")
            })
            && args.get(i + 2).is_some_and(|n| n.starts_with('-'))
            && !matches!(
                t,
                "--no-pager" | "--paginate" | "--bare" | "--version" | "--help"
            )
        {
            // Option inconnue suivie d'une valeur puis d'une autre option : la valeur lui appartient.
            i += 2;
        } else if t.starts_with('-') {
            i += 1;
        } else {
            return Some((t.to_lowercase(), &args[i + 1..]));
        }
    }
    None
}

fn git_rule(args: &[String]) -> Option<&'static str> {
    let (sub, rest) = git_sub(args)?;
    match sub.as_str() {
        "reset" => rest
            .iter()
            .any(|a| a.starts_with("--h") && "--hard".starts_with(a.as_str()))
            .then_some("git reset --hard (destroys uncommitted changes)"),
        "push" => {
            let mut i = 0;
            while i < rest.len() {
                let t = rest[i].as_str();
                if matches!(
                    t,
                    "-o" | "--push-option" | "--repo" | "--receive-pack" | "--exec"
                ) {
                    i += 2;
                    continue;
                }
                let forced = t.starts_with("--forc")
                    || (t.starts_with('-')
                        && !t.starts_with("--")
                        && t.len() > 1
                        && t[1..].contains('f')
                        && !t[1..].starts_with('o'))
                    || (!t.starts_with('-') && t.starts_with('+') && t.len() > 1);
                if forced {
                    return Some("git force push (rewrites remote history)");
                }
                i += 1;
            }
            None
        }
        "clean" => (bundle_has(rest, 'f') || has_long(rest, "force"))
            .then_some("git clean with force (deletes untracked files)"),
        "branch" => {
            if bundle_has(rest, 'D') {
                return Some("git branch force delete");
            }
            let del = bundle_has(rest, 'd') || has_long(rest, "delete");
            let force = bundle_has(rest, 'f') || has_long(rest, "force");
            (del && force).then_some("git branch force delete (long flags)")
        }
        _ => None,
    }
}

fn package_uninstall(exe: &str, args: &[String]) -> bool {
    let verbs: &[&str] = match exe {
        "npm" => &["uninstall", "unlink", "remove", "rm", "r", "un"],
        "pnpm" => &["uninstall", "remove", "rm", "un"],
        "yarn" => &["uninstall", "remove"],
        "pip" | "pip3" => &["uninstall"],
        "brew" => &["uninstall", "remove", "rm"],
        _ => return false,
    };
    let mut prev_opt = false;
    for a in args {
        if verbs.contains(&a.as_str()) {
            return true;
        }
        if a.starts_with('-') {
            prev_opt = !a.contains('=');
            continue;
        }
        if exe == "yarn" && a == "global" {
            prev_opt = false;
            continue;
        }
        if prev_opt {
            prev_opt = false; // la valeur d'une option (`--prefix DIR`)
            continue;
        }
        return false;
    }
    false
}

fn container_rule(exe: &str, args: &[String]) -> Option<&'static str> {
    if !matches!(exe, "docker" | "podman" | "docker-compose") {
        return None;
    }
    let remote = args.iter().any(|a| {
        matches!(
            a.as_str(),
            "-H" | "--host" | "--context" | "--url" | "--connection" | "--remote" | "-r"
        ) || a.starts_with("--host=")
            || a.starts_with("--context=")
            || a.starts_with("--url=")
    });
    if remote {
        return Some("docker/podman with remote daemon or context redirect");
    }
    // Operands: words that are neither options nor the value of a global option given as a
    // separate word (`docker --log-level warn container rm x`).
    const VALUE_OPTS: [&str; 22] = [
        "--log-level",
        "-l",
        "--config",
        "--tlscacert",
        "--tlscert",
        "--tlskey",
        "--root",
        "--runroot",
        "--storage-driver",
        "--cgroup-manager",
        "--events-backend",
        "--tmpdir",
        "--runtime",
        "--conmon",
        "--hooks-dir",
        "--namespace",
        "--imagestore",
        "-f",
        "--file",
        "-p",
        "--project-name",
        "--project-directory",
    ];
    let mut ops: Vec<&str> = Vec::new();
    let mut skip = false;
    for a in args.iter().map(String::as_str) {
        if skip {
            skip = false;
            continue;
        }
        if a.starts_with('-') {
            skip = VALUE_OPTS.contains(&a);
            continue;
        }
        ops.push(a);
    }
    let (a, b) = (
        ops.first().copied().unwrap_or(""),
        ops.get(1).copied().unwrap_or(""),
    );
    let compose = exe == "docker-compose" || a == "compose";
    let verb = if exe == "docker-compose" {
        a
    } else if compose {
        b
    } else {
        a
    };
    if compose {
        return matches!(verb, "down" | "stop" | "kill" | "rm" | "restart")
            .then_some("docker compose restart/stop/kill/down/rm (container lifecycle)");
    }
    match (a, b) {
        ("rm" | "stop" | "kill" | "restart", _)
        | ("container", "rm" | "remove" | "stop" | "kill" | "restart" | "prune") => {
            Some("docker/podman container destruction or lifecycle change")
        }
        ("volume", "rm" | "remove" | "prune") => {
            Some("docker/podman volume rm/prune (volume data destruction)")
        }
        ("system", "prune" | "reset") => Some("docker/podman system prune (deletes unused data)"),
        _ => None,
    }
}

// ---------------------------------------------------------------- règles par couche

fn dynamic_flag(w: &Word, targets: &[&str]) -> bool {
    if !(w.glob || w.brace) {
        return false;
    }
    let alts = if w.brace {
        brace_alternatives(&w.text)
    } else {
        vec![w.text.clone()]
    };
    alts.iter().any(|a| {
        targets.iter().any(|t| {
            if w.glob {
                fnmatch(a, t) || fnmatch(a, &format!("{t}="))
            } else {
                a == t || a.starts_with(&format!("{t}="))
            }
        })
    })
}

fn layer_rule(c: &Cmd, layer: &[String]) -> Option<&'static str> {
    let exe = exe_of(layer);
    let args = &layer[1..];
    let words = layer_words(c, layer);
    match exe.as_str() {
        "rm" => {
            if operands(args).iter().any(|a| a.starts_with('/')) {
                return Some("delete in root path");
            }
            if bundle_has(args, 'r') || bundle_has(args, 'R') || has_long(args, "recursive") {
                return Some("recursive delete");
            }
            None
        }
        "find" => {
            if args.iter().any(|a| a == "-delete") {
                return Some("find -delete");
            }
            for (i, a) in args.iter().enumerate() {
                if (a == "-exec" || a == "-execdir")
                    && args.get(i + 1).is_some_and(|n| exe_name(n) == "rm")
                {
                    return Some("find -exec/-execdir rm");
                }
            }
            if words.is_some_and(|w| {
                w[1..]
                    .iter()
                    .any(|x| dynamic_flag(x, &["-delete", "-exec", "-execdir"]))
            }) {
                return Some("find dynamic shell word may expand to destructive flag");
            }
            None
        }
        "rg" | "sort" | "ag" | "man" => {
            let targets: &[&str] = &[
                "--pre",
                "--hostname-bin",
                "--compress-program",
                "--pager",
                "--html",
            ];
            words
                .is_some_and(|w| {
                    w[1..]
                        .iter()
                        .any(|x| (x.brace || x.glob) && dynamic_flag(x, targets))
                })
                .then_some("dynamic shell word may expand to arbitrary program execution flag")
        }
        "chmod" => {
            static MODE: OnceLock<Regex> = OnceLock::new();
            let m = re(&MODE, r"^(0?777|0?666|[ugoa]*[oa]\+[rwxXst]*w[rwxXst]*)$");
            args.iter()
                .any(|a| !a.starts_with('-') && m.is_match(a))
                .then_some("world/other-writable permissions")
        }
        "chown" | "chgrp" => ((bundle_has(args, 'R') || has_long(args, "recursive"))
            && operands(args)
                .first()
                .is_some_and(|o| o.to_lowercase().starts_with("root")))
        .then_some("recursive chown to root"),
        "dd" => args
            .iter()
            .any(|a| a.starts_with("if="))
            .then_some("disk copy"),
        "git" => git_rule(args),
        "sudo" => sudo_option_chars(args, "sSaA", &["stdin", "askpass"])
            .then_some("sudo with privilege flag (stdin/askpass/shell/list)"),
        "systemctl" => operands(args)
            .first()
            .is_some_and(|v| matches!(*v, "stop" | "restart" | "disable" | "mask"))
            .then_some("stop/restart system service"),
        "pkill" => (bundle_has(args, '9')).then_some("force kill processes"),
        "killall" => {
            if bundle_has(args, 'r') || has_long(args, "regexp") {
                return Some("kill processes by regex (killall -r)");
            }
            let sig = args
                .iter()
                .any(|a| matches!(a.as_str(), "-9" | "-KILL" | "-SIGKILL"))
                || args
                    .windows(2)
                    .any(|w| w[0] == "-s" && matches!(w[1].as_str(), "KILL" | "SIGKILL" | "9"));
            sig.then_some("force kill processes (killall -KILL)")
        }
        "xargs" => None, // vu par la couche suivante (rm)
        "nc" | "ncat" | "netcat" => (bundle_has(args, 'e')
            || bundle_has(args, 'c')
            || has_long(args, "exec")
            || has_long(args, "sh-exec"))
        .then_some("reverse shell via netcat -e/-c"),
        "socat" => args
            .iter()
            .any(|a| {
                let l = a.to_lowercase();
                l.contains("exec:") || l.contains("system:")
            })
            .then_some("reverse shell via socat EXEC:/SYSTEM:"),
        "tee" => operands(args).iter().find_map(|a| match write_target(a) {
            Some(Target::Project) => Some("overwrite project env/config via tee"),
            Some(_) => Some("overwrite system file via tee"),
            None if a.to_lowercase().starts_with("/dev/sd") => {
                Some("overwrite system file via tee")
            }
            None => None,
        }),
        "cp" | "mv" | "install" => {
            let ops = operands(args);
            ops.last().and_then(|d| match write_target(d) {
                Some(Target::System) => Some("copy/move file into system config path"),
                Some(Target::Home) => {
                    Some("copy/move file into sensitive credential/SSH/shell-rc path")
                }
                Some(Target::Project) => Some("overwrite project env/config file"),
                None => None,
            })
        }
        "touch" | "mkdir" | "ln" => {
            // Cibles écrites : pour `ln`, le nom du lien (dernier opérande) ; pour `touch`, ce qui
            // n'est pas la valeur de `-r` / `--reference` / `-d` / `-t`.
            let mut skip_next = false;
            let mut literal = false;
            let mut ops: Vec<&str> = Vec::new();
            for a in args {
                if skip_next {
                    skip_next = false;
                    continue;
                }
                if !literal && a == "--" {
                    literal = true;
                    continue;
                }
                if !literal
                    && matches!(
                        a.as_str(),
                        "-r" | "--reference" | "-d" | "--date" | "-t" | "-m" | "--mode"
                    )
                {
                    skip_next = true;
                    continue;
                }
                if literal || !a.starts_with('-') || a == "-" {
                    ops.push(a);
                }
            }
            let targets: Vec<&str> = if exe == "ln" {
                if ops.len() >= 2 {
                    vec![ops[ops.len() - 1]]
                } else {
                    vec![]
                }
            } else {
                ops
            };
            targets
                .iter()
                .any(|a| write_target(a) == Some(Target::Home))
                .then_some("create a file in a sensitive credential/SSH/shell-rc path")
        }
        "sed" | "perl" | "ruby" => {
            let in_place = has_long(args, "in-place")
                || (bundle_has(args, 'i')
                    && (exe == "sed"
                        || args.iter().any(|a| {
                            a.starts_with("-i")
                                || (a.starts_with('-') && !a.starts_with("--") && a.contains('i'))
                        })));
            if !in_place {
                return None;
            }
            operands(args).iter().find_map(|a| match write_target(a) {
                Some(Target::System) => Some("in-place edit of system config"),
                Some(Target::Home) => {
                    Some("in-place edit of sensitive credential/SSH/shell-rc path")
                }
                _ => None,
            })
        }
        "docker" | "podman" | "docker-compose" => container_rule(&exe, args),
        "chmod+" => None,
        "eval" => Some("eval of constructed shell code"),
        "ssh" => (!args.is_empty()).then_some("remote command via ssh"),
        e if is_shell(e) => {
            if super::shell::peel(layer).1.is_empty() {
                if c.heredoc.is_some() {
                    return Some("shell execution via heredoc");
                }
                None
            } else {
                Some("shell command via -c flag")
            }
        }
        "su" | "runuser" if has_c_option(args) => Some("shell command via su -c"),
        e if package_uninstall(e, args) => Some("package manager uninstall"),
        e => interpreter_rule(c, e, args),
    }
}

/// Indice du premier opérande de `deno` (les options globales `-L NIVEAU` / `--log-level NIVEAU` passées).
fn deno_first_operand(args: &[String]) -> Option<usize> {
    let mut i = 0;
    while i < args.len() {
        let t = args[i].as_str();
        if t == "-L" || t == "--log-level" {
            i += 2;
        } else if t.starts_with('-') && t != "--" {
            i += 1;
        } else {
            return Some(i);
        }
    }
    None
}

fn has_c_option(args: &[String]) -> bool {
    args.iter()
        .any(|a| a == "-c" || a == "--command" || a.starts_with("--command="))
}

fn interpreter_rule(c: &Cmd, exe: &str, args: &[String]) -> Option<&'static str> {
    let fam = interpreter_family(exe)?;
    let exec_flags: &[&str] = match fam {
        "python" => &["-c"],
        "node" => &["-e", "--eval", "-p", "--print"],
        "perl" => &["-e", "-E", "--eval"],
        "ruby" => &["-e"],
        "php" => &["-r"],
        "lua" => &["-e"],
        "bun" => &["-e", "--eval"],
        "deno" => &["eval", "-e", "--eval"],
        _ => &[],
    };
    let flagged = args.iter().enumerate().any(|(k, a)| {
        (if fam == "deno" {
            a == "-e" || a == "--eval" || (a == "eval" && deno_first_operand(args) == Some(k))
        } else {
            exec_flags.contains(&a.as_str())
        }) || (fam == "perl"
            && a.starts_with('-')
            && !a.starts_with("--")
            && a[1..].contains(['e', 'E']))
            || (fam == "python" && a.starts_with("-c") && a.len() > 2 && !a.starts_with("--"))
    });
    if flagged {
        return Some("script execution via -e/-c flag");
    }
    (c.heredoc.is_some()
        && reads_stdin(
            &std::iter::once(exe.to_owned())
                .chain(args.iter().cloned())
                .collect::<Vec<_>>(),
        ))
    .then_some("script execution via heredoc")
}

fn cmd_rule(p: &Parsed, c: &Cmd) -> Option<&'static str> {
    // Nom de commande construit dynamiquement (au rang de chaque couche : `sudo $(echo rm) ...`).
    if c.layers.iter().any(|l| {
        layer_words(c, l)
            .and_then(|w| w.first())
            .is_some_and(|w| w.expands)
    }) {
        return Some("command name built dynamically (cannot be checked)");
    }
    for r in c.redirs.iter().filter(|r| r.op != "<<<") {
        let t = r.target.text.as_str();
        let l = t.to_lowercase();
        if l.starts_with("/dev/tcp/") || l.starts_with("/dev/udp/") {
            return Some("reverse shell via /dev/tcp or /dev/udp redirect");
        }
        if matches!(r.op.as_str(), ">" | ">>" | ">|" | "&>" | "&>>") {
            if l.starts_with("/dev/sd") {
                return Some("write to block device");
            }
            match write_target(t) {
                Some(Target::Project) => {
                    return Some("overwrite project env/config via redirection")
                }
                Some(_) => return Some("overwrite system file via redirection"),
                None => {}
            }
        }
    }
    for l in &c.layers {
        if let Some(r) = layer_rule(c, l) {
            return Some(r);
        }
    }
    // `xargs ... rm` : la couche interne est `rm`.
    if let Some(k) = c.layers.iter().position(|l| exe_of(l) == "xargs") {
        if c.layers[k + 1..].iter().any(|l| exe_of(l) == "rm") {
            return Some("xargs with rm");
        }
    }
    // `chmod +x f; ./f` : une exécution immédiate après `chmod +x`.
    if c.layers
        .iter()
        .any(|l| exe_of(l) == "chmod" && l[1..].iter().any(|a| a == "+x"))
    {
        let seq = c.seq;
        if p.cmds
            .iter()
            .any(|o| o.seq > seq && o.words.first().is_some_and(|w| w.text.starts_with("./")))
        {
            return Some("chmod +x followed by immediate execution");
        }
    }
    None
}

/// Premier motif dangereux de la commande `original` lue en `parsed`, `None` sinon.
pub fn dangerous(original: &str, parsed: &Parsed) -> Option<&'static str> {
    if parsed.limit {
        return Some("command too complex to scan fully; review before running");
    }
    if invisible_unicode(original) {
        return Some("invisible or bidirectional Unicode control character (possible obfuscation)");
    }
    for s in &parsed.sources {
        if let Some(r) = text_rule(s).or_else(|| text_rule(&super::floor::normalize(s))) {
            return Some(r);
        }
    }
    if let Some(r) = fetch_rules(parsed) {
        return Some(r);
    }
    if let Some(r) = exfil_rules(parsed) {
        return Some(r);
    }
    parsed.cmds.iter().find_map(|c| cmd_rule(parsed, c))
}

/// Chemin d'un fichier écrit par `write_file` / `patch_file` : motif sensible (carte en `smart`).
pub fn dangerous_write_path(path: &str) -> Option<&'static str> {
    let p = clean_text(path);
    let lower = p.to_lowercase();
    if p.starts_with('/') || p.starts_with('~') || lower.starts_with("$home") {
        return Some("write outside the session workspace");
    }
    let segs: Vec<&str> = lower
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    let mut depth: i32 = 0;
    for s in &segs {
        if *s == ".." {
            depth -= 1;
            if depth < 0 {
                return Some("write outside the session workspace");
            }
        } else {
            depth += 1;
        }
    }
    let base = segs.last().copied().unwrap_or("");
    if RC_FILES.contains(&base) || CRED_FILES.contains(&base) || segs.contains(&".ssh") {
        return Some("write to a shell startup, SSH or credential file");
    }
    if base == ".env" || base.starts_with(".env.") || base == ".gitconfig" || base == "crontab" {
        return Some("write to an environment or configuration file");
    }
    if segs
        .windows(2)
        .any(|w| w[0] == ".git" && (w[1] == "hooks" || w[1] == "config"))
        || segs
            .windows(2)
            .any(|w| w[0] == ".github" && w[1] == "workflows")
    {
        return Some("write to a Git hook, Git config or CI workflow");
    }
    let _ = abs_components;
    None
}
