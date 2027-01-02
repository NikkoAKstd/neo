//! Talking to the agents from Slack and Microsoft Teams (`chat.*`). Off by default.
//!
//! This module is what both have in common: who is who, which thread is which conversation, the queue of a thread, the
//! cards, the limits. [`slack`] and [`teams`] only translate.
//!
//! - **A thread is a conversation of neo**, owned by the login of the person who opened it, and shown in its interfaces
//!   like any other. A message there is a prompt of that person: same rights, same budgets.
//! - **An account of a platform is not an account of neo.** A signed-in person gets a code in neo, sends it from the
//!   account, then confirms in neo the account that sent it. Until then the account gets the way to do that, and nothing
//!   else. The link and the login are checked again at each message, at each click, and before an answer is posted.
//! - **neo only answers where it was asked.** The agent chooses neither the channel nor the person, and has no tool for
//!   it. What people say without calling the agent is not read.
//! - **A channel is read by all its members**: closed unless an administrator opened it to an agent. There, the agent
//!   does not write its memory, and only the person who asked sees what a card is about.
//! - **A card is answered by someone who could answer it in neo**, judged when they click, once or not at all: nothing
//!   lasting is granted from a thread.

mod files;
pub mod format;
pub mod out;
pub(crate) mod setup;
mod slack;
pub mod teams;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use neo_core::{ApprovalDecision, ApprovalSpec, Question, TurnInteraction};
use neo_store::chat_config::{ChatChannel, ChatSettings};
use neo_store::config::{Config, Role};
use neo_store::{ChatAccount, ChatThread};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::app::AppState;
use crate::cron::hooks::Rates;
use crate::methods::approvals::{answer, answer_question, CardEnd, CardWatch};
use crate::methods::{
    interrupt_turn, start_cron_turn, Background, BackgroundTurn, Priority, Seat, ServerInteraction,
    Terminal,
};
use crate::tracing::Why;
pub use files::{Given, Incoming, Missed, Outgoing};

/// How long a code can be sent, then confirmed.
pub const CODE_TTL: Duration = Duration::from_secs(600);
/// Messages waiting in one thread.
const MAX_WAITING: usize = 5;
/// Longest message taken.
const MAX_TEXT: usize = 32_000;
/// Messages an account that may do nothing gets back, per minute.
const NOTICES: u32 = 5;
/// How long a message waits for a turn started in neo to end.
const MAX_BUSY: Duration = Duration::from_secs(1800);
/// Characters of the action shown on a card.
const CARD_CHARS: usize = 1500;

/// Where an answer goes: the thread that asked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub team: String,
    pub channel: String,
    pub thread: String,
    /// A conversation with one person.
    pub private: bool,
    /// Teams: the address of the service, and what the platform calls the person there.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub service: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub person: String,
}

impl Place {
    /// A channel, or with `private` a person (Slack opens their direct messages), outside any thread.
    fn of_slack(channel: &str, private: bool) -> Place {
        Place {
            team: String::new(),
            channel: channel.to_owned(),
            thread: String::new(),
            private,
            service: String::new(),
            person: String::new(),
        }
    }
}

/// A message that calls the agent.
#[derive(Debug, Clone)]
pub struct Message {
    /// The same twice is one message.
    pub event: String,
    /// The platform's id of the message.
    pub id: String,
    pub from: ChatAccount,
    pub place: Place,
    pub text: String,
    /// The files that came with it, not downloaded yet.
    pub files: Vec<Incoming>,
}

/// An approval as the platform shows it.
pub struct Card {
    /// What the buttons send back.
    pub key: String,
    pub title: String,
    /// What would be done; in a channel, for the person who asked only.
    pub detail: String,
    /// Said to everybody in a channel.
    pub public: String,
    pub yes: String,
    pub no: String,
}

type Sent<T> = Result<T, String>;

#[async_trait::async_trait]
pub trait Platform: Send + Sync {
    /// Largest message, in characters.
    fn max_chars(&self) -> usize;
    /// Posts Markdown in the thread.
    async fn say(&self, to: &Place, text: &str) -> Sent<()>;
    /// Posts an answer with the two buttons that rate it (#160); a press sends `key` back.
    async fn say_rated(&self, to: &Place, text: &str, key: &str) -> Sent<()>;
    /// Tells `account` something, alone when the platform can.
    async fn aside(&self, to: &Place, account: &str, text: &str) -> Sent<()>;
    /// Shows a card to `account`; gives what [`Platform::card_end`] needs.
    async fn card(&self, to: &Place, account: &str, card: &Card) -> Sent<String>;
    /// The card does not wait any more.
    async fn card_end(&self, to: &Place, posted: &str, text: &str) -> Sent<()>;
    /// The bytes of a file of a message, `max` at most: from the platform's own addresses, or not at all.
    async fn fetch(&self, at: &Place, file: &Incoming, max: usize) -> Result<Vec<u8>, Missed>;
    /// Gives a file to the person of a private chat.
    async fn give(&self, to: &Place, file: &Outgoing) -> Result<Given, Missed>;
    /// The message is being worked on, or not any more.
    async fn working(&self, to: &Place, message: &str, on: bool);
}

struct Shown {
    platform: String,
    channel: String,
    session: String,
    title: String,
    detail: String,
    account: String,
}

struct Asking {
    session: String,
    card: String,
    questions: Vec<(String, Vec<String>)>,
    /// The one people answer now.
    at: usize,
}

/// What the threads are doing right now.
#[derive(Default)]
pub struct ChatState {
    /// The messages waiting, for each thread at work.
    threads: Mutex<HashMap<ChatThread, VecDeque<Message>>>,
    /// The approvals on show, by what their buttons send back.
    cards: Mutex<HashMap<String, Shown>>,
    questions: Mutex<HashMap<ChatThread, Asking>>,
    /// The files that wait for the person to take them, by what their button sends back.
    offers: Mutex<HashMap<String, files::Offer>>,
    rates: Rates,
    notices: Rates,
    /// The platforms whose secrets changed since the start: what runs may still use the former ones.
    renewed: Mutex<HashSet<String>>,
    slack: Option<Arc<slack::Slack>>,
    pub(crate) teams: Option<Arc<teams::Teams>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl ChatState {
    pub fn new(config: &Config) -> ChatState {
        let c = &config.chat;
        ChatState {
            slack: c
                .slack
                .enabled
                .then(|| Arc::new(slack::Slack::new(&c.slack, &config.data_dir))),
            teams: c
                .teams
                .enabled
                .then(|| Arc::new(teams::Teams::new(&c.teams, &config.data_dir))),
            ..ChatState::default()
        }
    }

    fn platform(&self, name: &str) -> Option<Arc<dyn Platform>> {
        match name {
            slack::NAME => self.slack.clone().map(|s| s as Arc<dyn Platform>),
            teams::NAME => self.teams.clone().map(|t| t as Arc<dyn Platform>),
            _ => None,
        }
    }

    pub(crate) fn renew(&self, name: &str) {
        lock(&self.renewed).insert(name.to_owned());
    }

    pub(crate) fn renewed(&self, name: &str) -> bool {
        lock(&self.renewed).contains(name)
    }

    /// Why Slack is not connected, as a code.
    pub(crate) fn slack_problem(&self) -> Option<String> {
        self.slack.as_ref()?.problem()
    }

    /// When Microsoft last called, seconds.
    pub(crate) fn teams_heard(&self) -> Option<i64> {
        self.teams.as_ref()?.heard()
    }

    /// `(name, open, connected)` of each platform.
    pub fn status(&self) -> [(&'static str, bool, bool); 2] {
        [
            (
                slack::NAME,
                self.slack.is_some(),
                self.slack.as_ref().is_some_and(|s| s.connected()),
            ),
            (teams::NAME, self.teams.is_some(), self.teams.is_some()),
        ]
    }
}

/// `en` or `fr`, as `chat.language` says.
fn t<'a>(c: &ChatSettings, en: &'a str, fr: &'a str) -> &'a str {
    if c.language == "fr" {
        fr
    } else {
        en
    }
}

fn named(platform: &str) -> &'static str {
    if platform == teams::NAME {
        "Teams"
    } else {
        "Slack"
    }
}

/// Runs until `shutdown`: tells the threads a former process left without an answer, then listens to Slack.
pub async fn run(app: AppState, shutdown: CancellationToken) {
    for (name, open, _) in app.chat.status() {
        let Some(p) = app.chat.platform(name).filter(|_| open) else {
            continue;
        };
        for place in app.store.chat_events_cut(name).await.unwrap_or_default() {
            let Ok(place) = serde_json::from_str::<Place>(&place) else {
                continue;
            };
            let text = t(
                &app.config.chat,
                "neo restarted before it answered. Send your message again.",
                "neo a redémarré avant d'avoir répondu. Renvoyez votre message.",
            );
            let _ = p.say(&place, text).await;
        }
    }
    if let Some(s) = app.chat.slack.clone() {
        s.listen(app, shutdown).await;
    }
}

// ------------------------------------------------------------------ who

/// A code to send from the account to link, and what is kept of it.
pub fn new_code() -> std::io::Result<(String, String)> {
    // Without what reads like something else (0 O, 1 I L).
    const LETTERS: &[u8; 32] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789*";
    let mut code = String::new();
    while code.len() < 9 {
        let mut b = [0u8; 16];
        crate::auth::os_random(&mut b).map_err(|_| std::io::Error::other("no random source"))?;
        for x in b {
            let c = LETTERS[usize::from(x % 32)];
            if c == b'*' || code.len() >= 9 {
                continue;
            }
            if code.len() == 4 {
                code.push('-');
            }
            code.push(char::from(c));
        }
    }
    let hash = hash_of(&code);
    Ok((code, hash))
}

fn hash_of(code: &str) -> String {
    let plain: String = code
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .collect();
    Sha256::digest(plain.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The code of a `link CODE` message.
fn code_in(text: &str) -> Option<&str> {
    let mut words = text.split_whitespace();
    let first = words.next()?.to_lowercase();
    let code = words.next()?.trim_matches('`');
    let whole = words.next().is_none() && matches!(first.as_str(), "link" | "lier");
    let shape = code.chars().filter(char::is_ascii_alphanumeric).count() == 8 && code.len() <= 9;
    (whole && shape).then_some(code)
}

/// May `login` act in neo at this moment? The words to answer when not.
async fn may_act(
    config: &Config,
    store: &neo_store::Store,
    governance: &crate::governance::Governance,
    login: &str,
) -> Result<Role, &'static str> {
    let c = &config.chat;
    let listed = login == crate::auth::LOCAL_LOGIN
        || crate::auth::identity::login_allowed(&config.auth.allowed_logins, login);
    if !listed || !governance.may_enter(login).await {
        return Err(t(
            c,
            "Your neo account has no access any more.",
            "Votre compte neo n'a plus accès.",
        ));
    }
    if !crate::governance::may_use_chat(store, config, login).await {
        return Err(t(
            c,
            "You may not use neo from Slack or Teams. Ask an administrator.",
            "Vous ne pouvez pas utiliser neo depuis Slack ou Teams. Demandez à un administrateur.",
        ));
    }
    match governance.role(login).await {
        Role::Reader => Err(t(
            c,
            "Your neo account may only read.",
            "Votre compte neo peut seulement lire.",
        )),
        role => Ok(role),
    }
}

/// The login of an account, if it may still act.
async fn login_of(app: &AppState, who: &ChatAccount) -> Result<Option<(String, Role)>, String> {
    let found = app
        .store
        .chat_link_of(&who.platform, &who.team, &who.account)
        .await
        .map_err(|_| later(app))?;
    let Some(l) = found else {
        return Ok(None);
    };
    let role = may_act(&app.config, &app.store, &app.governance, &l.login)
        .await
        .map_err(str::to_owned)?;
    Ok(Some((l.login, role)))
}

/// A name as shown to the person who confirms it: a short label without anything odd.
fn clean_name(name: &str) -> String {
    let kept: String = name
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| c.is_alphanumeric() || " .-_'@()".contains(*c))
        .take(80)
        .collect();
    kept.trim().to_owned()
}

fn later(app: &AppState) -> String {
    t(
        &app.config.chat,
        "neo cannot answer now. Try again in a moment.",
        "neo ne peut pas répondre maintenant. Réessayez dans un instant.",
    )
    .to_owned()
}

fn how_to_link(app: &AppState, platform: &str) -> String {
    let c = &app.config.chat;
    let url = c.public_url.trim_end_matches('/');
    let there = if url.is_empty() {
        t(c, "In neo", "Dans neo").to_owned()
    } else {
        format!(
            "{} {url}/settings/?tab=integrations",
            t(c, "In neo:", "Dans neo :")
        )
    };
    let p = named(platform);
    match c.language.as_str() {
        "fr" => format!(
            "Ce compte {p} n'est pas encore lié à neo. {there}, Réglages › Intégrations › Slack et Teams, demandez un code, \
             puis envoyez-le-moi en message direct : `lier CODE`."
        ),
        _ => format!(
            "This {p} account is not linked to neo yet. {there}, Settings › Integrations › Slack and Teams, ask for a code, \
             then send it to me in a direct message: `link CODE`."
        ),
    }
}

/// The address of a conversation in neo, when neo knows its own.
fn link_to(c: &ChatSettings, session: &str) -> Option<String> {
    let url = c.public_url.trim_end_matches('/');
    (!url.is_empty()).then(|| format!("{url}/?id={session}"))
}

/// The agent that answers in this place; `None`: the channel is closed to it.
fn agent_for(c: &ChatSettings, platform: &str, place: &Place) -> Option<String> {
    let (agent, channels): (&String, &Vec<ChatChannel>) = if platform == teams::NAME {
        (&c.teams.agent, &c.teams.channels)
    } else {
        (&c.slack.agent, &c.slack.channels)
    };
    if place.private {
        return Some(agent.clone());
    }
    channels
        .iter()
        .find(|x| x.id == place.channel)
        .map(|x| x.agent.clone())
}

// ------------------------------------------------------------------ a message

impl Message {
    fn thread(&self) -> ChatThread {
        ChatThread {
            platform: self.from.platform.clone(),
            team: self.place.team.clone(),
            channel: self.place.channel.clone(),
            thread: self.place.thread.clone(),
        }
    }
}

/// Takes a message, in the order of arrival. Quick: the turn runs elsewhere.
pub async fn receive(app: &AppState, m: Message) {
    let place = serde_json::to_string(&m.place).unwrap_or_default();
    match app
        .store
        .chat_event(&m.from.platform, &m.event, &place)
        .await
    {
        Ok(true) => {}
        // Sent twice, or impossible to know: never done twice.
        _ => return,
    }
    let event = (m.from.platform.clone(), m.event.clone());
    if let Some(told) = took(app, m.clone()).await {
        let _ = app.store.chat_event_done(&event.0, &event.1).await;
        if !told.is_empty() {
            aside(app, &m, told);
        }
    }
}

fn aside(app: &AppState, m: &Message, text: String) {
    if let Some(p) = app.chat.platform(&m.from.platform) {
        let (place, account) = (m.place.clone(), m.from.account.clone());
        tokio::spawn(async move {
            let _ = p.aside(&place, &account, &text).await;
        });
    }
}

/// `None`: a turn will answer. `Some`: it ends here, with something to say to the person (or nothing).
async fn took(app: &AppState, m: Message) -> Option<String> {
    let c = &app.config.chat;
    let say = |en: &str, fr: &str| Some(t(c, en, fr).to_owned());
    let who = format!("{}/{}/{}", m.from.platform, m.from.team, m.from.account);
    // An account without a link costs nothing, and learns nothing.
    let notice = |text: String| {
        Some(if app.chat.notices.allow(&who, NOTICES) {
            text
        } else {
            String::new()
        })
    };
    let Some(agent) = agent_for(c, &m.from.platform, &m.place) else {
        return notice(
            t(
                c,
                "neo is not open in this channel. An administrator can open it.",
                "neo n'est pas ouvert dans ce canal. Un administrateur peut l'ouvrir.",
            )
            .into(),
        );
    };
    if m.place.private {
        if let Some(code) = code_in(&m.text) {
            if !app.chat.notices.allow(&who, NOTICES) {
                return Some(String::new());
            }
            let claimed = app.store.chat_code_claim(&hash_of(code), &m.from).await;
            return match claimed {
                Ok(Some(login)) => Some(match c.language.as_str() {
                    "fr" => format!("Encore une étape : confirmez ce compte dans neo, où le code a été créé (compte neo « {login} »). Si ce n'est pas le vôtre, ne faites rien."),
                    _ => format!("One more step: confirm this account in neo, where the code was made (neo account “{login}”). If it is not yours, do nothing."),
                }),
                Ok(None) => say("This code is wrong, used or too old. Ask for another one in neo.", "Ce code est faux, déjà servi ou trop ancien. Demandez-en un autre dans neo."),
                Err(_) => Some(later(app)),
            };
        }
    }
    let (login, role) = match login_of(app, &m.from).await {
        Ok(Some(l)) => l,
        Ok(None) => return notice(how_to_link(app, &m.from.platform)),
        Err(why) => return notice(why),
    };
    let rate = format!("login/{login}");
    if app.governance.admit(&login).await.is_err() || !app.chat.rates.allow(&rate, c.max_per_minute)
    {
        return say(
            "Too many messages. Wait a minute.",
            "Trop de messages. Attendez une minute.",
        );
    }
    let text = m.text.trim();
    if text.is_empty() && m.files.is_empty() {
        return say("What can I do for you?", "Que puis-je faire pour vous ?");
    }
    if text.chars().count() > MAX_TEXT || text.contains('\0') {
        return say("This message is too long.", "Ce message est trop long.");
    }
    let thread = m.thread();
    let session = match app.store.chat_session(&thread).await {
        Ok(s) => s,
        Err(_) => return Some(later(app)),
    };
    if let Some(s) = &session {
        if !app.governance.can_access_session(&login, role, &s.0).await {
            return say(
                "This conversation belongs to someone else. Start another thread.",
                "Cette conversation appartient à quelqu'un d'autre. Ouvrez un autre fil.",
            );
        }
        let word = text.trim_end_matches(['.', '!']).to_lowercase();
        if matches!(word.as_str(), "stop" | "arrête" | "arrete") {
            return stop(app, &thread, &s.0).await;
        }
        if matches!(word.as_str(), "new" | "nouveau") && m.place.private {
            let _ = app.store.chat_forget_thread(&thread).await;
            return say(
                "Done: your next message starts another conversation.",
                "C'est fait : votre prochain message commence une autre conversation.",
            );
        }
        // Files alone answer no question: they wait for their turn.
        let told = (!text.is_empty()).then(|| answered(app, &thread, &s.0, text));
        if let Some(mut told) = told.flatten() {
            if !m.files.is_empty() {
                told = format!(
                    "{}\n\n{told}",
                    t(
                        c,
                        "Your answer is taken, not the files: send them in another message.",
                        "Votre réponse est prise, pas les fichiers : envoyez-les dans un autre message.",
                    )
                );
            }
            return Some(told.trim_end().to_owned());
        }
        // With the ratings turned off (`interface.ratings`), these words are a message like any other.
        if let Some((good, comment)) = rating_words(text) {
            if crate::rest::interface_now(app).await.ratings {
                return keep_rating(app, &s.0, &login, good, comment).await;
            }
        }
    }
    app.governance.audit(
        &login,
        "chat.message",
        &agent,
        "ok",
        json!({"platform": m.from.platform, "channel": m.place.channel}),
    );
    let first = {
        let mut g = lock(&app.chat.threads);
        match g.get_mut(&thread) {
            Some(q) if q.len() >= MAX_WAITING => {
                return say(
                    "Too many messages are waiting in this thread. Wait for the answer.",
                    "Trop de messages attendent dans ce fil. Attendez la réponse.",
                )
            }
            Some(q) => {
                q.push_back(m);
                false
            }
            None => {
                g.insert(thread.clone(), VecDeque::from([m]));
                true
            }
        }
    };
    if first {
        tokio::spawn(work(app.clone(), thread));
    }
    None
}

/// `+1` or `-1` (or a thumb), alone or, for a bad answer, followed by what was wrong.
fn rating_words(text: &str) -> Option<(bool, Option<String>)> {
    let (first, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    // Slack writes a thumb as its name, with the skin tone after it.
    let thumb = first.split("::skin-tone-").next().unwrap_or(first);
    let good = match thumb.trim_end_matches(':').trim_start_matches(':') {
        "+1" | "thumbsup" | "👍" => true,
        "-1" | "thumbsdown" | "👎" => false,
        _ => return None,
    };
    let rest = rest.trim();
    // Words after a good mark are a message for the agent.
    match (good, rest.is_empty()) {
        (true, false) => None,
        _ => Some((good, (!rest.is_empty()).then(|| rest.to_owned()))),
    }
}

/// Keeps what the person thought of the last answer of the thread (#160). No turn runs.
async fn keep_rating(
    app: &AppState,
    session: &str,
    login: &str,
    good: bool,
    comment: Option<String>,
) -> Option<String> {
    let c = &app.config.chat;
    let Ok(Some(message_id)) = app.store.rating_last_answer(session).await else {
        return Some(
            t(
                c,
                "There is no answer to rate yet.",
                "Aucune réponse à noter pour l'instant.",
            )
            .to_owned(),
        );
    };
    let rating = neo_store::Rating {
        message_id,
        good,
        reason: None,
        comment,
    };
    match app.store.rating_set(session, login, rating).await {
        Ok(()) => Some(t(c, "Noted, thank you.", "C'est noté, merci.").to_owned()),
        Err(_) => Some(later(app)),
    }
}

/// A press on 👍 or 👎 under an answer: `key` is what [`Platform::say_rated`] sent with it. The words to tell who
/// pressed.
pub async fn rate_click(
    app: &AppState,
    who: &ChatAccount,
    key: &str,
    good: bool,
) -> Result<String, String> {
    let c = &app.config.chat;
    let gone = || {
        t(
            c,
            "This answer cannot be rated any more.",
            "Cette réponse ne peut plus être notée.",
        )
        .to_owned()
    };
    let (message_id, session) = key.split_once(':').ok_or_else(gone)?;
    let message_id: i64 = message_id.parse().map_err(|_| gone())?;
    if !crate::rest::interface_now(app).await.ratings {
        return Err(gone());
    }
    let Some((login, role)) = login_of(app, who).await? else {
        return Err(how_to_link(app, &who.platform));
    };
    if !app
        .governance
        .can_access_session(&login, role, session)
        .await
    {
        return Err(t(
            c,
            "This conversation belongs to someone else.",
            "Cette conversation appartient à quelqu'un d'autre.",
        )
        .into());
    }
    let rating = neo_store::Rating {
        message_id,
        good,
        reason: None,
        comment: None,
    };
    app.store
        .rating_set(session, &login, rating)
        .await
        .map_err(|_| gone())?;
    Ok(t(c, "Noted, thank you.", "C'est noté, merci.").to_owned())
}

/// Stops the turn of the thread, and forgets what waits behind it.
async fn stop(app: &AppState, thread: &ChatThread, session: &str) -> Option<String> {
    let waiting: Vec<Message> = lock(&app.chat.threads)
        .get_mut(thread)
        .map(|q| q.drain(..).collect())
        .unwrap_or_default();
    for m in waiting {
        let _ = app.store.chat_event_done(&m.from.platform, &m.event).await;
    }
    match app.sessions.registry.running_by_stored(session) {
        // Its own answer says that it stopped.
        Some((s, _)) => {
            interrupt_turn(&app.sessions, &s);
            Some(String::new())
        }
        None => Some(
            t(
                &app.config.chat,
                "Nothing is running.",
                "Rien n'est en cours.",
            )
            .into(),
        ),
    }
}

/// `text` answers the question open in the thread, if there is one.
fn answered(app: &AppState, thread: &ChatThread, session: &str, text: &str) -> Option<String> {
    let mut g = lock(&app.chat.questions);
    let q = g.get_mut(thread).filter(|q| q.session == session)?;
    let (_, choices) = q.questions.get(q.at)?;
    let chosen = text
        .parse::<usize>()
        .ok()
        .and_then(|n| choices.get(n.checked_sub(1)?).cloned())
        .unwrap_or_else(|| text.to_owned());
    match answer_question(&app.sessions, session, &q.card, chosen) {
        // Answered in neo meanwhile: the message is one like any other.
        None => {
            g.remove(thread);
            None
        }
        Some(0) => {
            g.remove(thread);
            Some(String::new())
        }
        Some(left) => {
            q.at = q.questions.len().saturating_sub(left);
            Some(question_text(app, &q.questions[q.at]))
        }
    }
}

fn question_text(app: &AppState, (question, choices): &(String, Vec<String>)) -> String {
    let c = &app.config.chat;
    let mut text = app.secrets.redact(question);
    for (i, x) in choices.iter().enumerate() {
        text.push_str(&format!("\n{}. {}", i + 1, app.secrets.redact(x)));
    }
    text.push_str("\n\n");
    text.push_str(match choices.is_empty() {
        true => t(c, "_Answer in this thread._", "_Répondez dans ce fil._"),
        false => t(
            c,
            "_Answer in this thread, with a number or your own words._",
            "_Répondez dans ce fil, par un numéro ou avec vos mots._",
        ),
    });
    format::harmless(&text)
}

/// The messages of a thread, one after the other.
async fn work(app: AppState, thread: ChatThread) {
    let stopping = app.sessions.supervisor.turn_token();
    loop {
        let next = {
            let mut g = lock(&app.chat.threads);
            let next = g.get_mut(&thread).and_then(VecDeque::pop_front);
            if next.is_none() {
                g.remove(&thread);
            }
            next
        };
        let Some(m) = next else { return };
        let Some(p) = app.chat.platform(&thread.platform) else {
            return;
        };
        p.working(&m.place, &m.id, true).await;
        let since = (crate::clock::now_secs_f64() * 1000.0) as i64;
        let said = turn(&app, &*p, &m, &thread).await;
        // Cut by a stop of the server: the next one says so (`run`).
        if stopping.is_cancelled() {
            return;
        }
        // Whoever lost their access, or removed the link, during the turn does not get its answer.
        if let Ok(Some((login, _))) = login_of(&app, &m.from).await {
            let session = said.session.clone();
            post(&app, &*p, &m.place, said).await;
            if let Some(s) = session {
                files::give(&app, &*p, &m, &login, &s, since).await;
            }
        }
        p.working(&m.place, &m.id, false).await;
        let _ = app.store.chat_event_done(&thread.platform, &m.event).await;
    }
}

struct Said {
    text: String,
    session: Option<String>,
    /// The answer of this turn, when it can be rated.
    answer: Option<i64>,
}

async fn post(app: &AppState, p: &dyn Platform, to: &Place, said: Said) {
    let text = format::harmless(&app.secrets.redact(&said.text));
    let (parts, cut) = format::parts(&text, p.max_chars(), 5);
    let last = parts.len();
    for (i, mut part) in parts.into_iter().enumerate() {
        if cut && i + 1 == last {
            let c = &app.config.chat;
            let there = said.session.as_deref().and_then(|s| link_to(c, s));
            part = format!(
                "{part}\n\n_{}_ {}",
                t(c, "The rest is in neo.", "La suite est dans neo."),
                there.unwrap_or_default()
            );
        }
        let rated = said
            .session
            .as_deref()
            .zip(said.answer)
            .filter(|_| i + 1 == last);
        let posted = match rated {
            Some((s, answer)) => p.say_rated(to, &part, &format!("{answer}:{s}")).await,
            None => p.say(to, &part).await,
        };
        if let Err(e) = posted {
            app.sessions
                .log
                .warn(&format!("chat: an answer was not posted ({e})"));
            return;
        }
    }
}

const IN_CHAT: &str = "This conversation takes place in {platform}, where the person writes to you. Your final answer is \
     posted there, in Markdown: go to the point, and prefer short lists to wide tables.";
const IN_PRIVATE: &str = "What you present as an artifact during your answer is sent there too, as a file. Another file \
     you make stays in neo: say so.";
const IN_CHANNEL: &str = "It is a channel: everything you answer is read by all its members, who may not have the rights \
     of the person asking. Leave out what is private (memory, other conversations, personal files) unless the request \
     is clearly about it. You only see the messages that call you. Files and images you make are not sent there: say \
     that they are in neo.";

/// Runs the turn of `m`, and gives what to post.
async fn turn(app: &AppState, p: &dyn Platform, m: &Message, thread: &ChatThread) -> Said {
    let c = &app.config.chat;
    let only = |text: String| Said {
        text,
        session: None,
        answer: None,
    };
    let say = |en: &str, fr: &str| only(t(c, en, fr).to_owned());
    // It may have waited: judged again.
    let login = match login_of(app, &m.from).await {
        Ok(Some((l, _))) => l,
        Ok(None) => return only(String::new()),
        Err(why) => return only(why),
    };
    let Some(agent) = agent_for(c, &m.from.platform, &m.place) else {
        return only(String::new());
    };
    let layer = &app.sessions;
    if layer.watchdog.over_limit() {
        return only(later(app));
    }
    if let Some(why) = app.governance.user_daily_exhausted(&login).await {
        return only(why);
    }
    let known = match app.store.chat_session(thread).await {
        Ok(k) => k,
        Err(_) => return only(later(app)),
    };
    let mut open = None;
    if let Some(id) = known {
        // Another agent answers here since: another conversation.
        if let Ok(rec) = app.store.get_session(&id).await {
            open = (rec.profile == agent).then_some(id);
        }
    }
    let id = match open {
        Some(id) => id,
        None => {
            let mut about = IN_CHAT.replace("{platform}", named(&m.from.platform));
            about.push('\n');
            about.push_str(if m.place.private {
                IN_PRIVATE
            } else {
                IN_CHANNEL
            });
            let made = layer
                .new_chat_session(&login, &agent, &about, m.place.private)
                .await;
            let Ok(rec) = made else {
                return say(
                    "This agent does not answer. An administrator can check it.",
                    "Cet agent ne répond pas. Un administrateur peut le vérifier.",
                );
            };
            if app.store.chat_open_session(&rec.id, thread).await.is_err() {
                let _ = app.store.delete_session(&rec.id).await;
                return only(later(app));
            }
            rec.id
        }
    };
    if let Some(why) = layer.agent.daily_exhausted(&id.0).await {
        return only(why);
    }
    // Someone else than the person whose conversation it is: the agent is told.
    let owner = app.store.session_owner(&id).await.ok().flatten();
    let mut text = m.text.trim().to_owned();
    if !m.files.is_empty() {
        let taken = files::take(app, p, m, &id.0).await;
        app.governance.audit(
            &login,
            "chat.files",
            &id.0,
            "ok",
            json!({"platform": m.from.platform, "received": taken.lines.len(), "refused": taken.missing.len()}),
        );
        let told = taken.told.join("\n");
        if text.is_empty() && taken.lines.is_empty() {
            return only(told);
        }
        if !told.is_empty() {
            let _ = p.aside(&m.place, &m.from.account, &told).await;
        }
        text = files::with_files(app, &text, &taken);
    }
    // Someone else writes in the thread: they must be allowed its agent too.
    let agent = app.store.get_session(&id).await.map(|r| r.profile);
    if let Ok(agent) = agent {
        if !app.governance.may_use_agent(&login, &agent).await {
            return only(crate::governance::AGENT_CLOSED.to_owned());
        }
    }
    // A thread several people write in uses nobody's personal accounts, save when its owner asks.
    app.governance.mark_shared_turn(
        &id.0,
        owner
            .as_deref()
            .is_some_and(|o| !o.eq_ignore_ascii_case(&login)),
    );
    let prompt = match owner {
        Some(o) if !o.eq_ignore_ascii_case(&login) => format!("[Message from {login}]\n{text}"),
        _ => text,
    };
    if app.sessions.draining() {
        return only(
            t(
                c,
                "neo is about to restart: send your message again in a moment.",
                "neo va redémarrer : renvoyez votre message dans un instant.",
            )
            .to_owned(),
        );
    }
    let before = app.store.rating_last_answer(&id.0).await.ok().flatten();
    let ended = run_turn(app, m, thread, &id.0, &prompt).await;
    // Only an answer this turn gave: a failed one leaves the former answer the last.
    let answer = match &ended {
        Some(Terminal::Complete { .. }) if crate::rest::interface_now(app).await.ratings => app
            .store
            .rating_last_answer(&id.0)
            .await
            .ok()
            .flatten()
            .filter(|a| Some(*a) != before),
        _ => None,
    };
    let text = match ended {
        Some(Terminal::Complete { text, .. }) if text.trim().is_empty() => {
            t(c, "Done.", "C'est fait.").to_owned()
        }
        Some(Terminal::Complete { text, .. }) => text,
        Some(Terminal::Error(why)) => format!("{} {why}", t(c, "It failed:", "Échec :")),
        Some(Terminal::Interrupted { .. }) => t(c, "Stopped.", "Arrêté.").to_owned(),
        None => later(app),
    };
    Said {
        text,
        session: Some(id.0),
        answer,
    }
}

async fn run_turn(
    app: &AppState,
    m: &Message,
    thread: &ChatThread,
    session: &str,
    prompt: &str,
) -> Option<Terminal> {
    let layer = &app.sessions;
    let _watch = layer.interaction.watch(
        session,
        Arc::new(InThread {
            app: app.clone(),
            place: m.place.clone(),
            account: m.from.account.clone(),
            thread: thread.clone(),
            session: session.to_owned(),
            ends: Mutex::default(),
        }),
    );
    let idle = layer.registry.idle_signal();
    let since = tokio::time::Instant::now();
    loop {
        let freed = idle.notified();
        tokio::pin!(freed);
        freed.as_mut().enable();
        let seat = Arc::new(Seat::new(layer.limiter.clone(), Priority::Resumed));
        let wait = Duration::from_secs(app.config.chat.approval_timeout_s);
        let (done, ended) = oneshot::channel();
        let turn = BackgroundTurn {
            interaction: Arc::new(Asker {
                inner: layer.interaction.clone(),
                wait,
            }),
            seat,
            done,
            max_duration: None,
            tap: None,
        };
        match start_cron_turn(layer, session, prompt, turn, Why::of("chat")).await {
            Background::Started => return ended.await.ok(),
            Background::Gone => return None,
            Background::Busy if since.elapsed() > MAX_BUSY => return None,
            // A turn started in neo.
            Background::Busy => {
                let _ = tokio::time::timeout(Duration::from_secs(5), freed).await;
            }
        }
    }
}

/// The person is there, but may take their time: a card waits longer than in neo.
struct Asker {
    inner: Arc<ServerInteraction>,
    wait: Duration,
}

#[async_trait::async_trait]
impl TurnInteraction for Asker {
    async fn approve(
        &self,
        session: &str,
        spec: &ApprovalSpec,
        cancel: &CancellationToken,
    ) -> ApprovalDecision {
        self.inner
            .approve_with_timeout(session, spec, cancel, self.wait)
            .await
    }

    async fn resume(&self, session: &str, cancel: &CancellationToken) {
        self.inner.resume(session, cancel).await;
    }

    async fn clarify(
        &self,
        session: &str,
        questions: Vec<Question>,
        cancel: &CancellationToken,
    ) -> Result<Vec<String>, String> {
        self.inner.clarify(session, questions, cancel).await
    }
}

// ------------------------------------------------------------------ cards

/// Shows the cards of a turn in the thread that asked for it.
struct InThread {
    app: AppState,
    place: Place,
    account: String,
    thread: ChatThread,
    session: String,
    /// By card: who posted it waits to say how it ended, and what its buttons send.
    ends: Mutex<HashMap<String, (oneshot::Sender<CardEnd>, String)>>,
}

impl InThread {
    fn approval(&self, card: &str, params: &Value) {
        let (app, c) = (&self.app, &self.app.config.chat);
        let word = |k: &str| app.secrets.redact(params[k].as_str().unwrap_or_default());
        let key = params["request_id"].as_str().unwrap_or_default().to_owned();
        let command = word("command");
        let mut detail: String = command.chars().take(CARD_CHARS).collect();
        if detail.len() < command.len() {
            detail.push_str(t(
                c,
                "\n[cut: read it in neo]",
                "\n[coupé : lisez-la dans neo]",
            ));
        }
        // A block that the action cannot close.
        detail = format!("```\n{}\n```", detail.replace("```", "`\u{200b}``"));
        if let Some(from) = params["tainted_by"].as_array().filter(|a| !a.is_empty()) {
            let from: Vec<&str> = from.iter().filter_map(Value::as_str).collect();
            detail.push_str(&format!(
                "\n{} {}",
                t(
                    c,
                    "The agent has read text from outside:",
                    "L'agent a lu du texte venu de l'extérieur :"
                ),
                format::harmless(&app.secrets.redact(&from.join(", ")))
            ));
        }
        if let Some(url) = link_to(c, &self.session) {
            detail.push_str(&format!(
                "\n[{}]({url})",
                t(c, "See in neo", "Voir dans neo")
            ));
        }
        let shown = Card {
            key: key.clone(),
            title: format::harmless(&word("description")),
            detail,
            public: t(
                c,
                "⏳ An action waits for the approval of the person who asked.",
                "⏳ Une action attend l'accord de la personne qui a demandé.",
            )
            .into(),
            yes: t(c, "Approve once", "Approuver une fois").into(),
            no: t(c, "Refuse", "Refuser").into(),
        };
        lock(&app.chat.cards).insert(
            key.clone(),
            Shown {
                platform: self.thread.platform.clone(),
                channel: self.place.channel.clone(),
                session: self.session.clone(),
                title: shown.title.clone(),
                detail: shown.detail.clone(),
                account: self.account.clone(),
            },
        );
        let (tx, rx) = oneshot::channel();
        lock(&self.ends).insert(card.to_owned(), (tx, key));
        let Some(p) = app.chat.platform(&self.thread.platform) else {
            return;
        };
        let (place, account) = (self.place.clone(), self.account.clone());
        let (log, c) = (app.sessions.log.clone(), c.clone());
        tokio::spawn(async move {
            let posted = match p.card(&place, &account, &shown).await {
                Ok(id) => id,
                Err(e) => {
                    log.warn(&format!("chat: a card was not posted ({e})"));
                    return;
                }
            };
            let end = rx.await.unwrap_or(CardEnd::Withdrawn);
            let how = match end {
                CardEnd::Approved | CardEnd::Told => t(&c, "✅ Approved", "✅ Approuvé"),
                CardEnd::Denied => t(&c, "⛔ Refused", "⛔ Refusé"),
                CardEnd::TimedOut => t(
                    &c,
                    "⌛ No answer in time: refused",
                    "⌛ Pas de réponse à temps : refusé",
                ),
                CardEnd::Withdrawn => t(&c, "Not needed any more", "Plus nécessaire"),
            };
            let text = if place.private {
                format!("{how}\n{}\n{}", shown.title, shown.detail)
            } else {
                how.to_owned()
            };
            let _ = p.card_end(&place, &posted, &text).await;
        });
    }

    fn questions(&self, card: &str, params: &Value) {
        let questions: Vec<(String, Vec<String>)> = params["questions"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|q| {
                let choices = q["choices"].as_array().into_iter().flatten();
                (
                    q["question"].as_str().unwrap_or_default().to_owned(),
                    choices
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect(),
                )
            })
            .collect();
        let Some(first) = questions.first() else {
            return;
        };
        let text = question_text(&self.app, first);
        lock(&self.app.chat.questions).insert(
            self.thread.clone(),
            Asking {
                session: self.session.clone(),
                card: card.to_owned(),
                questions,
                at: 0,
            },
        );
        if let Some(p) = self.app.chat.platform(&self.thread.platform) {
            let place = self.place.clone();
            tokio::spawn(async move {
                let _ = p.say(&place, &text).await;
            });
        }
    }
}

impl CardWatch for InThread {
    fn opened(&self, card: &str, method: &str, params: &Value) {
        match method {
            "approval" => self.approval(card, params),
            _ => self.questions(card, params),
        }
    }

    fn closed(&self, card: &str, end: CardEnd) {
        if let Some((tx, key)) = lock(&self.ends).remove(card) {
            lock(&self.app.chat.cards).remove(&key);
            let _ = tx.send(end);
        }
        let mut g = lock(&self.app.chat.questions);
        if g.get(&self.thread).is_some_and(|q| q.card == card) {
            g.remove(&self.thread);
        }
    }
}

/// What a card is about, for the person who asked: `(title, detail)`.
pub(crate) fn card_for(
    app: &AppState,
    platform: &str,
    channel: &str,
    account: &str,
    key: &str,
) -> Option<(String, String)> {
    lock(&app.chat.cards)
        .get(key)
        .filter(|s| s.platform == platform && s.channel == channel && s.account == account)
        .map(|s| (s.title.clone(), s.detail.clone()))
}

/// Someone pressed a button of a card. `Err`: nothing changed, and why.
pub async fn click(
    app: &AppState,
    who: &ChatAccount,
    channel: &str,
    key: &str,
    yes: bool,
) -> Result<(), String> {
    let c = &app.config.chat;
    let gone = || {
        t(
            c,
            "This card does not wait any more.",
            "Cette carte n'attend plus.",
        )
        .to_owned()
    };
    let session = lock(&app.chat.cards)
        .get(key)
        .filter(|s| s.platform == who.platform && s.channel == channel)
        .map(|s| s.session.clone())
        .ok_or_else(gone)?;
    let Some((login, role)) = login_of(app, who).await? else {
        return Err(how_to_link(app, &who.platform));
    };
    let choice = if yes { "once" } else { "deny" };
    if !app
        .governance
        .can_access_session(&login, role, &session)
        .await
    {
        app.governance.audit(
            &login,
            "chat.approve",
            &session,
            "denied",
            json!({"choice": choice}),
        );
        return Err(t(
            c,
            "This conversation belongs to someone else.",
            "Cette conversation appartient à quelqu'un d'autre.",
        )
        .into());
    }
    let params = json!({"session_id": session, "request_id": key, "choice": choice});
    let got = answer(&app.sessions, &login, &params, Box::pin(async {})).await;
    if !got.is_ok_and(|v| v["resolved"] == 1) {
        return Err(gone());
    }
    app.governance.audit(
        &login,
        "chat.approve",
        &session,
        "ok",
        json!({"choice": choice, "platform": who.platform}),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_read_as_it_was_typed() {
        let (code, hash) = new_code().unwrap();
        assert!(code.len() == 9 && code.as_bytes()[4] == b'-', "{code}");
        for typed in [
            format!("link {code}"),
            format!("Link  {} ", code.to_lowercase()),
            format!("lier `{}`", code.replace('-', "")),
        ] {
            assert_eq!(hash_of(code_in(&typed).unwrap()), hash, "{typed}");
        }
        for other in [
            "link",
            "link me to the report",
            "link ABCD-23456",
            "ABCD-2345",
        ] {
            assert!(code_in(other).is_none(), "{other}");
        }
    }
}
