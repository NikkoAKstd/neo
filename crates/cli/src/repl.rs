//! Le REPL : une invite, des tours, et les commandes `/…`.

use std::sync::LazyLock;

use neo_core::fan_out;
use neo_core::llm::EFFORT_LADDER;
use neo_store::{MessageOrder, Role};

use crate::chat::{Chat, TurnEnd};
use crate::dial::{Dial, Dialed};
use crate::finder::{Found, Row};
use crate::input;
use crate::render::put;
use crate::talk;
use crate::term::Input;
use crate::util::{fmt_ms, one_line, truncate};
use crate::{cli_err, Result};

/// A built-in command: its name, its arguments, what it does.
type Command = (&'static str, &'static str, &'static str);

/// The built-in commands as `/help` shows them; those of the skills come on top.
const GROUPS: [(&str, &[Command]); 4] = [
    (
        "Conversation",
        &[
            ("new", "[agent]", "start another conversation"),
            ("sessions", "[n]", "the most recent conversations"),
            (
                "resume",
                "[id]",
                "go back to one; alone, choose from a list",
            ),
            (
                "fork",
                "[title]",
                "go on in a copy, the original stays as it is",
            ),
            ("title", "[text]", "show or change its title"),
            ("history", "[n]", "the last messages"),
            ("btw", "<question>", "ask on the side, nothing is kept"),
            ("undo", "", "take back the last message and its answer"),
            ("retry", "", "run a failed or interrupted turn again"),
            ("copy", "[n]", "copy the last answer to the clipboard"),
            (
                "export",
                "[file]",
                "write the conversation to a Markdown file",
            ),
            ("clear", "", "clear the screen"),
            ("quit", "", "leave (also Ctrl-D)"),
        ],
    ),
    (
        "Work",
        &[
            (
                "code",
                "",
                "work on a repository, GitHub or GitLab (/code help)",
            ),
            (
                "plan",
                "[on|off|request]",
                "read only, until you approve a plan",
            ),
            ("diff", "[file]", "what the agent changed in the files"),
            (
                "rollback",
                "[id]",
                "put a file back as it was before a change",
            ),
            ("review", "[what]", "have the changes reviewed"),
            ("init", "", "write an AGENTS.md for the folder"),
            ("yolo", "", "run commands without asking, or ask again"),
            ("permissions", "", "what the agent may do here"),
        ],
    ),
    (
        "Model and context",
        &[
            ("model", "[name]", "choose the model"),
            ("effort", "[level|auto]", "how long the model thinks"),
            ("fast", "[on|off]", "the provider's priority tier"),
            ("context", "", "what fills the context window"),
            ("compact", "[focus]", "summarise the old part to make room"),
            ("usage", "", "tokens and cost of the conversation"),
        ],
    ),
    (
        "neo",
        &[
            ("status", "", "session, model, modes, context, folder"),
            ("agents", "", "the agents and sub-agents"),
            ("skills", "", "the custom commands and those of the skills"),
            ("mcp", "", "the MCP servers and their state"),
            ("memory", "", "what neo remembers"),
            ("learn", "", "keep what matters from this conversation"),
            ("doctor", "", "check the installation"),
            ("help", "", "this list"),
        ],
    ),
];

/// The other names of a command, those of the other terminal agents among them.
const ALIASES: [(&str, &str); 21] = [
    ("h", "help"),
    ("?", "help"),
    ("exit", "quit"),
    ("q", "quit"),
    ("reset", "new"),
    ("continue", "resume"),
    ("branch", "fork"),
    ("rename", "title"),
    ("side", "btw"),
    ("rewind", "undo"),
    ("compress", "compact"),
    ("reasoning", "effort"),
    ("cost", "usage"),
    ("stats", "usage"),
    ("checkpoint", "rollback"),
    ("restore", "rollback"),
    ("allowed-tools", "permissions"),
    ("agent", "agents"),
    ("memories", "memory"),
    ("skill", "skills"),
    ("checkup", "doctor"),
];

/// The command of the fan-out mode; its name follows `neo_core::fan_out::NAME`.
static FAN_OUT: LazyLock<String> = LazyLock::new(fan_out::keyword);

/// Every command of a group, the fan-out mode after `/plan`.
fn in_group(group: &'static [Command]) -> Vec<Command> {
    let mut all = group.to_vec();
    if let Some(i) = all.iter().position(|c| c.0 == "plan") {
        let fan = (
            FAN_OUT.as_str(),
            "[on|off]",
            "split the work between several agents",
        );
        all.insert(i + 1, fan);
    }
    all
}

fn names() -> impl Iterator<Item = &'static str> {
    GROUPS.iter().flat_map(|(_, g)| in_group(g)).map(|c| c.0)
}

/// The arguments of a command and what it does, for another front end.
pub fn describe(name: &str) -> Option<(&'static str, &'static str)> {
    let mut all = GROUPS.iter().flat_map(|(_, g)| in_group(g));
    all.find(|c| c.0 == name).map(|c| (c.1, c.2))
}

/// The command `typed` names, by its own name or another.
pub(crate) fn canonical(typed: &str) -> &str {
    let alias = ALIASES.iter().find(|(a, _)| *a == typed);
    alias.map_or(typed, |(_, name)| name)
}

/// Ce que le REPL fait après une commande.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Flow {
    Continue,
    Quit,
    /// Le texte à envoyer au modèle à la place de la commande (commande de skill).
    Send(String),
}

const HISTORY_DEFAULT: u32 = 10;
const SESSIONS_SHOWN: u32 = 15;

/// Le REPL jusqu'à `/quit`, Ctrl-D ou la fin du flux.
pub async fn run(chat: &mut Chat) -> Result<()> {
    banner(chat);
    chat.term.set_completions(words(chat).await);
    // What `!command` wrote since the last message, and in which conversation.
    let mut outputs: Vec<String> = Vec::new();
    let mut session = chat.session.id.clone();
    loop {
        if session != chat.session.id {
            session = chat.session.id.clone();
            outputs.clear();
        }
        let line = match chat.term.read_line(&prompt(chat).await, true).await {
            Input::Line(l) => l,
            Input::Interrupted => {
                chat.note("(Ctrl-D or /quit to leave)");
                continue;
            }
            Input::Eof => {
                chat.note("");
                break;
            }
        };
        let text = line.trim();
        if text.is_empty() {
            continue;
        }
        if let Some(line) = text.strip_prefix('!') {
            match line.trim() {
                "" => chat.note("usage: !command (its output goes with your next message)"),
                line => outputs.push(input::run(&here(chat), line).await),
            }
            continue;
        }
        let send = if input::is_command(text) {
            match command(chat, text).await? {
                Flow::Continue => continue,
                Flow::Quit => break,
                Flow::Send(t) => t,
            }
        } else {
            text.to_owned()
        };
        let send = input::attach(&here(chat), chat.engine.as_ref(), text, send).await;
        let text = input::with_outputs(send, &mut outputs);
        match chat.send(&text).await? {
            TurnEnd::Completed {
                usage: Some((i, o)),
            } => {
                chat.note(&format!("  [{i} in / {o} out tokens]"));
            }
            TurnEnd::Completed { usage: None } | TurnEnd::Interrupted => {}
            // L'erreur est déjà affichée par le rendu ; la session reste utilisable.
            TurnEnd::Failed(_) => {
                let st = chat.style();
                chat.emit(&format!(
                    "  {} {}",
                    st.hot("/retry"),
                    st.dim("runs it again")
                ));
            }
        }
    }
    bye(chat).await;
    Ok(())
}

/// The line of this conversation. The keys of the providers are not for `!command`.
fn here(chat: &Chat) -> input::Here<'_> {
    let config = &chat.engine.config;
    let keys = config
        .providers
        .values()
        .flat_map(|p| p.api_key_envs.iter().chain([&p.api_key_env]));
    input::Here {
        term: chat.term.as_ref(),
        err: &chat.err,
        quiet: chat.opts.quiet,
        st: chat.style(),
        hidden: keys.chain([&config.llm.api_key_env]).cloned().collect(),
    }
}

/// En partant : comment reprendre cette conversation (rien si elle est vide).
async fn bye(chat: &Chat) {
    let used = chat
        .engine
        .store()
        .last_messages(&chat.session.id, 1)
        .await
        .is_ok_and(|(rows, _)| !rows.is_empty());
    if used {
        let st = chat.style();
        chat.emit(&format!(
            "{} {}",
            st.dim("resume with"),
            st.accent(&format!("neo -r {}", chat.session.id.0))
        ));
    }
}

/// Ce que Tab complète : les commandes, les modèles déclarés, les commandes de skills.
async fn words(chat: &Chat) -> Vec<String> {
    let mut w: Vec<String> = names().map(|n| format!("/{n}")).collect();
    w.extend(crate::code::VERBS.iter().map(|(v, _)| format!("/code {v}")));
    w.extend(
        chat.engine
            .config
            .effective_models()
            .into_keys()
            .map(|m| format!("/model {m}")),
    );
    let more = chat.more_commands().await;
    w.extend(more.into_iter().map(|c| format!("/{}", c.slug)));
    w
}

/// La commande que `/typed` voulait sans doute dire : même début, ou une faute de frappe.
fn suggest(typed: &str) -> Option<&'static str> {
    if typed.is_empty() {
        return None;
    }
    names()
        .find(|n| n.starts_with(typed))
        .or_else(|| names().find(|n| typed.len() > 2 && one_slip(typed, n)))
}

/// Une lettre de trop, de moins, changée, ou deux voisines inversées.
fn one_slip(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let head = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let (ra, rb) = (&a[head..], &b[head..]);
    let skip = |r: &[char], n: usize| r.get(n..).map(<[char]>::to_vec);
    skip(ra, 1).as_deref() == Some(rb)
        || skip(rb, 1).as_deref() == Some(ra)
        || (!ra.is_empty() && !rb.is_empty() && ra[1..] == rb[1..])
        || (ra.len() > 1 && rb.len() > 1 && ra[0] == rb[1] && ra[1] == rb[0] && ra[2..] == rb[2..])
}

/// L'invite : un chevron or (ASCII si besoin), précédé du dépôt et de la branche d'une session de code, puis
/// du nom du mode de dispersion quand il est actif.
async fn prompt(chat: &Chat) -> String {
    let st = crate::ui::Style::new(chat.opts.color);
    let mode = if fan_out_on(chat).await {
        format!("{} ", st.green(&FAN_OUT))
    } else {
        String::new()
    };
    let code = match crate::code::current(chat).await {
        Some(c) => format!(
            "{} {} ",
            st.bold(crate::code::short(&c.repo)),
            st.dim(&c.work_branch)
        ),
        None => String::new(),
    };
    format!("{code}{mode}{} ", st.accent(st.g_prompt()))
}

pub(crate) async fn fan_out_on(chat: &Chat) -> bool {
    let on = chat.engine.store().session_fan_out(&chat.session.id).await;
    on.unwrap_or(false) && chat.engine.state.sessions.fan_out().is_some()
}

fn banner(chat: &Chat) {
    if chat.opts.quiet {
        return;
    }
    let s = &chat.session;
    let text = crate::ui::banner(
        crate::ui::Style::new(chat.opts.color),
        neo_server::VERSION,
        &s.model,
        &s.id.0,
    );
    chat.note(text.trim_end());
    crate::local::warn(chat);
}

/// Exécute une commande `/…`. Chaque commande a son futur sur le tas : ensemble, ils débordaient la pile.
pub async fn command(chat: &mut Chat, line: &str) -> Result<Flow> {
    let body = line.trim_start_matches('/');
    let (name, rest) = match body.split_once(char::is_whitespace) {
        Some((n, r)) => (n, r.trim()),
        None => (body, ""),
    };
    if let Some(text) = talk::request(name, rest) {
        // A command or a skill called `review` or `init` was chosen by the person: it comes first.
        let own = chat.expand(line).await;
        return Ok(Flow::Send(own.map_or(text, |_| line.to_owned())));
    }
    match canonical(name) {
        "help" => help(chat),
        "quit" => return Ok(Flow::Quit),
        "new" => Box::pin(new(chat, rest)).await?,
        "clear" => {
            if chat.opts.color && chat.term.interactive() {
                chat.term.say("\x1b[2J\x1b[3J\x1b[H");
            }
            chat.emit(
                &chat
                    .style()
                    .dim("the conversation goes on; /new starts another"),
            );
        }
        "fork" => Box::pin(talk::fork(chat, rest)).await?,
        "btw" => Box::pin(talk::btw(chat, rest)).await,
        "undo" => Box::pin(talk::undo(chat)).await?,
        "copy" => Box::pin(talk::copy(chat, rest)).await?,
        "export" => Box::pin(talk::export(chat, rest)).await?,
        "compact" => Box::pin(talk::compact(chat, rest)).await,
        "context" => Box::pin(talk::context(chat)).await,
        "status" => {
            let fan = fan_out_on(chat).await;
            Box::pin(talk::status(chat, fan)).await?;
        }
        "permissions" => talk::permissions(chat),
        "diff" if crate::code::current(chat).await.is_some() => {
            let rest = format!("diff {rest}");
            Box::pin(crate::code::command(chat, rest.trim())).await?;
        }
        "diff" => Box::pin(talk::diff(chat, rest)).await,
        "rollback" => Box::pin(talk::rollback(chat, rest)).await,
        "fast" => Box::pin(talk::fast(chat, rest)).await?,
        "agents" => talk::agents(chat)?,
        "mcp" => Box::pin(talk::mcp(chat)).await,
        "memory" => talk::memory(chat),
        "learn" => Box::pin(talk::learn(chat)).await,
        "doctor" => {
            Box::pin(crate::backup::doctor_in(
                &chat.engine.home,
                chat.err.clone(),
            ))
            .await?;
        }
        "sessions" => Box::pin(sessions(chat, rest)).await?,
        "resume" => Box::pin(resume(chat, rest)).await?,
        "history" => Box::pin(history(chat, rest)).await?,
        "title" => Box::pin(title(chat, rest)).await?,
        "model" => Box::pin(model(chat, rest)).await?,
        "effort" => Box::pin(effort(chat, rest)).await?,
        "code" if rest.split_whitespace().next() == Some("review") => {
            let arg = rest["review".len()..].trim();
            if let Some(ask) = Box::pin(crate::code::review(chat, arg)).await? {
                return Ok(Flow::Send(ask));
            }
        }
        "code" => Box::pin(crate::code::command(chat, rest)).await?,
        n if n == *FAN_OUT => Box::pin(fan_out_mode(chat, rest)).await?,
        "yolo" => {
            let on = !chat.opts.yolo;
            if chat.set_yolo(on) {
                chat.note(if on {
                    "yolo on: commands run without asking (the hard floor still applies)"
                } else {
                    "yolo off"
                });
            } else {
                chat.note("yolo: too many sessions in yolo, nothing changed");
            }
        }
        "plan" => {
            let on = match rest {
                "" => !chat.plan_on(),
                "on" | "1" => true,
                "off" | "0" => false,
                // `/plan <request>`: the mode, and the first message with it.
                request => {
                    chat.set_plan(true);
                    return Ok(Flow::Send(request.to_owned()));
                }
            };
            chat.set_plan(on);
            chat.note(if on {
                "plan mode on: read-only tools; the agent will submit a plan for your approval"
            } else {
                "plan mode off"
            });
        }
        "retry" => match crate::cmd::retry_text(chat).await {
            Ok(t) => return Ok(Flow::Send(t)),
            Err(e) => chat.note(&format!("{e}")),
        },
        "usage" => Box::pin(talk::usage(chat)).await?,
        "skills" => skills(chat).await,
        _ => {
            // Une commande personnalisée ou de skill (`/nom [arguments]`) part au modèle ; sinon inconnue.
            if chat.expand(line).await.is_some() {
                return Ok(Flow::Send(line.to_owned()));
            }
            let st = chat.style();
            let instead = suggest(name).unwrap_or("help");
            chat.emit(
                crate::ui::warn(
                    st,
                    &format!(
                        "unknown command /{name} (try {})",
                        st.hot(&format!("/{instead}"))
                    ),
                )
                .trim_end(),
            );
        }
    }
    Ok(Flow::Continue)
}

/// What a message can hold besides words; `/help` ends with them.
pub const TYPED: [(&str, &str); 3] = [
    (
        "@file",
        "put a file in the message (Tab finds it; @file:10-20)",
    ),
    ("@image.png", "attach an image, or drop it on the terminal"),
    ("!command", "run it yourself; the agent sees what it wrote"),
];

fn help(chat: &Chat) {
    let st = chat.style();
    let mut s = String::new();
    for (title, group) in &GROUPS {
        s.push_str(&format!("{}\n", st.accent(title)));
        for (name, args, text) in in_group(group) {
            // The arguments are dimmer than the name; the text starts in one column.
            let gap = 24usize.saturating_sub(name.len() + args.len() + 2).max(1);
            s.push_str(&format!(
                "  {} {}{}{}\n",
                st.hot(&format!("/{name}")),
                st.dim(args),
                " ".repeat(gap),
                text
            ));
        }
    }
    s.push_str(&format!("{}\n", st.accent("In a message")));
    for (what, text) in TYPED {
        s.push_str(&format!("  {}{text}\n", st.hot(&format!("{what:<24}"))));
    }
    put(&chat.err, &s);
}

/// `/new [agent]`: another conversation, with another agent when one is named.
async fn new(chat: &mut Chat, agent: &str) -> Result<()> {
    let before = chat.opts.profile.clone();
    if !agent.is_empty() {
        if !chat.engine.state.sessions.profiles.exists(agent) {
            chat.note(&format!("no agent is called {agent} (/agents lists them)"));
            return Ok(());
        }
        chat.opts.profile = Some(agent.to_owned());
    }
    if let Err(e) = chat.new_session().await {
        chat.opts.profile = before;
        crate::code::say_fail(chat, &e.0);
        return Ok(());
    }
    let st = chat.style();
    let with = match agent {
        "" => String::new(),
        a => format!(" with {}", st.accent(a)),
    };
    crate::code::say_ok(
        chat,
        &format!("new session {}{with}", st.bold(&chat.session.id.0)),
    );
    Ok(())
}

/// The conversations with at least a message, the last used first.
async fn recent(chat: &Chat, limit: u32) -> Result<Vec<neo_store::SessionSummary>> {
    let page = chat
        .engine
        .store()
        .session_page_filtered(
            neo_store::SessionQuery {
                limit,
                offset: 0,
                min_messages: 1,
                archived: neo_store::ArchivedFilter::Exclude,
                order: neo_store::SessionOrder::Recent,
            },
            &neo_store::SourceFilter {
                include: Vec::new(),
                exclude: crate::engine::background_sources(),
                owner: None,
            },
        )
        .await
        .map_err(cli_err)?;
    Ok(page.rows)
}

/// Its title, else how it starts.
fn label(s: &neo_store::SessionSummary) -> String {
    s.title
        .clone()
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| truncate(&one_line(&s.preview), 50))
}

async fn sessions(chat: &Chat, arg: &str) -> Result<()> {
    let limit = arg.parse::<u32>().unwrap_or(SESSIONS_SHOWN).clamp(1, 200);
    let rows = recent(chat, limit).await?;
    if rows.is_empty() {
        chat.note("no session yet");
    }
    for s in &rows {
        let st = chat.style();
        let current = s.id == chat.session.id;
        let mark = if current {
            st.accent(st.g_head())
        } else {
            " ".into()
        };
        let title = label(s);
        put(
            &chat.err,
            &format!(
                "{mark} {}  {}  {}\n",
                st.dim(&s.id.0),
                st.dim(&fmt_ms(s.updated_at)),
                if current { st.bold(&title) } else { title }
            ),
        );
    }
    Ok(())
}

async fn resume(chat: &mut Chat, spec: &str) -> Result<()> {
    let chosen;
    let spec = if spec.is_empty() {
        let mut rows = recent(chat, 100).await?;
        rows.retain(|s| s.id != chat.session.id);
        if rows.is_empty() || !chat.term.interactive() {
            chat.note("usage: /resume <session id or its first characters> (/sessions lists them)");
            return Ok(());
        }
        let shown = rows
            .iter()
            .map(|s| Row::new(label(s), fmt_ms(s.updated_at)))
            .collect();
        match crate::code::pick(chat, shown, 0, None).await {
            Found::Row(i) => chosen = rows.swap_remove(i).id.0,
            _ => return Ok(()),
        }
        &chosen
    } else {
        spec
    };
    match chat.engine.resolve_session(spec).await {
        Ok(rec) => {
            chat.switch_to(rec);
            chat.note(&format!(
                "resumed {} ({})",
                chat.session.id.0,
                chat.session.title.as_deref().unwrap_or("untitled")
            ));
            history(chat, "3").await?;
        }
        Err(e) => chat.note(&format!("{e}")),
    }
    Ok(())
}

async fn history(chat: &Chat, arg: &str) -> Result<()> {
    let n = arg.parse::<u32>().unwrap_or(HISTORY_DEFAULT).clamp(1, 200);
    let page = chat
        .engine
        .store()
        .messages_page(&chat.session.id, n, 0, MessageOrder::Latest)
        .await
        .map_err(cli_err)?;
    for m in page.rows.iter().filter(|m| m.display_kind.is_none()) {
        let (who, body) = match m.role {
            Role::User => ("you", one_line(&m.content)),
            Role::Assistant if m.content.trim().is_empty() => ("neo", "[tool calls]".into()),
            Role::Assistant => ("neo", one_line(&m.content)),
            Role::Tool => ("tool", one_line(&m.content)),
            Role::System => continue,
        };
        let st = chat.style();
        let (tag, text) = match m.role {
            Role::User => (st.accent(&format!("{who}>")), truncate(&body, 300)),
            Role::Assistant => (st.hot(&format!("{who}>")), truncate(&body, 300)),
            _ => (st.dim(&format!("{who}>")), st.dim(&truncate(&body, 300))),
        };
        put(&chat.err, &format!("{tag} {text}\n"));
    }
    Ok(())
}

async fn title(chat: &mut Chat, text: &str) -> Result<()> {
    if text.is_empty() {
        chat.note(&format!(
            "title: {}",
            chat.session.title.as_deref().unwrap_or("(none)")
        ));
        return Ok(());
    }
    match chat.engine.store().set_title(&chat.session.id, text).await {
        Ok(()) => {
            chat.session.title = Some(text.to_owned());
            chat.note("title updated");
        }
        Err(e) => chat.note(&format!("title refused: {e}")),
    }
    Ok(())
}

async fn model(chat: &mut Chat, name: &str) -> Result<()> {
    let picked = match name {
        "" => talk::choose_model(chat).await,
        _ => None,
    };
    let name = match &picked {
        Some(None) => return Ok(()),
        Some(Some(n)) => n.as_str(),
        None => name,
    };
    if name.is_empty() {
        let st = chat.style();
        chat.emit(&format!(
            "{} {}",
            st.dim("model:"),
            st.accent(&chat.session.model)
        ));
        let declared: Vec<String> = chat
            .engine
            .config
            .effective_models()
            .into_keys()
            .map(|n| {
                if n == chat.session.model {
                    st.accent(&n)
                } else {
                    n
                }
            })
            .collect();
        chat.emit(&format!("{} {}", st.dim("declared:"), declared.join(", ")));
        return Ok(());
    }
    match chat
        .engine
        .validate_model(name, Some(&chat.session.profile))
    {
        Ok(resolved) => {
            chat.engine
                .store()
                .set_session_model(&chat.session.id, &resolved)
                .await
                .map_err(cli_err)?;
            chat.session.model = resolved.clone();
            let st = chat.style();
            chat.emit(crate::ui::ok(st, &format!("model: {}", st.accent(&resolved))).trim_end());
        }
        Err(e) => chat.note(&format!("{e}")),
    }
    Ok(())
}

/// `/effort`: the selector, or the level given.
async fn effort(chat: &mut Chat, arg: &str) -> Result<()> {
    let scale = chat
        .engine
        .state
        .models
        .effort_scale(&chat.session.model)
        .await;
    let levels = match &scale.levels {
        Some(l) if l.is_empty() => {
            chat.note(&format!(
                "{} does not reason: no effort to set",
                chat.session.model
            ));
            return Ok(());
        }
        Some(l) => l.clone(),
        None => ["low", "medium", "high"].map(String::from).to_vec(),
    };
    let store = chat.engine.store().clone();
    let id = chat.session.id.clone();
    let now = store.session_reasoning_effort(&id).await.map_err(cli_err)?;
    let st = chat.style();
    if !arg.is_empty() {
        let level = (!matches!(arg, "auto" | "default")).then_some(arg);
        if level.is_some_and(|l| !EFFORT_LADDER.contains(&l)) {
            chat.note(&format!("usage: /effort [auto|{}]", levels.join("|")));
            return Ok(());
        }
        store
            .set_session_reasoning_effort(&id, level)
            .await
            .map_err(cli_err)?;
        let mut text = format!("effort: {}", st.accent(level.unwrap_or("auto")));
        if level.is_some_and(|l| scale.levels.is_some() && !levels.iter().any(|x| x == l)) {
            text.push_str(&st.dim(&format!(
                " ({} has no such level: its nearest one is used)",
                chat.session.model
            )));
        }
        chat.emit(crate::ui::ok(st, &text).trim_end());
        return Ok(());
    }
    let place = |l: &Option<String>| l.as_ref().and_then(|l| levels.iter().position(|x| x == l));
    let fan = match chat.engine.state.sessions.fan_out() {
        Some(_) => Some(fan_out_on(chat).await),
        None => None,
    };
    let dial = Dial {
        level: place(&now),
        auto: place(&scale.auto),
        levels: levels.clone(),
        fan,
    };
    match chat.term.dial(dial.clone(), st).await {
        Dialed::Set(d) => {
            let level = d.level.map(|i| levels[i].as_str());
            if d.level != dial.level {
                store
                    .set_session_reasoning_effort(&id, level)
                    .await
                    .map_err(cli_err)?;
            }
            let kept = if d.level == dial.level {
                now.as_deref()
            } else {
                level
            };
            let text = format!("effort: {}", st.accent(kept.unwrap_or("auto")));
            chat.emit(crate::ui::ok(st, &text).trim_end());
            if let Some(on) = d.fan.filter(|_| d.fan != dial.fan) {
                set_fan_out(chat, on).await?;
            }
        }
        Dialed::Cancelled => {}
        Dialed::Unsupported => {
            let auto = scale.auto.as_deref().unwrap_or("the model's own");
            chat.emit(&format!(
                "{} {}",
                st.dim("effort:"),
                match now.as_deref() {
                    Some(l) => st.accent(l),
                    None => format!("{} {}", st.accent("auto"), st.dim(&format!("({auto})"))),
                }
            ));
            chat.emit(&format!(
                "{} auto, {}",
                st.dim("levels:"),
                levels.join(", ")
            ));
        }
    }
    Ok(())
}

async fn fan_out_mode(chat: &mut Chat, arg: &str) -> Result<()> {
    if chat.engine.state.sessions.fan_out().is_none() {
        chat.note(&format!(
            "{} mode is not available: it needs tools (tools.enabled, or neo --tools local) and delegation.fan_out.enabled",
            fan_out::NAME
        ));
        return Ok(());
    }
    let on = match arg {
        "" => !fan_out_on(chat).await,
        "on" | "1" => true,
        "off" | "0" => false,
        _ => {
            chat.note(&format!("usage: /{} [on|off]", *FAN_OUT));
            return Ok(());
        }
    };
    if on {
        chat.term.shower(chat.style()).await;
    }
    set_fan_out(chat, on).await
}

async fn set_fan_out(chat: &Chat, on: bool) -> Result<()> {
    let id = &chat.session.id;
    chat.engine
        .store()
        .set_session_fan_out(id, on)
        .await
        .map_err(cli_err)?;
    chat.note(&if on {
        format!(
            "{} mode on: the agent can split the work between several agents and report only the synthesis",
            fan_out::NAME
        )
    } else {
        format!("{} mode off", fan_out::NAME)
    });
    Ok(())
}

async fn skills(chat: &Chat) {
    let cmds = chat.more_commands().await;
    if cmds.is_empty() {
        chat.note("no skill or custom command (write one in commands/<name>.md, see docs/cli/customize.md)");
    }
    for c in cmds {
        put(
            &chat.err,
            &format!(
                "  {} {}\n",
                chat.style()
                    .hot(&format!("/{:<24}", format!("{} {}", c.slug, c.hint))),
                chat.style().dim(&truncate(&one_line(&c.description), 80))
            ),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{canonical, names, suggest, ALIASES, FAN_OUT, GROUPS};

    #[test]
    fn a_mistyped_command_gets_its_neighbour() {
        assert_eq!(suggest("hist"), Some("history"));
        assert_eq!(suggest("modle"), Some("model"));
        assert_eq!(suggest("sesions"), Some("sessions"));
        assert_eq!(suggest("titlee"), Some("title"));
        assert_eq!(suggest("efort"), Some("effort"));
        assert_eq!(suggest(&FAN_OUT[..4]), Some(FAN_OUT.as_str()));
        assert_eq!(suggest("deploy"), None);
        assert_eq!(suggest(""), None);
    }

    #[test]
    fn every_name_leads_to_one_command_and_help_fits_eighty_columns() {
        let all: Vec<&str> = names().collect();
        for (i, n) in all.iter().enumerate() {
            assert!(!all[..i].contains(n), "/{n} twice");
            assert_eq!(canonical(n), *n, "an alias hides /{n}");
        }
        for (alias, name) in ALIASES {
            assert!(all.contains(&name), "/{alias} leads nowhere");
        }
        for (name, args, text) in GROUPS.iter().flat_map(|(_, g)| *g) {
            assert!(name.len() + args.len() + 2 < 24, "/{name} {args}");
            assert!(26 + text.chars().count() <= 80, "/{name}: {text}");
        }
    }
}
