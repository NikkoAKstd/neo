//! Politique des commandes à identifiants (`cli_run`), partagée par la
//! configuration, le serveur et le démon d'outils.
//!
//! Une commande déclarée (par exemple `gh`) s'exécute SANS shell, avec ses
//! secrets dans son seul environnement : ils ne sont jamais dans celui de
//! `shell_exec`. Les fonctions ci-dessous sont pures.

/// Programmes qu'on ne peut pas déclarer : ils afficheraient l'environnement qu'on leur injecte
/// (`env`, un interpréteur, un shell) ou lanceraient n'importe quelle autre commande avec lui.
pub const FORBIDDEN_PROGRAMS: &[&str] = &[
    "sh", "bash", "dash", "zsh", "ksh", "csh", "tcsh", "fish", "ash", "busybox", "env", "printenv",
    "export", "xargs", "nohup", "setsid", "timeout", "nice", "ionice", "chroot", "sudo", "su",
    "doas", "python", "python3", "perl", "ruby", "node", "nodejs", "php", "lua", "awk", "gawk",
    "sed", "tclsh", "expect", "cat", "strings", "eval", "exec",
];

/// Variables réservées : l'environnement de base, ou ce qui changerait le chargement du programme.
const RESERVED_ENV: [&str; 3] = ["PATH", "HOME", "LANG"];

/// Plus petite valeur de secret expurgée de la sortie (en dessous, on abîmerait du texte courant).
pub const MIN_REDACT_LEN: usize = 6;
/// Remplacement d'un secret dans une sortie.
pub const REDACTED: &str = "[REDACTED]";

pub const MAX_ARGS: usize = 64;
pub const MAX_ARG_BYTES: usize = 4096;
pub const MAX_ENV_VARS: usize = 16;
pub const MAX_ENV_VALUE_BYTES: usize = 4096;
pub const MAX_DENY: usize = 32;
pub const MAX_DENY_BYTES: usize = 64;

/// Nom de programme déclarable : un nom simple (jamais un chemin), hors liste interdite.
pub fn check_program(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > 64 {
        return Err("program must be 1 to 64 characters".into());
    }
    let ok = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-');
    if !name.chars().all(ok) || name.starts_with(['-', '.']) {
        return Err(format!(
            "program {name:?}: use a plain file name (letters, digits, . _ + -)"
        ));
    }
    let base = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    if FORBIDDEN_PROGRAMS.contains(&name) || FORBIDDEN_PROGRAMS.contains(&base) {
        return Err(format!(
            "program {name:?} cannot hold credentials: it could reveal them or run anything"
        ));
    }
    Ok(())
}

/// Nom de variable d'environnement injectable : majuscules, chiffres, `_`, hors variables réservées
/// et hors chargeur dynamique (`LD_*`).
pub fn check_env_name(name: &str) -> Result<(), String> {
    let b = name.as_bytes();
    let well_formed = !b.is_empty()
        && b.len() <= 64
        && (b[0].is_ascii_uppercase() || b[0] == b'_')
        && b.iter()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == b'_');
    if !well_formed {
        return Err(format!("environment variable {name:?}: use A-Z, 0-9 and _"));
    }
    if RESERVED_ENV.contains(&name) || name.starts_with("LD_") {
        return Err(format!("environment variable {name:?} is reserved"));
    }
    Ok(())
}

/// Les arguments commencent par l'une des séquences autorisées (`allow`). Liste vide : rien.
/// Aucun argument d'une séquence n'est interprété : comparaison exacte, mot à mot.
pub fn args_allowed(allow: &[Vec<String>], args: &[String]) -> bool {
    allow.iter().any(|prefix| {
        !prefix.is_empty() && args.len() >= prefix.len() && args[..prefix.len()] == prefix[..]
    })
}

/// Mots refusés partout dans les arguments (`deny`) : défense en profondeur pour une commande qui
/// parle à un service où certaines cibles ou options ne doivent jamais être atteintes
/// (`main`, `--force`, `--admin`…).
///
/// Un mot est refusé s'il est égal à un argument, ou à l'un de ses segments une fois coupé sur
/// `: / = +` : `HEAD:main`, `refs/heads/main`, `+main` et `--force=1` sont donc vus, `feature/ma-branche`
/// non. Volontairement prudent : `fix/main` est refusé aussi. Renvoie le premier mot refusé trouvé.
pub fn args_denied<'a>(deny: &'a [String], args: &[String]) -> Option<&'a str> {
    deny.iter().map(String::as_str).find(|d| {
        !d.is_empty()
            && args
                .iter()
                .any(|a| a == d || a.split([':', '/', '=', '+']).any(|seg| seg == *d))
    })
}

/// Comme [`args_denied`], avec la distinction lecture / écriture : `deny` s'applique toujours,
/// `deny_write` seulement si l'appel ne commence pas par un préfixe de `read` (sous-commandes qui
/// ne font que lire : `fetch`, `pull --ff-only`…). Permet de refuser `main` en écriture
/// (`push origin main`) tout en laissant `fetch origin main` ou `pull --ff-only origin main`.
pub fn args_denied_for<'a>(
    deny: &'a [String],
    deny_write: &'a [String],
    read: &[Vec<String>],
    args: &[String],
) -> Option<&'a str> {
    args_denied(deny, args).or_else(|| {
        if args_allowed(read, args) {
            None
        } else {
            args_denied(deny_write, args)
        }
    })
}

/// Forme bornée des arguments : nombre, taille, pas de NUL.
pub fn check_args(args: &[String]) -> Result<(), String> {
    if args.len() > MAX_ARGS {
        return Err(format!("at most {MAX_ARGS} arguments"));
    }
    if let Some(a) = args
        .iter()
        .find(|a| a.len() > MAX_ARG_BYTES || a.contains('\0'))
    {
        return Err(format!(
            "an argument is too long or contains a NUL byte ({} bytes)",
            a.len()
        ));
    }
    Ok(())
}

/// Remplace chaque occurrence de chaque secret (d'au moins [`MIN_REDACT_LEN`] octets) par
/// [`REDACTED`]. Les plus longs d'abord : un secret contenu dans un autre ne laisse pas de reste.
pub fn redact(text: &str, secrets: &[String]) -> String {
    let mut sorted: Vec<&str> = secrets
        .iter()
        .map(String::as_str)
        .filter(|s| s.len() >= MIN_REDACT_LEN)
        .collect();
    sorted.sort_by_key(|s| std::cmp::Reverse(s.len()));
    sorted.dedup();
    let mut out = text.to_string();
    for s in sorted {
        out = out.replace(s, REDACTED);
    }
    out
}
