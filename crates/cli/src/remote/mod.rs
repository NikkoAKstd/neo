//! `neo --server <address>`: the terminal of a neo that runs elsewhere. The conversation, the model and the
//! tools are on the server; only what is typed and drawn is here. Neither the engine, the database nor the
//! configuration of this machine is opened.

mod browser;
mod repl;
pub mod server;
mod talk;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use tokio_util::sync::CancellationToken;

use crate::args::ChatArgs;
use crate::chat::{watch_ctrl_c, TurnEnd};
use crate::json_out::InputFormat;
use crate::render::{put, Sink};
use crate::term::Terminal;
use crate::{CliError, Result};
use server::Server;
use talk::{Talk, Which};

/// Where the sign-ins are kept in the data folder (`browser`).
pub const SIGN_INS: &str = browser::FOLDER;

/// The options whose work is done by the engine, which is not here.
fn check(args: &ChatArgs) -> Result<()> {
    let refused = [
        (args.max_turns.is_some(), "--max-turns"),
        (args.max_tokens.is_some(), "--max-tokens"),
        (args.max_budget_usd.is_some(), "--max-budget-usd"),
        (args.json_schema.is_some(), "--json-schema"),
        (args.input_format != InputFormat::Text, "--input-format"),
        (args.retry, "--retry"),
    ];
    match refused.iter().find(|(on, _)| *on) {
        Some((_, name)) => Err(CliError(format!("{name} is not available with --server"))),
        None => Ok(()),
    }
}

/// The data folder of this machine, where a sign-in is kept; it may not exist.
pub(crate) fn home() -> Option<PathBuf> {
    neo_store::config::resolve_home(|k| std::env::var(k).ok()).ok()
}

/// `neo logout`: the server is not told, it has nothing to forget (the token ends by itself).
pub fn logout(address: &str, out: &Sink) -> Result<u8> {
    let base = server::address(address)?;
    let host = base.host_str().unwrap_or_default().to_owned();
    let there = match home() {
        Some(home) => browser::forget(&home, &base).map_err(crate::cli_err)?,
        None => false,
    };
    put(
        out,
        &if there {
            format!("Signed out of {host}.\n")
        } else {
            format!("No sign-in to {host} is kept here.\n")
        },
    );
    Ok(0)
}

/// One call to the server at `address`, without a conversation (`neo commit --server`).
pub async fn ask(
    address: &str,
    term: &Arc<dyn Terminal>,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value> {
    let server = Server::new(server::address(address)?, home(), term.clone())?;
    let (link, _frames) = server.open(false).await?;
    link.call(method, params).await.map_err(CliError::from)
}

pub async fn run(
    address: &str,
    args: &ChatArgs,
    term: Arc<dyn Terminal>,
    out: Sink,
    err: Sink,
) -> Result<u8> {
    check(args)?;
    let query = crate::cmd::query(args)?;
    let server = Server::new(server::address(address)?, home(), term.clone())?;
    let which = match (&args.resume, args.continue_last) {
        (Some(id), _) => Which::Resume(id.clone()),
        (None, true) => Which::Last,
        (None, false) => Which::New,
    };
    let opts = crate::cmd::chat_opts(args);
    let mut talk = Talk::open(server, which, term, out.clone(), err.clone(), opts).await?;
    let Some(q) = query else {
        repl::run(&mut talk).await?;
        return Ok(0);
    };
    let started = Instant::now();
    let cancel = CancellationToken::new();
    let watcher = tokio::spawn(watch_ctrl_c(cancel.clone()));
    let end = talk.send(&q, cancel).await;
    watcher.abort();
    let end = end?;
    if talk.opts.output.is_json() {
        let got = talk.last.take().unwrap_or_default();
        let subtype = match &end {
            TurnEnd::Completed { .. } => "success",
            TurnEnd::Interrupted => "interrupted",
            TurnEnd::Failed(_) => "error",
        };
        let ms = started.elapsed().as_millis();
        crate::json_out::put_line(
            &out,
            &crate::json_out::result_json(&talk.id, subtype, &got, ms, None),
        );
    } else if !args.quiet {
        put(&err, &format!("session: {}\n", talk.id));
    }
    Ok(end.exit_code())
}
