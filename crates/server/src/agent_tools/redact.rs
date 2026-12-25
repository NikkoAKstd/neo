//! Masquage des secrets dans le texte DÉRIVÉ qu'un outil rend d'un historique (extraits de recherche,
//! aperçus, texte envoyé à un modèle de résumé) : comme `redact_derived_text` d'upstream, la lecture
//! explicite d'une conversation reste fidèle. Motifs : clés de fournisseurs connues (`sk-…`, `AKIA…`,
//! `AIza…`, `ghp_…`, `xox…-…`), jetons JWT, `Bearer <jeton>`, blocs de clé privée, et une valeur
//! affectée à un nom de secret (`api_key=…`, `password: …`). Pas d'expression régulière : lecture en un
//! passage sur des mots, sans retour arrière.
//!
//! Écart assumé : ce n'est pas un détecteur d'entropie ; un secret d'une forme inconnue n'est pas masqué.
//! La borne est « ne pas répéter ce que le motif reconnaît », pas « garantir l'absence de secret ».

const MASK: &str = "[REDACTED]";
const SECRET_NAMES: [&str; 7] = [
    "api_key", "apikey", "api-key", "secret", "token", "password", "passwd",
];

fn is_sep(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '"' | '\'' | '`' | '(' | ')' | ',' | ';' | '<' | '>' | '[' | ']' | '{' | '}'
        )
}

fn alnum_run(s: &str) -> usize {
    s.chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        .count()
}

/// Le mot est-il, à lui seul, un secret d'une forme connue ?
fn secret_word(w: &str) -> bool {
    let n = w.chars().count();
    let rest = |p: &str| w.strip_prefix(p).filter(|r| !r.is_empty());
    if let Some(r) = rest("sk-") {
        return alnum_run(r) >= 16;
    }
    if let Some(r) = rest("AKIA").or_else(|| rest("ASIA")) {
        return r.len() >= 12
            && r.chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
    }
    if let Some(r) = rest("AIza") {
        return alnum_run(r) >= 30;
    }
    for p in ["ghp_", "gho_", "ghs_", "ghu_", "ghr_", "github_pat_"] {
        if let Some(r) = rest(p) {
            return alnum_run(r) >= 20;
        }
    }
    if w.starts_with("xox")
        && w.len() > 12
        && w.chars().nth(3).is_some_and(|c| "abprs".contains(c))
        && w.chars().nth(4) == Some('-')
    {
        return true;
    }
    // JWT: three base64url parts, the first starting with `eyJ`.
    if w.starts_with("eyJ") && n > 30 {
        let parts: Vec<&str> = w.split('.').collect();
        return parts.len() == 3
            && parts.iter().all(|p| {
                !p.is_empty()
                    && p.chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '='))
            });
    }
    false
}

/// Un bloc `-----BEGIN … PRIVATE KEY-----` … `-----END …-----` devient [`MASK`] ; sans fin, jusqu'à la fin du texte.
fn mask_private_keys(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let Some(a) = rest.find("-----BEGIN") else {
            out.push_str(rest);
            return out;
        };
        let head_end = rest[a + 10..].find("-----").map(|h| a + 10 + h + 5);
        match head_end {
            Some(he) if rest[a..he].contains("PRIVATE KEY") => {
                out.push_str(&rest[..a]);
                out.push_str(MASK);
                let tail = &rest[he..];
                rest = match tail.find("-----END") {
                    Some(e) => {
                        let after = &tail[e + 8..];
                        after.find("-----").map_or("", |c| &after[c + 5..])
                    }
                    None => "",
                };
            }
            _ => {
                out.push_str(&rest[..a + 10]);
                rest = &rest[a + 10..];
            }
        }
    }
}

/// `nom=valeur` ou `nom: valeur` collé dans un mot : `(début de la valeur, longueur de la valeur)`.
fn assignment(word: &str) -> Option<(usize, usize)> {
    let lower = word.to_ascii_lowercase();
    SECRET_NAMES.iter().find_map(|n| {
        let at = lower.find(n)?;
        let mut i = at + n.len();
        i += lower[i..]
            .chars()
            .take_while(|c| matches!(c, '"' | '\''))
            .count();
        let sep = lower[i..]
            .chars()
            .next()
            .filter(|c| matches!(c, ':' | '='))?;
        i += sep.len_utf8();
        let value = word[i..].trim_matches(|c| matches!(c, '"' | '\''));
        (value.chars().count() >= 8).then_some((i, value.len()))
    })
}

/// `text` sans les secrets que les motifs reconnaissent.
pub fn redact_derived(text: &str) -> String {
    let text = mask_private_keys(text);
    let mut out = String::with_capacity(text.len());
    // The previous word, lowercased: `Bearer` and `password:` mask the word that follows.
    let mut prev = String::new();
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String, prev: &mut String| {
        if word.is_empty() {
            return;
        }
        // The mask itself (`[REDACTED]`) is left alone: masking is idempotent.
        if word == "REDACTED" && out.ends_with('[') {
            out.push_str(word);
            *prev = word.to_ascii_lowercase();
            word.clear();
            return;
        }
        // `"token":"value"` : the name, then a lone `:`/`=` between quotes, then the value.
        let name = prev.trim_matches(|c| matches!(c, '"' | '\''));
        if (word == ":" || word == "=") && SECRET_NAMES.contains(&name) {
            out.push_str(word);
            *prev = format!("{name}{word}");
            word.clear();
            return;
        }
        let p = prev.trim_matches(|c| matches!(c, '"' | '\''));
        let after_name = SECRET_NAMES.iter().any(|n| {
            p.strip_suffix(':')
                .or_else(|| p.strip_suffix('='))
                .is_some_and(|x| x == *n)
        });
        let long_value =
            word.chars().filter(|c| c.is_ascii_alphanumeric()).count() >= 8 && word.len() >= 8;
        if secret_word(word)
            || (p == "bearer" && alnum_run(word) >= 20)
            || (after_name && long_value)
        {
            out.push_str(MASK);
        } else if let Some((cut, _)) = assignment(word) {
            out.push_str(&word[..cut]);
            out.push_str(MASK);
        } else {
            out.push_str(word);
        }
        *prev = word.to_ascii_lowercase();
        word.clear();
    };
    for c in text.chars() {
        if is_sep(c) {
            flush(&mut word, &mut out, &mut prev);
            out.push(c);
        } else {
            word.push(c);
        }
    }
    flush(&mut word, &mut out, &mut prev);
    out
}
