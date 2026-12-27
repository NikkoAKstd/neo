//! Repository intelligence: where a name is defined, where it is used, what does not parse.
//!
//! One interface ([`Backend`]) for two kinds of answers:
//! - [`index::Syntax`], an incremental index built with tree-sitter. It is always there, reads nothing but the
//!   files it is shown, runs nothing and sends nothing. It matches names, not meanings.
//! - [`lsp::Lsp`], a language server (rust-analyzer). It resolves names, but it needs a toolchain, memory and
//!   time, and a repository can make it run code: it is off unless a person turns it on.
//!
//! [`ask`] tries the server and falls back to the index, saying so.

pub mod index;
pub mod lsp;

use std::time::Duration;

use async_trait::async_trait;

pub use index::{Cache, Index, Sources, Stamp, Syntax, Visit};

use crate::daemon::files::{escape_pub as escape, HitPage};

/// Places shown in one answer.
pub const SHOWN_MAX: usize = 100;
/// Characters of a symbol or of a path asked about.
pub const NAME_MAX: usize = 200;

/// A place in the project: a definition, a use or a diagnostic.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Location {
    /// From the folder that was asked about, `/` between components.
    pub path: String,
    /// From 1.
    pub line: usize,
    /// The signature, the line of code or the message.
    pub text: String,
    /// What else is known: `call`, `in fn main`, `definition`…
    pub note: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Query {
    Definitions,
    References,
    /// Where a function is called, and by which.
    Callers,
    /// What a function calls that is defined in the folder.
    Callees,
    Diagnostics,
}

impl Query {
    /// The query of the arguments of `code_intel`.
    pub fn of(args: &serde_json::Value) -> Result<(Query, String), String> {
        let query =
            match args["action"].as_str() {
                Some("definition") => Query::Definitions,
                Some("references") => Query::References,
                Some("callers") => Query::Callers,
                Some("callees") => Query::Callees,
                Some("diagnostics") => Query::Diagnostics,
                _ => return Err(
                    "invalid arguments: `action` is definition, references, callers, callees or \
                     diagnostics"
                        .into(),
                ),
            };
        let symbol = args["symbol"].as_str().unwrap_or("").trim();
        if query != Query::Diagnostics && (symbol.is_empty() || symbol.len() > NAME_MAX) {
            return Err(format!(
                "invalid arguments: `symbol` must be a name of 1 to {NAME_MAX} bytes"
            ));
        }
        Ok((query, symbol.to_owned()))
    }
}

/// An answer to a query, and how far to trust it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Answer {
    pub locations: Vec<Location>,
    /// The walk or the answer was cut: there may be more.
    pub truncated: bool,
    /// Said before the results: the backend, its limits, why another one did not answer.
    pub note: String,
}

impl Answer {
    /// The answer as the model reads it, grouped by file like a search; `shown` makes the path to write.
    /// The second value: something was left out.
    pub fn render(&self, shown: impl Fn(&str) -> String, max_output: usize) -> (String, bool) {
        let mut page = HitPage::new(max_output.saturating_sub(self.note.len() + 128));
        for l in self.locations.iter().take(SHOWN_MAX) {
            let note = match &l.note {
                Some(n) => format!("  [{}]", escape(n)),
                None => String::new(),
            };
            let text = format!("{}{note}", escape(&l.text));
            if !page.line(&escape(&shown(&l.path)), l.line as u64, &text, false) {
                break;
            }
        }
        let left = self.locations.len() - page.hits;
        let cut = left > 0 || self.truncated;
        let mut lines = vec![self.note.clone()];
        lines.extend(page.rows);
        if self.locations.is_empty() {
            lines.push("nothing found".into());
        }
        if left > 0 {
            lines.push(format!("[{left} more: narrow with `path`]"));
        } else if self.truncated {
            lines.push("[not everything was looked at: narrow with `path`]".into());
        }
        (lines.join("\n"), cut)
    }
}

#[async_trait]
pub trait Backend: Send + Sync {
    fn name(&self) -> &str;
    /// `name`: the symbol; for diagnostics, a path or nothing.
    async fn query(&self, query: Query, name: &str) -> Result<Answer, String>;
}

/// Asks `server` and, when it fails, is too slow or knows nothing of a name, the index.
pub async fn ask(
    server: Option<&dyn Backend>,
    index: &dyn Backend,
    query: Query,
    name: &str,
    patience: Duration,
) -> Result<Answer, String> {
    let Some(server) = server else {
        return index.query(query, name).await;
    };
    let why = match tokio::time::timeout(patience, server.query(query, name)).await {
        // No diagnostic is an answer; no definition may only mean the server has not read the project.
        Ok(Ok(a)) if !a.locations.is_empty() || query == Query::Diagnostics => return Ok(a),
        Ok(Ok(_)) => "it found nothing".to_owned(),
        Ok(Err(e)) => e,
        Err(_) => format!("no answer in {} s", patience.as_secs()),
    };
    let mut answer = index.query(query, name).await?;
    answer.note = format!("[{} unavailable: {why}]\n{}", server.name(), answer.note);
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed(&'static str, Result<usize, &'static str>);

    #[async_trait]
    impl Backend for Fixed {
        fn name(&self) -> &str {
            self.0
        }
        async fn query(&self, _: Query, _: &str) -> Result<Answer, String> {
            let n = self.1.map_err(str::to_owned)?;
            Ok(Answer {
                locations: (0..n)
                    .map(|i| Location {
                        path: "a.rs".into(),
                        line: i + 1,
                        text: String::new(),
                        note: None,
                    })
                    .collect(),
                truncated: false,
                note: self.0.to_owned(),
            })
        }
    }

    #[tokio::test]
    async fn the_index_answers_when_the_server_cannot() {
        let index = Fixed("index", Ok(1));
        let wait = Duration::from_secs(1);
        let ask_with = |server: Fixed, q| {
            let index = &index;
            async move { ask(Some(&server), index, q, "x", wait).await.unwrap() }
        };
        let a = ask_with(Fixed("server", Ok(2)), Query::Definitions).await;
        assert_eq!((a.locations.len(), a.note.as_str()), (2, "server"));
        let a = ask_with(Fixed("server", Err("not installed")), Query::References).await;
        assert_eq!(a.locations.len(), 1);
        assert_eq!(a.note, "[server unavailable: not installed]\nindex");
        let a = ask_with(Fixed("server", Ok(0)), Query::Definitions).await;
        assert!(a.note.contains("found nothing"), "{}", a.note);
        // No diagnostic is a good answer, not a failure.
        let a = ask_with(Fixed("server", Ok(0)), Query::Diagnostics).await;
        assert_eq!((a.locations.len(), a.note.as_str()), (0, "server"));
    }
}
