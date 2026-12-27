//! `neo skills`: the skills the agent writes, the state of each version, and the decisions a person
//! takes on them. The same rules as Settings > Skills (see `neo_server::skill_lifecycle`), from the
//! machine that holds the data.

use std::path::Path;
use std::sync::Arc;

use neo_extensions::skills::lifecycle::{Check, State};
use neo_extensions::skills::SkillCatalog;
use neo_server::skill_lifecycle::{run_fixtures, Lifecycle};
use neo_store::config::Config;
use neo_store::profile::DEFAULT_PROFILE;
use neo_store::{NewAudit, SkillRecord, Store};

use crate::engine::Engine;
use crate::render::{put, Sink};
use crate::{cli_err, CliError, Result};

/// Who the history says decided.
const ACTOR: &str = "cli";
/// Characters of a version's hash a person is asked to repeat.
const SHORT: usize = 12;

/// Text the agent wrote, printed to a terminal: what would move the cursor or hide is shown as `�`.
fn safe(s: &str) -> String {
    s.chars()
        .map(|c| {
            let hidden = (c.is_control() && c != '\n' && c != '\t')
                || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
            if hidden {
                '\u{fffd}'
            } else {
                c
            }
        })
        .collect()
}

struct Skills {
    config: Config,
    store: Store,
    lifecycle: Lifecycle,
    catalog: SkillCatalog,
}

/// The lifecycle over the data folder, with the skills written or changed since the last server
/// start judged, as the server does.
async fn open(home: &Path) -> Result<Skills> {
    let config = Config::load(home).map_err(cli_err)?;
    let store = Store::open_configured(&config, home, neo_server::DB_FILE).map_err(cli_err)?;
    let root = config.data_dir.join("skills");
    let lifecycle = Lifecycle::new(
        store.clone(),
        root.clone(),
        config.skills.agent_created_enabled,
        config.skills.require_evaluation,
    )
    .with_model_review(config.skills.model_review);
    let catalog = SkillCatalog::scan(&root);
    if config.skills.enabled {
        lifecycle.sync(&catalog).await;
    }
    Ok(Skills {
        config,
        store,
        lifecycle,
        catalog,
    })
}

impl Skills {
    async fn record(&self, name: &str) -> Result<SkillRecord> {
        self.lifecycle
            .record(name)
            .await
            .map_err(cli_err)?
            .ok_or_else(|| CliError(format!("no skill written by the agent is called {name:?}")))
    }

    async fn audit(&self, action: &str, name: &str, ok: bool, detail: serde_json::Value) {
        if !self.config.audit.active(self.config.deployment.mode) {
            return;
        }
        let _ = self
            .store
            .audit_append(NewAudit {
                actor: ACTOR.to_owned(),
                action: action.to_owned(),
                target: name.to_owned(),
                outcome: if ok { "ok" } else { "refused" }.to_owned(),
                detail,
            })
            .await;
    }
}

fn checks_of(record: &SkillRecord) -> Vec<Check> {
    serde_json::from_str(&record.checks).unwrap_or_default()
}

fn short(hash: &str) -> &str {
    &hash[..hash.len().min(SHORT)]
}

pub async fn list(home: &Path, out: &Sink) -> Result<u8> {
    let s = open(home).await?;
    let records = s.lifecycle.records().await.map_err(cli_err)?;
    if records.is_empty() {
        put(out, "the agent has written no skill\n");
        return Ok(0);
    }
    for r in records {
        let held = State::parse(&r.state).is_some_and(|s| !s.served());
        let findings = checks_of(&r).iter().filter(|c| c.blocking).count();
        put(
            out,
            &format!(
                "{:<32} {:<11} v{}{}{}\n",
                r.name,
                r.state,
                r.version,
                if held { "  not in use" } else { "" },
                if findings > 0 {
                    format!("  {findings} finding(s) to read")
                } else {
                    String::new()
                },
            ),
        );
    }
    Ok(0)
}

pub async fn show(home: &Path, name: &str, out: &Sink) -> Result<u8> {
    let s = open(home).await?;
    let r = s.record(name).await?;
    put(
        out,
        &format!(
            "{}  {}  v{}  version {}\nwritten by {} (profile {})\n",
            r.name,
            r.state,
            r.version,
            short(&r.hash),
            r.creator,
            r.profile
        ),
    );
    for c in checks_of(&r) {
        let level = if c.blocking { "blocks" } else { "note" };
        let at = match (c.file.as_str(), c.line) {
            ("", _) => String::new(),
            (file, 0) => format!(" ({file})"),
            (file, line) => format!(" ({file}:{line})"),
        };
        put(
            out,
            &safe(&format!("  {level}: {} {}{at}\n", c.id, c.message)),
        );
    }
    put(out, "\nhistory:\n");
    for e in s.lifecycle.history(name).await.map_err(cli_err)? {
        let when = chrono::DateTime::from_timestamp_millis(e.at)
            .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
            .unwrap_or_default();
        put(
            out,
            &safe(&format!(
                "  {when}  {} -> {}  {}  by {}  {}\n",
                e.from_state.as_deref().unwrap_or("-"),
                e.to_state,
                short(&e.hash),
                e.actor,
                e.reason
            )),
        );
    }
    // What a person accepts is read here: the text the agent wrote, controls made visible.
    let path = s
        .catalog
        .get(name)
        .and_then(|m| m.rel_path.strip_prefix("skills/"))
        .map(|rel| s.config.data_dir.join("skills").join(rel));
    if let Some(text) = path.and_then(|p| std::fs::read_to_string(p).ok()) {
        put(out, "\n----- SKILL.md -----\n");
        put(out, &safe(&text));
        put(out, "\n");
    }
    Ok(0)
}

/// Accept, deprecate or revoke the current version. One whose checks found something is accepted
/// only with the version that was read (`--version`, as `show` prints it).
pub async fn decide(
    home: &Path,
    name: &str,
    to: State,
    version: Option<&str>,
    reason: &str,
    out: &Sink,
) -> Result<u8> {
    let s = open(home).await?;
    let r = s.record(name).await?;
    if let Some(v) = version {
        if v.len() < 8 || !r.hash.starts_with(v) {
            return Err(CliError(format!(
                "{name} is now at version {}: read it again with `neo skills show {name}`",
                short(&r.hash)
            )));
        }
    } else if to == State::Active && checks_of(&r).iter().any(|c| c.blocking) {
        return Err(CliError(format!(
            "the checks found something in {name}: read it with `neo skills show {name}`, then \
             accept that version with --version {}",
            short(&r.hash)
        )));
    }
    let done = s
        .lifecycle
        .decide(name, to, &r.hash, ACTOR, reason, &s.catalog)
        .await;
    s.audit(
        "skill.lifecycle.decide",
        name,
        done.is_ok(),
        serde_json::json!({"to": to.as_str(), "version": r.hash}),
    )
    .await;
    let done = done.map_err(cli_err)?;
    put(out, &format!("{name} is {}\n", done.state));
    Ok(0)
}

pub async fn rollback(home: &Path, name: &str, out: &Sink) -> Result<u8> {
    let s = open(home).await?;
    s.record(name).await?;
    let done = s.lifecycle.rollback(name, ACTOR, &s.catalog).await;
    s.audit(
        "skill.lifecycle.rollback",
        name,
        done.is_ok(),
        serde_json::json!({}),
    )
    .await;
    let done = done.map_err(cli_err)?;
    put(
        out,
        &format!(
            "{name} is back to version {}, {}\n",
            short(&done.hash),
            done.state
        ),
    );
    Ok(0)
}

/// Runs the fixtures of the skill against the model of the `skills` slot. It costs a call per case.
pub async fn evaluate(engine: Arc<Engine>, home: &Path, name: &str, out: &Sink) -> Result<u8> {
    let s = open(home).await?;
    let r = s.record(name).await?;
    let fixtures = s
        .lifecycle
        .fixtures(name)
        .await
        .map_err(CliError)?
        .ok_or_else(|| {
            CliError(format!(
                "no fixtures: write {}",
                s.lifecycle.fixtures_path(name).display()
            ))
        })?;
    let layer = &engine.state.sessions;
    let text = match &layer.extensions {
        Some(ext) => ext.skill_content(name).await.map(|c| c.0),
        None => None,
    }
    .ok_or_else(|| CliError(format!("{name} cannot be read")))?;
    let agent = layer
        .skill_agent
        .get()
        .ok_or_else(|| CliError("skills cannot be evaluated here".into()))?;
    let model = layer
        .model_for_work("skills", DEFAULT_PROFILE, None, true)
        .await
        .ok()
        .map(|c| c.model)
        .or_else(|| engine.config.default_model.clone())
        .ok_or_else(|| CliError("no model is configured".into()))?;
    let (passed, results) = run_fixtures(agent, &model, &text, &fixtures)
        .await
        .map_err(CliError)?;
    let done = s
        .lifecycle
        .evaluated(name, &r.hash, ACTOR, passed, results.clone(), &s.catalog)
        .await;
    s.audit(
        "skill.lifecycle.evaluate",
        name,
        done.is_ok(),
        serde_json::json!({"passed": passed}),
    )
    .await;
    let done = done.map_err(cli_err)?;
    put(
        out,
        &format!(
            "evaluation {}: {name} is {}\n{}\n",
            if passed { "passed" } else { "failed" },
            done.state,
            safe(&results.to_string())
        ),
    );
    Ok(u8::from(!passed))
}
