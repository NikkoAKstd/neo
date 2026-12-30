//! `semantic`: search by meaning in the documents, in addition to the search by words. On the floor of the `config`
//! tool: with a remote model, the text of the documents leaves the machine.

use serde::{Deserialize, Serialize};

use crate::config::ConfigError;

/// Entries in one list of what is kept out.
const RULES_MAX: usize = 100;

/// Why a glob of `semantic.exclude` would not do what it says.
fn pattern_problem(p: &str) -> Option<&'static str> {
    if p.starts_with('!') {
        return Some("there is no exception (`!`)");
    }
    if p.starts_with(['/', '~']) {
        return Some(
            "a path starts in the workspace, or with the name of a host folder (`@name/…`)",
        );
    }
    if p.contains('\\') {
        return Some("folders are separated by `/`");
    }
    let path = p.trim_start_matches("./").trim_end_matches('/');
    if matches!(path, "" | "." | "@workspace") {
        return Some("it names no file and no folder");
    }
    if path.split('/').any(|c| matches!(c, "" | "." | "..")) {
        return Some("`.`, `..` and `//` are not followed");
    }
    // Braces: neither nested nor left open, and few enough to be all looked at.
    let (mut open, mut choices, mut ways) = (false, 1usize, 1usize);
    for c in path.chars() {
        match c {
            '{' if open => return Some("braces cannot be nested"),
            '{' => (open, choices) = (true, 1),
            ',' if open => choices += 1,
            '}' if !open => return Some("a brace is not open"),
            '}' => {
                open = false;
                ways = ways.saturating_mul(choices);
            }
            _ => {}
        }
    }
    if open {
        return Some("a brace is not closed");
    }
    if ways > 32 {
        return Some("too many choices in braces");
    }
    let mut rest = path;
    while let Some((_, class)) = rest.split_once('[') {
        // The first character of a class may be `]` itself, after `!` or `^` too.
        let inside = class.strip_prefix(['!', '^']).unwrap_or(class);
        let first = inside.chars().next().map_or(0, char::len_utf8);
        let Some(end) = inside[first..].find(']') else {
            return Some("a bracket is not closed");
        };
        rest = &inside[first + end + 1..];
    }
    None
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SemanticSettings {
    pub enabled: bool,
    /// A provider declared in `providers` (or `default`), of the kind `openai-compatible`: `/embeddings` is called.
    pub provider: String,
    /// The embedding model, as the provider names it.
    pub model: String,
    /// The machine the text of the documents may be sent to: the host of the provider's address, written again. Not
    /// needed for a model on this machine. Nothing is sent while it is another one.
    pub send_to: String,
    /// Only a model on this machine: with another one nothing is sent, even to the machine `send_to` names.
    pub local_only: bool,
    /// Files and folders kept out: globs (`*.csv`, `hr/`, `@legal/contracts`), at any depth, capitals and accents
    /// ignored. A folder takes all it holds with it.
    pub exclude: Vec<String>,
    /// Agents and shared workspaces kept out, by name: nothing searched from there is indexed or sent.
    pub exclude_workspaces: Vec<String>,
    /// Mentions that keep out the documents whose text bears them (`Confidential`).
    pub exclude_marked: Vec<String>,
    /// What some models want before a question and before a passage (`query: `, `passage: `).
    pub query_prefix: String,
    pub document_prefix: String,
    /// Tokens the index may use per day, 0: no limit.
    pub max_tokens_per_day: u64,
    /// Price of the model, dollars for a million tokens, for the spending.
    pub usd_per_million: f64,
    /// How long a search waits for the model, milliseconds (200..=20000). Past it, the words answer alone.
    pub timeout_ms: u64,
}

impl Eq for SemanticSettings {}

impl Default for SemanticSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: String::new(),
            model: String::new(),
            send_to: String::new(),
            local_only: false,
            exclude: Vec::new(),
            exclude_workspaces: Vec::new(),
            exclude_marked: Vec::new(),
            query_prefix: String::new(),
            document_prefix: String::new(),
            max_tokens_per_day: 5_000_000,
            usd_per_million: 0.0,
            timeout_ms: 3000,
        }
    }
}

impl SemanticSettings {
    pub(crate) fn validate(&self) -> Result<(), ConfigError> {
        let checks = [
            (
                !self.enabled || (!self.provider.is_empty() && !self.model.is_empty()),
                "semantic.enabled needs semantic.provider and semantic.model",
            ),
            (
                self.model.len() <= 200 && !self.model.chars().any(char::is_control),
                "semantic.model is not a model name",
            ),
            (
                self.query_prefix.len() <= 200 && self.document_prefix.len() <= 200,
                "semantic prefixes: at most 200 bytes",
            ),
            (
                self.usd_per_million.is_finite() && (0.0..=1000.0).contains(&self.usd_per_million),
                "semantic.usd_per_million must be in 0..=1000",
            ),
            (
                (200..=20_000).contains(&self.timeout_ms),
                "semantic.timeout_ms must be in 200..=20000",
            ),
        ];
        if let Some((_, why)) = checks.iter().find(|(ok, _)| !ok) {
            return Err(ConfigError::Invalid((*why).into()));
        }
        // A rule that can never apply would let through what it was written to keep: it is refused.
        let lists = [
            ("exclude", &self.exclude),
            ("exclude_workspaces", &self.exclude_workspaces),
            ("exclude_marked", &self.exclude_marked),
        ];
        for (key, list) in lists {
            let wrong = |why: &str| Err(ConfigError::Invalid(format!("semantic.{key}: {why}")));
            if list.len() > RULES_MAX {
                return wrong("at most 100 entries");
            }
            for rule in list {
                if rule.trim().is_empty() || rule.len() > 200 || rule.chars().any(char::is_control)
                {
                    return wrong(
                        "an entry is empty, too long (200 bytes) or has a control character",
                    );
                }
                let problem = match key {
                    "exclude" => pattern_problem(rule.trim()),
                    "exclude_marked" if rule.trim().chars().count() < 3 => {
                        Some("a mention has at least 3 characters")
                    }
                    _ => None,
                };
                if let Some(why) = problem {
                    return wrong(&format!("{rule:?}: {why}"));
                }
            }
        }
        Ok(())
    }

    /// How the spending and the budget name it.
    pub fn ledger_name(&self) -> String {
        format!("{} (search by meaning)", self.model)
    }

    /// What the vectors depend on: vectors of another one cannot be compared.
    pub fn signature(&self) -> String {
        let prefix = &self.document_prefix;
        format!("{}/{}\n{prefix}", self.provider, self.model)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_that_could_never_apply_is_refused() {
        let with = |exclude: &str| SemanticSettings {
            exclude: vec![exclude.into()],
            ..SemanticSettings::default()
        };
        for good in [
            "*.csv",
            "*.{csv,xlsx}",
            "hr/",
            "./hr",
            "**/pay/**",
            "@legal",
            "@legal/20[0-9][0-9]",
            "[]a].md",
            "congés/*.pdf",
            "@workspace/hr",
        ] {
            assert!(with(good).validate().is_ok(), "{good}");
        }
        for bad in [
            "",
            "  ",
            "/srv/hr",
            "~/hr",
            "!hr/open.md",
            "hr\\pay",
            "../hr",
            "hr//pay",
            "/",
            "./",
            "@workspace",
            "@workspace/",
            "*.{csv",
            "*.csv}",
            "{a,{b,c}}",
            "{a,b,c,d}{a,b,c,d}{a,b,c}",
            "[abc",
            "a\nb",
        ] {
            let e = with(bad).validate().unwrap_err().to_string();
            assert!(e.contains("semantic.exclude"), "{bad}: {e}");
        }
        let marked = |m: &str| SemanticSettings {
            exclude_marked: vec![m.into()],
            ..SemanticSettings::default()
        };
        assert!(marked("C1").validate().is_err());
        assert!(marked("Confidentiel défense").validate().is_ok());
        let many = SemanticSettings {
            exclude_workspaces: vec!["a".into(); RULES_MAX + 1],
            ..SemanticSettings::default()
        };
        assert!(many.validate().is_err());
    }
}
