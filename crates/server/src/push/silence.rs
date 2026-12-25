//! La règle de silence du gateway de Neo : une réponse qui n'est qu'un marqueur comme `[SILENT]`
//! signifie que l'agent a choisi de ne pas répondre, et un marqueur sur la dernière ligne d'une vraie
//! réponse n'est pas destiné au lecteur.

const MARKERS: [&str; 8] = [
    "[SILENT]", "SILENT", "NO_REPLY", "NO REPLY", "[静默]", "静默", "[沉默]", "沉默",
];
const MARKER_LENGTH_CAP: usize = 64;

fn is_edge_punctuation(c: char) -> bool {
    !matches!(c, '[' | ']')
        && (c.is_ascii_punctuation()
            || matches!(
                c,
                '。' | '、'
                    | '！'
                    | '？'
                    | '，'
                    | '；'
                    | '：'
                    | '…'
                    | '—'
                    | '“'
                    | '”'
                    | '‘'
                    | '’'
            ))
}

fn normalised(s: &str) -> String {
    s.to_uppercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn is_intentional_silence(text: &str) -> bool {
    let stripped = text.trim();
    let len = stripped.chars().count();
    if len == 0 || len > MARKER_LENGTH_CAP {
        return false;
    }
    let inner = stripped
        .trim_start_matches(is_edge_punctuation)
        .trim_end_matches(is_edge_punctuation);
    [stripped, inner]
        .iter()
        .any(|form| MARKERS.contains(&normalised(form).as_str()))
}

/// Une vraie réponse dont la dernière ligne est un marqueur : sans cette ligne.
pub fn strip_trailing_marker(text: &str) -> String {
    let trimmed = text.trim_end();
    match trimmed.rsplit_once('\n') {
        Some((head, tail)) if !head.trim().is_empty() && is_intentional_silence(tail) => {
            head.trim_end().to_owned()
        }
        _ => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_that_is_only_a_marker_is_silence() {
        for t in [
            "[SILENT]",
            " silent ",
            "No_Reply",
            "NO  REPLY",
            "[静默]",
            "**SILENT**.",
            "(NO_REPLY)",
        ] {
            assert!(is_intentional_silence(t), "{t:?}");
        }
        for t in ["", "   ", "Hello", "silent night", &"x".repeat(80)] {
            assert!(!is_intentional_silence(t), "{t:?}");
        }
    }

    #[test]
    fn a_marker_on_the_last_line_of_a_real_reply_is_dropped() {
        assert_eq!(strip_trailing_marker("Done.\n[SILENT]"), "Done.");
        assert_eq!(strip_trailing_marker("Done.\nAll good"), "Done.\nAll good");
        assert_eq!(
            strip_trailing_marker("[SILENT]"),
            "[SILENT]",
            "nothing left to keep"
        );
    }
}
