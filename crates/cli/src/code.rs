//! `/code`: the mode Code in the terminal. Three choices (repository, branch, environment), then a session
//! that works in a fresh clone; the commands under it push, open the pull request and end the session. The
//! engine is the server's own (`neo_server::code`): git and the token of the forge stay out of the agent's reach.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use neo_core::netpolicy::{NetMode, NetSettings};
use neo_server::code::forge::{shown, split, Forge, Repo};
use neo_server::code::{CodeMode, PullRequest};
use neo_store::{CodeEnvironment, CodeReview, CodeSession, SessionPatch};
use serde_json::Value;

use crate::chat::Chat;
use crate::finder::{Finder, Found, Row};
use crate::render::put;
use crate::term::Input;
use crate::ui::{fail, ok, step_header, warn};
use crate::util::{fmt_ms, one_line, truncate};
use crate::{cli_err, Result};

/// What follows `/code`, for the help and for Tab.
pub const VERBS: &[(&str, &str)] = &[
    (
        "new",
        "start another session: repository, branch, environment",
    ),
    ("status", "what changed, and what is not pushed yet"),
    ("diff", "[file] : the changes since the branch started"),
    (
        "push",
        "[message] : push; the message commits what is not committed",
    ),
    ("pr", "[--draft] [title] : push, then open the pull request"),
    (
        "watch",
        "[auto|off] : follow the pull request: neo-server wakes the agent on a failed check or a comment",
    ),
    (
        "review",
        "<address|owner/name#12> : draft comments on someone else's pull request",
    ),
    (
        "comments",
        "[rm <n>] : the draft of the review; nothing is sent yet",
    ),
    ("send", "send these comments, from your account"),
    ("fetch", "bring what others pushed"),
    ("list", "switch to another code session"),
    ("env", "[rm <name>] : list, or delete, the environments"),
    (
        "login",
        "[github|gitlab] : sign in (/code logout forgets it)",
    ),
    ("end", "end the session: its folder is destroyed"),
];

/// Files listed by `/code status`.
const FILES_SHOWN: usize = 20;
/// Lines of a `/code diff` before it is cut.
pub(crate) const DIFF_LINES: usize = 400;

/// The name of a repository without its owner.
pub fn short(repo: &str) -> &str {
    repo.rsplit('/').next().unwrap_or(repo)
}

/// The code session this chat is in, if it is one.
pub async fn current(chat: &Chat) -> Option<CodeSession> {
    let store = chat.engine.store();
    store.code_session(&chat.session.id.0).await.ok().flatten()
}

pub(crate) fn say_ok(chat: &Chat, text: &str) {
    chat.emit(ok(chat.style(), text).trim_end());
}
pub(crate) fn say_warn(chat: &Chat, text: &str) {
    chat.emit(warn(chat.style(), text).trim_end());
}
pub(crate) fn say_fail(chat: &Chat, text: &str) {
    chat.emit(fail(chat.style(), text).trim_end());
}

/// `/code …`
pub async fn command(chat: &mut Chat, rest: &str) -> Result<()> {
    let Some(code) = chat.engine.state.sessions.code.get().cloned() else {
        chat.note(
            "the mode Code is not available: it needs the tools (tools.enabled) and code.enabled",
        );
        return Ok(());
    };
    let (verb, arg) = match rest.split_once(char::is_whitespace) {
        Some((v, a)) => (v, a.trim()),
        None => (rest, ""),
    };
    let here = current(chat).await;
    // Boxed: these hold whole conversations and clones, too much for the stack of one thread.
    match (verb, &here) {
        ("", None) | ("new", _) => Box::pin(start(chat, &code, arg)).await,
        ("", Some(s)) | ("status", Some(s)) => status(chat, &code, s).await,
        ("diff", Some(s)) => diff(chat, &code, s, arg).await,
        ("push", Some(s)) => push(chat, &code, s, arg).await,
        ("pr", Some(s)) => Box::pin(pull_request(chat, &code, s, arg)).await,
        ("watch", Some(s)) => watch(chat, &code, s, arg).await,
        ("fetch", Some(s)) => {
            match busy(chat, "fetching", code.fetch(&s.session_id)).await {
                Ok(t) => say_ok(chat, &t),
                Err(e) => say_fail(chat, &e),
            }
            Ok(())
        }
        ("end", Some(s)) => Box::pin(end(chat, &code, s)).await,
        ("comments", Some(s)) => comments(chat, &code, s, arg).await,
        ("send", Some(s)) => send(chat, &code, s).await,
        (
            "status" | "diff" | "push" | "pr" | "watch" | "fetch" | "end" | "comments" | "send",
            None,
        ) => {
            chat.note(
                "this is not a code session: /code starts one, /code list shows the open ones",
            );
            Ok(())
        }
        ("list", _) => list(chat).await,
        ("env", _) => Box::pin(environments(chat, &code, arg)).await,
        ("login" | "logout", _) => {
            let forge = match (arg, Forge::parse(arg)) {
                (_, Some(f)) => f,
                ("", _) => match which(chat, verb, &Forge::ALL).await {
                    Some(f) => f,
                    None => return Ok(()),
                },
                _ => {
                    chat.note(&format!("/code {verb} github, or /code {verb} gitlab"));
                    return Ok(());
                }
            };
            if verb == "login" {
                return sign_in(chat, &code, forge).await.map(drop);
            }
            match code.sign_out(CodeMode::TERMINAL, forge) {
                Ok(true) => say_ok(chat, &format!("signed out of {}", forge.label())),
                Ok(false) => chat.note("no sign-in was made from this terminal"),
                Err(e) => say_fail(chat, &e),
            }
            Ok(())
        }
        // `/code owner/name [branch] [environment]`, `/code gitlab:group/name`: the choices already made are not asked.
        (v, _) if v.contains('/') => Box::pin(start(chat, &code, rest)).await,
        _ => {
            let st = chat.style();
            let mut s = format!(
                "{} {}\n",
                st.hot("/code [owner/name [branch]]"),
                st.dim(": start a session on a repository (GitLab: gitlab:group/name)")
            );
            for (v, d) in VERBS {
                s.push_str(&format!("  {} {}\n", st.hot(&format!("{v:<8}")), st.dim(d)));
            }
            put(&chat.err, &s);
            Ok(())
        }
    }
}

/// Waits for `work` with a line that says what is going on.
pub(crate) async fn busy<T>(
    chat: &Chat,
    label: &str,
    work: impl std::future::Future<Output = T>,
) -> T {
    let ticker = (chat.opts.color && chat.term.interactive() && !chat.opts.quiet).then(|| {
        let t = crate::status::Ticker::start();
        t.show(label);
        t
    });
    let out = work.await;
    drop(ticker);
    out
}

/// A line typed by the person; `None`: they gave up.
pub(crate) async fn ask(chat: &Chat, label: &str, default: &str) -> Option<String> {
    let st = chat.style();
    let hint = if default.is_empty() {
        String::new()
    } else {
        st.dim(&format!(" [{default}]"))
    };
    let prompt = format!("  {} {label}{hint} : ", st.accent("?"));
    match chat.term.read_line(&prompt, false).await {
        Input::Line(l) if l.trim().is_empty() => Some(default.to_owned()),
        Input::Line(l) => Some(l.trim().to_owned()),
        _ => None,
    }
}

/// Lets the person take one of `rows`; without an interactive terminal, by its number or its name.
pub(crate) async fn pick(
    chat: &Chat,
    rows: Vec<Row>,
    at: usize,
    free: Option<&'static str>,
) -> Found {
    let st = chat.style();
    match chat
        .term
        .find(Finder::new(rows.clone(), at, free), st)
        .await
    {
        Found::Unsupported => {}
        found => return found,
    }
    for (i, r) in rows.iter().enumerate() {
        chat.term.say(&format!(
            "  {} {}  {}\n",
            st.accent(&format!("{:>2})", i + 1)),
            r.label,
            st.dim(&truncate(&r.note, 60))
        ));
    }
    loop {
        let default = rows.get(at).map_or("", |r| r.label.as_str());
        let Some(typed) = ask(chat, "number or name", default).await else {
            return Found::Cancelled;
        };
        let number = typed.parse::<usize>().ok();
        let row = number
            .and_then(|n| n.checked_sub(1))
            .filter(|i| *i < rows.len())
            .or_else(|| {
                rows.iter()
                    .position(|r| r.label.eq_ignore_ascii_case(&typed))
            });
        match (row, free) {
            (Some(i), _) => return Found::Row(i),
            (None, Some(_)) if !typed.is_empty() => return Found::Text(typed),
            _ => chat.term.say(&fail(st, "nothing by that name")),
        }
    }
}

// ---------------------------------------------------------------------- the access to a forge

/// One of these forges, chosen by the person when there are several.
async fn which(chat: &Chat, verb: &str, among: &[Forge]) -> Option<Forge> {
    if let [one] = among {
        return Some(*one);
    }
    let rows = among.iter().map(|f| Row::new(f.label(), verb)).collect();
    match pick(chat, rows, 0, None).await {
        Found::Row(i) => among.get(i).copied(),
        _ => None,
    }
}

/// Is there an access to GitHub or GitLab? Offers to sign in when there is none.
async fn access(chat: &Chat, code: &Arc<CodeMode>) -> Result<bool> {
    let v = busy(chat, "checking your access", code.overview(None)).await;
    if let Some(e) = v["tools_refused"].as_str() {
        say_fail(chat, e);
        return Ok(false);
    }
    let forges = v["forges"].as_array().cloned().unwrap_or_default();
    // One that fails does not prevent working with the other.
    let mut failed = false;
    for e in forges.iter().filter_map(|f| f["error"].as_str()) {
        say_fail(chat, e);
        failed = true;
    }
    if forges
        .iter()
        .any(|f| f["access"].is_string() && f["error"].is_null())
    {
        return Ok(true);
    }
    if failed {
        return Ok(false);
    }
    let open: Vec<Forge> = forges
        .iter()
        .filter(|f| f["can_sign_in"] == true)
        .filter_map(|f| Forge::parse(f["forge"].as_str()?))
        .collect();
    if !open.is_empty() && chat.term.interactive() {
        return match which(chat, "sign in", &open).await {
            Some(f) => sign_in(chat, code, f).await,
            None => Ok(false),
        };
    }
    let names: Vec<&str> = forges
        .iter()
        .filter_map(|f| f["secret_names"][0].as_str())
        .collect();
    say_warn(
        chat,
        &format!(
            "no access to GitHub or GitLab: set the secret {}",
            names.join(" or ")
        ),
    );
    Ok(false)
}

/// The device flow: a code to type on the forge, in any browser.
async fn sign_in(chat: &Chat, code: &Arc<CodeMode>, forge: Forge) -> Result<bool> {
    let v = match code.sign_in(CodeMode::TERMINAL, forge).await {
        Ok(v) => v,
        Err(e) => {
            say_fail(chat, &e);
            return Ok(false);
        }
    };
    let st = chat.style();
    let of = |k: &str| v[k].as_str().unwrap_or_default().to_owned();
    chat.emit(&format!(
        "  open {} and type {}",
        st.accent(&of("url")),
        st.bold(&of("user_code"))
    ));
    let wait = async {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            match code.sign_in_poll(CodeMode::TERMINAL, forge).await {
                Ok(v) if v["done"] == true => {
                    return Ok(v["account"].as_str().unwrap_or_default().to_owned())
                }
                Ok(_) => {}
                Err(e) => return Err(e),
            }
        }
    };
    let label = format!("waiting for {} (Ctrl-C to give up)", forge.label());
    let done = busy(chat, &label, async {
        tokio::select! {
            r = wait => r,
            _ = tokio::signal::ctrl_c() => Err("given up".into()),
        }
    })
    .await;
    match done {
        Ok(account) => {
            say_ok(chat, &format!("signed in as {}", st.bold(&account)));
            Ok(true)
        }
        Err(e) => {
            say_fail(chat, &e);
            Ok(false)
        }
    }
}

// ---------------------------------------------------------------------- the three choices

#[derive(Default)]
struct Choice {
    repo: String,
    branch: String,
    /// `(id, name)`.
    environment: (String, String),
}

/// What a step ended on.
enum Step {
    Next,
    Back,
    /// It cannot go on; the reason is already said.
    Stop,
}

/// The profile of the sessions this chat opens.
fn profile(chat: &Chat) -> Result<String> {
    let layer = &chat.engine.state.sessions;
    let p = layer
        .choose_profile(chat.opts.profile.as_deref())
        .map_err(|e| crate::CliError(e.message.to_string()))?;
    Ok(p.name)
}

async fn start(chat: &mut Chat, code: &Arc<CodeMode>, given: &str) -> Result<()> {
    if !access(chat, code).await? {
        return Ok(());
    }
    let mut words = given.splitn(3, char::is_whitespace).map(str::trim);
    let mut next = || words.next().unwrap_or_default().to_owned();
    let mut c = Choice {
        repo: next(),
        branch: next(),
        ..Choice::default()
    };
    let environment = next();
    if !environment.is_empty() {
        let all = code.environments(&profile(chat)?).await;
        let all = all.map_err(crate::CliError)?;
        match all
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case(&environment))
        {
            Some(e) => c.environment = (e.id.clone(), e.name.clone()),
            None => say_warn(chat, &format!("no environment is called {environment}")),
        }
    }
    let mut step = [&c.repo, &c.branch, &c.environment.0]
        .iter()
        .position(|v| v.is_empty())
        .unwrap_or(3);
    let first = step;
    while step < 3 {
        let end = match step {
            0 => choose_repo(chat, code, &mut c).await?,
            1 => choose_branch(chat, code, &mut c).await?,
            _ => Box::pin(choose_environment(chat, code, &mut c)).await?,
        };
        match end {
            Step::Next => step += 1,
            Step::Back if step > first => step -= 1,
            Step::Back => {
                chat.note("nothing started");
                return Ok(());
            }
            Step::Stop => return Ok(()),
        }
    }
    Box::pin(open(chat, code, &c)).await
}

/// A choice made, kept on screen under its step.
fn chosen(chat: &Chat, name: &str) {
    say_ok(chat, &chat.style().bold(name));
}

async fn choose_repo(chat: &Chat, code: &Arc<CodeMode>, c: &mut Choice) -> Result<Step> {
    let st = chat.style();
    chat.term.say(&step_header(st, 1, 3, "Repository"));
    let mut query = String::new();
    loop {
        let list = match busy(chat, "listing repositories", code.repos(None, &query)).await {
            Ok(l) => l,
            Err(e) if query.is_empty() => {
                say_fail(chat, &e);
                return Ok(Step::Stop);
            }
            Err(e) => {
                say_fail(chat, &e);
                query.clear();
                continue;
            }
        };
        if list.is_empty() && !query.is_empty() {
            say_warn(
                chat,
                &format!("no repository is called {query} (or the token cannot see it)"),
            );
            query.clear();
            continue;
        }
        let row = |r: &Repo| {
            let note = one_line(&r.description);
            let kind = if r.private { "private" } else { "public" };
            Row::new(
                &r.name,
                match note.is_empty() {
                    true => kind.to_owned(),
                    false => format!("{kind}, {note}"),
                },
            )
        };
        // One exact answer to a name typed in full: no need to ask again.
        let found = match list.as_slice() {
            [one]
                if one.name.eq_ignore_ascii_case(&query)
                    || split(&one.name).1.eq_ignore_ascii_case(&query) =>
            {
                Found::Row(0)
            }
            _ => {
                let at = list.iter().position(|r| r.name == c.repo).unwrap_or(0);
                pick(chat, list.iter().map(row).collect(), at, Some("look up")).await
            }
        };
        match found {
            Found::Row(i) => {
                if c.repo != list[i].name {
                    c.repo = list[i].name.clone();
                    c.branch.clear();
                }
                chosen(chat, &c.repo);
                return Ok(Step::Next);
            }
            Found::Text(t) => query = t,
            Found::Cancelled | Found::Unsupported => return Ok(Step::Back),
        }
    }
}

async fn choose_branch(chat: &Chat, code: &Arc<CodeMode>, c: &mut Choice) -> Result<Step> {
    let st = chat.style();
    chat.term.say(&step_header(st, 2, 3, "Branch"));
    let mut query = String::new();
    loop {
        let work = code.branches(None, &c.repo, &query);
        let (list, default) = match busy(chat, "listing branches", work).await {
            Ok(l) => l,
            Err(e) => {
                say_fail(chat, &e);
                return Ok(Step::Stop);
            }
        };
        if list.is_empty() {
            let text = match query.is_empty() {
                true => format!(
                    "{} has no branch yet: push a first commit to it",
                    shown(&c.repo)
                ),
                false => format!("no branch starts with {query}"),
            };
            say_warn(chat, &text);
            if query.is_empty() {
                return Ok(Step::Stop);
            }
            query.clear();
            continue;
        }
        let row = |(name, protected): &(String, bool)| {
            let note = match (*name == default, *protected) {
                (true, _) => "default, the work goes to a new branch",
                (_, true) => "protected, the work goes to a new branch",
                _ => "the work goes to this branch",
            };
            Row::new(name, note)
        };
        let found = match list.as_slice() {
            [one] if one.0 == query => Found::Row(0),
            _ => {
                let at = list.iter().position(|b| b.0 == c.branch).unwrap_or(0);
                pick(chat, list.iter().map(row).collect(), at, Some("look up")).await
            }
        };
        match found {
            Found::Row(i) => {
                c.branch = list[i].0.clone();
                chosen(chat, &c.branch);
                return Ok(Step::Next);
            }
            Found::Text(t) => query = t,
            Found::Cancelled | Found::Unsupported => return Ok(Step::Back),
        }
    }
}

/// What an environment lets the commands do, in a few words.
fn about(e: &CodeEnvironment) -> String {
    let mut parts = vec![match e.network.mode {
        NetMode::Open => "network open".to_owned(),
        NetMode::Allowlist => format!("network: {}", e.network.allow.join(", ")),
        NetMode::Deny => "no network".to_owned(),
    }];
    match e.variables.len() {
        0 => {}
        1 => parts.push("1 variable".into()),
        n => parts.push(format!("{n} variables")),
    }
    match e.secrets.len() {
        0 => {}
        1 => parts.push("1 secret".into()),
        n => parts.push(format!("{n} secrets")),
    }
    if !e.setup.trim().is_empty() {
        parts.push("set-up script".into());
    }
    parts.join(", ")
}

async fn choose_environment(chat: &Chat, code: &Arc<CodeMode>, c: &mut Choice) -> Result<Step> {
    let st = chat.style();
    chat.term.say(&step_header(st, 3, 3, "Environment"));
    let profile = profile(chat)?;
    loop {
        let list = match code.environments(&profile).await {
            Ok(l) => l,
            Err(e) => {
                say_fail(chat, &e);
                return Ok(Step::Stop);
            }
        };
        let mut rows: Vec<Row> = list.iter().map(|e| Row::new(&e.name, about(e))).collect();
        rows.push(Row::new(
            NEW_ENVIRONMENT,
            "network, variables, set-up script",
        ));
        let taken = match pick(chat, rows, 0, None).await {
            Found::Row(i) if i < list.len() => list[i].clone(),
            Found::Row(_) => match new_environment(chat).await {
                Some((e, hidden)) => match code.save_environment(&profile, e, Some(hidden)).await {
                    Ok(e) => e,
                    Err(e) => {
                        say_fail(chat, &e);
                        continue;
                    }
                },
                None => continue,
            },
            _ => return Ok(Step::Back),
        };
        chosen(chat, &taken.name);
        c.environment = (taken.id, taken.name);
        return Ok(Step::Next);
    }
}

const NEW_ENVIRONMENT: &str = "New environment";

/// The questions of a new environment; `None`: the person gave up.
async fn new_environment(
    chat: &Chat,
) -> Option<(CodeEnvironment, BTreeMap<String, Option<String>>)> {
    let mut name = String::new();
    while name.is_empty() {
        name = ask(chat, "name", "").await?;
    }
    let nets = [
        (NetMode::Open, "open", "all the server allows"),
        (NetMode::Allowlist, "some hosts", "only those you list"),
        (NetMode::Deny, "none", "cloning and pushing still work"),
    ];
    let rows = nets.iter().map(|n| Row::new(n.1, n.2)).collect();
    chat.term.say(&format!(
        "  {} network of the commands\n",
        chat.style().accent("?")
    ));
    let Found::Row(i) = pick(chat, rows, 0, None).await else {
        return None;
    };
    let mode = nets[i].0;
    let allow = if mode == NetMode::Allowlist {
        let typed = ask(chat, "hosts (@npm, @pypi, @crates or names)", "@registries").await?;
        typed
            .split([',', ' '])
            .filter(|h| !h.is_empty())
            .map(str::to_owned)
            .collect()
    } else {
        Vec::new()
    };
    let mut variables = BTreeMap::new();
    loop {
        let typed = ask(chat, "variable NAME=value (Enter: no more)", "").await?;
        match typed.split_once('=') {
            _ if typed.is_empty() => break,
            Some((k, v)) => {
                variables.insert(k.trim().to_owned(), v.trim().to_owned());
            }
            None => say_warn(
                chat,
                "a variable is written NAME=value; the agent reads it: secrets come next",
            ),
        }
    }
    let mut hidden = BTreeMap::new();
    loop {
        let label = "secret NAME, kept in the vault and hidden from the agent (Enter: no more)";
        let name = ask(chat, label, "").await?;
        if name.is_empty() {
            break;
        }
        let prompt = format!("  {} value of {name} : ", chat.style().accent("?"));
        match chat.term.read_secret(&prompt).await {
            Input::Line(v) if v.trim().is_empty() => say_warn(chat, "no value: not kept"),
            Input::Line(v) => {
                hidden.insert(name, Some(v.trim().to_owned()));
            }
            _ => return None,
        }
    }
    let mut setup = String::new();
    loop {
        let typed = ask(
            chat,
            "set-up command, run in each clone (Enter: no more)",
            "",
        )
        .await?;
        if typed.is_empty() {
            break;
        }
        setup.push_str(&typed);
        setup.push('\n');
    }
    let e = CodeEnvironment {
        id: String::new(),
        name,
        network: NetSettings {
            mode,
            allow,
            ..Default::default()
        },
        variables,
        secrets: Default::default(),
        setup,
    };
    Some((e, hidden))
}

/// Opens the session of a choice, and makes its folder before the first message.
async fn open(chat: &mut Chat, code: &Arc<CodeMode>, c: &Choice) -> Result<()> {
    let layer = chat.engine.state.sessions.clone();
    let profile = chat.opts.profile.clone();
    let choice = layer.code_start(
        None,
        profile.as_deref(),
        &c.repo,
        Some(&c.branch),
        Some(&c.environment.0),
    );
    let start = match busy(chat, "checking the branch", choice).await {
        Ok(s) => s,
        Err(e) => {
            say_fail(chat, &e.message);
            return Ok(());
        }
    };
    if !make(chat, code, &start).await? {
        return Ok(());
    }
    let st = chat.style();
    chat.emit(&format!(
        "  {}",
        st.dim(&format!(
            "describe the work; /code shows the changes, /code pr opens a {}, /code end ends it",
            pull(&start.repo.name)
        ))
    ));
    Ok(())
}

/// Opens the session and makes its folder; `false`: the folder could not be made, and it is said.
async fn make(
    chat: &mut Chat,
    code: &Arc<CodeMode>,
    start: &neo_server::code::Start,
) -> Result<bool> {
    let store = chat.engine.store().clone();
    chat.new_code_session(start).await?;
    let id = chat.session.id.0.clone();
    let label = format!("cloning {}", shown(&start.repo.name));
    let made = busy(chat, &label, code.clone().ensure_whole(&id)).await;
    let st = chat.style();
    chat.emit("");
    if let Err(e) = made {
        say_fail(chat, &format!("the working folder could not be made: {e}"));
        chat.note("  your next message tries again");
        return Ok(false);
    }
    let from = if start.work == start.base || start.review.is_some() {
        String::new()
    } else {
        st.dim(&format!(" (new, from {})", start.base))
    };
    say_ok(
        chat,
        &format!(
            "{} is cloned, on {}{from}",
            st.bold(&shown(&start.repo.name)),
            st.accent(&start.work)
        ),
    );
    if let Ok(Some(row)) = store.code_session(&id).await {
        if !row.detail.is_empty() {
            say_warn(chat, &row.detail);
        }
    }
    Ok(true)
}

// ---------------------------------------------------------------------- the review of a pull request

/// `/code review <address>`; with a repository, or nothing in a code session: one of the open ones. What to ask
/// the agent once its folder is there.
pub async fn review(chat: &mut Chat, arg: &str) -> Result<Option<String>> {
    let Some(code) = chat.engine.state.sessions.code.get().cloned() else {
        chat.note(
            "the mode Code is not available: it needs the tools (tools.enabled) and code.enabled",
        );
        return Ok(None);
    };
    if !access(chat, &code).await? {
        return Ok(None);
    }
    let here = current(chat).await.map(|s| s.repo).unwrap_or_default();
    let mut said = arg.to_owned();
    if said.is_empty() && here.is_empty() {
        let label = "address of the pull request, or repository";
        said = ask(chat, label, "").await.unwrap_or_default();
        if said.is_empty() {
            return Ok(None);
        }
    }
    let mut repo = here;
    // Neither a number nor an address: a repository, whose pull requests are offered.
    if code.pull_named(&said, &repo).is_err() && !said.contains("://") {
        if !said.is_empty() {
            repo = said;
        }
        let list = match busy(chat, "listing", code.pulls(None, &repo)).await {
            Ok(l) => l,
            Err(e) => {
                say_fail(chat, &e);
                return Ok(None);
            }
        };
        if list.is_empty() {
            let what = pull(&repo);
            chat.note(&format!("no {what} is open on {}", shown(&repo)));
            return Ok(None);
        }
        let row = |p: &neo_server::code::review::Listed| {
            let draft = if p.draft { ", draft" } else { "" };
            let note = format!("{}, by {}{draft}", one_line(&p.title), p.author);
            Row::new(split(&repo).0.number(p.number), note)
        };
        let Found::Row(i) = pick(chat, list.iter().map(row).collect(), 0, None).await else {
            return Ok(None);
        };
        said = list[i].number.to_string();
    }
    let layer = chat.engine.state.sessions.clone();
    let profile = chat.opts.profile.clone();
    let start = layer.code_review_start(None, profile.as_deref(), &repo, &said, None);
    let start = match busy(chat, "reading it", start).await {
        Ok(s) => s,
        Err(e) => {
            say_fail(chat, &e.message);
            return Ok(None);
        }
    };
    if !make(chat, &code, &start).await? {
        return Ok(None);
    }
    chat.note("  /code comments shows the draft, /code send sends it: nothing leaves before");
    Ok(Some(format!("Review this {}.", pull(&start.repo.name))))
}

/// The draft of the review of this session, or `None` when there is none (it is said).
async fn draft(chat: &Chat, code: &Arc<CodeMode>, s: &CodeSession) -> Option<CodeReview> {
    match code.review_of(&s.session_id).await {
        Ok(Some(r)) => return Some(r),
        Ok(None) => chat.note("this session does not review a pull request: /code review does"),
        Err(e) => say_fail(chat, &e),
    }
    None
}

fn show_draft(chat: &Chat, r: &CodeReview) {
    let st = chat.style();
    let mut out = String::new();
    let width = crossterm::terminal::size().map_or(80, |(w, _)| usize::from(w));
    let indent = |t: &str| {
        t.lines()
            .flat_map(|l| crate::front::wrap(&clean(l), width.saturating_sub(6).clamp(20, 100)))
            .map(|l| format!("     {l}\n"))
            .collect::<String>()
    };
    if !r.summary.is_empty() {
        out.push_str(&indent(&r.summary));
    }
    for c in &r.comments {
        out.push_str(&format!(
            "  {} {}\n",
            st.accent(&format!("{:>2}", c.id)),
            st.bold(&clean(&c.place()))
        ));
        for l in &c.excerpt {
            out.push_str(&format!("     {}", paint_diff(st, l, 1)));
        }
        out.push_str(&indent(&c.body));
    }
    put(&chat.err, &out);
}

/// `/code comments [rm <n>]`
async fn comments(chat: &Chat, code: &Arc<CodeMode>, s: &CodeSession, arg: &str) -> Result<()> {
    let Some(mut r) = draft(chat, code, s).await else {
        return Ok(());
    };
    if let Some(n) = arg.strip_prefix("rm ") {
        let gone = n.trim().parse().ok();
        let Some(id) = gone.filter(|id| r.comments.iter().any(|c| c.id == *id)) else {
            chat.note(&format!("no comment has the number {}", n.trim()));
            return Ok(());
        };
        match code
            .edit_review(&s.session_id, &r.summary, &[], &[id])
            .await
        {
            Ok(left) => r = left,
            Err(e) => {
                say_fail(chat, &e);
                return Ok(());
            }
        }
    }
    if r.comments.is_empty() && r.summary.is_empty() {
        chat.note("the draft is empty");
        return Ok(());
    }
    show_draft(chat, &r);
    chat.note("  /code comments rm <n> removes one, /code send sends them");
    Ok(())
}

/// `/code send`: shows them, then asks. Only what was shown is sent.
async fn send(chat: &Chat, code: &Arc<CodeMode>, s: &CodeSession) -> Result<()> {
    let Some(r) = draft(chat, code, s).await else {
        return Ok(());
    };
    if r.comments.is_empty() && r.summary.is_empty() {
        chat.note("the draft is empty");
        return Ok(());
    }
    show_draft(chat, &r);
    let (forge, _) = split(&s.repo);
    let what = match r.comments.len() as u64 {
        0 => "this message".to_owned(),
        n => plural(n, "comment"),
    };
    let on = format!("{} {}", forge.pull(), forge.number(r.number));
    let label = format!("send {what} on {on}? y/n");
    let yes = ask(chat, &label, "n").await.unwrap_or_default();
    if !matches!(yes.to_ascii_lowercase().as_str(), "y" | "yes" | "o" | "oui") {
        chat.note("nothing is sent");
        return Ok(());
    }
    let shown: Vec<(u32, String)> = r.comments.iter().map(|c| (c.id, c.body.clone())).collect();
    let sent = code.send_review(&s.session_id, &r.summary, &shown, &[]);
    match busy(chat, "sending", sent).await {
        Ok(_) => say_ok(chat, &format!("sent on {on}")),
        Err(e) => {
            say_fail(chat, &e);
            chat.note("  /code comments shows what is left");
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------- the session

fn plural(n: u64, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// What the forge of this repository calls a pull request.
fn pull(repo: &str) -> &'static str {
    split(repo).0.pull()
}

/// What is not pushed yet; `None`: everything is.
fn left(changes: &Value) -> Option<String> {
    let of = |k: &str| changes[k].as_u64().unwrap_or(0);
    let mut parts = Vec::new();
    if of("uncommitted") > 0 {
        parts.push(format!(
            "{} not committed",
            plural(of("uncommitted"), "file")
        ));
    }
    if of("unpushed") > 0 {
        parts.push(format!("{} not pushed", plural(of("unpushed"), "commit")));
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

async fn status(chat: &Chat, code: &Arc<CodeMode>, s: &CodeSession) -> Result<()> {
    let read = busy(chat, "reading the changes", code.state(&s.session_id, true)).await;
    let v = match read {
        Ok(v) => v.unwrap_or_default(),
        Err(e) => {
            say_fail(chat, &e);
            return Ok(());
        }
    };
    let st = chat.style();
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    let from = if s.work_branch == s.base_branch {
        String::new()
    } else {
        format!("from {}, ", s.base_branch)
    };
    let mut out = format!(
        "  {}  {}  {}\n",
        st.bold(&shown(&s.repo)),
        st.accent(&s.work_branch),
        st.dim(&format!(
            "{from}environment {}",
            text(&v["environment"]["name"])
        ))
    );
    let review = v["review"].is_object();
    match v["state"].as_str().unwrap_or_default() {
        "ready" => {}
        "failed" => out.push_str(&fail(st, &text(&v["detail"]))),
        _ => out.push_str(&format!(
            "  {}\n",
            st.dim("the clone is made with your next message")
        )),
    }
    if let Some(e) = v["changes_error"].as_str() {
        out.push_str(&fail(st, e));
    }
    let changes = &v["changes"];
    let count = |f: &Value, k: &str| f[k].as_u64().unwrap_or(0);
    let marks = |f: &Value| {
        format!(
            "{} {}",
            st.green(&format!("+{}", count(f, "added"))),
            st.red(&format!("-{}", count(f, "removed")))
        )
    };
    let files = changes["files"].as_array().cloned().unwrap_or_default();
    if changes.is_object() {
        if files.is_empty() {
            out.push_str(&format!("  {}\n", st.dim("no change yet")));
        } else {
            let more = if changes["more_files"] == true {
                "+"
            } else {
                ""
            };
            let n = plural(files.len() as u64, "file").replacen(' ', &format!("{more} "), 1);
            out.push_str(&format!(
                "  {} {}\n",
                marks(changes),
                st.dim(&format!("in {n}"))
            ));
        }
        for f in files.iter().take(FILES_SHOWN) {
            out.push_str(&format!("     {}  {}\n", text(&f["path"]), marks(f)));
        }
        if files.len() > FILES_SHOWN {
            let n = files.len() - FILES_SHOWN;
            out.push_str(&format!("     {}\n", st.dim(&format!("and {n} more"))));
        }
        match left(changes) {
            _ if review => {}
            Some(l) => out.push_str(&warn(st, &l)),
            None if files.is_empty() => {}
            None => {
                let on = split(v["repo"].as_str().unwrap_or("")).0.label();
                out.push_str(&ok(st, &format!("everything is on {on}")));
            }
        }
    }
    if let Some(url) = v["pr_url"].as_str() {
        out.push_str(&format!(
            "  {} {}\n",
            st.dim(pull(v["repo"].as_str().unwrap_or(""))),
            st.accent(url)
        ));
    }
    if v["watch"].is_object() {
        out.push_str(&format!(
            "  {} {}\n",
            st.dim("follow-up"),
            followed(&v["watch"])
        ));
    }
    out.push_str(&format!(
        "  {}\n",
        match review {
            true => ["diff", "comments", "send", "end"],
            false => ["diff", "push", "pr", "end"],
        }
        .map(|v| st.hot(&format!("/code {v}")))
        .join(&format!(" {} ", st.sep()))
    ));
    put(&chat.err, &out);
    Ok(())
}

/// Where the follow-up of the pull request is.
fn followed(w: &Value) -> String {
    let of = |k: &str| w[k].as_u64().unwrap_or(0);
    let state = w["state"].as_str().unwrap_or_default();
    match (state, w["error"].as_str().unwrap_or_default()) {
        ("watching", "") => format!(
            "checks: {} passed, {} failed, {} running",
            of("passed"),
            of("failing"),
            of("pending")
        ),
        ("watching", e) => e.to_owned(),
        ("paused", _) => format!(
            "paused after {} without you: /code watch resumes",
            plural(of("max_rounds"), "turn")
        ),
        (s, _) => s.to_owned(),
    }
}

/// `/code watch`: the looks are those of the server that shares this data folder.
async fn watch(chat: &Chat, code: &Arc<CodeMode>, s: &CodeSession, arg: &str) -> Result<()> {
    let (on, auto) = match arg {
        "" => (true, false),
        "auto" => (true, true),
        "off" => (false, false),
        _ => {
            chat.note(
                "/code watch, /code watch auto (push and answer without asking), /code watch off",
            );
            return Ok(());
        }
    };
    let pull = pull(&s.repo);
    let set = busy(
        chat,
        &format!("reading the {pull}"),
        code.set_watch(&s.session_id, on, auto),
    )
    .await;
    match set {
        Err(e) => say_fail(chat, &e),
        Ok(()) if !on => say_ok(chat, &format!("the {pull} is no longer followed")),
        Ok(()) => {
            say_ok(chat, &format!("the {pull} is followed until it is merged"));
            chat.note(if auto {
                "  by neo-server, when it runs on this data folder; it pushes and answers without asking"
            } else {
                "  by neo-server, when it runs on this data folder; each push waits for you in its cards"
            });
        }
    }
    Ok(())
}

/// The changes of the session, or `None` when they cannot be read (the reason is said).
async fn changes(chat: &Chat, code: &Arc<CodeMode>, id: &str) -> Option<Value> {
    let read = busy(chat, "reading the changes", code.state(id, true)).await;
    let why = match read {
        Ok(Some(v)) if v["changes"].is_object() => return Some(v["changes"].clone()),
        Ok(Some(v)) => v["changes_error"].as_str().map(str::to_owned),
        Ok(None) => None,
        Err(e) => Some(e),
    };
    say_fail(
        chat,
        &why.unwrap_or_else(|| "the working folder is not there: nothing changed yet".into()),
    );
    None
}

async fn diff(chat: &Chat, code: &Arc<CodeMode>, s: &CodeSession, path: &str) -> Result<()> {
    let paths: Vec<String> = if path.is_empty() {
        let Some(c) = changes(chat, code, &s.session_id).await else {
            return Ok(());
        };
        let files = c["files"].as_array().cloned().unwrap_or_default();
        files
            .iter()
            .filter_map(|f| f["path"].as_str().map(str::to_owned))
            .collect()
    } else {
        vec![path.to_owned()]
    };
    if paths.is_empty() {
        chat.note("no change yet");
    }
    let st = chat.style();
    let mut room = DIFF_LINES;
    for (i, p) in paths.iter().enumerate() {
        let text = match code.diff(&s.session_id, p).await {
            Ok(t) if t.trim().is_empty() => format!("{p}: no change\n"),
            Ok(t) => t,
            Err(e) => {
                say_fail(chat, &e);
                return Ok(());
            }
        };
        put(&chat.err, &paint_diff(st, &text, room));
        let shown = text.lines().count();
        if shown >= room && (shown > room || i + 1 < paths.len()) {
            chat.note("cut here: /code diff <file> shows one file");
            break;
        }
        room = room.saturating_sub(shown);
    }
    Ok(())
}

/// The first `max` lines of a diff, coloured.
pub(crate) fn paint_diff(st: crate::ui::Style, text: &str, max: usize) -> String {
    let mut out = String::new();
    for l in text.lines().take(max) {
        let l = clean(l);
        out.push_str(&match l.as_bytes().first() {
            Some(b'+') if !l.starts_with("+++") => st.green(&l),
            Some(b'-') if !l.starts_with("---") => st.red(&l),
            Some(b'@') => st.accent(&l),
            Some(b' ') | None => l,
            _ => st.dim(&l),
        });
        out.push('\n');
    }
    out
}

/// A line of a file, without what would drive the terminal.
pub(crate) fn clean(line: &str) -> String {
    line.replace('\t', "    ")
        .chars()
        .filter(|c| !c.is_control())
        .collect()
}

/// The message that commits what is not: `given`, else one asked for. `Err(())`: the person gave up.
async fn message(
    chat: &Chat,
    changes: &Value,
    given: &str,
) -> std::result::Result<Option<String>, ()> {
    let n = changes["uncommitted"].as_u64().unwrap_or(0);
    if n == 0 {
        return Ok(None);
    }
    if !given.is_empty() {
        return Ok(Some(given.to_owned()));
    }
    let title = chat.session.title.clone().unwrap_or_default();
    let label = format!("commit message for {}", plural(n, "file"));
    match ask(chat, &label, &title).await {
        Some(m) if !m.is_empty() => Ok(Some(m)),
        _ => Err(()),
    }
}

/// `true` once pushed.
async fn push_now(chat: &Chat, code: &Arc<CodeMode>, s: &CodeSession, given: &str) -> bool {
    let Some(c) = changes(chat, code, &s.session_id).await else {
        return false;
    };
    let Ok(m) = message(chat, &c, given).await else {
        chat.note("nothing pushed");
        return false;
    };
    match busy(chat, "pushing", code.push(&s.session_id, m.as_deref())).await {
        Ok(t) => {
            say_ok(chat, &t);
            true
        }
        Err(e) => {
            say_fail(chat, &e);
            false
        }
    }
}

async fn push(chat: &Chat, code: &Arc<CodeMode>, s: &CodeSession, given: &str) -> Result<()> {
    push_now(chat, code, s, given).await;
    Ok(())
}

async fn pull_request(
    chat: &Chat,
    code: &Arc<CodeMode>,
    s: &CodeSession,
    given: &str,
) -> Result<()> {
    let (draft, title) = match given.strip_prefix("--draft") {
        Some(t) => (true, t.trim()),
        None => (false, given),
    };
    let Some(c) = changes(chat, code, &s.session_id).await else {
        return Ok(());
    };
    let kind = pull(&s.repo);
    let mut pr = PullRequest {
        title: title.to_owned(),
        body: String::new(),
        draft,
    };
    // One is open already: this only pushes to it.
    if s.pr_url.is_none() && pr.title.is_empty() {
        let default = chat.session.title.clone().unwrap_or_default();
        let Some(t) = ask(chat, &format!("title of the {kind}"), &default).await else {
            return Ok(());
        };
        let Some(b) = ask(chat, "description (Enter: none)", "").await else {
            return Ok(());
        };
        (pr.title, pr.body) = (t, b);
    }
    let given = if pr.title.is_empty() { "" } else { &pr.title };
    let Ok(m) = message(chat, &c, given).await else {
        chat.note("nothing pushed");
        return Ok(());
    };
    let work = code.pull_request(&s.session_id, pr, m.as_deref());
    match busy(chat, &format!("opening the {kind}"), work).await {
        Ok(url) => say_ok(chat, &format!("{kind} {}", chat.style().accent(&url))),
        Err(e) => say_fail(chat, &e),
    }
    Ok(())
}

async fn end(chat: &mut Chat, code: &Arc<CodeMode>, s: &CodeSession) -> Result<()> {
    let layer = chat.engine.state.sessions.clone();
    let closing = layer.archive_code(&s.session_id, false);
    let mut done = busy(chat, "ending the session", closing).await;
    let lost = done.as_ref().err();
    if let Some(what) = lost.and_then(|e| e.strip_prefix(neo_server::code::UNPUSHED)) {
        say_warn(
            chat,
            &format!("not on {} yet: {what}", split(&s.repo).0.label()),
        );
        let rows = vec![
            Row::new("push, then end", ""),
            Row::new("end and lose it", "the folder is destroyed"),
            Row::new("keep the session", ""),
        ];
        // Without an answer, the work stays.
        let discard = match pick(chat, rows, 0, None).await {
            Found::Row(0) if push_now(chat, code, s, "").await => false,
            Found::Row(1) => true,
            _ => {
                chat.note("the session goes on");
                return Ok(());
            }
        };
        done = layer.archive_code(&s.session_id, discard).await;
    }
    if let Err(e) = done {
        say_fail(chat, &e);
        return Ok(());
    }
    let patch = SessionPatch {
        archived: Some(true),
        ..SessionPatch::default()
    };
    layer
        .store
        .update_session_flags(&chat.session.id, patch)
        .await
        .map_err(cli_err)?;
    say_ok(
        chat,
        "session ended, its folder is destroyed; back to the chat",
    );
    chat.new_session().await
}

/// The open code sessions, to switch to one.
async fn list(chat: &mut Chat) -> Result<()> {
    let store = chat.engine.store().clone();
    let mut found = Vec::new();
    for c in store.code_sessions().await.map_err(cli_err)? {
        let id = neo_store::SessionId(c.session_id.clone());
        let Ok(s) = store.get_session(&id).await else {
            continue;
        };
        let used = store.message_count(&id).await.unwrap_or(0) > 0;
        if used && !s.archived {
            found.push((s, c));
        }
    }
    if found.is_empty() {
        chat.note("no open code session: /code starts one");
        return Ok(());
    }
    found.sort_by_key(|(s, _)| std::cmp::Reverse(s.updated_at));
    let rows = found.iter().map(|(s, c)| {
        let title = s.title.as_deref().unwrap_or("untitled");
        let pr = match c.pr_url {
            Some(_) => format!(", {} open", pull(&c.repo)),
            None => String::new(),
        };
        let note = format!(
            "{} {}{pr}, {}",
            short(&c.repo),
            c.work_branch,
            fmt_ms(s.updated_at)
        );
        Row::new(one_line(title), note)
    });
    let at = found.iter().position(|(s, _)| s.id == chat.session.id);
    let Found::Row(i) = pick(chat, rows.collect(), at.unwrap_or(0), None).await else {
        return Ok(());
    };
    let (s, c) = found.swap_remove(i);
    chat.switch_to(s);
    say_ok(chat, &format!("{} on {}", shown(&c.repo), c.work_branch));
    Ok(())
}

async fn environments(chat: &Chat, code: &Arc<CodeMode>, arg: &str) -> Result<()> {
    let profile = profile(chat)?;
    let all = code.environments(&profile).await.map_err(crate::CliError)?;
    let st = chat.style();
    if let Some(name) = arg.strip_prefix("rm ").map(str::trim) {
        let Some(e) = all.iter().find(|e| e.name.eq_ignore_ascii_case(name)) else {
            chat.note(&format!("no environment is called {name}"));
            return Ok(());
        };
        match code.delete_environment(&profile, &e.id).await {
            Ok(_) => say_ok(
                chat,
                &format!("{} deleted, with what was installed in it", e.name),
            ),
            Err(e) => say_fail(chat, &e),
        }
        return Ok(());
    }
    let mut out = String::new();
    for e in &all {
        out.push_str(&format!("  {}  {}\n", st.bold(&e.name), st.dim(&about(e))));
    }
    put(&chat.err, &out);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn what_is_left_is_said_in_plain_numbers() {
        assert_eq!(left(&json!({"uncommitted": 0, "unpushed": 0})), None);
        assert_eq!(
            left(&json!({"uncommitted": 1, "unpushed": 2})).as_deref(),
            Some("1 file not committed, 2 commits not pushed")
        );
        assert_eq!(short("acme/app"), "app");
    }

    #[test]
    fn a_file_cannot_drive_the_terminal_through_its_diff() {
        assert_eq!(clean("+\x1b[2Jgone\tthere\r"), "+[2Jgone    there");
    }
}
