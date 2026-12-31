//! Provenance of the context: which untrusted content the model has read.
//!
//! A prompt injection works in two steps: hostile text enters the context (a web page, an MCP
//! answer), then the model is talked into a sensitive call. The approval card used to show the
//! second step alone. This module remembers the first one: the tools whose output comes from
//! outside (the web, MCP servers, the human's own list) mark the session as *tainted*, and the card
//! of every later call says what the context has read ("after reading web_fetch evil.example").
//!
//! Policy (`security.taint` in `config.yaml`, decided by the server, never by the model):
//! - `off`: nothing is tracked;
//! - `warn` (default): the card says it; nothing else changes;
//! - `strict`: the card says it AND no remembered approval (`session`, `always`) covers the call:
//!   each call asks again, as long as the tainted content is in the context.
//!
//! The state is rebuilt from the stored history at the start of each turn, so it survives a
//! restart and a reconnection. Compaction replaces old rows by a summary: the sources that were
//! read before it stay in the state only while their rows are in the history (a known limit).

use serde_json::Value;

use crate::agent::HistoryMessage;

/// What the agent does with the provenance (see the module documentation).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TaintPolicy {
    Off,
    #[default]
    Warn,
    Strict,
}

impl TaintPolicy {
    /// `off`, `warn` or `strict` (any other word: `None`).
    pub fn parse(s: &str) -> Option<TaintPolicy> {
        match s {
            "off" => Some(TaintPolicy::Off),
            "warn" => Some(TaintPolicy::Warn),
            "strict" => Some(TaintPolicy::Strict),
            _ => None,
        }
    }
}

/// Tools whose output comes from outside the server, whatever the configuration.
const BUILTIN_SOURCES: &[&str] = &[
    "web_fetch",
    "web_extract",
    "web_search",
    "x_search",
    "browser",
    "computer",
    "code_review",
    "kanban_attach_url",
    "oracle_agenda",
    "oracle_mail",
    // Shows a sample of what its sources answered.
    "artifact_live",
];

/// How the block of an inbound webhook starts in the message that opens a run (see the server's
/// `cron::hooks`): what follows was written by a caller from outside.
pub const WEBHOOK_MARK: &str = "[WEBHOOK DELIVERY";
/// The source such a message is shown as.
const WEBHOOK_SOURCE: &str = "webhook";
/// How Oracle signs work it hands over after reading mails or a calendar: the session did not read them, but
/// what it is asked may come from them.
pub const HANDED_MARK: &str = "[HANDED OVER AFTER READING OUTSIDE CONTENT";
const HANDED_SOURCE: &str = "oracle_mail";
/// How the answers of an interview start: someone without an account wrote them.
pub const INTERVIEW_MARK: &str = "[INTERVIEW ANSWERS";
const INTERVIEW_SOURCE: &str = "interview";
/// How a task shown on the isolated desktop starts: it names windows and shows what was in them.
pub const DEMO_MARK: &str = "[DEMONSTRATION";
const DEMO_SOURCE: &str = "computer";
/// How the files someone sent from Slack or Teams start in a message: anyone may have written them.
pub const CHAT_FILES_MARK: &str = "[FILES FROM A CHAT";
const CHAT_FILES_SOURCE: &str = "chat_files";

/// Distinct sources kept (the first ones; the card shows fewer).
const MAX_SOURCES: usize = 8;
/// Longest label of one source.
const MAX_LABEL: usize = 80;
/// Sources named on a card.
pub const SHOWN_SOURCES: usize = 3;

/// Whether `tool`'s output is untrusted: a built-in network tool, any MCP tool, or a name the human
/// declared (`security.taint_tools`).
pub fn is_untrusted_source(tool: &str, extra: &[String]) -> bool {
    BUILTIN_SOURCES.contains(&tool) || tool.starts_with("mcp__") || extra.iter().any(|t| t == tool)
}

/// The sources read so far, in order of first appearance.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Taint {
    sources: Vec<String>,
}

impl Taint {
    pub fn is_empty(&self) -> bool {
        self.sources.is_empty()
    }

    pub fn sources(&self) -> &[String] {
        &self.sources
    }

    /// Records that `tool` returned content (`args`: its arguments, only to name the host).
    pub fn note(&mut self, tool: &str, args: &Value) {
        let label = label(tool, args);
        if self.sources.len() < MAX_SOURCES && !self.sources.contains(&label) {
            self.sources.push(label);
        }
    }

    /// The sources of the history of a session: every answered call of an untrusted tool.
    pub fn from_history(history: &[HistoryMessage], extra: &[String]) -> Taint {
        let mut calls: Vec<(String, String, Value)> = Vec::new();
        let mut taint = Taint::default();
        for m in history {
            if let (Some(json), "assistant") = (&m.tool_calls_json, m.role.as_str()) {
                if let Ok(Value::Array(list)) = serde_json::from_str::<Value>(json) {
                    for c in list {
                        let id = c["id"].as_str().unwrap_or_default().to_owned();
                        let name = c["function"]["name"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned();
                        let args = c["function"]["arguments"]
                            .as_str()
                            .and_then(|a| serde_json::from_str(a).ok())
                            .unwrap_or(Value::Null);
                        let (name, args) = unbridged(name, args);
                        calls.push((id, name, args));
                    }
                }
            } else if m.role == "user" && m.content.contains(WEBHOOK_MARK) {
                taint.note(WEBHOOK_SOURCE, &Value::Null);
            } else if m.role == "user" && m.content.contains(HANDED_MARK) {
                taint.note(HANDED_SOURCE, &Value::Null);
            } else if m.role == "user" && m.content.contains(INTERVIEW_MARK) {
                taint.note(INTERVIEW_SOURCE, &Value::Null);
            } else if m.role == "user" && m.content.contains(DEMO_MARK) {
                taint.note(DEMO_SOURCE, &Value::Null);
            } else if m.role == "user" && m.content.contains(CHAT_FILES_MARK) {
                taint.note(CHAT_FILES_SOURCE, &Value::Null);
            } else if m.role == "tool" && !m.interrupted {
                let Some(id) = &m.tool_call_id else { continue };
                if let Some((_, name, args)) = calls.iter().find(|(i, _, _)| i == id) {
                    if is_untrusted_source(name, extra) && !m.content.starts_with("error") {
                        taint.note(name, args);
                    }
                }
            }
        }
        taint
    }

    /// The text a card starts with, e.g. `untrusted content in context (web_search, web_fetch
    /// evil.example, +2 more)`.
    pub fn summary(&self) -> String {
        let shown: Vec<&str> = self
            .sources
            .iter()
            .take(SHOWN_SOURCES)
            .map(String::as_str)
            .collect();
        let rest = self.sources.len().saturating_sub(SHOWN_SOURCES);
        let more = if rest > 0 {
            format!(", +{rest} more")
        } else {
            String::new()
        };
        format!("untrusted content in context ({}{more})", shown.join(", "))
    }
}

/// `tool host` when the arguments hold a URL (only the host: a query string may carry a secret),
/// else `tool`.
fn label(tool: &str, args: &Value) -> String {
    let url = args["url"]
        .as_str()
        .or_else(|| args["urls"].as_array().and_then(|u| u.first()?.as_str()));
    let host = url.and_then(host_of);
    let mut s = match host {
        Some(h) => format!("{tool} {h}"),
        None => tool.to_owned(),
    };
    if s.chars().count() > MAX_LABEL {
        s = s.chars().take(MAX_LABEL).collect();
    }
    s
}

fn host_of(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next()?;
    // No credentials, no port.
    let host = authority.rsplit('@').next()?;
    let host = host.split(':').next()?;
    (!host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-'))
    .then(|| host.to_ascii_lowercase())
}

/// What a `tool_call` runs: the tool it names, with its arguments (an object, or JSON text).
fn unbridged(name: String, args: Value) -> (String, Value) {
    if name != crate::tool::LAZY_BRIDGE[1] {
        return (name, args);
    }
    let Some(inner) = args["name"].as_str() else {
        return (name, args);
    };
    let given = match &args["arguments"] {
        Value::String(s) => serde_json::from_str(s).unwrap_or(Value::Null),
        v => v.clone(),
    };
    (inner.trim().to_owned(), given)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn msg(role: &str, content: &str, calls: Option<&str>, id: Option<&str>) -> HistoryMessage {
        HistoryMessage {
            role: role.into(),
            content: content.into(),
            interrupted: false,
            display_kind: None,
            tool_calls_json: calls.map(str::to_owned),
            tool_call_id: id.map(str::to_owned),
        }
    }

    #[test]
    fn sources_are_the_network_tools_mcp_and_the_declared_names() {
        let extra = vec!["my_scraper".to_owned()];
        assert!(is_untrusted_source("web_fetch", &extra));
        assert!(is_untrusted_source("mcp__github__get_issue", &extra));
        assert!(is_untrusted_source("my_scraper", &extra));
        assert!(!is_untrusted_source("read_file", &extra));
        assert!(!is_untrusted_source("shell_exec", &extra));
    }

    #[test]
    fn a_label_keeps_the_host_only() {
        let mut t = Taint::default();
        t.note(
            "web_fetch",
            &json!({"url": "https://user:pw@Evil.Example:8443/a/b?token=SECRET#x"}),
        );
        assert_eq!(t.sources(), ["web_fetch evil.example"]);
        t.note("web_search", &json!({"query": "my private question"}));
        assert_eq!(t.sources(), ["web_fetch evil.example", "web_search"]);
        assert!(!t.summary().contains("SECRET"));
        assert!(!t.summary().contains("private"));
    }

    #[test]
    fn sources_are_deduplicated_and_bounded() {
        let mut t = Taint::default();
        for i in 0..20 {
            t.note(
                "web_fetch",
                &json!({"url": format!("https://h{i}.example/")}),
            );
            t.note(
                "web_fetch",
                &json!({"url": format!("https://h{i}.example/x")}),
            );
        }
        assert_eq!(t.sources().len(), MAX_SOURCES);
        assert!(t.summary().ends_with(", +5 more)"));
    }

    #[test]
    fn a_webhook_delivery_taints_the_run() {
        let sent = format!("{WEBHOOK_MARK} 12ab: received …]\nhello\n[END]\n\nLook at it.");
        let t = Taint::from_history(&[msg("user", &sent, None, None)], &[]);
        assert_eq!(t.sources(), ["webhook"]);
        assert!(Taint::from_history(&[msg("user", "Look at it.", None, None)], &[]).is_empty());
    }

    #[test]
    fn the_history_rebuilds_the_taint() {
        let calls = json!([
            {"id": "c1", "type": "function",
             "function": {"name": "web_fetch", "arguments": "{\"url\":\"https://a.example/p\"}"}},
            {"id": "c2", "type": "function",
             "function": {"name": "read_file", "arguments": "{\"path\":\"x\"}"}},
            {"id": "c3", "type": "function",
             "function": {"name": "web_fetch", "arguments": "{\"url\":\"https://down.example/\"}"}},
        ])
        .to_string();
        let history = vec![
            msg("user", "go", None, None),
            msg("assistant", "", Some(&calls), None),
            msg("tool", "page text", None, Some("c1")),
            msg("tool", "file text", None, Some("c2")),
            msg("tool", "error: timeout", None, Some("c3")),
        ];
        let t = Taint::from_history(&history, &[]);
        assert_eq!(t.sources(), ["web_fetch a.example"]);
        assert!(Taint::from_history(&history[..2], &[]).is_empty());
    }

    #[test]
    fn answers_of_an_interview_and_lazy_tools_taint_the_history() {
        let sent = format!("{INTERVIEW_MARK} 12ab: Lea answered \"Site\". …]\nblue\n[END]");
        let t = Taint::from_history(&[msg("user", &sent, None, None)], &[]);
        assert_eq!(t.sources(), ["interview"]);

        let inner = json!({"name": "web_fetch", "arguments": {"url": "https://a.example/p"}});
        let calls = json!([{"id": "c1", "type": "function",
            "function": {"name": "tool_call", "arguments": inner.to_string()}}])
        .to_string();
        let history = [
            msg("assistant", "", Some(&calls), None),
            msg("tool", "page text", None, Some("c1")),
        ];
        let t = Taint::from_history(&history, &[]);
        assert_eq!(t.sources(), ["web_fetch a.example"]);
    }

    #[test]
    fn files_from_a_chat_taint_the_history() {
        let sent = format!("read\n\n{CHAT_FILES_MARK}: …]\n[Attached file: a.pdf — @file:a.pdf]");
        let t = Taint::from_history(&[msg("user", &sent, None, None)], &[]);
        assert_eq!(t.sources(), ["chat_files"]);
    }

    #[test]
    fn a_policy_word_is_parsed_strictly() {
        assert_eq!(TaintPolicy::parse("strict"), Some(TaintPolicy::Strict));
        assert_eq!(TaintPolicy::parse("Strict"), None);
        assert_eq!(TaintPolicy::default(), TaintPolicy::Warn);
    }
}
