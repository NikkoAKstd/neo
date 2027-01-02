//! `neo retention`: what this server keeps and for how long (#187), read from its configuration. Nothing is changed.

use std::path::Path;

use neo_store::config::Config;
use serde_json::{json, Value};

use crate::render::{put, Sink};
use crate::{CliError, Result};

/// The durations, in days (`null`: no duration deletes it), and the logins under a hold.
fn view(c: &Config) -> Value {
    let days = |d: u32| (d > 0).then_some(d);
    let r = &c.retention;
    json!({
        "conversations_days": days(r.sessions_days),
        "pinned_conversations_days": days(r.pinned_days),
        "agents_days": r.agents,
        "scheduled_runs_days": c.cron.retention_days,
        "traces_days": c.telemetry.retention_days,
        "audit_days": days(c.audit.retention_days),
        "held": r.hold,
    })
}

fn lines(v: &Value) -> String {
    let kept = |v: &Value| match v.as_u64() {
        Some(d) => format!("deleted after {d} days"),
        None => "kept until someone deletes it".to_owned(),
    };
    let mut out = format!(
        "Conversations, after that long without activity: {}\n",
        kept(&v["conversations_days"])
    );
    for (agent, d) in v["agents_days"].as_object().into_iter().flatten() {
        out.push_str(&format!("  of the agent `{agent}`: {}\n", kept(d)));
    }
    let pinned = match v["pinned_conversations_days"].as_u64() {
        Some(d) => format!("deleted after {d} days"),
        None => "kept while pinned".to_owned(),
    };
    out.push_str(&format!("Pinned conversations: {pinned}\n"));
    out.push_str(&format!(
        "Finished runs of scheduled tasks: {}\n",
        kept(&v["scheduled_runs_days"])
    ));
    out.push_str(&format!("Traces: {}\n", kept(&v["traces_days"])));
    out.push_str(&format!("Audit log: {}\n", kept(&v["audit_days"])));
    let held: Vec<&str> = v["held"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if !held.is_empty() {
        out.push_str(&format!(
            "Under a hold, nothing of theirs is deleted: {}\n",
            held.join(", ")
        ));
    }
    out
}

pub(crate) fn show(home: &Path, json: bool, out: Sink) -> Result<u8> {
    let config = Config::load(home).map_err(|e| CliError(e.to_string()))?;
    let v = view(&config);
    put(&out, &if json { format!("{v}\n") } else { lines(&v) });
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_says_how_long_it_is_kept() {
        let home = tempfile::tempdir().unwrap();
        let mut config = Config::load(home.path()).unwrap();
        config.retention.sessions_days = 365;
        config.retention.agents = [("hr".to_owned(), 180)].into();
        config.retention.hold = vec!["ann@example.com".to_owned()];
        let text = lines(&view(&config));
        for said in [
            "deleted after 365 days",
            "`hr`: deleted after 180 days",
            "Pinned conversations: kept while pinned",
            "Under a hold, nothing of theirs is deleted: ann@example.com",
        ] {
            assert!(text.contains(said), "{said}\n{text}");
        }
    }
}
