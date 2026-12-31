//! The commands of the prompt that act on the conversation itself or tell where it stands: `/compact`,
//! `/context`, `/fork`, `/undo`, `/btw`, `/diff`, `/rollback`, `/export`, `/copy`, `/status`…

use std::io::Write as _;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use neo_server::extensions::mcp::ServerRow;
use neo_server::methods::Saved;
use neo_store::{MessageRecord, Role, SessionId};
use serde_json::Value;

use crate::chat::Chat;
use crate::code::{ask, busy, clean, paint_diff, pick, say_fail, say_ok, say_warn, DIFF_LINES};
use crate::finder::{Found, Row};
use crate::markdown::Markdown;
use crate::render::put;
use crate::term::Pick;
use crate::util::{one_line, truncate};
use crate::{cli_err, Result};

/// `/review`: what the agent is asked. A skill of the same name comes first.
const REVIEW: &str = "Review the changes of the working folder: what is not committed and, on a branch, what it adds \
to its base branch. Read the code around each change before judging it, and check who calls what changed. Report real \
problems only (bugs, security, lost data, broken callers, missing tests), the most serious first, each with its file \
and line, what goes wrong and how to fix it. Do not change any file. If nothing is wrong, say so. Answer in the \
language of this conversation, or of the project when there is none yet.";

/// `/init`: what the agent is asked. A skill of the same name comes first.
const INIT: &str = "Write an AGENTS.md at the root of the working folder, for the coding agents that will work here. \
Read the README, the manifests, the CI configuration and the main folders first. Keep what an agent could not guess: \
how to build, run and test (one test alone too), how the code is laid out, the conventions and the traps. Check that \
each command you give exists. Stay under a page. If AGENTS.md or CLAUDE.md is already there, improve it instead of \
starting over, and keep what people wrote. Write in the language of the project's documentation.";

/// Most bytes sent to the clipboard at once: terminals drop a longer sequence.
const CLIPBOARD_MAX: usize = 56 * 1024;
/// Width of the gauge of `/context`.
const GAUGE: usize = 40;
/// From this share of the context window on, `/context` suggests `/compact`.
const NEARLY_FULL: f64 = 70.0;

/// The request a command stands for (`/review security`), if it is one of those.
pub fn request(name: &str, rest: &str) -> Option<String> {
    let base = match name {
        "review" => REVIEW,
        "init" => INIT,
        _ => return None,
    };
    Some(if rest.is_empty() {
        base.to_owned()
    } else {
        format!("{base}\n\nThe person asks in particular: {rest}")
    })
}

/// `work`, with a line that says what is going on; Ctrl-C gives up (`None`).
async fn wait<T>(
    chat: &Chat,
    label: &str,
    work: impl std::future::Future<Output = T>,
) -> Option<T> {
    tokio::select! {
        out = busy(chat, label, work) => Some(out),
        _ = tokio::signal::ctrl_c() => {
            chat.note("interrupted");
            None
        }
    }
}

async fn messages(chat: &Chat) -> Result<Vec<MessageRecord>> {
    let store = chat.engine.store();
    store.load_messages(&chat.session.id).await.map_err(cli_err)
}

/// `950`, `12.4k`, `1.2M`.
fn count(n: u64) -> String {
    let (n, unit) = match n {
        0..=999 => return n.to_string(),
        1_000..=999_949 => (n as f64 / 1e3, "k"),
        _ => (n as f64 / 1e6, "M"),
    };
    let short = format!("{n:.1}");
    format!("{}{unit}", short.strip_suffix(".0").unwrap_or(&short))
}

/// `8s`, `12m`, `3h`, `2d`.
fn age(s: i64) -> String {
    match s.max(0) {
        s @ 0..=59 => format!("{s}s"),
        s @ 60..=3_599 => format!("{}m", s / 60),
        s @ 3_600..=86_399 => format!("{}h", s / 3_600),
        s => format!("{}d", s / 86_400),
    }
}

/// A text of several lines, without what would drive the terminal.
fn tame(text: &str) -> String {
    text.lines().map(clean).collect::<Vec<_>>().join("\n")
}

// ------------------------------------------------------------------ the conversation

pub async fn compact(chat: &Chat, focus: &str) {
    let layer = &chat.engine.state.sessions;
    let focus = (!focus.is_empty()).then_some(focus);
    let work = layer.compact(&chat.session.id.0, focus);
    match wait(chat, "summarising the conversation", work).await {
        None => {}
        Some(Err(e)) => say_fail(chat, &e),
        Some(Ok(v)) if v["status"] == "compressed" => {
            let s = &v["summary"];
            say_ok(
                chat,
                &format!(
                    "{} {}",
                    s["headline"].as_str().unwrap_or("compressed"),
                    chat.style()
                        .dim(&format!("({})", s["token_line"].as_str().unwrap_or("")))
                ),
            );
        }
        Some(Ok(v)) => say_warn(chat, v["message"].as_str().unwrap_or("nothing changed")),
    }
}

pub async fn undo(chat: &Chat) -> Result<()> {
    let rows = messages(chat).await?;
    let asked = rows
        .iter()
        .rev()
        .find(|m| m.role == Role::User && m.display_kind.as_deref() != Some("hidden"));
    let Some(asked) = asked else {
        chat.note("nothing to undo: no message yet");
        return Ok(());
    };
    let layer = &chat.engine.state.sessions;
    match layer.undo_turn(&chat.session.id.0).await {
        Ok(_) => {
            say_ok(
                chat,
                &format!(
                    "took back: {}",
                    truncate(&one_line(&clean(&asked.content)), 70)
                ),
            );
            chat.emit(
                &chat
                    .style()
                    .dim("    the files the agent changed stay as they are (/diff, /rollback)"),
            );
        }
        Err(e) => say_fail(chat, &e),
    }
    Ok(())
}

pub async fn fork(chat: &mut Chat, name: &str) -> Result<()> {
    let layer = chat.engine.state.sessions.clone();
    let from = chat.session.id.0.clone();
    let work = layer.branch_off(&from, Some(name));
    let made = match wait(chat, "copying the conversation", work).await {
        None => return Ok(()),
        Some(Err(e)) => {
            say_fail(chat, &e);
            return Ok(());
        }
        Some(Ok(v)) => v,
    };
    let id = SessionId(made["stored_session_id"].as_str().unwrap_or("").to_owned());
    let rec = chat.engine.store().get_session(&id).await;
    chat.switch_to(rec.map_err(cli_err)?);
    let st = chat.style();
    say_ok(
        chat,
        &format!(
            "copied to {} {}",
            st.bold(&chat.session.id.0),
            st.dim(&format!("(the original: /resume {from})"))
        ),
    );
    let files = &made["workspace"];
    if files["status"] != "forked" && layer.tools.is_some() {
        let why = files["reason"]
            .as_str()
            .unwrap_or("they could not be copied");
        chat.emit(&st.dim(&format!("    same files as the original: {why}")));
    }
    Ok(())
}

pub async fn btw(chat: &Chat, question: &str) {
    if question.is_empty() {
        chat.note("usage: /btw <question> (answered from the conversation, and left out of it)");
        return;
    }
    let layer = &chat.engine.state.sessions;
    let work = layer.side_answer(&chat.session.id.0, question);
    match wait(chat, "answering on the side", work).await {
        None => {}
        Some(Err(e)) => say_fail(chat, &e),
        Some(Ok(text)) => {
            let text = tame(text.trim());
            let shown = match chat.opts.markdown {
                Some(width) => {
                    let mut md = Markdown::new(chat.style(), width);
                    md.push(&text) + &md.finish()
                }
                None => text,
            };
            put(&chat.err, &format!("{}\n", shown.trim_end()));
            chat.emit(&chat.style().dim("  (not kept in the conversation)"));
        }
    }
}

/// The answers of the agent, the last first.
fn answers(rows: &[MessageRecord]) -> impl Iterator<Item = &str> {
    rows.iter()
        .rev()
        .filter(|m| m.role == Role::Assistant && m.display_kind.as_deref() != Some("hidden"))
        .map(|m| m.content.trim())
        .filter(|t| !t.is_empty())
}

pub async fn copy(chat: &Chat, arg: &str) -> Result<()> {
    let nth = match arg {
        "" => 1,
        n => match n.parse::<usize>() {
            Ok(n) if n > 0 => n,
            _ => {
                chat.note("usage: /copy [n] (1: the last answer, 2: the one before…)");
                return Ok(());
            }
        },
    };
    let rows = messages(chat).await?;
    let Some(text) = answers(&rows).nth(nth - 1) else {
        chat.note("no such answer to copy");
        return Ok(());
    };
    if !chat.term.interactive() {
        chat.note("/copy needs a terminal; /export writes the conversation to a file");
    } else if text.len() > CLIPBOARD_MAX {
        say_warn(
            chat,
            "too long for the clipboard of a terminal: use /export",
        );
    } else {
        // OSC 52: the terminal itself fills its clipboard, over SSH too.
        let data = base64::engine::general_purpose::STANDARD.encode(text);
        chat.term.say(&format!("\x1b]52;c;{data}\x07"));
        say_ok(
            chat,
            &format!(
                "{} characters sent to the clipboard {}",
                text.chars().count(),
                chat.style().dim("(if this terminal accepts OSC 52)")
            ),
        );
    }
    Ok(())
}

/// The conversation as Markdown: what the person and the agent said, and the tools by their names.
fn as_markdown(title: &str, about: &str, rows: &[MessageRecord]) -> String {
    let mut s = format!("# {title}\n\n{about}\n");
    let mut last = None;
    for m in rows
        .iter()
        .filter(|m| m.display_kind.as_deref() != Some("hidden"))
    {
        let who = match m.role {
            Role::User => "You",
            Role::Assistant => "neo",
            Role::System | Role::Tool => continue,
        };
        let calls: Vec<Value> = m
            .tool_calls_json
            .as_deref()
            .and_then(|j| serde_json::from_str(j).ok())
            .unwrap_or_default();
        let tools: Vec<String> = calls
            .iter()
            .filter_map(|c| c["function"]["name"].as_str().or(c["name"].as_str()))
            .map(|n| format!("`{n}`"))
            .collect();
        if m.content.trim().is_empty() && tools.is_empty() {
            continue;
        }
        if last != Some(who) {
            s.push_str(&format!("\n## {who}\n"));
            last = Some(who);
        }
        if !m.content.trim().is_empty() {
            s.push_str(&format!("\n{}\n", m.content.trim()));
        }
        if !tools.is_empty() {
            s.push_str(&format!("\n*Tools: {}*\n", tools.join(", ")));
        }
    }
    s
}

/// `~/x` in the home folder of the person; anything else as typed.
fn at_home(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => Path::new(&home).join(rest),
        _ => PathBuf::from(path),
    }
}

/// Writes a new file only its owner reads; never over another.
fn write_new(path: &Path, text: &str) -> std::io::Result<()> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(path)?.write_all(text.as_bytes())
}

pub async fn export(chat: &Chat, file: &str) -> Result<()> {
    let rows = messages(chat).await?;
    if answers(&rows).next().is_none() && !rows.iter().any(|m| m.role == Role::User) {
        chat.note("nothing to export yet");
        return Ok(());
    }
    let s = &chat.session;
    let path = match file {
        "" => PathBuf::from(format!("neo-{}.md", s.id.0)),
        f => at_home(f),
    };
    let text = as_markdown(
        s.title.as_deref().unwrap_or("Conversation"),
        &format!("Session `{}`, model `{}`.", s.id.0, s.model),
        &rows,
    );
    match write_new(&path, &text) {
        Ok(()) => say_ok(chat, &format!("written to {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => say_fail(
            chat,
            &format!("{} already exists: give another name", path.display()),
        ),
        Err(e) => say_fail(chat, &format!("{}: {e}", path.display())),
    }
    Ok(())
}

// -------------------------------------------------------------------------- the files

/// The files saved before the agent wrote them, or why there is none to show.
async fn saved(chat: &Chat) -> Option<Vec<Saved>> {
    let layer = &chat.engine.state.sessions;
    match layer.saved_files(&chat.session.id.0).await {
        Ok(Some(rows)) if rows.is_empty() => {
            chat.note("the agent has not written any file in this session");
            None
        }
        Ok(Some(rows)) => Some(rows),
        Ok(None) => {
            chat.note(if layer.local_tools.is_some() {
                "neo saves no copy of the files of this folder: look with !git diff"
            } else {
                "the files are not saved before the agent writes them: turn on tools.enabled and tools.checkpoints.enabled"
            });
            None
        }
        Err(e) => {
            say_fail(chat, &e);
            None
        }
    }
}

/// The first save of each file (its state before the agent touched it), in the order they were made.
fn first_saves(rows: &[Saved]) -> Vec<&Saved> {
    let mut first: Vec<&Saved> = Vec::new();
    for r in rows.iter().rev() {
        if !first.iter().any(|f| f.path == r.path) {
            first.push(r);
        }
    }
    first
}

/// `/diff [file]` outside of a code session: what the agent changed, file by file.
pub async fn diff(chat: &Chat, file: &str) {
    let Some(rows) = saved(chat).await else {
        return;
    };
    let files = first_saves(&rows);
    let files: Vec<&Saved> = files
        .into_iter()
        .filter(|f| file.is_empty() || f.path == file)
        .collect();
    if files.is_empty() {
        chat.note(&format!("the agent has not written {file}"));
        return;
    }
    let layer = &chat.engine.state.sessions;
    let mut room = DIFF_LINES;
    let mut changed = false;
    for f in &files {
        let text = match layer.saved_diff(&chat.session.id.0, &f.id).await {
            Ok(t) => t,
            Err(e) => {
                say_fail(chat, &format!("{}: {e}", f.path));
                continue;
            }
        };
        if text.trim().is_empty() {
            continue;
        }
        changed = true;
        put(&chat.err, &paint_diff(chat.style(), &text, room));
        let shown = text.lines().count();
        if shown > room {
            chat.note("cut here: /diff <file> shows one file");
            return;
        }
        room -= shown;
    }
    if !changed {
        chat.note("no change left");
    }
}

pub async fn rollback(chat: &Chat, id: &str) {
    let Some(rows) = saved(chat).await else {
        return;
    };
    let chosen = if id.is_empty() {
        let shown = rows
            .iter()
            .map(|r| {
                Row::new(
                    &r.path,
                    format!("{}, before {} {} ago", r.id, r.tool, age(r.age_s)),
                )
            })
            .collect();
        match pick(chat, shown, 0, None).await {
            Found::Row(i) => &rows[i],
            _ => return,
        }
    } else {
        match rows.iter().find(|r| r.id == id) {
            Some(r) => r,
            None => {
                chat.note(&format!("no save is called {id} (/rollback lists them)"));
                return;
            }
        }
    };
    let layer = &chat.engine.state.sessions;
    let sid = &chat.session.id.0;
    match layer.saved_diff(sid, &chosen.id).await {
        Ok(t) if t.trim().is_empty() => {
            chat.note(&format!("{} is already as it was then", chosen.path));
            return;
        }
        Ok(t) => {
            chat.emit(&chat.style().dim("changed since, and about to be undone:"));
            put(&chat.err, &paint_diff(chat.style(), &t, 60));
            if t.lines().count() > 60 {
                chat.note("(cut here: /diff shows all of it)");
            }
        }
        Err(e) => {
            say_fail(chat, &e);
            return;
        }
    }
    let label = format!("put {} back as it was? (y/N)", chosen.path);
    let yes = ask(chat, &label, "").await;
    if !yes.is_some_and(|a| matches!(a.to_lowercase().as_str(), "y" | "yes" | "o" | "oui")) {
        chat.note("nothing changed");
        return;
    }
    match layer.restore_saved(sid, chosen).await {
        Ok(()) => say_ok(
            chat,
            &format!(
                "{} is back {}",
                chosen.path,
                chat.style()
                    .dim("(its last state was saved: /rollback again)")
            ),
        ),
        Err(e) => say_fail(chat, &e),
    }
}

// ------------------------------------------------------------------------ where it stands

pub async fn context(chat: &Chat) {
    let layer = &chat.engine.state.sessions;
    let v = match layer.context_of(&chat.session.id.0).await {
        Ok(v) => v,
        Err(e) => return say_fail(chat, &e),
    };
    let st = chat.style();
    let n = |k: &str| v[k].as_u64().unwrap_or(0);
    let (used, max) = (n("context_used"), n("context_max").max(1));
    let percent = v["context_percent"].as_f64().unwrap_or(0.0);
    let lit = ((percent / 100.0 * GAUGE as f64).ceil() as usize).min(GAUGE);
    chat.emit(&format!(
        "{}{} {} / {} tokens {}",
        st.accent(&st.bar_full().repeat(lit)),
        st.dim(&st.bar_empty().repeat(GAUGE - lit)),
        st.bold(&count(used)),
        count(max),
        st.dim(&format!(
            "({percent:.0}%{})",
            if v["context_source"] == "estimated" {
                ", estimated"
            } else {
                ""
            }
        ))
    ));
    for c in v["categories"].as_array().into_iter().flatten() {
        chat.emit(&format!(
            "  {:<18} {:>7}",
            c["label"].as_str().unwrap_or(""),
            count(c["tokens"].as_u64().unwrap_or(0))
        ));
    }
    if percent >= NEARLY_FULL {
        chat.emit(&format!(
            "  {} {}",
            st.hot("/compact"),
            st.dim("summarises the old part and makes room")
        ));
    }
}

/// The percentage of `input` the provider read from its prompt cache; `None` when it reported none.
pub fn cached_share(input: u64, cached: u64) -> Option<u64> {
    (input > 0 && cached > 0).then(|| (cached.min(input) * 100 + input / 2) / input)
}

pub async fn usage(chat: &Chat) -> Result<()> {
    let store = chat.engine.store();
    let u = store.session_usage(&chat.session.id).await;
    let u = u.map_err(cli_err)?;
    let mut text = format!(
        "{} in / {} out tokens over {} model calls; last prompt {} tokens",
        u.input, u.output, u.calls, u.last_prompt
    );
    if let Some(share) = cached_share(u.input, u.cached) {
        text.push_str(&format!("; {share}% of the input read from the cache"));
    }
    if u.cost_nusd > 0 {
        text.push_str(&format!("; ${:.4} billed", u.cost_nusd as f64 / 1e9));
    } else if let Some(price) = chat.price(&chat.session.model) {
        let cost = price.usd(u.input, u.output, u.cached);
        text.push_str(&format!("; about ${cost:.4} at the prices of config.yaml"));
    }
    chat.note(&text);
    Ok(())
}

pub async fn status(chat: &Chat, fan_out: bool) -> Result<()> {
    let st = chat.style();
    let s = &chat.session;
    let (store, layer) = (chat.engine.store(), &chat.engine.state.sessions);
    let effort = store
        .session_reasoning_effort(&s.id)
        .await
        .map_err(cli_err)?;
    let fast = store.session_fast(&s.id).await.map_err(cli_err)?;
    let mut modes = vec![format!(
        "approvals {}",
        layer.policy_of(&s.id.0).approvals.mode.as_str()
    )];
    let flags = [
        (chat.plan_on(), "plan"),
        (layer.registry.yolo(&s.id.0), "yolo"),
        (fan_out, neo_core::fan_out::NAME),
        (fast, "fast"),
    ];
    modes.extend(
        flags
            .iter()
            .filter(|(on, _)| *on)
            .map(|(_, n)| (*n).to_owned()),
    );
    let context = layer.context_of(&s.id.0).await.ok().map_or_else(
        || "unknown".to_owned(),
        |v| {
            format!(
                "{} of {} tokens ({:.0}%)",
                count(v["context_used"].as_u64().unwrap_or(0)),
                count(v["context_max"].as_u64().unwrap_or(0)),
                v["context_percent"].as_f64().unwrap_or(0.0)
            )
        },
    );
    let code = crate::code::current(chat).await;
    let folder = match &code {
        Some(c) => format!("{} on {}", c.repo, c.work_branch),
        None => s.cwd.clone().unwrap_or_else(|| "its own workspace".into()),
    };
    let rows = [
        ("version", format!("neo {}", neo_server::VERSION)),
        ("session", s.id.0.clone()),
        ("title", s.title.clone().unwrap_or_else(|| "(none)".into())),
        ("agent", shown(&s.profile)),
        (
            "model",
            format!(
                "{}, effort {}",
                s.model,
                effort.as_deref().unwrap_or("auto")
            ),
        ),
        ("modes", modes.join(", ")),
        ("context", context),
        ("folder", folder),
        (
            "tools",
            match (&layer.tools, &layer.local_tools) {
                (Some(_), _) => "on",
                (None, Some(_)) => "on this machine, not isolated",
                (None, None) => "off",
            }
            .to_owned(),
        ),
        ("data", chat.engine.home.display().to_string()),
    ];
    for (k, v) in rows {
        chat.emit(&format!("  {} {}", st.dim(&format!("{k:<8}")), clean(&v)));
    }
    Ok(())
}

pub fn permissions(chat: &Chat) {
    let st = chat.style();
    let layer = &chat.engine.state.sessions;
    let sid = &chat.session.id.0;
    let p = layer.policy_of(sid);
    let line = |k: &str, v: &str| chat.emit(&format!("  {} {v}", st.dim(&format!("{k:<10}"))));
    let mode = p.approvals.mode.as_str();
    line(
        "approvals",
        &if layer.registry.yolo(sid) {
            format!("{mode}, {}", st.yellow("yolo: commands run without asking"))
        } else {
            mode.to_owned()
        },
    );
    let none = |l: Vec<String>| {
        if l.is_empty() {
            "none".to_owned()
        } else {
            clean(&l.join(", "))
        }
    };
    line(
        "allowed",
        &none(p.approvals.allow.iter().map(ToString::to_string).collect()),
    );
    line(
        "denied",
        &none(p.approvals.deny.iter().map(ToString::to_string).collect()),
    );
    let roots = p.roots.iter();
    line(
        "folders",
        &none(
            roots
                .map(|r| format!("{} ({})", r.name, r.mode.as_str()))
                .collect(),
        ),
    );
    line(
        "network",
        &if p.network.allow.is_empty() {
            p.network.mode.as_str().to_owned()
        } else {
            format!(
                "{}: {}",
                p.network.mode.as_str(),
                p.network.allow.join(", ")
            )
        },
    );
    chat.emit(&st.dim(
        "  the rules live in config.yaml (approvals, tools); /yolo and /plan change this session",
    ));
}

pub async fn mcp(chat: &Chat) {
    let Some(service) = chat.engine.state.mcp_service() else {
        chat.note("no MCP server (mcp_servers in config.yaml)");
        return;
    };
    let rows = service.rows().await;
    if rows.is_empty() {
        chat.note("no MCP server (mcp_servers in config.yaml)");
    }
    let st = chat.style();
    for r in &rows {
        chat.emit(&format!(
            "  {} {}",
            st.hot(&format!("{:<20}", clean(&r.name))),
            mcp_line(r)
        ));
        if let Some(e) = r.error.as_ref().or(r.last_error.as_ref()) {
            chat.emit(&st.dim(&format!("    {}", truncate(&one_line(&clean(e)), 100))));
        }
    }
}

fn mcp_line(r: &ServerRow) -> String {
    let kind = if r.http { "http" } else { "stdio" };
    let tools = match (r.enabled, r.offered) {
        (false, _) => String::new(),
        (true, 1) => ", 1 tool".to_owned(),
        (true, n) => format!(", {n} tools"),
    };
    let more = if r.on_demand { " loaded on demand" } else { "" };
    format!("{} ({kind}{tools}{more})", r.status.replace('_', " "))
}

pub fn memory(chat: &Chat) {
    use neo_extensions::memory::MemoryTarget;
    let store = chat.engine.state.sessions.extensions.as_ref();
    let Some(store) = store.and_then(|e| e.memory_for(&chat.session.profile)) else {
        chat.note("the memory is off");
        return;
    };
    let st = chat.style();
    for (target, what) in [
        (MemoryTarget::User, "About you"),
        (MemoryTarget::Memory, "Notes of the agent"),
    ] {
        if !store.limits().enabled(target) {
            continue;
        }
        match store.read_text(target) {
            Ok(text) => {
                let used = text.chars().count();
                let limit = store.limits().limit(target);
                chat.emit(&format!(
                    "{} {}",
                    st.accent(what),
                    st.dim(&format!(
                        "{}, {used} of {limit} characters",
                        target.file_name()
                    ))
                ));
                let text = tame(text.trim());
                chat.note(if text.is_empty() { "  (empty)" } else { &text });
            }
            Err(e) => say_fail(chat, &format!("{}: {}", target.file_name(), e.error)),
        }
    }
}

pub async fn learn(chat: &Chat) {
    let layer = &chat.engine.state.sessions;
    let work = layer.learn_from(&chat.session.id.0);
    let v = match wait(chat, "reading the conversation again", work).await {
        None => return,
        Some(Err(e)) => return say_fail(chat, &e),
        Some(Ok(v)) => v,
    };
    let list = |k: &str| v[k].as_array().cloned().unwrap_or_default();
    let (kept, skills, notes) = (list("remembered"), list("skills"), list("notes"));
    for n in &kept {
        let n = clean(n.as_str().unwrap_or_default());
        say_ok(
            chat,
            &format!("remembered: {}", truncate(&one_line(&n), 100)),
        );
    }
    for s in &skills {
        let name = clean(s["name"].as_str().unwrap_or_default());
        say_ok(
            chat,
            &format!("skill: {}", chat.style().hot(&format!("/{name}"))),
        );
    }
    for n in &notes {
        say_warn(chat, &clean(n.as_str().unwrap_or_default()));
    }
    if kept.is_empty() && skills.is_empty() && notes.is_empty() {
        chat.note("nothing new worth keeping");
    }
}

/// An agent's name as shown: the root profile is called `neo`.
pub(crate) fn shown(profile: &str) -> String {
    use neo_store::profile::{DEFAULT_PROFILE, DEFAULT_PROFILE_NAME};
    if profile == DEFAULT_PROFILE {
        DEFAULT_PROFILE_NAME.to_owned()
    } else {
        profile.to_owned()
    }
}

/// The agents to talk to (`/new <name>`), then the sub-agents defined for the delegations.
pub fn agents(chat: &Chat) -> Result<()> {
    let st = chat.style();
    chat.emit(&st.accent("Agents"));
    for p in chat.engine.state.sessions.profiles.list() {
        let mark = if p.name == chat.session.profile {
            st.accent(st.g_head())
        } else {
            " ".into()
        };
        let about = one_line(&clean(&p.meta.description));
        chat.emit(&format!(
            "{mark} {} {}",
            st.hot(&format!("{:<20}", shown(&p.name))),
            st.dim(&truncate(&about, 70))
        ));
    }
    chat.emit(&format!(
        "  {} {}",
        st.hot("/new <agent>"),
        st.dim("starts a conversation with one of them")
    ));
    chat.emit(&st.accent("Sub-agents"));
    crate::cmd::agents(&chat.engine.home, None, chat.err.clone()).map(|_| ())
}

pub async fn fast(chat: &Chat, arg: &str) -> Result<()> {
    let (store, id) = (chat.engine.store(), &chat.session.id);
    let on = match arg {
        "" => !store.session_fast(id).await.map_err(cli_err)?,
        "on" | "1" => true,
        "off" | "0" => false,
        _ => {
            chat.note("usage: /fast [on|off]");
            return Ok(());
        }
    };
    store.set_session_fast(id, on).await.map_err(cli_err)?;
    let models = chat.engine.config.effective_models();
    let has = models
        .get(&chat.session.model)
        .is_some_and(|m| m.fast_tier.is_some());
    chat.note(match (on, has) {
        (false, _) => "fast mode off",
        (true, true) => "fast mode on: the provider's priority tier, when it accepts it (often dearer)",
        (true, false) => {
            "fast mode on, but this model declares no fast tier (models.<name>.fast_tier): no effect"
        }
    });
    Ok(())
}

/// The model chosen in a menu; `None`: no menu here, or nothing chosen (`Some(None)`).
pub async fn choose_model(chat: &Chat) -> Option<Option<String>> {
    let names: Vec<String> = chat.engine.config.effective_models().into_keys().collect();
    let now = names.iter().position(|n| *n == chat.session.model);
    match chat
        .term
        .select(&names, now.unwrap_or(0), chat.style())
        .await
    {
        Pick::Chosen(i) => Some(Some(names[i].clone())),
        Pick::Cancelled => Some(None),
        Pick::Unsupported => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn save(id: &str, path: &str) -> Saved {
        Saved {
            id: id.into(),
            age_s: 5,
            tool: "write_file".into(),
            path: path.into(),
        }
    }

    #[test]
    fn numbers_and_ages_stay_short() {
        let shown: Vec<String> = [999, 12_400, 128_000, 999_950, 1_250_000]
            .map(count)
            .to_vec();
        assert_eq!(shown, ["999", "12.4k", "128k", "1M", "1.2M"]);
        let shown: Vec<String> = [-3, 59, 60, 7_200, 200_000].map(age).to_vec();
        assert_eq!(shown, ["0s", "59s", "1m", "2h", "2d"]);
    }

    #[test]
    fn a_diff_starts_from_the_first_save_of_each_file() {
        let rows = [save("c3", "a"), save("c2", "b"), save("c1", "a")];
        let first: Vec<&str> = first_saves(&rows).iter().map(|s| s.id.as_str()).collect();
        assert_eq!(first, ["c1", "c2"]);
    }

    #[test]
    fn an_export_never_overwrites_and_is_private() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x.md");
        write_new(&p, "one").unwrap();
        assert!(write_new(&p, "two").is_err());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "one");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn what_was_said_cannot_drive_the_terminal() {
        assert_eq!(tame("a\x1b]52;c;eA==\x07\nb"), "a]52;c;eA==\nb");
    }

    #[test]
    fn a_request_carries_what_the_person_adds() {
        assert!(request("review", "")
            .unwrap()
            .starts_with("Review the changes"));
        assert!(request("review", "security")
            .unwrap()
            .ends_with(": security"));
        assert!(request("reviews", "").is_none());
    }
}
