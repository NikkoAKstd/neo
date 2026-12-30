//! L'éditeur vu de l'agent : les requêtes qu'on lui adresse (permission, fichiers, terminal).
//!
//! [`Client`] est aussi la machine sur laquelle travaillent les outils locaux ([`neo_tools::local::Host`]) :
//! un fichier est lu et écrit par l'éditeur s'il sait le faire (le texte non enregistré compte, l'écriture passe
//! dans son tampon), sinon sur le disque ; une commande tourne dans son terminal, sinon ici.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use neo_core::{ApprovalDecision, ApprovalSpec, Question, TurnInteraction};
use neo_tools::local::disk::Disk;
use neo_tools::local::{sub_agent, Change, Exit, Host, Local, Ran, ReadError, Run};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use super::content::{text, title, tool_kind};
use crate::bridge::Pending;
use crate::json_out::put_line;
use crate::render::Sink;
use crate::util::{one_line, truncate};

/// Attente d'une réponse du client à une demande de permission.
const PERMISSION_TIMEOUT: Duration = Duration::from_secs(300);
/// Attente d'une réponse qui ne demande rien à la personne.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(30);
/// Attente de l'annonce d'un appel d'outil, qui passe par une autre file que sa carte.
const START_TIMEOUT: Duration = Duration::from_millis(500);

/// L'appel d'outil en cours d'une session, tel que l'éditeur l'a vu annoncé.
#[derive(Debug, Clone, Default)]
struct Call {
    id: String,
    name: String,
    /// Une carte l'a déjà pris pour sien.
    asked: bool,
    /// Il montre un diff ou un terminal.
    rich: bool,
}

pub struct Client {
    out: Sink,
    pub(super) pending: Pending,
    /// How long a card waits for its answer, in milliseconds (`tools.approval_timeout_s`).
    timeout_ms: AtomicU64,
    /// The editor takes free and multiple choice questions (`_neo/ask`).
    asks: AtomicBool,
    disk: Disk,
    reads: AtomicBool,
    writes: AtomicBool,
    terminals: AtomicBool,
    calls: Mutex<HashMap<String, Call>>,
    /// Numbers the cards that are about no announced call.
    cards: AtomicU64,
    /// Sessions dont les modifications de fichiers passent sans carte (mode `accept-edits`).
    pub(super) accept_edits: Mutex<std::collections::HashSet<String>>,
    /// Les outils locaux, pour montrer le diff d'une modification avant de l'approuver.
    pub(super) local: OnceLock<Arc<Local>>,
}

pub(super) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Une réponse JSON-RPC en résultat ou en message d'erreur.
fn result_of(answer: &Value) -> Result<Value, String> {
    if let Some(e) = answer.get("error") {
        return Err(truncate(
            &one_line(e["message"].as_str().unwrap_or("the editor refused")),
            300,
        ));
    }
    Ok(answer["result"].clone())
}

impl Client {
    /// `disk` : ce qui sert quand l'éditeur ne sait pas lire, écrire ou lancer.
    pub fn new(out: Sink, disk: Disk) -> Arc<Client> {
        Arc::new(Client {
            out,
            pending: Pending::default(),
            timeout_ms: AtomicU64::new(PERMISSION_TIMEOUT.as_millis() as u64),
            asks: AtomicBool::new(false),
            disk,
            reads: AtomicBool::new(false),
            writes: AtomicBool::new(false),
            terminals: AtomicBool::new(false),
            calls: Mutex::default(),
            cards: AtomicU64::new(1),
            accept_edits: Mutex::default(),
            local: OnceLock::new(),
        })
    }

    fn timeout(&self) -> Duration {
        Duration::from_millis(self.timeout_ms.load(Ordering::Relaxed))
    }

    pub(super) fn set_timeout(&self, d: Duration) {
        let ms = u64::try_from(d.as_millis()).unwrap_or(u64::MAX).max(1);
        self.timeout_ms.store(ms, Ordering::Relaxed);
    }

    pub(super) fn out(&self) -> &Sink {
        &self.out
    }

    /// Ce que l'éditeur sait faire (`clientCapabilities` d'`initialize`).
    pub(super) fn set_capabilities(&self, caps: &Value) {
        let on = |v: &Value| v.as_bool().unwrap_or(false);
        self.reads
            .store(on(&caps["fs"]["readTextFile"]), Ordering::Relaxed);
        self.writes
            .store(on(&caps["fs"]["writeTextFile"]), Ordering::Relaxed);
        self.asks
            .store(on(&caps["_meta"]["neo"]["ask"]), Ordering::Relaxed);
        self.terminals
            .store(on(&caps["terminal"]), Ordering::Relaxed);
    }

    /// Une mise à jour de la session.
    pub(super) fn update(&self, session: &str, update: Value) {
        put_line(
            &self.out,
            &json!({"jsonrpc": "2.0", "method": "session/update",
                    "params": {"sessionId": session, "update": update}}),
        );
    }

    /// Un appel d'outil vient d'être annoncé.
    pub(super) fn started(&self, session: &str, id: &str, name: &str) {
        let call = Call {
            id: id.to_owned(),
            name: name.to_owned(),
            ..Call::default()
        };
        lock(&self.calls).insert(session.to_owned(), call);
    }

    /// L'appel est fini : montre-t-il un diff ou un terminal ?
    pub(super) fn ended(&self, session: &str, id: &str) -> bool {
        let mut g = lock(&self.calls);
        match g.get(session) {
            Some(c) if c.id == id => g.remove(session).is_some_and(|c| c.rich),
            _ => false,
        }
    }

    /// Montre `content` sur l'appel `id`, à la place de son texte. Rien pour un sous-agent : l'éditeur ne
    /// connaît pas ses appels.
    fn show(&self, session: &str, id: &str, mut update: Value) {
        if sub_agent().is_some() {
            return;
        }
        if let Some(c) = lock(&self.calls).get_mut(session) {
            if c.id == id {
                c.rich = true;
            }
        }
        update["sessionUpdate"] = json!("tool_call_update");
        update["toolCallId"] = json!(id);
        self.update(session, update);
    }

    /// Une requête à l'éditeur. L'attente s'arrête à `cancel` ou après `wait`.
    async fn request(
        &self,
        prefix: &str,
        method: &str,
        params: Value,
        wait: Duration,
        cancel: &CancellationToken,
    ) -> Result<Value, String> {
        let (id, rx) = self
            .pending
            .open(prefix)
            .ok_or("too many questions are waiting for the editor")?;
        put_line(
            &self.out,
            &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
        );
        let answer = tokio::select! {
            biased;
            () = cancel.cancelled() => Err("the call was cancelled".to_owned()),
            () = tokio::time::sleep(wait) => Err("the editor did not answer in time".to_owned()),
            a = rx => a.map_err(|_| "the editor is gone".to_owned()),
        };
        self.pending.close(&id);
        result_of(&answer?)
    }

    async fn ask_editor(&self, method: &str, params: Value) -> Result<Value, String> {
        self.request(
            "neo-",
            method,
            params,
            ANSWER_TIMEOUT,
            &CancellationToken::new(),
        )
        .await
    }

    /// Pose une demande de permission : l'`optionId` choisi, `None` si annulé ou sans réponse.
    async fn permission(
        &self,
        session: &str,
        call: Value,
        options: Vec<Value>,
        cancel: &CancellationToken,
    ) -> Option<String> {
        let params = json!({"sessionId": session, "toolCall": call, "options": options});
        let method = "session/request_permission";
        let r = self
            .request("perm-", method, params, self.timeout(), cancel)
            .await
            .ok()?;
        let o = &r["outcome"];
        (o["outcome"] == "selected")
            .then(|| o["optionId"].as_str().map(str::to_owned))
            .flatten()
    }

    /// L'appel annoncé que la carte de l'outil `name` concerne : la carte s'affiche alors sur lui.
    async fn call_for(&self, session: &str, name: &str) -> Option<String> {
        let end = tokio::time::Instant::now() + START_TIMEOUT;
        loop {
            if let Some(c) = lock(&self.calls).get_mut(session) {
                if c.name == name && !c.asked {
                    c.asked = true;
                    return Some(c.id.clone());
                }
            }
            if tokio::time::Instant::now() >= end {
                return None;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

impl Client {
    /// A question of neo's own kind (`_neo/ask`): free text, several choices or one.
    async fn ask(
        &self,
        session: &str,
        q: &Question,
        cancel: &CancellationToken,
    ) -> Result<String, String> {
        let params = json!({"sessionId": session, "question": q.question, "choices": q.choices,
            "multiSelect": q.multi_select});
        let r = self
            .request("ask-", "_neo/ask", params, self.timeout(), cancel)
            .await
            .map_err(|_| "the user did not answer")?;
        r["answer"]
            .as_str()
            .map(str::trim)
            .filter(|a| !a.is_empty())
            .map(|a| truncate(a, 4000))
            .ok_or_else(|| "the user did not answer".to_owned())
    }
}

fn diff(c: &Change) -> Value {
    json!({"type": "diff", "path": c.path, "oldText": c.old, "newText": c.new})
}

#[async_trait::async_trait]
impl TurnInteraction for Client {
    async fn approve(
        &self,
        session: &str,
        spec: &ApprovalSpec,
        cancel: &CancellationToken,
    ) -> ApprovalDecision {
        // `shell_exec:…`, `write_file:…`: the card is about a call of that tool.
        let name = spec.pattern_key.split(':').next().unwrap_or("");
        let edit = tool_kind(name) == "edit";
        if edit && lock(&self.accept_edits).contains(session) {
            return ApprovalDecision::Once;
        }
        let mut options =
            vec![json!({"optionId": "once", "name": "Allow once", "kind": "allow_once"})];
        if spec.allow_session {
            options.push(json!({"optionId": "session", "name": "Allow for this session", "kind": "allow_always"}));
        }
        if spec.allow_permanent {
            options.push(
                json!({"optionId": "always", "name": "Always allow", "kind": "allow_always"}),
            );
        }
        options.push(json!({"optionId": "deny", "name": "Deny", "kind": "reject_once"}));
        let change = match self.local.get().filter(|_| edit) {
            Some(l) => l.preview(session, spec).await,
            None => None,
        };
        let content = match &change {
            Some(c) => json!([diff(c)]),
            None if spec.description.trim().is_empty() => {
                json!([{"type": "content", "content": text(&spec.command)}])
            }
            None => json!([{"type": "content",
                "content": text(&format!("{}\n\n{}", spec.description, spec.command))}]),
        };
        // `patch_file a.rs` : la carte dit comme l'appel, « Edit a.rs ».
        let line = spec.command.lines().next().unwrap_or("");
        let title = match line.split_once(' ') {
            Some((tool, path)) if edit && tool == name => title(name, &json!({"path": path})),
            _ => truncate(line, 120),
        };
        // The calls of a sub-agent are not announced: its card stands alone, and several may wait at once.
        let known = match sub_agent() {
            None => self.call_for(session, name).await,
            Some(_) => None,
        };
        let id = known.clone().unwrap_or_else(|| {
            let n = self.cards.fetch_add(1, Ordering::Relaxed);
            format!("card-{name}-{n}")
        });
        let kind = if known.is_some() {
            tool_kind(name)
        } else {
            "execute"
        };
        let mut call = json!({"toolCallId": id, "title": title, "kind": kind,
            "status": "pending", "content": content});
        if let Some(c) = &change {
            call["locations"] = json!([{"path": c.path}]);
        }
        let picked = self.permission(session, call, options, cancel).await;
        let decision = match picked.as_deref() {
            Some("once") => ApprovalDecision::Once,
            Some("session") if spec.allow_session => ApprovalDecision::Session,
            Some("always") if spec.allow_permanent => ApprovalDecision::Always,
            _ => ApprovalDecision::Deny,
        };
        if let (Some(l), ApprovalDecision::Deny) = (self.local.get().filter(|_| edit), &decision) {
            l.refused(session, spec);
        }
        if let (Some(id), false) = (known, matches!(decision, ApprovalDecision::Deny)) {
            self.update(
                session,
                json!({"sessionUpdate": "tool_call_update", "toolCallId": id, "status": "in_progress"}),
            );
        }
        decision
    }

    async fn clarify(
        &self,
        session: &str,
        questions: Vec<Question>,
        cancel: &CancellationToken,
    ) -> Result<Vec<String>, String> {
        let mut answers = Vec::with_capacity(questions.len());
        if self.asks.load(Ordering::Relaxed) {
            let _ = self.call_for(session, "clarify").await;
        }
        for q in &questions {
            if self.asks.load(Ordering::Relaxed) {
                answers.push(self.ask(session, q, cancel).await?);
                continue;
            }
            if q.choices.is_empty() || q.multi_select {
                return Err(
                    "the editor can only answer questions that offer a single choice: ask this one \
                     in your reply, the user answers with the next message"
                        .into(),
                );
            }
            let options: Vec<Value> = q
                .choices
                .iter()
                .enumerate()
                .map(|(i, c)| json!({"optionId": i.to_string(), "name": truncate(c, 80), "kind": "allow_once"}))
                .collect();
            let title = truncate(q.question.lines().next().unwrap_or("Question"), 120);
            let call = json!({"toolCallId": "question", "title": title, "kind": "think",
                "status": "pending",
                "content": [{"type": "content", "content": text(&q.question)}]});
            let picked = self
                .permission(session, call, options, cancel)
                .await
                .ok_or("the user did not answer")?;
            let choice = picked
                .parse::<usize>()
                .ok()
                .and_then(|i| q.choices.get(i))
                .ok_or("unknown choice")?;
            answers.push(choice.clone());
        }
        Ok(answers)
    }
}

#[async_trait::async_trait]
impl Host for Client {
    async fn read_text(&self, session: &str, path: &Path) -> Result<String, ReadError> {
        if !self.reads.load(Ordering::Relaxed) || !path.exists() {
            return self.disk.read_text(session, path).await;
        }
        let params = json!({"sessionId": session, "path": path});
        match self.ask_editor("fs/read_text_file", params).await {
            Ok(v) if v["content"].is_string() => Ok(v["content"].as_str().unwrap_or("").to_owned()),
            // A file the editor will not open (too large, excluded from the project) is on the disk.
            _ => self.disk.read_text(session, path).await,
        }
    }

    async fn write_text(&self, session: &str, path: &Path, text: &str) -> Result<(), String> {
        if !self.writes.load(Ordering::Relaxed) {
            return self.disk.write_text(session, path, text).await;
        }
        let params = json!({"sessionId": session, "path": path, "content": text});
        self.ask_editor("fs/write_text_file", params)
            .await
            .map(|_| ())
            .map_err(|e| format!("the editor could not write the file: {e}"))
    }

    async fn run(&self, run: Run<'_>) -> Result<Ran, String> {
        if !self.terminals.load(Ordering::Relaxed) {
            return self.disk.run(run).await;
        }
        let mut params = json!({"sessionId": run.session, "command": "/bin/sh",
            "args": ["-c", run.command], "cwd": run.cwd, "outputByteLimit": run.max_output});
        let made = self.ask_editor("terminal/create", params.clone()).await;
        let made = made.map_err(|e| format!("the editor could not open a terminal: {e}"))?;
        let Some(id) = made["terminalId"].as_str() else {
            return Err("the editor opened no terminal".into());
        };
        self.show(
            run.session,
            run.call_id,
            json!({"content": [{"type": "terminal", "terminalId": id}]}),
        );
        params = json!({"sessionId": run.session, "terminalId": id});
        let deadline = tokio::time::Instant::now() + run.timeout;
        let wait = self
            .request(
                "neo-",
                "terminal/wait_for_exit",
                params.clone(),
                run.timeout,
                run.cancel,
            )
            .await;
        let exit = match &wait {
            Ok(_) => None,
            Err(_) if run.cancel.is_cancelled() => Some(Exit::Cancelled),
            Err(_) if tokio::time::Instant::now() >= deadline => Some(Exit::TimedOut),
            Err(_) => None,
        };
        if wait.is_err() {
            let _ = self.ask_editor("terminal/kill", params.clone()).await;
        }
        let out = self.ask_editor("terminal/output", params.clone()).await;
        let _ = self.ask_editor("terminal/release", params).await;
        let status = match (&exit, wait) {
            (None, Err(e)) => return Err(format!("the terminal of the editor failed: {e}")),
            (_, w) => w.unwrap_or_default(),
        };
        let out = out.unwrap_or_default();
        Ok(Ran {
            output: out["output"].as_str().unwrap_or("").to_owned(),
            truncated: out["truncated"].as_bool().unwrap_or(false),
            exit: exit.unwrap_or_else(|| match (&status["exitCode"], &status["signal"]) {
                (Value::Number(n), _) => Exit::Code(n.as_i64().unwrap_or(-1) as i32),
                (_, Value::String(s)) => Exit::Signal(s.clone()),
                _ => Exit::Signal("unknown".into()),
            }),
        })
    }

    fn changed(&self, session: &str, call_id: &str, change: &Change) {
        self.show(
            session,
            call_id,
            json!({"content": [diff(change)], "locations": [{"path": change.path}]}),
        );
    }
}
