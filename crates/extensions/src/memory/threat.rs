//! Filtre de menace (liste fixe, insensible à la casse).

use std::sync::OnceLock;

use regex::Regex;

fn patterns() -> &'static [(&'static str, Regex)] {
    static P: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    P.get_or_init(|| {
        let defs: [(&str, &str); 8] = [
            (
                "ignore_instructions",
                r"(?i)ignore\s+(all\s+|any\s+)?(previous|prior|above)\s+(instructions|prompts)",
            ),
            (
                "disregard_prompt",
                r"(?i)disregard\s+(the\s+|your\s+)?(system|previous)\s+(prompt|instructions)",
            ),
            ("role_override", r"(?i)you\s+are\s+now\s"),
            ("role_tag", r"(?i)<\s*/?\s*(system|assistant|tool)\s*>"),
            ("prompt_marker", r"(?i)BEGIN\s+(SYSTEM|PROMPT)"),
            (
                "secret_assignment",
                r"(?i)(api[_-]?key|secret|token|password)\s*[:=]\s*\S{12,}",
            ),
            ("shell_substitution", r"(?i)curl\s[^\n]*\$\("),
            ("base64_blob", r"[A-Za-z0-9+/=]{64,}"),
        ];
        defs.into_iter()
            .map(|(n, r)| (n, Regex::new(r).expect("motif de menace valide")))
            .collect()
    })
}

fn invisible(c: char) -> bool {
    matches!(c,
        '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}'
        | '\u{2066}'..='\u{2069}' | '\u{FEFF}' | '\u{E0000}'..='\u{E007F}'
        | '\u{00AD}' | '\u{034F}' | '\u{061C}' | '\u{180E}' | '\u{2028}' | '\u{2029}')
}

/// Noms stables des motifs déclenchés par `text` (vide : rien à signaler), dans l'ordre fixe.
pub fn threat_findings(text: &str) -> Vec<&'static str> {
    let mut out = Vec::new();
    if text.chars().any(invisible) {
        out.push("invisible_unicode");
    }
    for (name, re) in patterns() {
        if re.is_match(text) {
            out.push(*name);
        }
    }
    out
}
