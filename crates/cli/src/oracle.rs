//! `neo oracle` : Oracle dans le terminal (voir `neo_server::oracle` et `docs/oracle.md`).
//!
//! Comme le reste de la CLI, tout se passe dans le processus, sur la même base que le serveur : les
//! tours de la conversation d'Oracle sont joués et affichés ici. Un travail délégué tourne lui aussi dans
//! ce processus ; `say` et `brief` attendent donc les rapports, les posent dans la conversation et
//! affichent ce qu'Oracle en fait. Ctrl-C arrête l'attente : les travaux encore en cours passent `failed`.

use std::sync::Arc;
use std::time::Duration;

use neo_server::oracle::Oracle;
use neo_store::{OracleWork, SessionId, Store};
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

use crate::args::OracleAction;
use crate::chat::{watch_ctrl_c, Chat, ChatOpts, TurnEnd};
use crate::engine::{home_dir, Engine};
use crate::render::{put, Sink};
use crate::term::Terminal;
use crate::ui::{color_wanted, Style};
use crate::util::{fmt_ms, one_line, truncate};
use crate::{cli_err, CliError, Result};

/// Pause entre deux regards sur les travaux en cours.
const POLL: Duration = Duration::from_millis(250);
/// Le rapport d'un travail abandonné par la CLI.
const ABANDONED: &str = "Stopped: the `neo oracle` command exited before the turn finished.";

pub async fn run(
    action: Option<OracleAction>,
    term: Arc<dyn Terminal>,
    out: Sink,
    err: Sink,
) -> Result<u8> {
    let (engine, _) = Engine::open(&home_dir()?, term.clone()).await?;
    let engine = Arc::new(engine);
    let code = run_on(
        action.unwrap_or(OracleAction::Status {
            all: false,
            json: false,
        }),
        engine.clone(),
        term,
        out,
        err,
    )
    .await;
    engine.shutdown().await;
    code
}

/// La commande sur un moteur déjà ouvert (les tests l'appellent directement).
pub async fn run_on(
    action: OracleAction,
    engine: Arc<Engine>,
    term: Arc<dyn Terminal>,
    out: Sink,
    err: Sink,
) -> Result<u8> {
    let oracle = engine.state.oracle.clone();
    let st = Style::stdout();
    match action {
        OracleAction::Status { all, json } => {
            if json {
                let v = oracle.status(all).await;
                put(
                    &out,
                    &format!("{}\n", serde_json::to_string_pretty(&v).map_err(cli_err)?),
                );
                return Ok(0);
            }
            put(&out, &status_text(&oracle, st).await);
            put(&out, &board_text(engine.store(), all, st).await?);
            Ok(0)
        }
        OracleAction::Work { all } => {
            put(&out, &board_text(engine.store(), all, st).await?);
            Ok(0)
        }
        OracleAction::Show { id } => {
            let w = engine
                .store()
                .oracle_work_get(work_id(&id)?)
                .await
                .map_err(cli_err)?;
            put(&out, &show_text(&w, oracle.is_active(w.id), st));
            Ok(0)
        }
        OracleAction::Close { id } => {
            let (w, archived) = oracle.close(work_id(&id)?).await.map_err(CliError)?;
            let tail = if archived {
                " (its session went to the archives)"
            } else {
                ""
            };
            put(&out, &format!("closed #{} \"{}\"{tail}\n", w.id, w.title));
            Ok(0)
        }
        OracleAction::New => {
            enabled(&oracle).await?;
            let id = oracle.new_conversation().await.map_err(CliError)?;
            put(&out, &format!("new conversation {id}\n"));
            Ok(0)
        }
        OracleAction::Notes { set, append } => notes(&oracle, set, append, &out).await,
        OracleAction::On | OracleAction::Off => {
            let on = matches!(action, OracleAction::On);
            let mut patch = Map::new();
            patch.insert("enabled".into(), Value::Bool(on));
            oracle.update_settings(&patch).await.map_err(CliError)?;
            put(
                &out,
                if on {
                    "Oracle is on\n"
                } else {
                    "Oracle is off\n"
                },
            );
            Ok(0)
        }
        OracleAction::Set { key, value } => {
            let mut patch = Map::new();
            patch.insert(key.clone(), setting_value(&value));
            let s = oracle.update_settings(&patch).await.map_err(CliError)?;
            let now = serde_json::to_value(&s)
                .ok()
                .and_then(|v| v.get(&key).cloned())
                .unwrap_or(Value::Null);
            put(&out, &format!("{key} = {now}\n"));
            Ok(0)
        }
        OracleAction::Say { text } => {
            let text = if text == "-" {
                let mut s = String::new();
                std::io::Read::read_to_string(&mut std::io::stdin(), &mut s).map_err(cli_err)?;
                s
            } else {
                text
            };
            if text.trim().is_empty() {
                return Err(CliError("empty message".into()));
            }
            enabled(&oracle).await?;
            let conv = oracle.conversation().await.map_err(CliError)?;
            converse(&engine, &oracle, &conv, &text, term, out, err).await
        }
        OracleAction::Brief => {
            enabled(&oracle).await?;
            let conv = oracle.conversation().await.map_err(CliError)?;
            let text = oracle.brief_text().await;
            converse(&engine, &oracle, &conv, &text, term, out, err).await
        }
        OracleAction::Night => {
            let (sid, prompt) = oracle.prepare_night().await.map_err(CliError)?;
            let cancel = CancellationToken::new();
            let watcher = tokio::spawn(watch_ctrl_c(cancel.clone()));
            let mut chat = chat_on(&engine, &sid, term, out.clone(), err.clone()).await?;
            let end = chat.send_with(prompt, cancel).await?;
            watcher.abort();
            let (notes, _) = oracle.notes().await;
            put(
                &err,
                &format!(
                    "{}\n",
                    Style::stderr().dim(&format!(
                        "night pass in session {sid} · notes: {} lines",
                        notes.lines().count()
                    ))
                ),
            );
            Ok(end.exit_code())
        }
    }
}

/// Oracle éteinte : une erreur qui dit comment l'allumer.
async fn enabled(oracle: &Oracle) -> Result<()> {
    if oracle.settings().await.enabled {
        Ok(())
    } else {
        Err(CliError(
            "Oracle is off: turn it on with `neo oracle on`".into(),
        ))
    }
}

/// `3` ou `#3`.
fn work_id(s: &str) -> Result<i64> {
    s.trim()
        .trim_start_matches('#')
        .parse()
        .map_err(|_| CliError(format!("{s:?} is not a work id (a number, as in `#3`)")))
}

/// `true`/`false`, un entier, sinon le texte tel quel.
fn setting_value(v: &str) -> Value {
    match v.trim() {
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        t => t
            .parse::<u64>()
            .map_or_else(|_| Value::String(v.to_owned()), Value::from),
    }
}

async fn chat_on(
    engine: &Arc<Engine>,
    sid: &str,
    term: Arc<dyn Terminal>,
    out: Sink,
    err: Sink,
) -> Result<Chat> {
    let rec = engine
        .store()
        .get_session(&SessionId(sid.to_owned()))
        .await
        .map_err(cli_err)?;
    let opts = ChatOpts {
        color: color_wanted(),
        markdown: crate::ui::answer_width(),
        ..ChatOpts::default()
    };
    Ok(Chat::resume(engine.clone(), term, out, err, opts, rec))
}

/// Les tours délégués passent par le superviseur des tours, que le serveur fait tourner dans `main` :
/// ici, c'est à nous de le lancer (une fois par processus).
async fn drive_turns(engine: &Engine) {
    if let Some(turns) = engine.state.take_supervisor_loop() {
        tokio::spawn(turns.run());
    }
    for _ in 0..200 {
        if engine.state.supervisor.is_running() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Un tour de la conversation, puis les rapports des travaux lancés, tant qu'il en reste.
async fn converse(
    engine: &Arc<Engine>,
    oracle: &Arc<Oracle>,
    conv: &str,
    text: &str,
    term: Arc<dyn Terminal>,
    out: Sink,
    err: Sink,
) -> Result<u8> {
    drive_turns(engine).await;
    let cancel = CancellationToken::new();
    let watcher = tokio::spawn(watch_ctrl_c(cancel.clone()));
    let mut chat = chat_on(engine, conv, term, out, err.clone()).await?;
    let end = follow(oracle, &mut chat, text, &cancel, &err).await;
    watcher.abort();
    if oracle.active_count() > 0 {
        oracle.abandon_active(ABANDONED).await;
    }
    Ok(end?.exit_code())
}

async fn follow(
    oracle: &Oracle,
    chat: &mut Chat,
    text: &str,
    cancel: &CancellationToken,
    err: &Sink,
) -> Result<TurnEnd> {
    let es = Style::stderr();
    let mut end = chat.send_with(text, cancel.clone()).await?;
    let mut announced = 0;
    loop {
        if !matches!(end, TurnEnd::Completed { .. }) {
            return Ok(end);
        }
        if let Some(reports) = oracle.take_reports().await {
            let n = reports.matches("[Rapport #").count().max(1);
            put(
                err,
                &format!(
                    "\n{}\n",
                    es.dim(&format!(
                        "── {n} report{} delivered to Oracle",
                        if n > 1 { "s" } else { "" }
                    ))
                ),
            );
            announced = 0;
            end = chat.send_with(&reports, cancel.clone()).await?;
            continue;
        }
        let active = oracle.active_count();
        if active == 0 {
            return Ok(end);
        }
        if active != announced {
            announced = active;
            put(
                err,
                &format!(
                    "{}\n",
                    es.dim(&format!(
                        "… waiting for {active} delegated work{} (Ctrl-C stops; it then fails)",
                        if active > 1 { "s" } else { "" }
                    ))
                ),
            );
        }
        tokio::select! {
            () = tokio::time::sleep(POLL) => {}
            () = cancel.cancelled() => return Ok(TurnEnd::Interrupted),
        }
    }
}

async fn notes(
    oracle: &Oracle,
    set: Option<String>,
    append: Option<String>,
    out: &Sink,
) -> Result<u8> {
    let next = match (set, append) {
        (Some(t), _) if t == "-" => {
            let mut s = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut s).map_err(cli_err)?;
            Some(s)
        }
        (Some(t), _) => Some(t),
        (None, Some(line)) => {
            let (cur, _) = oracle.notes().await;
            Some(if cur.trim().is_empty() {
                line
            } else {
                format!("{}\n{line}", cur.trim_end())
            })
        }
        (None, None) => None,
    };
    if let Some(text) = next {
        oracle.set_notes(&text).await.map_err(CliError)?;
        put(out, "notes saved\n");
        return Ok(0);
    }
    let (text, at) = oracle.notes().await;
    let st = Style::stdout();
    if text.is_empty() {
        put(out, &format!("{}\n", st.dim("no notes yet")));
    } else {
        if let Some(at) = at {
            put(
                out,
                &format!("{}\n", st.dim(&format!("updated {}", fmt_ms(at)))),
            );
        }
        put(out, &format!("{text}\n"));
    }
    Ok(0)
}

/// L'en-tête de `status` : réglages, conversation, notes.
async fn status_text(oracle: &Oracle, st: Style) -> String {
    let s = oracle.settings().await;
    let state = if s.enabled {
        st.green("on")
    } else {
        st.dim("off")
    };
    let time = |t: &str| {
        if t.is_empty() {
            "off".to_owned()
        } else {
            t.to_owned()
        }
    };
    let tz = if s.timezone.is_empty() {
        "UTC".to_owned()
    } else {
        s.timezone.clone()
    };
    let mut o = format!(
        "{} {state} {} agent {} {} works in {} {} brief {} {} night {} ({tz})\n",
        st.bold("Oracle"),
        st.sep(),
        crate::talk::shown(&s.profile),
        st.sep(),
        crate::talk::shown(&s.work_profile),
        st.sep(),
        time(&s.brief_time),
        st.sep(),
        time(&s.night_time),
    );
    let mut flags = Vec::new();
    if s.ask_first {
        flags.push("asks first");
    }
    if s.continue_sessions {
        flags.push("continues sessions");
    }
    if s.archive_done {
        flags.push("archives done work");
    }
    if s.daily_reset {
        flags.push("daily reset");
    }
    let rounds = format!("{} rounds max", s.max_rounds);
    flags.push(&rounds);
    o.push_str(&format!("{}\n", st.dim(&flags.join(" · "))));
    match oracle.current_conversation().await {
        Some(c) => o.push_str(&format!("conversation  {c}\n")),
        None => o.push_str(&format!("conversation  {}\n", st.dim("none yet"))),
    }
    let (notes, at) = oracle.notes().await;
    if notes.is_empty() {
        o.push_str(&format!("notes         {}\n", st.dim("none yet")));
    } else {
        let when = at
            .map(|t| format!(" · updated {}", fmt_ms(t)))
            .unwrap_or_default();
        let n = notes.lines().count();
        o.push_str(&format!(
            "notes         {n} line{}{when}\n",
            if n == 1 { "" } else { "s" }
        ));
    }
    o
}

fn status_label(status: &str) -> &str {
    match status {
        "waiting" => "waiting (approval)",
        "taken_over" => "taken over",
        other => other,
    }
}

fn status_mark(status: &str, st: Style) -> String {
    match status {
        "running" => st.accent("●"),
        "waiting" => st.yellow("◐"),
        "answered" => st.green(st.g_ok()),
        "failed" => st.red(st.g_fail()),
        _ => st.dim("·"),
    }
}

/// Le tableau des travaux.
async fn board_text(store: &Store, all: bool, st: Style) -> Result<String> {
    let list = store.oracle_work_list(all, 200).await.map_err(cli_err)?;
    let mut o = format!("\n{}\n", st.bold("Work"));
    if list.is_empty() {
        o.push_str(&format!(
            "  {}\n",
            st.dim(if all {
                "nothing delegated yet"
            } else {
                "nothing open (--all shows the closed work)"
            })
        ));
        return Ok(o);
    }
    for w in &list {
        let mut meta = vec![status_label(&w.status).to_owned()];
        if let Some(p) = &w.project {
            meta.push(p.clone());
        }
        if w.rounds > 1 {
            meta.push(format!("{} rounds", w.rounds));
        }
        if w.closed_at.is_some() {
            meta.push("closed".into());
        }
        o.push_str(&format!(
            "  {} {:>4}  {}  {}\n",
            status_mark(&w.status, st),
            format!("#{}", w.id),
            w.title,
            st.dim(&meta.join(" · ")),
        ));
        if let Some(r) = w.report.as_deref().filter(|r| !r.trim().is_empty()) {
            o.push_str(&format!(
                "         {}\n",
                st.dim(&truncate(&one_line(r), 84))
            ));
        }
    }
    Ok(o)
}

/// Un travail en entier.
fn show_text(w: &OracleWork, active: bool, st: Style) -> String {
    let mut o = format!(
        "{} #{} \"{}\"\n",
        status_mark(&w.status, st),
        w.id,
        st.bold(&w.title)
    );
    o.push_str(&format!(
        "status   {}{}\n",
        status_label(&w.status),
        if active { " (in this process)" } else { "" }
    ));
    o.push_str(&format!(
        "session  {}{}\n",
        w.session_id,
        if w.created { "" } else { " (resumed)" }
    ));
    if let Some(p) = &w.project {
        o.push_str(&format!("project  {p}\n"));
    }
    o.push_str(&format!("rounds   {}\n", w.rounds));
    o.push_str(&format!(
        "started  {} · updated {}\n",
        fmt_ms(w.created_at),
        fmt_ms(w.updated_at)
    ));
    if let Some(c) = w.closed_at {
        o.push_str(&format!("closed   {}\n", fmt_ms(c)));
    }
    match w.report.as_deref().filter(|r| !r.trim().is_empty()) {
        Some(r) => o.push_str(&format!("\n{r}\n")),
        None => o.push_str(&format!("\n{}\n", st.dim("no report yet"))),
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_ids_and_values() {
        assert_eq!(work_id("#12").unwrap(), 12);
        assert_eq!(work_id(" 3 ").unwrap(), 3);
        assert!(work_id("x").is_err());
        assert_eq!(setting_value("true"), Value::Bool(true));
        assert_eq!(setting_value("8"), Value::from(8u64));
        assert_eq!(setting_value("08:00"), Value::String("08:00".into()));
        assert_eq!(setting_value(""), Value::String(String::new()));
    }
}
