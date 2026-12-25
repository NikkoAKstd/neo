//! `neo computer share`: lends the screen, the mouse and the keyboard of this computer to one's own conversations on a
//! neo that runs elsewhere, until Ctrl-C. `neo computer check`: what would be lent.
//!
//! What may be seen and touched is decided here (`neo_desktop::lend`), not by the server; every order is written on the
//! terminal.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use neo_desktop::lend::{Lent, Order, Rules, Shown};
use neo_desktop::{Action, Screen};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::args::{ComputerAction, ComputerShareArgs};
use crate::remote::server::{address, Frame, Server};
use crate::render::{put, Sink};
use crate::term::Terminal;
use crate::ui::Style;
use crate::{CliError, Result};

/// How long an action under way is given to end when the person stops.
const LAST_ACTION: Duration = Duration::from_secs(3);

pub async fn run(action: ComputerAction, term: Arc<dyn Terminal>, out: Sink) -> Result<u8> {
    let screen = tokio::task::spawn_blocking(neo_desktop::own_screen)
        .await
        .map_err(crate::cli_err)?
        .map_err(CliError)?;
    match action {
        ComputerAction::Check { only } => {
            tokio::task::spawn_blocking(move || check(screen, only, &out))
                .await
                .map_err(crate::cli_err)?
        }
        ComputerAction::Share(args) => {
            let server = Server::new(address(&args.server)?, crate::remote::home(), term)?;
            let cancel = CancellationToken::new();
            let watcher = tokio::spawn(crate::chat::watch_ctrl_c(cancel.clone()));
            let end = share(&server, screen, &args, out, cancel).await;
            watcher.abort();
            end
        }
    }
}

fn check(screen: Box<dyn Screen>, only: Vec<String>, out: &Sink) -> Result<u8> {
    let st = Style::stdout();
    let mut lent = Lent::new(screen, Rules { only }, Arc::default());
    let shown = lent.follow(Order::Look).map_err(CliError)?;
    let mut text = format!(
        "The screen can be seen; the agent would get a picture of {} by {}.\n",
        shown.size.0, shown.size.1
    );
    let mut said = BTreeSet::new();
    for (w, refused) in lent.list().map_err(CliError)? {
        if w.app.is_empty() || !said.insert((w.app.clone(), refused)) {
            continue;
        }
        text.push_str(&match refused {
            None => format!("  {}      {}\n", st.accent("lent"), w.app),
            Some(why) => format!("  not lent  {}: {why}\n", w.app),
        });
    }
    put(out, &text);
    Ok(0)
}

/// The name of this computer, for the person who answers the cards.
fn name() -> String {
    let said = std::process::Command::new("hostname")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .or_else(|| std::fs::read_to_string("/proc/sys/kernel/hostname").ok())
        .unwrap_or_default();
    let short = said.trim().split('.').next().unwrap_or_default();
    if short.is_empty() {
        "computer".into()
    } else {
        short.to_owned()
    }
}

/// An order, in a few words. What is typed is only counted: a terminal keeps its text.
fn described(o: &Order) -> String {
    match o {
        Order::Look => "look at the screen".into(),
        Order::Wait { seconds } => format!("wait {seconds} s"),
        Order::Focus { app, .. } => format!("bring {app} to the front"),
        Order::Act { act, app } => {
            let what = match act {
                Action::Click { count: 1, .. } => "click".to_owned(),
                Action::Click { count, .. } => format!("click {count} times"),
                Action::Move { .. } => "move the mouse".into(),
                Action::Drag { .. } => "drag".into(),
                Action::Scroll { .. } => "scroll".into(),
                Action::Type { text } => format!("type {} characters", text.chars().count()),
                Action::Key { keys } => format!("press {keys}"),
            };
            format!("{what} in {app}")
        }
    }
}

fn answer(shown: Shown) -> Value {
    let mut v = json!(shown);
    v["image"] = json!(base64::engine::general_purpose::STANDARD.encode(&shown.jpeg));
    v
}

/// The first sentence of a refusal: the rest is for the model.
fn first(e: &str) -> &str {
    e.split(". ").next().unwrap_or(e).trim_end_matches('.')
}

struct Done {
    id: u64,
    said: String,
    result: std::result::Result<Value, String>,
}

/// Lends `screen` until `cancel`, or until the connection is lost.
pub async fn share(
    server: &Server,
    screen: Box<dyn Screen>,
    args: &ComputerShareArgs,
    out: Sink,
    cancel: CancellationToken,
) -> Result<u8> {
    let st = Style::stdout();
    let (link, mut frames) = server.open(false).await?;
    let link = Arc::new(link);
    let asked = json!({"name": args.name.clone().unwrap_or_else(name)});
    let got = link
        .call("computer.share", asked)
        .await
        .map_err(CliError::from)?;
    let what = if args.only.is_empty() {
        "Every window is lent, except password managers, system settings, terminals\nand neo's own page.".to_owned()
    } else {
        format!("Only this is lent: {}.", args.only.join(", "))
    };
    put(
        &out,
        &format!(
            "{} {:?} is shared with your conversations on {}.\n{what}\n\n  Each program asks for your agreement, in the conversation.\n  \
             Moving the mouse makes the agent wait.\n  {} stops everything.\n\n",
            st.accent("●"),
            got["name"].as_str().unwrap_or("computer"),
            server.host(),
            st.accent("Ctrl-C"),
        ),
    );
    let stop = Arc::new(AtomicBool::new(false));
    let rules = Rules {
        only: args.only.clone(),
    };
    let lent = Arc::new(Mutex::new(Lent::new(screen, rules, stop.clone())));
    // The last request the server gave up: those before it are not started any more.
    let given_up = Arc::new(AtomicU64::new(0));
    let (done, mut ended) = mpsc::unbounded_channel::<Done>();
    let mut under_way = 0usize;
    let end = loop {
        tokio::select! {
            _ = cancel.cancelled() => break Ok(0),
            Some(d) = ended.recv() => {
                under_way -= 1;
                let (params, note) = match d.result {
                    Ok(v) => {
                        let note = v["message"].as_str().map(|_| "not done: you were using the mouse".to_owned());
                        (json!({"id": d.id, "result": v}), note)
                    }
                    Err(e) => (json!({"id": d.id, "error": e}), Some(format!("refused: {}", first(&e)))),
                };
                let at = chrono::Local::now().format("%H:%M:%S");
                let note = note.map(|n| format!(" ({n})")).unwrap_or_default();
                put(&out, &format!("{}  {}{note}\n", st.dim(&at.to_string()), d.said));
                let link = link.clone();
                // Not awaited: the next order, or Ctrl-C, does not wait for it.
                tokio::spawn(async move { link.call("computer.reply", params).await });
            }
            frame = frames.recv() => match frame {
                Some(Frame::Event { kind, payload, .. }) if kind == "computer.request" => {
                    let id = payload["id"].as_u64().unwrap_or(0);
                    let (lent, stop, given_up, done) = (lent.clone(), stop.clone(), given_up.clone(), done.clone());
                    under_way += 1;
                    tokio::task::spawn_blocking(move || {
                        let (said, result) = match serde_json::from_value::<Order>(payload) {
                            Err(_) => (
                                "an order this neo does not know".to_owned(),
                                Err("this computer runs another version of neo: update it".to_owned()),
                            ),
                            Ok(order) => {
                                let said = described(&order);
                                let mut l = lent.lock().unwrap_or_else(|p| p.into_inner());
                                stop.store(false, Ordering::SeqCst);
                                let r = if id <= given_up.load(Ordering::SeqCst) {
                                    Err("stopped".to_owned())
                                } else {
                                    l.follow(order).map(answer)
                                };
                                (said, r)
                            }
                        };
                        let _ = done.send(Done { id, said, result });
                    });
                }
                Some(Frame::Event { kind, payload, .. }) if kind == "computer.stop" => {
                    given_up.store(payload["id"].as_u64().unwrap_or(0), Ordering::SeqCst);
                    stop.store(true, Ordering::SeqCst);
                }
                Some(Frame::Lost) | None => break Err(CliError(
                    "the connection to the server was lost: this computer is not shared any more".into(),
                )),
                Some(_) => {}
            }
        }
    };
    // A button that is down is released, a text that is being typed stops.
    given_up.store(u64::MAX, Ordering::SeqCst);
    stop.store(true, Ordering::SeqCst);
    let _ = tokio::time::timeout(LAST_ACTION, async {
        while under_way > 0 && ended.recv().await.is_some() {
            under_way -= 1;
        }
    })
    .await;
    if end.is_ok() {
        put(&out, "This computer is not shared any more.\n");
    }
    end
}
