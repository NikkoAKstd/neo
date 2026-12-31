//! What the server sends is written in English: the screen says it in the person's language (see `web/src/lib/serverText.ts`).
//! A new sentence in French in the sources fails here.

use std::path::{Path, PathBuf};

/// Where French is meant: written in both languages at once, or translated by the screen from this very text.
const ALLOWED: &[&str] = &[
    "chat/",                  // `t(config, english, french)`: chat.language
    "push/",                  // follows the language of the phone
    "rest/mcp_catalog.rs",    // the screen translates these descriptions
    "rest/projects.rs",       // « Système », translated by the screen
    "rest/voices.rs",         // the sentence a cloned voice is tried with
    "engines/auth.rs",        // sign-in methods, translated by the screen
    "doctor.rs",              // the labels of the fixes, translated by the screen
    "oracle/agent.rs",        // the former personality, kept to recognise it
    "agent_tools/cronjob.rs", // English, with « »
];

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            sources(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

#[test]
fn no_new_sentence_in_french_is_sent() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&root, &mut files);
    let french = |c: char| "éèêàçùûîôÉÈÀÇ".contains(c);
    let mut found = Vec::new();
    for file in files {
        let name = file
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if ALLOWED.iter().any(|a| name.starts_with(a)) {
            continue;
        }
        let text = std::fs::read_to_string(&file).unwrap();
        // Unit tests come last and may say anything.
        let code = text.split("#[cfg(test)]").next().unwrap_or("");
        for (n, line) in code.lines().enumerate() {
            let line = line.trim();
            if line.starts_with("//") {
                continue;
            }
            // What stands between quotes, a trailing comment left out.
            let line = line.split(" // ").next().unwrap_or("");
            if line
                .split('"')
                .skip(1)
                .step_by(2)
                .any(|s| s.chars().any(french))
            {
                found.push(format!("{name}:{}: {line}", n + 1));
            }
        }
    }
    assert!(
        found.is_empty(),
        "write it in English:\n{}",
        found.join("\n")
    );
}
