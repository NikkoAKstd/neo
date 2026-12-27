//! A conversation held on the server: its turns drawn here as they come, its cards answered here, and the
//! connection taken up again when it breaks (a turn goes on without us).

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use neo_core::{AgentEvent, ApprovalDecision, ApprovalSpec, Question, TurnInteraction};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::server::{Frame, Link, Refusal, Server};
use crate::chat::{ChatOpts, TurnEnd};
use crate::front::TerminalFront;
use crate::json_out::{Collected, JsonRenderer};
use crate::render::{put, Renderer, Sink};
use crate::term::{Input, Terminal};
use crate::util::one_line;
use crate::{CliError, Result};

/// The server's word for a conversation that already runs a turn.
const BUSY: i64 = 4009;
/// Seconds between two tries to reach the server again.
const RETRIES: [u64; 9] = [0, 1, 2, 4, 8, 15, 30, 30, 30];
/// How long an interrupted turn has to say it stopped.
const LAST_WORDS: Duration = Duration::from_secs(10);
/// How often to ask whether the sub-agents we wait for are still there.
const LOOK: Duration = Duration::from_secs(3);

pub struct Talk {
    pub server: Arc<Server>,
    pub term: Arc<dyn Terminal>,
    pub out: Sink,
    pub err: Sink,
    pub opts: ChatOpts,
    /// The id of the conversation, the one to resume it with.
    pub id: String,
    pub title: String,
    /// What the server last said of the conversation: model, modes, usage.
    pub info: Value,
    pub last: Option<Collected>,
    link: Link,
    rx: mpsc::UnboundedReceiver<Frame>,
    /// Its id on the server for as long as it is loaded there: what the events carry.
    live: String,
    /// Frames read while a card was open.
    later: VecDeque<Frame>,
    running: bool,
    /// The answer of the running turn, as far as it came.
    streamed: String,
}

/// How the frames of a turn are written.
enum View {
    Text(Box<Renderer>),
    Json(JsonRenderer),
}

impl View {
    fn handle(&mut self, ev: AgentEvent) {
        match self {
            View::Text(r) => r.handle(ev),
            View::Json(r) => r.handle(ev),
        }
    }
}

/// Which conversation to open.
pub enum Which {
    New,
    /// Its id, or the first characters of it.
    Resume(String),
    Last,
}

/// What a turn is waited for.
#[derive(Clone, Copy, PartialEq)]
enum Until {
    /// Our message has its answer, and the sub-agents it started are done.
    Answered,
    /// Nothing runs any more (a turn started from another screen, or by a sub-agent).
    Idle,
}

impl Talk {
    pub async fn open(
        server: Server,
        which: Which,
        term: Arc<dyn Terminal>,
        out: Sink,
        err: Sink,
        opts: ChatOpts,
    ) -> Result<Talk> {
        let server = Arc::new(server);
        let (link, rx) = server.open(term.interactive()).await?;
        let mut talk = Talk {
            server,
            term,
            out,
            err,
            opts,
            id: String::new(),
            title: String::new(),
            info: Value::Null,
            last: None,
            link,
            rx,
            live: String::new(),
            later: VecDeque::new(),
            running: false,
            streamed: String::new(),
        };
        match which {
            Which::New => talk.create().await?,
            Which::Resume(id) => talk.resume(&id).await?,
            Which::Last => {
                let last = talk.call("session.most_recent", json!({})).await?;
                let id = last["session_id"]
                    .as_str()
                    .ok_or_else(|| CliError("no session to continue".into()))?;
                talk.enter(id).await?;
            }
        }
        talk.apply().await?;
        Ok(talk)
    }

    /// A call of the server, with its refusal as an error.
    pub async fn call(&self, method: &str, params: Value) -> Result<Value> {
        Ok(self.link.call(method, params).await?)
    }

    /// A call about this conversation.
    pub async fn ask(&self, method: &str, mut params: Value) -> Result<Value> {
        params["session_id"] = json!(self.live);
        self.call(method, params).await
    }

    pub async fn set(&mut self, key: &str, value: &str) -> Result<Value> {
        self.ask("config.set", json!({"key": key, "value": value}))
            .await
    }

    /// The server keeps any name it is given: one it does not declare is refused here.
    pub async fn choose_model(&mut self, name: &str, declared: &[String]) -> Result<()> {
        if !declared.is_empty() && !declared.iter().any(|d| d == name) {
            return Err(CliError(format!(
                "{} declares no model {name:?} ({})",
                self.server.host(),
                declared.join(", ")
            )));
        }
        let done = self.set("model", name).await?;
        self.info["model"] = json!(done["value"].as_str().unwrap_or(name));
        Ok(())
    }

    /// The options of the command line, on this conversation.
    async fn apply(&mut self) -> Result<()> {
        if let Some(m) = self.opts.model.clone() {
            let names = super::repl::models(self).await;
            self.choose_model(&m, &names).await?;
        }
        if self.opts.yolo {
            self.set("yolo", "1").await?;
            self.info["yolo"] = json!(true);
        }
        if self.opts.plan {
            self.set("plan_mode", "on").await?;
            self.info["plan_mode"] = json!(true);
        }
        Ok(())
    }

    /// Another conversation, with the profile, the model and the modes asked on the command line.
    pub async fn renew(&mut self, profile: Option<&str>) -> Result<()> {
        let before = self.opts.profile.clone();
        if let Some(p) = profile {
            self.opts.profile = Some(p.to_owned());
        }
        if let Err(e) = self.create().await {
            self.opts.profile = before;
            return Err(e);
        }
        self.apply().await
    }

    async fn create(&mut self) -> Result<()> {
        let mut p = json!({"cols": 100, "source": "cli"});
        for (k, v) in [("profile", &self.opts.profile), ("cwd", &self.opts.cwd)] {
            if let Some(v) = v {
                p[k] = json!(v);
            }
        }
        let made = self.call("session.create", p).await?;
        self.settle(
            &made,
            made["stored_session_id"].as_str().unwrap_or_default(),
        );
        self.title.clear();
        Ok(())
    }

    fn settle(&mut self, answer: &Value, id: &str) {
        self.live = answer["session_id"].as_str().unwrap_or_default().to_owned();
        self.id = id.to_owned();
        self.info = answer["info"].clone();
        self.later.clear();
        self.running = false;
        self.streamed.clear();
    }

    /// The conversations with something in them, the last used first; not those of the automations.
    pub async fn sessions(&self) -> Result<Vec<Value>> {
        let mut all = self.call("session.list", json!({"limit": 200})).await?;
        let hidden = crate::engine::background_sources();
        let mut rows = match all["sessions"].take() {
            Value::Array(rows) => rows,
            _ => Vec::new(),
        };
        rows.retain(|s| {
            s["message_count"].as_i64() != Some(0)
                && !hidden.iter().any(|h| s["source"].as_str() == Some(h))
        });
        Ok(rows)
    }

    pub async fn resume(&mut self, spec: &str) -> Result<()> {
        let rows = self.call("session.list", json!({"limit": 200})).await?;
        let ids: Vec<&str> = rows["sessions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s["id"].as_str())
            .filter(|id| id.starts_with(spec))
            .collect();
        let id = match ids.as_slice() {
            // Older than the list, perhaps: the server knows.
            [] => spec,
            [one] => one,
            many if many.contains(&spec) => spec,
            many => {
                return Err(CliError(format!(
                    "{} sessions start with {spec:?}; give more characters",
                    many.len()
                )))
            }
        };
        self.enter(id).await
    }

    /// Goes into a conversation; what it says of a turn in progress is taken up by the next message.
    async fn enter(&mut self, id: &str) -> Result<()> {
        let got = self
            .call(
                "session.resume",
                json!({"session_id": id, "cols": 100, "source": "cli", "omit_messages": true}),
            )
            .await?;
        self.settle(&got, got["session_key"].as_str().unwrap_or(id));
        self.running = got["running"] == true;
        self.cards(&got);
        self.title = got["info"]["title"].as_str().unwrap_or_default().to_owned();
        Ok(())
    }

    /// The cards open in a conversation we come (back) to.
    fn cards(&mut self, resumed: &Value) {
        for c in resumed["open_requests"].as_array().into_iter().flatten() {
            self.later.push_back(Frame::Ask {
                id: c["id"].as_str().unwrap_or_default().to_owned(),
                method: c["method"].as_str().unwrap_or_default().to_owned(),
                params: c["params"].clone(),
            });
        }
    }

    /// The last messages, as the server shows them.
    pub async fn messages(&self) -> Result<Vec<Value>> {
        let mut got = self
            .call(
                "session.resume",
                json!({"session_id": self.id, "cols": 100, "source": "cli"}),
            )
            .await?;
        Ok(match got["messages"].take() {
            Value::Array(rows) => rows,
            _ => Vec::new(),
        })
    }

    pub fn style(&self) -> crate::ui::Style {
        crate::ui::Style::new(self.opts.color)
    }

    pub fn say(&self, text: &str) {
        if !self.opts.quiet {
            put(&self.err, &format!("{text}\n"));
        }
    }

    fn view(&self) -> View {
        if self.opts.output.is_json() {
            let r = JsonRenderer::new(self.out.clone(), self.opts.output);
            r.init(&self.id);
            return View::Json(r);
        }
        let mut r = Renderer::new(
            self.out.clone(),
            self.err.clone(),
            self.opts.quiet,
            self.opts.show_reasoning,
            self.opts.color,
        )
        .with_waiting_line();
        if let Some(width) = self.opts.markdown {
            r = r.with_markdown(width);
        }
        View::Text(Box::new(r))
    }

    fn close(&mut self, view: View) {
        match view {
            View::Text(mut r) => r.finish(),
            View::Json(r) => self.last = Some(r.got),
        }
    }

    /// Our message and its answer.
    pub async fn send(&mut self, text: &str, cancel: CancellationToken) -> Result<TurnEnd> {
        self.catch_up(&cancel).await?;
        let mut view = self.view();
        let end = self.exchange(text, &mut view, &cancel).await;
        self.close(view);
        // The state after the turn (usage, plan approved) comes right behind its end.
        let state = async {
            while let Some(f) = self.rx.recv().await {
                let last = matches!(&f, Frame::Lost)
                    || matches!(&f, Frame::Event { kind, .. } if kind == "session.info");
                self.later.push_back(f);
                if last {
                    break;
                }
            }
        };
        let _ = tokio::time::timeout(Duration::from_millis(300), state).await;
        self.refresh();
        end
    }

    /// Takes in what the server said of the state of the conversation; the rest waits for its turn.
    pub fn refresh(&mut self) {
        while let Ok(f) = self.rx.try_recv() {
            self.later.push_back(f);
        }
        for f in std::mem::take(&mut self.later) {
            match f {
                Frame::Event {
                    kind,
                    session,
                    payload,
                } if session == self.live && kind.starts_with("session.") => {
                    self.learn(&kind, payload);
                }
                f => self.later.push_back(f),
            }
        }
    }

    async fn exchange(
        &mut self,
        text: &str,
        view: &mut View,
        cancel: &CancellationToken,
    ) -> Result<TurnEnd> {
        self.streamed.clear();
        loop {
            match self
                .link
                .call(
                    "prompt.submit",
                    json!({"session_id": self.live, "text": text}),
                )
                .await
            {
                Ok(_) => {
                    self.running = true;
                    return self.follow(view, cancel, Until::Answered).await;
                }
                Err(Refusal::Error { code: BUSY, .. }) => {
                    self.say("another turn is running in this conversation; yours comes next");
                    self.running = true;
                    if self.follow(view, cancel, Until::Idle).await? == TurnEnd::Interrupted {
                        return Ok(TurnEnd::Interrupted);
                    }
                    self.streamed.clear();
                }
                Err(Refusal::Error { message, .. }) => return Err(CliError(message)),
                Err(Refusal::Lost) => {
                    let got = self.reconnect(cancel).await?;
                    let ours = |v: &Value| v.as_str().is_some_and(|t| t.trim() == text.trim());
                    // It may have arrived before the connection broke.
                    if ours(&got["inflight"]["user"]) {
                        self.running = true;
                        self.show_rest(view, got["inflight"]["assistant"].as_str().unwrap_or(""));
                        return self.follow(view, cancel, Until::Answered).await;
                    }
                    let rows = got["messages"].as_array().cloned().unwrap_or_default();
                    if let Some(at) = rows.iter().rposition(|m| m["role"] == "user") {
                        if ours(&rows[at]["text"]) && at + 1 < rows.len() {
                            return Ok(self.concluded(view, &got));
                        }
                    }
                }
            }
        }
    }

    /// Shows what happened since the last line was typed here.
    async fn catch_up(&mut self, cancel: &CancellationToken) -> Result<()> {
        self.refresh();
        let news = self.running
            || self.later.iter().any(|f| match f {
                Frame::Event { kind, session, .. } => {
                    *session == self.live
                        && matches!(kind.as_str(), "message.start" | "message.delta")
                }
                Frame::Ask { .. } => true,
                Frame::Lost => false,
            });
        if !news {
            // Only the state of the conversation, or a connection to take up again.
            while let Some(f) = self.later.pop_front() {
                match f {
                    Frame::Event {
                        kind,
                        session,
                        payload,
                    } if session == self.live => {
                        self.learn(&kind, payload);
                    }
                    Frame::Lost => {
                        self.reconnect(cancel).await?;
                    }
                    _ => {}
                }
            }
            if !self.running {
                return Ok(());
            }
        }
        self.say(&self.style().dim("… meanwhile, in this conversation"));
        let mut view = self.view();
        let end = self.follow(&mut view, cancel, Until::Idle).await;
        self.close(view);
        end.map(|_| ())
    }

    /// The state of the conversation an event carries.
    fn learn(&mut self, kind: &str, payload: Value) {
        match kind {
            "session.info" => {
                if let Some(t) = payload["title"].as_str() {
                    self.title = t.to_owned();
                }
                self.info = payload;
            }
            "session.title" => {
                if let Some(t) = payload["title"].as_str() {
                    self.title = t.to_owned();
                }
            }
            _ => {}
        }
    }

    /// Draws the frames until the end `until` asks for. Cancelling stops the turn on the server.
    async fn follow(
        &mut self,
        view: &mut View,
        cancel: &CancellationToken,
        until: Until,
    ) -> Result<TurnEnd> {
        let mut stopped: Option<Instant> = None;
        // The turn is over but its sub-agents work: their report makes another turn.
        let mut waited: Option<TurnEnd> = None;
        let mut gone = 0;
        let mut ticker = None;
        let mut last = TurnEnd::Completed { usage: None };
        loop {
            if until == Until::Idle && !self.running && self.later.is_empty() && self.rx.is_empty()
            {
                return Ok(last);
            }
            if stopped.is_some_and(|t| t.elapsed() > LAST_WORDS) {
                self.running = false;
                return Ok(TurnEnd::Interrupted);
            }
            let frame = match self.later.pop_front() {
                Some(f) => f,
                None => tokio::select! {
                    f = self.rx.recv() => f.unwrap_or(Frame::Lost),
                    () = cancel.cancelled(), if stopped.is_none() => {
                        stopped = Some(Instant::now());
                        // Our stop also stops the sub-agents.
                        let _ = self.ask("session.interrupt", json!({})).await;
                        if waited.is_some() {
                            return Ok(TurnEnd::Interrupted);
                        }
                        continue;
                    }
                    () = tokio::time::sleep(LOOK), if stopped.is_some() || waited.is_some() => {
                        if let (Some(end), false) = (&waited, self.running) {
                            let subs = self.ask("subagent.list", json!({})).await;
                            let none = subs.is_ok_and(|v| {
                                v["subagents"].as_array().is_none_or(Vec::is_empty)
                            });
                            gone = if none { gone + 1 } else { 0 };
                            if gone > 1 {
                                return Ok(end.clone());
                            }
                        }
                        continue;
                    }
                },
            };
            match frame {
                Frame::Event { session, .. } if session != self.live => {}
                Frame::Event { kind, payload, .. } => {
                    if kind == "message.start" {
                        self.running = true;
                        self.streamed.clear();
                        ticker = None;
                    }
                    if let Some(t) = payload["text"].as_str().filter(|_| kind == "message.delta") {
                        self.streamed.push_str(t);
                    }
                    let subs = payload["usage"]["active_subagents"].as_u64().unwrap_or(0);
                    let Some(ev) = event(&kind, &payload) else {
                        self.learn(&kind, payload);
                        continue;
                    };
                    let end = match &ev {
                        AgentEvent::MessageComplete { usage, .. } => {
                            Some(TurnEnd::Completed { usage: *usage })
                        }
                        AgentEvent::Interrupted => Some(TurnEnd::Interrupted),
                        AgentEvent::Error(e) => Some(TurnEnd::Failed(e.clone())),
                        _ => None,
                    };
                    view.handle(ev);
                    let Some(end) = end else { continue };
                    self.running = false;
                    last = end.clone();
                    if until == Until::Idle {
                        continue;
                    }
                    if subs == 0 || stopped.is_some() || end == TurnEnd::Interrupted {
                        return Ok(end);
                    }
                    (waited, gone) = (Some(end), 0);
                    if self.opts.color && !self.opts.quiet && !self.opts.output.is_json() {
                        let t = crate::status::Ticker::start();
                        t.show("waiting for the sub-agents (Ctrl-C stops them)");
                        ticker = Some(t);
                    }
                }
                Frame::Ask { id, method, params } => self.card(id, &method, params, cancel).await,
                Frame::Lost => {
                    ticker = None;
                    let got = self.reconnect(cancel).await?;
                    if self.running {
                        self.show_rest(view, got["inflight"]["assistant"].as_str().unwrap_or(""));
                    } else if waited.is_none() {
                        last = self.concluded(view, &got);
                        if until == Until::Answered {
                            return Ok(last);
                        }
                    }
                }
            }
            let _ = &ticker;
        }
    }

    /// What of the answer was written while we were away.
    fn show_rest(&mut self, view: &mut View, whole: &str) {
        let rest = rest(&self.streamed, whole).to_owned();
        if !rest.is_empty() {
            self.streamed.push_str(&rest);
            view.handle(AgentEvent::MessageDelta(rest));
        }
    }

    /// The turn ended while we were away: how, from the messages kept.
    fn concluded(&mut self, view: &mut View, resumed: &Value) -> TurnEnd {
        let last = resumed["messages"].as_array().and_then(|m| m.last());
        match last.filter(|m| m["role"] == "assistant") {
            Some(m) => {
                let text = m["text"].as_str().unwrap_or_default().trim_end().to_owned();
                self.show_rest(view, &text);
                view.handle(AgentEvent::MessageComplete {
                    text,
                    usage: None,
                    cut: m["display_kind"] == neo_core::DISPLAY_CUT,
                });
                TurnEnd::Completed { usage: None }
            }
            None => {
                let why = "the turn was cut short while the connection was down".to_owned();
                view.handle(AgentEvent::Error(why.clone()));
                TurnEnd::Failed(why)
            }
        }
    }

    /// Reaches the server again and comes back to the conversation; what `session.resume` says of it.
    async fn reconnect(&mut self, cancel: &CancellationToken) -> Result<Value> {
        crate::status::clear();
        self.say(&self.style().yellow("… connection lost, reconnecting"));
        let mut why = CliError("the connection to the server was lost".into());
        for wait in RETRIES {
            tokio::select! {
                () = cancel.cancelled() => return Err(why),
                () = tokio::time::sleep(Duration::from_secs(wait)) => {}
            }
            match self.back().await {
                Ok(got) => {
                    self.say(&self.style().dim("… connected again"));
                    return Ok(got);
                }
                Err(e) => why = e,
            }
        }
        Err(CliError(format!(
            "{why} (resume with neo --server {} -r {})",
            self.server.shown(),
            self.id
        )))
    }

    async fn back(&mut self) -> Result<Value> {
        let (link, rx) = self.server.open(self.term.interactive()).await?;
        (self.link, self.rx) = (link, rx);
        let got = self
            .call(
                "session.resume",
                json!({"session_id": self.id, "cols": 100, "source": "cli"}),
            )
            .await?;
        self.live = got["session_id"].as_str().unwrap_or_default().to_owned();
        self.info = got["info"].clone();
        self.running = got["running"] == true;
        self.later.clear();
        self.cards(&got);
        Ok(got)
    }

    /// Shows a card and sends the answer, unless the server takes it back first (answered on another
    /// screen, turn stopped).
    async fn card(&mut self, id: String, method: &str, params: Value, cancel: &CancellationToken) {
        let taken_back = CancellationToken::new();
        let wait = params["timeout_s"]
            .as_f64()
            .filter(|t| *t > 0.0 && *t < 1e6);
        let front = TerminalFront::new(
            self.term.clone(),
            wait.map_or(Duration::from_secs(3600), Duration::from_secs_f64),
        );
        let term = self.term.clone();
        let mut answers = match method {
            "approval" => Box::pin(approval(&front, &params, &taken_back))
                as std::pin::Pin<Box<dyn std::future::Future<Output = Vec<Value>> + Send + '_>>,
            "clarify" => Box::pin(clarify(&front, term, &params, &taken_back)),
            _ => return,
        };
        let mut open = true;
        let answers = loop {
            tokio::select! {
                a = &mut answers => break a,
                f = self.rx.recv(), if open => match f.unwrap_or(Frame::Lost) {
                    Frame::Event { kind, payload, .. } if kind == "request.cancel" && payload["id"] == json!(id) => {
                        open = false;
                        taken_back.cancel();
                    }
                    f => {
                        if f == Frame::Lost {
                            open = false;
                            taken_back.cancel();
                        }
                        self.later.push_back(f);
                    }
                },
                () = cancel.cancelled(), if open => {
                    open = false;
                    taken_back.cancel();
                }
            }
        };
        if taken_back.is_cancelled() {
            self.term.say("\n   no longer waiting for an answer here\n");
            return;
        }
        let call = if method == "approval" {
            "approval.respond"
        } else {
            "clarify.lock"
        };
        for mut a in answers {
            if method == "clarify" {
                a["request_id"] = json!(id);
            }
            if let Err(e) = self.ask(call, a).await {
                self.say(&format!("the answer did not arrive: {e}"));
                break;
            }
        }
    }
}

async fn approval(front: &TerminalFront, p: &Value, gone: &CancellationToken) -> Vec<Value> {
    let text = |k: &str| p[k].as_str().unwrap_or_default().to_owned();
    let offers = |c: &str| {
        p["choices"]
            .as_array()
            .is_some_and(|a| a.iter().any(|x| x == c))
    };
    let spec = ApprovalSpec {
        command: text("command"),
        description: text("description"),
        pattern_key: text("pattern_key"),
        allow_session: offers("session"),
        allow_permanent: offers("always"),
        tainted_by: Vec::new(),
    };
    let choice = match front.approve("", &spec, gone).await {
        ApprovalDecision::Once => "once",
        ApprovalDecision::Session => "session",
        ApprovalDecision::Always => "always",
        _ => "deny",
    };
    vec![json!({"choice": choice, "request_id": p["request_id"]})]
}

async fn clarify(
    front: &TerminalFront,
    term: Arc<dyn Terminal>,
    p: &Value,
    gone: &CancellationToken,
) -> Vec<Value> {
    let mut out = Vec::new();
    for q in p["questions"].as_array().into_iter().flatten() {
        let qid = q["qid"].as_str().unwrap_or_default();
        let answer = if qid == "plan_review" {
            review(
                term.as_ref(),
                q["question"].as_str().unwrap_or_default(),
                gone,
            )
            .await
        } else {
            let choices = q["choices"].as_array().into_iter().flatten();
            let question = Question {
                qid: qid.to_owned(),
                question: q["question"].as_str().unwrap_or_default().to_owned(),
                choices: choices
                    .filter_map(|c| c.as_str().map(str::to_owned))
                    .collect(),
                multi_select: q["multi_select"] == true,
            };
            let got = front.clarify("", vec![question], gone).await;
            got.ok()
                .and_then(|mut a| a.pop())
                .filter(|a| !a.is_empty())
                .unwrap_or_else(|| "(the user did not answer)".into())
        };
        out.push(json!({"question_id": qid, "answer": answer}));
    }
    out
}

/// The steps the agent proposes: Enter takes them, a sentence says what to change.
async fn review(term: &dyn Terminal, plan: &str, gone: &CancellationToken) -> String {
    let _hold = crate::status::hold();
    let plan: Value = serde_json::from_str(plan).unwrap_or_default();
    let mut card = String::from("\n?  The steps the agent proposes\n");
    for (i, s) in plan["steps"].as_array().into_iter().flatten().enumerate() {
        let text = one_line(s["content"].as_str().unwrap_or_default());
        card.push_str(&format!("   {}. {text}\n", i + 1));
    }
    term.say(&card);
    let typed = tokio::select! {
        biased;
        () = gone.cancelled() => return String::new(),
        got = term.read_line("   Enter accepts them, or say what to change > ", false) => got,
    };
    match typed {
        Input::Line(l) if l.trim().is_empty() => json!({"decision": "accept"}),
        Input::Line(l) => json!({"decision": "reject", "comment": l.trim()}),
        _ => json!({"decision": "reject"}),
    }
    .to_string()
}

/// What `whole` adds to what was already written: the longest end of `shown` that `whole` starts with is
/// not written twice.
fn rest<'a>(shown: &str, whole: &'a str) -> &'a str {
    let shown = shown.trim_end();
    let mut cuts = whole
        .char_indices()
        .map(|(i, _)| i)
        .chain([whole.len()])
        .rev();
    cuts.find(|i| shown.ends_with(whole[..*i].trim_end()))
        .map_or(whole, |i| &whole[i..])
}

/// An event of the server as the agent told it.
fn event(kind: &str, p: &Value) -> Option<AgentEvent> {
    let text = |k: &str| p[k].as_str().unwrap_or_default().to_owned();
    let number = |k: &str| p[k].as_u64().unwrap_or(0);
    Some(match kind {
        "message.start" => AgentEvent::MessageStart,
        "message.delta" => AgentEvent::MessageDelta(text("text")),
        "reasoning.delta" => AgentEvent::ReasoningDelta(text("text")),
        "tool.generating" => AgentEvent::ToolGenerating { name: text("name") },
        "tool.start" => AgentEvent::ToolStart {
            tool_id: text("tool_id"),
            name: text("name"),
            args: p["args"].clone(),
        },
        "tool.complete" => {
            let r = &p["result"];
            let (result, error) = outcome(r);
            AgentEvent::ToolComplete {
                tool_id: text("tool_id"),
                name: text("name"),
                args: p["args"].clone(),
                duration_s: p["duration_s"].as_f64().unwrap_or(0.0),
                result,
                error,
            }
        }
        "message.complete" if p["status"] == "interrupted" => AgentEvent::Interrupted,
        "message.complete" => {
            let n = |k: &str| p["usage"][k].as_u64().and_then(|n| u32::try_from(n).ok());
            AgentEvent::MessageComplete {
                text: text("text"),
                usage: n("prompt").zip(n("completion")),
                cut: p["finish_reason"] == "length",
            }
        }
        "error" => AgentEvent::Error(text("message")),
        "status.update" => match p["kind"].as_str()? {
            "rate_limited" => AgentEvent::RateLimited {
                retry_in_s: p["retry_in_s"].as_u64()? as _,
                attempt: number("attempt") as _,
                max: number("max") as _,
                reason: text("reason"),
            },
            "compacting" => AgentEvent::Compacting,
            "compacted" => {
                let said = text("text");
                let n: Vec<u64> = said
                    .split(|c: char| !c.is_ascii_digit())
                    .filter_map(|n| n.parse().ok())
                    .collect();
                match n[..] {
                    [removed, before, after] => AgentEvent::Compacted {
                        removed: removed as _,
                        before_tokens: before as _,
                        after_tokens: after as _,
                    },
                    _ => AgentEvent::CompactionFailed,
                }
            }
            "fallback" => AgentEvent::ModelFallback {
                from: text("from"),
                to: text("to"),
                reason: serde_json::from_value(p["reason"].clone()).ok()?,
            },
            "routed" => AgentEvent::Routed {
                tier: text("tier"),
                effort: p["effort"].as_str().map(str::to_owned),
                model: text("model"),
                fallback: serde_json::from_value(p["fallback"].clone()).ok()?,
            },
            _ => return None,
        },
        _ => return None,
    })
}

/// The text of a tool's result, and whether it failed.
fn outcome(r: &Value) -> (String, bool) {
    if let Some(e) = r["error"].as_str().filter(|e| !e.is_empty()) {
        return (e.to_owned(), true);
    }
    let text = [&r["output"], &r["result"], &r["user_summary"]]
        .iter()
        .find_map(|v| v.as_str())
        .map_or_else(|| r.to_string(), str::to_owned);
    let failed = r["exit_code"].as_i64().is_some_and(|c| c != 0);
    (text, failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_written_while_away_is_not_written_twice() {
        assert_eq!(rest("Bon", "Bonjour à tous"), "jour à tous");
        assert_eq!(rest("I look. Bonjour", "Bonjour"), "");
        assert_eq!(rest("I look.", "Bonjour"), "Bonjour");
        assert_eq!(rest("", "é"), "é");
        assert_eq!(rest("été ", "été "), "");
    }

    #[test]
    fn events_are_read_back_as_the_agent_told_them() {
        let ran = json!({"tool_id": "1", "name": "shell_exec", "args": {}, "duration_s": 0.5,
            "result": {"output": "no", "exit_code": 2, "error": null}});
        assert!(matches!(
            event("tool.complete", &ran),
            Some(AgentEvent::ToolComplete { error: true, result, .. }) if result == "no"
        ));
        let done =
            json!({"text": "ok", "status": "complete", "usage": {"prompt": 5, "completion": 2}});
        assert!(matches!(
            event("message.complete", &done),
            Some(AgentEvent::MessageComplete {
                usage: Some((5, 2)),
                ..
            })
        ));
        let cut = json!({"text": "o", "status": "interrupted"});
        assert!(matches!(
            event("message.complete", &cut),
            Some(AgentEvent::Interrupted)
        ));
        let small = json!({"kind": "compacted", "text": "✓ Context compressed: 12 messages summarized (~9000 -> ~800 tokens)"});
        assert!(matches!(
            event("status.update", &small),
            Some(AgentEvent::Compacted { removed: 12, .. })
        ));
        assert!(event("session.info", &json!({})).is_none());
    }
}
