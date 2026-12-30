//! What an administrator keeps out of the search by meaning (`semantic.exclude`, `exclude_workspaces`,
//! `exclude_marked`). A doubt keeps out: a pattern applies at any depth, whatever the capitals and the accents.

use neo_store::semantic_config::SemanticSettings;
use neo_tools::client::{WorkspaceRoute, PROFILE_WORKSPACE_PREFIX, SHARED_WORKSPACE_PREFIX};
use neo_tools::daemon::workspace::glob_matches;
use sha2::{Digest, Sha256};
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

#[derive(Debug, Default)]
pub(super) struct Rules {
    paths: Vec<String>,
    workspaces: Vec<String>,
    mentions: Vec<String>,
    /// What the documents of the index were read against: empty without a mention to look for.
    pub stamp: String,
}

/// Lowercase, without accents nor what cannot be seen: a name of a Mac (`e` then its accent) and the text of a PDF
/// (ligatures, soft hyphens) are as they would be typed.
fn fold(s: &str) -> String {
    let unseen = |c: &char| {
        is_combining_mark(*c) || matches!(c, '\u{ad}' | '\u{200b}'..='\u{200d}' | '\u{feff}')
    };
    s.nfkd()
        .flat_map(char::to_lowercase)
        .filter(|c| !unseen(c))
        .collect()
}

/// `s` folded, its words separated by one space.
fn flat(s: &str) -> String {
    let words = fold(s);
    let words: Vec<&str> = words.split_whitespace().collect();
    words.join(" ")
}

impl Rules {
    pub fn new(settings: &SemanticSettings) -> Rules {
        let path = |p: &String| {
            let p = p.trim().trim_start_matches("./");
            let p = p.strip_prefix("@workspace/").unwrap_or(p);
            fold(p.trim_end_matches('/'))
        };
        let mut mentions: Vec<String> = settings.exclude_marked.iter().map(|m| flat(m)).collect();
        mentions.sort();
        mentions.dedup();
        // A mention made of signs that are not kept would be in every text.
        mentions.retain(|m| !m.is_empty());
        let stamp = match mentions.is_empty() {
            true => String::new(),
            false => {
                let digest = Sha256::digest(mentions.join("\n").as_bytes());
                digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
            }
        };
        Rules {
            paths: settings.exclude.iter().map(path).collect(),
            workspaces: settings
                .exclude_workspaces
                .iter()
                .map(|w| fold(w.trim()))
                .collect(),
            mentions,
            stamp,
        }
    }

    /// Whether a rule looks at where a document is: known before anything of it is read.
    pub fn by_place(&self) -> bool {
        !self.paths.is_empty() || !self.workspaces.is_empty()
    }

    pub fn by_workspace(&self) -> bool {
        !self.workspaces.is_empty()
    }

    /// Whether the document `name` of a listing is kept out, or is in a folder that is.
    pub fn keeps_out(&self, name: &str) -> bool {
        if self.paths.is_empty() {
            return false;
        }
        let name = fold(name);
        // Where each part of the path begins, and its end.
        let mut from = vec![0];
        from.extend(name.match_indices('/').map(|(i, _)| i + 1));
        let to: Vec<usize> = from.iter().skip(1).map(|i| i - 1).collect();
        let to: Vec<usize> = to.into_iter().chain([name.len()]).collect();
        self.paths.iter().any(|p| {
            let starts = match p.starts_with('@') {
                true => &from[..1],
                false => &from[..],
            };
            let deep = p.contains('/');
            starts.iter().enumerate().any(|(i, start)| {
                let ends = if deep { &to[i..] } else { &to[i..=i] };
                ends.iter().any(|end| glob_matches(p, &name[*start..*end]))
            })
        })
    }

    /// Whether what is searched through `route` is kept out. Unknown: it is.
    pub fn keeps_out_workspace(&self, route: Option<&WorkspaceRoute>) -> bool {
        if self.workspaces.is_empty() {
            return false;
        }
        let Some(route) = route else { return true };
        // The clone of a code session is in the care of its agent.
        let name = [SHARED_WORKSPACE_PREFIX, PROFILE_WORKSPACE_PREFIX]
            .iter()
            .find_map(|p| route.key.strip_prefix(p))
            .unwrap_or(&route.daemon);
        let name = fold(name);
        self.workspaces.contains(&name)
    }

    /// Whether the passages of a document, in their order, bear a mention that keeps it out. A mention may be cut
    /// between two of them.
    pub fn marked<'a>(&self, passages: impl Iterator<Item = &'a str>) -> bool {
        if self.mentions.is_empty() {
            return false;
        }
        let mut text = String::new();
        for p in passages {
            text.push_str(&flat(p));
            text.push(' ');
        }
        self.mentions.iter().any(|m| text.contains(m))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(exclude: &[&str]) -> Rules {
        Rules::new(&SemanticSettings {
            exclude: exclude.iter().map(|s| (*s).to_owned()).collect(),
            ..SemanticSettings::default()
        })
    }

    #[test]
    fn a_pattern_keeps_out_what_it_names_and_all_below() {
        for (pattern, out, kept) in [
            ("*.csv", &["a.csv", "x/y/A.CSV"][..], &["a.csv.md"][..]),
            ("*.{xls,xlsx}", &["b/pay.xlsx"], &["b/pay.md"]),
            ("hr", &["hr/a.md", "x/HR/y/a.md"], &["hr.md", "chr/a.md"]),
            ("hr/", &["hr/a.md"], &["thr/a.md"]),
            (
                "./hr/pay",
                &["hr/pay/a.md", "x/hr/pay/b/c.md"],
                &["hr/a.md"],
            ),
            ("**/pay/**", &["x/pay/a.md", "pay/a.md"], &["paying/a.md"]),
            ("hr/*/draft*", &["hr/x/drafts/a.md"], &["hr/draft.md"]),
            ("@legal", &["@legal/a.md"], &["legal/a.md", "x/@legal/a.md"]),
            (
                "@legal/20??",
                &["@legal/2024/a.md"],
                &["@legal/a.md", "2024/a.md"],
            ),
            ("@workspace/hr", &["hr/a.md"], &["a.md"]),
            // Composed in the rule, not in the name, and the other way round.
            (
                "congés",
                &["conge\u{301}s/a.md", "CONGES/a.md"],
                &["conge/a.md"],
            ),
            ("conge\u{301}s", &["congés/a.md"], &["a.md"]),
        ] {
            let r = rules(&[pattern]);
            for name in out {
                assert!(r.keeps_out(name), "{pattern} {name}");
            }
            for name in kept {
                assert!(!r.keeps_out(name), "{pattern} {name}");
            }
        }
        assert!(!rules(&[]).keeps_out("a.md"));
    }

    #[test]
    fn a_workspace_goes_by_its_name() {
        let r = Rules::new(&SemanticSettings {
            exclude_workspaces: vec!["Legal".into()],
            ..SemanticSettings::default()
        });
        let route = |key: &str, daemon: &str| WorkspaceRoute {
            key: key.into(),
            daemon: daemon.into(),
            readonly: false,
        };
        for (key, daemon, out) in [
            ("p_legal", "legal", true),
            ("s_legal", "default", true),
            ("c_0123", "legal", true),
            // Its owner is kept out, not what it shares.
            ("s_open", "legal", false),
            ("p_default", "default", false),
        ] {
            assert_eq!(
                r.keeps_out_workspace(Some(&route(key, daemon))),
                out,
                "{key}"
            );
        }
        assert!(r.keeps_out_workspace(None));
        assert!(!rules(&[]).keeps_out_workspace(None));
    }

    #[test]
    fn a_mention_is_found_however_it_is_written() {
        let r = Rules::new(&SemanticSettings {
            exclude_marked: vec!["Confidentiel  défense".into(), "\u{ad}\u{ad}\u{ad}".into()],
            ..SemanticSettings::default()
        });
        for text in [
            &["Note CONFIDENTIEL DEFENSE du 3 mai"][..],
            &["conﬁden\u{ad}tiel\u{a0}de\u{301}fense"],
            &["… confidentiel", "Défense …"],
        ] {
            assert!(r.marked(text.iter().copied()), "{text:?}");
        }
        assert!(!r.marked(["confidentiel", "or not", "défense"].into_iter()));
        assert_ne!(r.stamp, "");
        assert_eq!(rules(&["a"]).stamp, "");
    }
}
