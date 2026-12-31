//! The commands of a conversation held on the server. Those that need the engine on this machine (`/diff`,
//! `/code`, `/doctor`…) are not here: the web page of the server has them.

use reqwest::Method;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use super::talk::Talk;
use crate::chat::{watch_ctrl_c, TurnEnd};
use crate::finder::{Finder, Found, Row};
use crate::input;
use crate::render::put;
use crate::repl::Flow;
use crate::term::{Input, Pick};
use crate::util::{fmt_ms, one_line, truncate};
use crate::Result;

/// The commands, in the order of `/help`; what they do is said by the ones of the local terminal.
const COMMANDS: [&str; 17] = [
    "new", "sessions", "resume", "fork", "title", "history", "undo", "clear", "quit", "plan",
    "yolo", "model", "effort", "compact", "usage", "status", "skills",
];
const SESSIONS_SHOWN: usize = 15;
const HISTORY_SHOWN: usize = 10;

pub async fn run(talk: &mut Talk) -> Result<()> {
    banner(talk);
    let mut skills = Vec::new();
    // The profile whose commands are known; `None`: nothing asked yet.
    let mut profile = None;
    let mut outputs: Vec<String> = Vec::new();
    let mut session = talk.id.clone();
    loop {
        talk.refresh();
        if session != talk.id {
            session = talk.id.clone();
            outputs.clear();
        }
        if profile.as_ref() != Some(&talk.info["profile_name"]) {
            profile = Some(talk.info["profile_name"].clone());
            skills = catalog(talk).await;
            let mut words: Vec<String> = COMMANDS.iter().map(|c| format!("/{c}")).collect();
            words.push("/help".into());
            words.extend(skills.iter().map(|(name, _)| name.clone()));
            words.extend(
                models(talk)
                    .await
                    .into_iter()
                    .map(|m| format!("/model {m}")),
            );
            talk.term.set_completions(words);
        }
        let line = match talk.term.read_line(&prompt(talk), true).await {
            Input::Line(l) => l,
            Input::Interrupted => {
                talk.say("(Ctrl-D or /quit to leave)");
                continue;
            }
            Input::Eof => {
                talk.say("");
                break;
            }
        };
        let text = line.trim();
        if text.is_empty() {
            continue;
        }
        if let Some(line) = text.strip_prefix('!') {
            match line.trim() {
                "" => talk.say("usage: !command (its output goes with your next message)"),
                line => outputs.push(input::run(&here(talk), line).await),
            }
            continue;
        }
        let mut send = text.to_owned();
        if input::is_command(text) {
            match command(talk, text, &skills).await {
                Ok(Flow::Continue) => continue,
                Ok(Flow::Quit) => break,
                Ok(Flow::Send(t)) => send = t,
                Err(e) => {
                    talk.say(&talk.style().yellow(&e.0));
                    continue;
                }
            }
        }
        let send = input::attach(&here(talk), talk.server.as_ref(), text, send).await;
        let send = input::with_outputs(send, &mut outputs);
        let cancel = CancellationToken::new();
        let watcher = tokio::spawn(watch_ctrl_c(cancel.clone()));
        let end = talk.send(&send, cancel).await;
        watcher.abort();
        match end {
            Ok(TurnEnd::Completed {
                usage: Some((i, o)),
            }) => talk.say(&format!("  [{i} in / {o} out tokens]")),
            Ok(_) => {}
            Err(e) => talk.say(&talk.style().red(&format!("error: {e}"))),
        }
    }
    let st = talk.style();
    talk.say(&format!(
        "{} {}",
        st.dim("resume with"),
        st.accent(&format!(
            "neo --server {} -r {}",
            talk.server.shown(),
            talk.id
        ))
    ));
    Ok(())
}

fn banner(talk: &Talk) {
    let st = talk.style();
    let model = talk.info["model"].as_str().unwrap_or_default();
    let text = crate::ui::banner(st, neo_server::VERSION, model, &talk.id);
    talk.say(text.trim_end());
    talk.say(&format!(
        " {} {} {}",
        st.dim("on"),
        st.accent(talk.server.host()),
        st.dim("· the agent works there; @files and !commands are from here")
    ));
}

/// The first name of the server before the sign: nobody should mistake where the agent acts.
fn prompt(talk: &Talk) -> String {
    let st = talk.style();
    let host = talk.server.host();
    let short = match host.parse::<std::net::IpAddr>() {
        Ok(_) => host,
        Err(_) => host.split('.').next().unwrap_or(host),
    };
    let plan = if talk.info["plan_mode"] == true {
        format!("{} ", st.yellow("plan"))
    } else {
        String::new()
    };
    format!("{} {plan}{} ", st.bold(short), st.accent(st.g_prompt()))
}

fn here(talk: &Talk) -> input::Here<'_> {
    input::Here {
        term: talk.term.as_ref(),
        err: &talk.err,
        quiet: talk.opts.quiet,
        st: talk.style(),
        // The keys of the providers are on the server.
        hidden: Vec::new(),
    }
}

/// The commands of the skills: `/name` and what it does.
async fn catalog(talk: &Talk) -> Vec<(String, String)> {
    let got = talk.ask("commands.catalog", json!({})).await;
    let got = got.unwrap_or_default();
    let pairs = got["pairs"].as_array().into_iter().flatten();
    pairs
        .filter_map(|p| Some((p[0].as_str()?.to_owned(), p[1].as_str()?.to_owned())))
        .collect()
}

/// The models of the server, the one in use among them even if it is the undeclared one of `llm:`; empty
/// when the server does not say.
pub async fn models(talk: &Talk) -> Vec<String> {
    let got = talk.server.api(Method::GET, "/api/model/options", None);
    let got = got.await.unwrap_or_default();
    let providers = got["providers"].as_array().into_iter().flatten();
    let mut names: Vec<String> = providers
        .flat_map(|p| p["model_details"].as_array().into_iter().flatten())
        .filter(|m| m["output"] == "chat")
        .filter_map(|m| m["alias"].as_str().map(str::to_owned))
        .collect();
    if let Some(now) = talk.info["model"].as_str() {
        if !names.is_empty() && !names.iter().any(|n| n == now) {
            names.insert(0, now.to_owned());
        }
    }
    names
}

async fn command(talk: &mut Talk, line: &str, skills: &[(String, String)]) -> Result<Flow> {
    let body = line.trim_start_matches('/');
    let (name, arg) = body.split_once(char::is_whitespace).unwrap_or((body, ""));
    let (name, arg) = (crate::repl::canonical(name), arg.trim());
    let st = talk.style();
    match name {
        "quit" => return Ok(Flow::Quit),
        "help" => help(talk),
        "clear" => put(&talk.err, "\x1b[2J\x1b[H"),
        "new" => {
            talk.renew(Some(arg).filter(|a| !a.is_empty())).await?;
            talk.say(&format!("new session {}", st.bold(&talk.id)));
        }
        "sessions" => {
            let n = arg.parse().unwrap_or(SESSIONS_SHOWN).clamp(1, 200);
            for s in talk.sessions().await?.iter().take(n) {
                let current = s["id"] == json!(talk.id);
                let mark = if current { st.g_head() } else { " " };
                let id = s["id"].as_str().unwrap_or_default();
                talk.say(&format!(
                    "{} {}  {}  {}",
                    st.accent(mark),
                    st.dim(id),
                    st.dim(&started(s)),
                    label(s)
                ));
            }
        }
        "resume" => {
            let spec = match arg {
                "" => match choose(talk).await? {
                    Some(id) => id,
                    None => return Ok(Flow::Continue),
                },
                id => id.to_owned(),
            };
            talk.resume(&spec).await?;
            let title = match talk.title.as_str() {
                "" => "untitled",
                t => t,
            };
            talk.say(&format!("resumed {} ({title})", talk.id));
            history(talk, 3).await?;
        }
        "fork" => {
            let made = talk.ask("session.branch", json!({"name": arg})).await?;
            let id = made["stored_session_id"].as_str().unwrap_or_default();
            let id = id.to_owned();
            talk.resume(&id).await?;
            talk.say(&format!("copied to {}", st.bold(&talk.id)));
        }
        "title" if arg.is_empty() => talk.say(&format!(
            "title: {}",
            Some(talk.title.as_str())
                .filter(|t| !t.is_empty())
                .unwrap_or("(none)")
        )),
        "title" => {
            talk.ask("session.title", json!({"title": arg})).await?;
            talk.title = arg.to_owned();
            talk.say("title updated");
        }
        "history" => {
            let n = arg.parse().unwrap_or(HISTORY_SHOWN).clamp(1, 200);
            history(talk, n).await?;
        }
        "undo" => {
            let gone = talk.ask("session.undo", json!({})).await?;
            talk.say(match gone["removed"].as_i64() {
                Some(1..) => "took back the last message and its answer",
                _ => "nothing to take back",
            });
        }
        "plan" => {
            let on = match arg {
                "on" | "" => arg == "on" || talk.info["plan_mode"] != true,
                "off" => false,
                _ => true,
            };
            talk.set("plan_mode", if on { "on" } else { "off" }).await?;
            talk.info["plan_mode"] = json!(on);
            talk.say(if on {
                "plan mode on: the agent reads and proposes, nothing is changed until you approve"
            } else {
                "plan mode off"
            });
            if !matches!(arg, "" | "on" | "off") {
                return Ok(Flow::Send(arg.to_owned()));
            }
        }
        "yolo" => {
            let on = talk.info["yolo"] != true;
            talk.set("yolo", if on { "1" } else { "0" }).await?;
            talk.info["yolo"] = json!(on);
            talk.say(&if on {
                st.yellow(&format!(
                    "yolo on: commands run on {} without asking",
                    talk.server.host()
                ))
            } else {
                "yolo off: commands ask again".to_owned()
            });
        }
        "model" => model(talk, arg).await?,
        "effort" if arg.is_empty() => talk.say(&format!(
            "effort: {}",
            st.accent(
                talk.info["reasoning_effort"]
                    .as_str()
                    .filter(|e| !e.is_empty())
                    .unwrap_or("auto")
            )
        )),
        "effort" => {
            let level = if arg == "auto" { "" } else { arg };
            talk.set("reasoning_effort", level).await?;
            talk.info["reasoning_effort"] = match level {
                "" => Value::Null,
                l => json!(l),
            };
            talk.say(&format!("effort: {}", st.accent(arg)));
        }
        "compact" => {
            talk.say(&st.dim("… compressing the context"));
            let done = talk
                .ask("session.compress", json!({"focus_topic": arg}))
                .await?;
            talk.say(match done["status"].as_str() {
                Some("compressed") => "context compressed",
                _ => done["message"].as_str().unwrap_or("nothing to compress"),
            });
        }
        "usage" => talk.say(&usage(&talk.info["usage"])),
        "status" => status(talk),
        "skills" if skills.is_empty() => talk.say("no skill or custom command in this profile"),
        "skills" => {
            for (name, text) in skills {
                let text = truncate(&one_line(text), 70);
                talk.say(&format!("  {} {text}", st.hot(&format!("{name:<24}"))));
            }
        }
        _ if skills.iter().any(|(s, _)| s[1..] == *name) => return Ok(Flow::Send(line.to_owned())),
        _ => {
            let known = crate::repl::describe(name).is_some();
            talk.say(
                crate::ui::warn(
                    st,
                    &if known {
                        format!("/{name} is not available with --server")
                    } else {
                        format!("unknown command /{name} (try {})", st.hot("/help"))
                    },
                )
                .trim_end(),
            );
        }
    }
    Ok(Flow::Continue)
}

fn help(talk: &Talk) {
    let st = talk.style();
    for name in COMMANDS {
        if let Some((args, text)) = crate::repl::describe(name) {
            let gap = 24usize.saturating_sub(name.len() + args.len() + 2).max(1);
            talk.say(&format!(
                "  {} {}{}{text}",
                st.hot(&format!("/{name}")),
                st.dim(args),
                " ".repeat(gap)
            ));
        }
    }
    for (what, text) in crate::repl::TYPED {
        talk.say(&format!("  {}{text}", st.hot(&format!("{what:<24}"))));
    }
}

fn label(s: &Value) -> String {
    let text = |k: &str| s[k].as_str().unwrap_or_default().to_owned();
    match text("title") {
        t if t.is_empty() => truncate(&one_line(&text("preview")), 50),
        t => t,
    }
}

fn started(s: &Value) -> String {
    fmt_ms((s["started_at"].as_f64().unwrap_or(0.0) * 1000.0) as i64)
}

async fn choose(talk: &Talk) -> Result<Option<String>> {
    let mut rows = talk.sessions().await?;
    rows.retain(|s| s["id"] != json!(talk.id));
    let shown = rows
        .iter()
        .map(|s| Row::new(label(s), started(s)))
        .collect();
    Ok(
        match talk
            .term
            .find(Finder::new(shown, 0, None), talk.style())
            .await
        {
            Found::Row(i) => rows[i]["id"].as_str().map(str::to_owned),
            Found::Unsupported => {
                talk.say("usage: /resume <session id or its first characters>");
                None
            }
            _ => None,
        },
    )
}

async fn history(talk: &Talk, n: usize) -> Result<()> {
    let st = talk.style();
    let rows = talk.messages().await?;
    let shown: Vec<&Value> = rows
        .iter()
        .filter(|m| m["display_kind"] != "hidden")
        .collect();
    for m in &shown[shown.len().saturating_sub(n)..] {
        let text = |k: &str| truncate(&one_line(m[k].as_str().unwrap_or_default()), 300);
        talk.say(&match m["role"].as_str() {
            Some("user") => format!("{} {}", st.accent("you>"), text("text")),
            Some("assistant") => format!("{} {}", st.hot("neo>"), text("text")),
            _ => st.dim(&format!("tool> {} {}", text("name"), text("context"))),
        });
    }
    Ok(())
}

async fn model(talk: &mut Talk, name: &str) -> Result<()> {
    let st = talk.style();
    let now = talk.info["model"].as_str().unwrap_or_default().to_owned();
    let names = models(talk).await;
    let name = if name.is_empty() {
        let at = names.iter().position(|n| *n == now).unwrap_or(0);
        match talk.term.select(&names, at, st).await {
            Pick::Chosen(i) => names[i].clone(),
            Pick::Cancelled => return Ok(()),
            Pick::Unsupported => {
                talk.say(&format!("model: {}", st.accent(&now)));
                talk.say(&format!("declared: {}", names.join(", ")));
                return Ok(());
            }
        }
    } else {
        name.to_owned()
    };
    talk.choose_model(&name, &names).await?;
    let now = talk.info["model"].as_str().unwrap_or_default();
    talk.say(&format!("model: {}", st.accent(now)));
    Ok(())
}

fn usage(u: &Value) -> String {
    let n = |k: &str| u[k].as_u64().unwrap_or(0);
    let mut s = format!(
        "{} in / {} out tokens over {} model calls",
        n("input"),
        n("output"),
        n("calls")
    );
    if let Some(share) = crate::talk::cached_share(n("input"), n("cache_read")) {
        s.push_str(&format!("; {share}% of the input read from the cache"));
    }
    if n("context_max") > 0 {
        s.push_str(&format!(
            "; context {} of {} tokens",
            n("context_used"),
            n("context_max")
        ));
    }
    s
}

fn status(talk: &Talk) {
    let st = talk.style();
    let i = &talk.info;
    let text = |k: &str| i[k].as_str().unwrap_or_default().to_owned();
    let modes: Vec<&str> = [("plan_mode", "plan"), ("yolo", "yolo"), ("fast", "fast")]
        .into_iter()
        .filter(|(k, _)| i[*k] == true)
        .map(|(_, n)| n)
        .collect();
    let rows = [
        ("server", talk.server.shown()),
        ("session", format!("{} {}", talk.id, talk.title)),
        ("profile", crate::talk::shown(&text("profile_name"))),
        ("model", text("model")),
        ("modes", modes.join(", ")),
        ("folder", text("cwd")),
        ("usage", usage(&i["usage"])),
    ];
    for (k, v) in rows.iter().filter(|(_, v)| !v.trim().is_empty()) {
        talk.say(&format!("{} {}", st.dim(&format!("{k:<9}")), v.trim_end()));
    }
}
