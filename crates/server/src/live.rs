//! Living artifacts: an HTML page whose figures stay fresh without a model call.
//!
//! The agent writes the page once and names where its figures come from (tool `artifact_live`, behind an approval
//! card that shows every source). Afterwards the server asks those sources itself, and hands their answers to the
//! page, whose frame has no network at all. A source is one of:
//!
//! - `url`: a public HTTPS address, read with GET (the SSRF client of `web_fetch`: no private address, no
//!   redirect), within the network policy of the agent;
//! - `http_tool`: one of the calls a person declared for this agent (`http_tools:`), when it is a GET. Its secrets
//!   stay on the server and are masked in the answer;
//! - `script`: a file a person put in the cron-scripts folder, run in the tool sandbox. What was approved is its
//!   content: once changed, it no longer runs.
//!
//! Nothing runs while nobody looks: a source is asked when someone has the page open and its answer is older than
//! the interval. The answers go to the page, never to a model.

use std::collections::BTreeMap;
use std::time::Duration;

use neo_store::{Artifact, ArtifactLive};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::agent_tools::http_call;
use crate::cron::scripts;
use crate::methods::SessionLayer;

/// Sources of one page.
pub const MAX_SOURCES: usize = 6;
/// Bounds of the interval, in minutes.
pub const MINUTES: std::ops::RangeInclusive<i64> = 1..=1440;
pub const DEFAULT_MINUTES: i64 = 15;
/// A person who presses "refresh" is not served faster than this, in seconds.
const FORCE_S: i64 = 10;
/// Time and size of one answer.
const TIMEOUT_S: u64 = 20;
const MAX_ANSWER: usize = 256 * 1024;
const MAX_ERROR_CHARS: usize = 300;

/// Where an answer comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum From {
    Url(String),
    HttpTool {
        tool: String,
        #[serde(default)]
        params: BTreeMap<String, String>,
    },
    /// `name#hash`: the script as it was approved.
    Script(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    /// The key of the answer in `neo.data`.
    pub name: String,
    pub from: From,
    /// JSON pointer: only this part of the answer is kept.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pick: String,
}

impl Source {
    /// What it is, in one line, for a card or the page's panel. Never a secret: there is none here.
    pub fn line(&self) -> String {
        let from = match &self.from {
            From::Url(u) => format!("GET {u}"),
            From::HttpTool { tool, params } if params.is_empty() => format!("HTTP tool {tool}"),
            From::HttpTool { tool, params } => format!("HTTP tool {tool} {}", json!(params)),
            From::Script(s) => format!("script {}", s.split('#').next().unwrap_or(s)),
        };
        match self.pick.as_str() {
            "" => format!("{}: {from}", self.name),
            p => format!("{}: {from} (only {p})", self.name),
        }
    }
}

fn valid_name(n: &str) -> bool {
    n.len() <= 32
        && n.starts_with(|c: char| c.is_ascii_lowercase())
        && n.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// The sources the model asked for. `pin` turns the name of a script into `name#hash`.
pub fn parse(
    list: &Value,
    pin: impl Fn(&str) -> Result<String, String>,
) -> Result<Vec<Source>, String> {
    let list = list.as_array().ok_or("`sources` must be a list")?;
    if list.len() > MAX_SOURCES {
        return Err(format!("at most {MAX_SOURCES} sources"));
    }
    let mut out: Vec<Source> = Vec::new();
    for s in list {
        let text = |k: &str| s[k].as_str().map(str::trim).filter(|v| !v.is_empty());
        let name = text("name").unwrap_or_default().to_owned();
        if !valid_name(&name) {
            return Err(
                "a source needs a `name`: lowercase letters, digits and _, 32 at most".into(),
            );
        }
        if out.iter().any(|o| o.name == name) {
            return Err(format!("two sources are named {name:?}"));
        }
        let from = match (text("url"), text("http_tool"), text("script")) {
            (Some(u), None, None) => {
                let ok = url::Url::parse(u).is_ok_and(|p| {
                    p.scheme() == "https"
                        && p.host_str().is_some()
                        && p.username().is_empty()
                        && p.password().is_none()
                });
                if !ok || u.len() > 2000 || u.chars().any(|c| c.is_control() || c.is_whitespace()) {
                    return Err(format!(
                        "source {name:?}: `url` must be a plain https address"
                    ));
                }
                From::Url(u.to_owned())
            }
            (None, Some(t), None) => From::HttpTool {
                tool: t.chars().take(64).collect(),
                params: http_call::values_of(s)?,
            },
            (None, None, Some(f)) => From::Script(pin(f)?),
            _ => {
                return Err(format!(
                    "source {name:?} needs exactly one of `url`, `http_tool` or `script`"
                ))
            }
        };
        let pick = text("pick").unwrap_or_default().to_owned();
        if !(pick.is_empty() || pick.starts_with('/') && pick.len() <= 200) {
            return Err(format!(
                "source {name:?}: `pick` is a JSON pointer, like /data/items"
            ));
        }
        out.push(Source { name, from, pick });
    }
    Ok(out)
}

/// An answer as the page gets it: the JSON it holds, else its text.
fn value_of(text: &str, pick: &str) -> Result<Value, String> {
    let v = serde_json::from_str::<Value>(text.trim());
    if pick.is_empty() {
        return Ok(v.unwrap_or_else(|_| Value::String(text.to_owned())));
    }
    v.map_err(|_| "the answer is not JSON".to_owned())?
        .pointer(pick)
        .cloned()
        .ok_or_else(|| format!("the answer has nothing at {pick}"))
}

async fn ask(layer: &SessionLayer, a: &Artifact, s: &Source) -> Result<Value, String> {
    let cfg = layer.root_config();
    // The policy of the agent as it is now: a network closed since then is closed here too.
    let net = match layer.policy_for_new_session(&a.profile) {
        Some(p) => p.network,
        None => cfg.tools.network.clone(),
    };
    let text = match &s.from {
        From::Url(u) => {
            let r = http_call::send(&net, "GET", u, &[], None, TIMEOUT_S, MAX_ANSWER).await?;
            if r.status >= 400 {
                return Err(format!("the address answered {}", r.status));
            }
            crate::agent_tools::redact::redact_derived(&String::from_utf8_lossy(&r.body))
        }
        From::HttpTool { tool, params } => {
            let ready = http_call::Ready::of(cfg, &a.profile, tool, params).await?;
            if ready.method() != "GET" {
                return Err("only an HTTP tool that reads (GET) can feed a page".into());
            }
            let r = ready.send(cfg, &net, MAX_ANSWER).await?;
            if r.status >= 400 {
                return Err(format!("the HTTP tool answered {}", r.status));
            }
            r.text
        }
        From::Script(pinned) => {
            if !cfg.cron.agent.scripts {
                return Err("scripts are disabled on this server (cron.agent.scripts)".into());
            }
            let client = layer
                .tools
                .as_ref()
                .ok_or("scripts need the tool daemon, which is not available")?;
            let sc = scripts::load_pinned(&cfg.data_dir, pinned)?;
            let room = a
                .session_id
                .clone()
                .unwrap_or_else(|| format!("live_{}", a.id));
            let out = scripts::run(
                client,
                &net,
                &room,
                &sc,
                TIMEOUT_S,
                MAX_ANSWER,
                &layer.supervisor.turn_token(),
            )
            .await?;
            if !out.ok {
                return Err(format!("the script failed: {}", out.output));
            }
            out.output
        }
    };
    value_of(&text, &s.pick)
}

fn object(json: &str) -> Map<String, Value> {
    match serde_json::from_str(json) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

/// Asks the sources of `a` when their answers are too old (`force`: a person asked), and gives what the page
/// shows. A source that fails keeps its previous answer, and says why.
pub async fn refresh(
    layer: &SessionLayer,
    a: &Artifact,
    mut live: ArtifactLive,
    force: bool,
) -> neo_store::Result<ArtifactLive> {
    let now = crate::clock::now_secs_f64() as i64;
    let after = if force { FORCE_S } else { live.every_s };
    if now - live.tried_at < after {
        return Ok(live);
    }
    if !layer.store.artifact_live_claim(&live, now).await? {
        // Someone else asks right now: a moment, then theirs.
        tokio::time::sleep(Duration::from_secs(1)).await;
        return Ok(layer.store.artifact_live(&a.id).await?.unwrap_or(live));
    }
    let sources: Vec<Source> = serde_json::from_str(&live.sources).unwrap_or_default();
    let answers = futures::future::join_all(sources.iter().map(|s| ask(layer, a, s))).await;
    let (mut data, mut errors) = (object(&live.data), Map::new());
    for (s, answer) in sources.iter().zip(answers) {
        match answer {
            Ok(v) => {
                data.insert(s.name.clone(), v);
            }
            Err(e) => {
                let e: String = e.chars().take(MAX_ERROR_CHARS).collect();
                errors.insert(s.name.clone(), e.into());
            }
        }
    }
    live.tried_at = now;
    if errors.len() < sources.len() {
        live.fresh_at = now;
    }
    live.data = Value::Object(data).to_string();
    live.errors = Value::Object(errors).to_string();
    layer.store.artifact_live_keep(&live).await?;
    Ok(live)
}

/// What the WebUI gets: the answers, their age, and where they come from.
pub fn view(l: &ArtifactLive) -> Value {
    let sources: Vec<Source> = serde_json::from_str(&l.sources).unwrap_or_default();
    json!({
        "every_s": l.every_s,
        "fresh_at": l.fresh_at,
        "tried_at": l.tried_at,
        "data": object(&l.data),
        "errors": object(&l.errors),
        "sources": sources.iter().map(|s| json!({"name": s.name, "line": s.line()})).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(v: Value) -> Result<Vec<Source>, String> {
        parse(&v, |n| Ok(format!("{n}#abc")))
    }

    #[test]
    fn a_source_is_one_plain_thing() {
        let ok = read(json!([
            {"name": "stars", "url": "https://api.example.com/repo?x=1", "pick": "/count"},
            {"name": "sales", "http_tool": "shop", "params": {"day": 3}},
            {"name": "disk", "script": "disk.sh"},
        ]))
        .unwrap();
        assert_eq!(
            ok[0].line(),
            "stars: GET https://api.example.com/repo?x=1 (only /count)"
        );
        assert_eq!(ok[1].line(), r#"sales: HTTP tool shop {"day":"3"}"#);
        assert_eq!(ok[2].from, From::Script("disk.sh#abc".into()));
        assert_eq!(ok[2].line(), "disk: script disk.sh");
        let kept = serde_json::to_string(&ok).unwrap();
        assert_eq!(serde_json::from_str::<Vec<Source>>(&kept).unwrap(), ok);
        for bad in [
            json!([{"name": "a"}]),
            json!([{"name": "A", "url": "https://x.example"}]),
            json!([{"name": "a", "url": "http://x.example"}]),
            json!([{"name": "a", "url": "https://me:pw@x.example"}]),
            json!([{"name": "a", "url": "https://x.example/ b"}]),
            json!([{"name": "a", "url": "https://x.example", "script": "b.sh"}]),
            json!([{"name": "a", "url": "https://x.example", "pick": "count"}]),
            json!([{"name": "a", "url": "https://x.example"}, {"name": "a", "script": "b.sh"}]),
            json!("https://x.example"),
        ] {
            assert!(read(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn an_answer_is_json_or_text() {
        assert_eq!(
            value_of(" {\"a\": [1, 2]} ", "").unwrap(),
            json!({"a": [1, 2]})
        );
        assert_eq!(value_of("{\"a\": [1, 2]}", "/a/1").unwrap(), json!(2));
        assert_eq!(value_of("up 3 days", "").unwrap(), json!("up 3 days"));
        assert!(value_of("up 3 days", "/a").is_err());
        assert!(value_of("{}", "/a").is_err());
    }
}
