//! `neo acp` : Neo comme agent de l'Agent Client Protocol (Zed, JetBrains, VS Code, Neovim…).
//!
//! JSON-RPC 2.0 sur stdio, un message par ligne. Le client lance `neo acp`, appelle `initialize`, ouvre une
//! session (`session/new`, `session/load`, `session/resume`) puis envoie des `session/prompt` ; l'agent répond par
//! des notifications `session/update` (texte, raisonnement, appels d'outils, diffs, plan) puis par le
//! `stopReason`. Les cartes d'approbation deviennent des `session/request_permission` ; les questions `clarify` à
//! choix aussi, ou des `_neo/ask` (texte libre, plusieurs choix) si l'éditeur les prend. Les fichiers et les commandes passent par l'éditeur (`client.rs`).
//!
//! stdout ne porte QUE du protocole : tout le reste (notes, erreurs) va sur stderr.

mod client;
mod content;
pub mod install;
mod subagents;

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use neo_core::{AgentEvent, TurnOutcome};
use neo_store::{
    ArchivedFilter, MessageOrder, SessionId, SessionOrder, SessionQuery, SourceFilter,
};
use serde_json::{json, Value};
use tokio::io::{AsyncBufRead, AsyncBufReadExt};
use tokio_util::sync::CancellationToken;

use crate::chat::{Chat, ChatOpts, Waiting};
use crate::engine::Engine;
use crate::json_out::put_line;
use crate::render::{put, sink, Sink};
use crate::repl::{self, Flow};
use crate::term::Terminal;
use crate::Result;

use client::lock;
pub use client::Client;
pub use content::tool_kind;
use content::{chunk, plan_of, read_prompt, replay, update_for, Prompt};
use subagents::Subagents;

/// Version du protocole parlée ici.
pub const PROTOCOL_VERSION: u64 = 1;
/// Plus longue ligne acceptée : une image jointe passe en base64.
const MAX_LINE: usize = 32 << 20;
/// Sessions ouvertes au plus par processus.
const MAX_SESSIONS: usize = 64;
/// Images d'un message.
const MAX_IMAGES: usize = 8;
/// Sessions regardées pour `session/list`, messages relus à la fois pour `session/load`.
const LISTED: u32 = 500;
const PAGE: u32 = 500;

const NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const INTERNAL: i64 = -32603;
const AUTH_REQUIRED: i64 = -32000;

/// Les commandes du REPL qui ont un sens dans un éditeur : celles qui répondent par du texte ou par un message.
/// Changer de conversation, de modèle ou d'effort a sa place dans l'interface de l'éditeur.
const COMMANDS: [&str; 18] = [
    "review",
    "init",
    "compact",
    "context",
    "usage",
    "status",
    "btw",
    "title",
    "retry",
    "fast",
    "yolo",
    "permissions",
    "skills",
    "agents",
    "mcp",
    "memory",
    "learn",
    "doctor",
];

type Answer = std::result::Result<Value, (i64, String)>;

/// Options de `neo acp`.
#[derive(Debug, Clone, Default)]
pub struct AcpOpts {
    pub profile: Option<String>,
    pub model: Option<String>,
}

struct AcpSession {
    chat: tokio::sync::Mutex<Chat>,
    cancel: Mutex<Option<CancellationToken>>,
    folder: Option<PathBuf>,
}

struct Acp {
    engine: Arc<Engine>,
    term: Arc<dyn Terminal>,
    client: Arc<Client>,
    err: Sink,
    opts: AcpOpts,
    sessions: Mutex<HashMap<String, Arc<AcpSession>>>,
    subagents: Arc<Subagents>,
}

fn reply(out: &Sink, id: &Value, result: Value) {
    put_line(out, &json!({"jsonrpc": "2.0", "id": id, "result": result}));
}

fn fail(out: &Sink, id: &Value, code: i64, message: &str) {
    put_line(
        out,
        &json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}),
    );
}

fn internal(e: impl std::fmt::Display) -> (i64, String) {
    (INTERNAL, e.to_string())
}

fn str_of<'a>(params: &'a Value, key: &str) -> &'a str {
    params[key].as_str().unwrap_or("")
}

fn modes(current: &str) -> Value {
    json!({
        "currentModeId": current,
        "availableModes": [
            {"id": "default", "name": "Default", "description": "Ask before changing a file or running a command"},
            {"id": "accept-edits", "name": "Accept edits", "description": "Change files without asking, ask before running a command"},
            {"id": "plan", "name": "Plan", "description": "Read-only until you approve a plan"}
        ]
    })
}

/// Une date en millisecondes, comme le protocole l'écrit.
fn iso(ms: i64) -> Option<String> {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
}

/// Ce qu'une commande du REPL écrit, gardé pour l'éditeur.
#[derive(Clone, Default)]
struct Page(Arc<Mutex<Vec<u8>>>);

impl Write for Page {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        lock(&self.0).extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Acp {
    fn session(&self, params: &Value) -> std::result::Result<Arc<AcpSession>, (i64, String)> {
        lock(&self.sessions)
            .get(str_of(params, "sessionId"))
            .cloned()
            .ok_or((INVALID_PARAMS, "unknown sessionId".to_owned()))
    }

    fn initialize(&self, params: &Value) -> Value {
        let caps = &params["clientCapabilities"];
        self.client.set_capabilities(caps);
        let mut auth = Vec::new();
        if caps["auth"]["terminal"] == true {
            auth.push(json!({"id": "setup", "name": "Set up Neo", "type": "terminal",
                "description": "Choose a provider and a model, and save its key", "args": ["--setup"]}));
        }
        let image = neo_server::agent_tools::vision::available(&self.engine.config);
        json!({
            "protocolVersion": PROTOCOL_VERSION,
            "agentCapabilities": {
                "loadSession": true,
                "promptCapabilities": {"image": image, "audio": false, "embeddedContext": true},
                "mcpCapabilities": {"http": false, "sse": false},
                "sessionCapabilities": {"list": {}, "resume": {}, "close": {}, "delete": {}}
            },
            "authMethods": auth,
            "agentInfo": {"name": "neo", "title": "Neo", "version": neo_server::VERSION}
        })
    }

    /// Sans clé pour un fournisseur distant, aucun tour n'aboutirait : l'éditeur propose alors `neo setup`.
    fn check_key(&self) -> std::result::Result<(), (i64, String)> {
        let llm = &self.engine.config.llm;
        let near = ["://127.", "://localhost", "://[::1]"];
        if llm.api_key_env.is_empty()
            || near.iter().any(|n| llm.base_url.contains(n))
            || self.engine.config.llm_api_key(&self.engine.home).is_some()
        {
            return Ok(());
        }
        Err((
            AUTH_REQUIRED,
            format!(
                "no key for the model: run `neo setup` in a terminal, or set {}",
                llm.api_key_env
            ),
        ))
    }

    fn chat_opts(&self, cwd: Option<String>) -> ChatOpts {
        ChatOpts {
            profile: self.opts.profile.clone(),
            model: self.opts.model.clone(),
            quiet: true,
            cwd,
            ..ChatOpts::default()
        }
    }

    /// Le dossier de `params` : absolu et présent quand les outils travaillent dessus.
    fn folder(&self, params: &Value) -> std::result::Result<Option<PathBuf>, (i64, String)> {
        let cwd = Path::new(str_of(params, "cwd"));
        if self.client.local.get().is_some() && !(cwd.is_absolute() && cwd.is_dir()) {
            return Err((
                INVALID_PARAMS,
                "`cwd` must be the absolute path of a folder".into(),
            ));
        }
        Ok(cwd.is_absolute().then(|| cwd.to_path_buf()))
    }

    /// Le mode Matrix s'offre-t-il ? Il demande des outils (le démon, ou le dossier de l'éditeur) et
    /// `delegation.fan_out.enabled`.
    fn matrix(&self) -> bool {
        self.engine.state.sessions.fan_out().is_some()
    }

    /// Les commandes `/…` de neo que l'éditeur peut lancer.
    fn is_command(&self, name: &str) -> bool {
        COMMANDS.contains(&name) || (self.matrix() && name == neo_core::fan_out::keyword())
    }

    /// Garde une session ouverte, son dossier donné aux outils.
    fn keep(
        &self,
        mut chat: Chat,
        folder: Option<PathBuf>,
    ) -> std::result::Result<Arc<AcpSession>, (i64, String)> {
        let id = chat.session.id.0.clone();
        let mut g = lock(&self.sessions);
        if g.len() >= MAX_SESSIONS && !g.contains_key(&id) {
            return Err((INTERNAL, "too many open sessions".into()));
        }
        if let (Some(l), Some(f)) = (self.client.local.get(), &folder) {
            l.open(&id, f).map_err(|e| (INVALID_PARAMS, e))?;
        }
        chat.listen_on(self.subagents.open(&id));
        let s = Arc::new(AcpSession {
            chat: tokio::sync::Mutex::new(chat),
            cancel: Mutex::new(None),
            folder,
        });
        g.insert(id, s.clone());
        Ok(s)
    }

    /// Ce que l'éditeur sait d'une session ouverte : ses modes et ses réglages.
    async fn state(&self, chat: &Chat) -> Value {
        let mode = if chat.plan_on() {
            "plan"
        } else if lock(&self.client.accept_edits).contains(&chat.session.id.0) {
            "accept-edits"
        } else {
            "default"
        };
        json!({"modes": modes(mode), "configOptions": self.config_options(chat).await})
    }

    /// Le modèle et l'effort de raisonnement, réglables depuis l'éditeur.
    async fn config_options(&self, chat: &Chat) -> Value {
        let current = &chat.session.model;
        let profile = Some(chat.session.profile.as_str());
        let mut models: Vec<String> = self
            .engine
            .config
            .effective_models()
            .into_keys()
            .filter(|m| m == current || self.engine.validate_model(m, profile).is_ok())
            .collect();
        // The model of `llm:` goes by its own name in a session.
        if !models.contains(current) {
            models.insert(0, current.clone());
        }
        let models: Vec<Value> = models
            .iter()
            .map(|m| json!({"value": m, "name": m}))
            .collect();
        let mut options = vec![json!({"id": "model", "name": "Model", "category": "model",
            "type": "select", "currentValue": current, "options": models})];
        let levels = self.levels(chat).await;
        if !levels.is_empty() {
            let store = self.engine.store();
            let now = store.session_reasoning_effort(&chat.session.id).await;
            let now = now.ok().flatten().unwrap_or_else(|| "auto".into());
            let mut all = vec!["auto".to_owned()];
            all.extend(levels);
            if !all.contains(&now) {
                all.push(now.clone());
            }
            let all: Vec<Value> = all.iter().map(|l| json!({"value": l, "name": l})).collect();
            options.push(
                json!({"id": "effort", "name": "Effort", "category": "thought_level",
                "type": "select", "currentValue": now, "options": all}),
            );
        }
        if self.matrix() {
            let now = if repl::fan_out_on(chat).await {
                "on"
            } else {
                "off"
            };
            options.push(json!({"id": neo_core::fan_out::keyword(),
                "name": format!("{} mode", neo_core::fan_out::NAME), "type": "select", "currentValue": now,
                "description": "Split the work between several agents and report only the synthesis",
                "options": [{"value": "off", "name": "Off"}, {"value": "on", "name": "On"}]}));
        }
        json!(options)
    }

    /// Les niveaux d'effort du modèle de la session ; vide quand il ne raisonne pas.
    async fn levels(&self, chat: &Chat) -> Vec<String> {
        let models = &self.engine.state.models;
        let scale = models.effort_scale(&chat.session.model).await;
        scale
            .levels
            .unwrap_or_else(|| ["low", "medium", "high"].map(String::from).to_vec())
    }

    /// Les commandes `/…` offertes : celles de neo, puis celles des skills activés.
    async fn announce_commands(&self, chat: &Chat) {
        let matrix = neo_core::fan_out::keyword();
        let mut all: Vec<Value> = COMMANDS
            .iter()
            .copied()
            .chain(self.matrix().then_some(matrix.as_str()))
            .filter_map(|n| {
                let (hint, about) = repl::describe(n)?;
                let mut c = json!({"name": n, "description": about});
                if !hint.is_empty() {
                    c["input"] = json!({"hint": hint});
                }
                Some(c)
            })
            .collect();
        for c in chat.more_commands().await {
            let hint = if c.hint.is_empty() {
                "instruction"
            } else {
                &c.hint
            };
            all.push(
                json!({"name": c.slug, "description": c.description, "input": {"hint": hint}}),
            );
        }
        self.client.update(
            &chat.session.id.0,
            json!({"sessionUpdate": "available_commands_update", "availableCommands": all}),
        );
    }

    async fn new_session(&self, params: &Value) -> Answer {
        self.check_key()?;
        let folder = self.folder(params)?;
        let cwd = params["cwd"].as_str().map(str::to_owned);
        let mk = |cwd: Option<String>| {
            Chat::start(
                self.engine.clone(),
                self.term.clone(),
                sink(std::io::sink()),
                self.err.clone(),
                self.chat_opts(cwd),
            )
        };
        // A folder the server does not know as a root is only a label: try without it.
        let chat = match mk(cwd).await {
            Ok(c) => c,
            Err(_) => mk(None).await.map_err(internal)?,
        };
        let id = chat.session.id.0.clone();
        let mut v = self.state(&chat).await;
        v["sessionId"] = json!(id);
        self.keep(chat, folder)?;
        Ok(v)
    }

    /// `session/load` (`history` : la conversation est rejouée) et `session/resume`.
    async fn open_session(&self, params: &Value, history: bool) -> Answer {
        let folder = self.folder(params)?;
        let id = str_of(params, "sessionId");
        let known = lock(&self.sessions).get(id).cloned();
        let s = match known {
            Some(s) => s,
            None => {
                let rec = self
                    .engine
                    .store()
                    .get_session(&SessionId(id.to_owned()))
                    .await
                    .map_err(|_| (INVALID_PARAMS, "unknown sessionId".to_owned()))?;
                let chat = Chat::resume(
                    self.engine.clone(),
                    self.term.clone(),
                    sink(std::io::sink()),
                    self.err.clone(),
                    self.chat_opts(rec.cwd.clone()),
                    rec,
                );
                self.keep(chat, folder)?
            }
        };
        let chat = s.chat.lock().await;
        if history {
            let mut offset = 0;
            loop {
                let page = self
                    .engine
                    .store()
                    .messages_page(&chat.session.id, PAGE, offset, MessageOrder::Oldest)
                    .await
                    .map_err(internal)?;
                for u in replay(&page.rows, s.folder.as_deref()) {
                    self.client.update(id, u);
                }
                offset += page.rows.len() as u32;
                if page.rows.is_empty() || i64::from(offset) >= page.total {
                    break;
                }
            }
        }
        Ok(self.state(&chat).await)
    }

    async fn list_sessions(&self, params: &Value) -> Answer {
        let wanted = params["cwd"].as_str();
        let page = self
            .engine
            .store()
            .session_page_filtered(
                SessionQuery {
                    limit: LISTED,
                    offset: 0,
                    min_messages: 1,
                    archived: ArchivedFilter::Exclude,
                    order: SessionOrder::Recent,
                },
                &SourceFilter {
                    include: Vec::new(),
                    exclude: crate::engine::background_sources(),
                    owner: None,
                },
            )
            .await
            .map_err(internal)?;
        let rows: Vec<Value> = page
            .rows
            .into_iter()
            .filter(|s| !s.hidden)
            .filter_map(|s| {
                let cwd = s.cwd.filter(|c| Path::new(c).is_absolute())?;
                if wanted.is_some_and(|w| w != cwd) {
                    return None;
                }
                let title = s.title.filter(|t| !t.is_empty()).unwrap_or(s.preview);
                Some(json!({"sessionId": s.id.0, "cwd": cwd, "title": title,
                    "updatedAt": iso(s.updated_at)}))
            })
            .collect();
        Ok(json!({"sessions": rows}))
    }

    /// Ferme une session : son tour s'arrête, la conversation reste enregistrée.
    async fn close_session(&self, params: &Value) -> Answer {
        let id = str_of(params, "sessionId");
        let known = lock(&self.sessions).remove(id);
        if let Some(s) = known {
            if let Some(c) = lock(&s.cancel).as_ref() {
                c.cancel();
            }
            drop(s.chat.lock().await);
            if let Some(l) = self.client.local.get() {
                // Its sub-agents have no folder any more: what they did is kept in the conversation.
                crate::chat::stop_all(&self.engine.state.sessions, id);
                l.close(id);
            }
            self.subagents.close(id);
            lock(&self.client.accept_edits).remove(id);
        }
        Ok(json!({}))
    }

    async fn delete_session(&self, params: &Value) -> Answer {
        self.close_session(params).await?;
        let id = SessionId(str_of(params, "sessionId").to_owned());
        let store = self.engine.store();
        if store.get_session(&id).await.is_ok() {
            store.delete_session(&id).await.map_err(internal)?;
        }
        Ok(json!({}))
    }

    async fn set_mode(&self, params: &Value) -> Answer {
        let s = self.session(params)?;
        let mode = str_of(params, "modeId");
        if !["default", "accept-edits", "plan"].contains(&mode) {
            return Err((INVALID_PARAMS, "unknown modeId".into()));
        }
        // Without waiting for the turn that runs: the mode counts from its next call.
        let id = str_of(params, "sessionId");
        let plans = &self.engine.state.sessions.plan_modes;
        plans.set(id, mode == "plan");
        if let Ok(mut chat) = s.chat.try_lock() {
            chat.set_plan(mode == "plan");
        }
        let mut accept = lock(&self.client.accept_edits);
        if mode == "accept-edits" {
            accept.insert(id.to_owned());
        } else {
            accept.remove(id);
        }
        Ok(json!({}))
    }

    async fn set_option(&self, params: &Value) -> Answer {
        let s = self.session(params)?;
        let value = str_of(params, "value");
        let mut chat = s.chat.lock().await;
        let store = self.engine.store();
        match str_of(params, "configId") {
            "model" => {
                let model = self
                    .engine
                    .validate_model(value, Some(&chat.session.profile))
                    .map_err(|e| (INVALID_PARAMS, e.to_string()))?;
                store
                    .set_session_model(&chat.session.id, &model)
                    .await
                    .map_err(internal)?;
                chat.session.model = model;
            }
            id if id == neo_core::fan_out::keyword() && self.matrix() => {
                if !["on", "off"].contains(&value) {
                    return Err((INVALID_PARAMS, "expected on or off".into()));
                }
                store
                    .set_session_fan_out(&chat.session.id, value == "on")
                    .await
                    .map_err(internal)?;
            }
            "effort" => {
                let level = (value != "auto").then_some(value);
                if level.is_some_and(|l| !neo_core::llm::EFFORT_LADDER.contains(&l)) {
                    return Err((INVALID_PARAMS, "unknown effort level".into()));
                }
                store
                    .set_session_reasoning_effort(&chat.session.id, level)
                    .await
                    .map_err(internal)?;
            }
            _ => return Err((INVALID_PARAMS, "unknown configId".into())),
        }
        Ok(json!({"configOptions": self.config_options(&chat).await}))
    }

    /// Les images du message, gardées comme celles de la WebUI : l'agent les regarde avec `vision_analyze`.
    async fn attach(&self, p: Prompt) -> std::result::Result<String, (i64, String)> {
        if p.images.is_empty() {
            return Ok(p.text);
        }
        if !neo_server::agent_tools::vision::available(&self.engine.config) {
            return Err((
                INVALID_PARAMS,
                "no model that can see images is set (routing.vision in config.yaml)".into(),
            ));
        }
        if p.images.len() > MAX_IMAGES {
            return Err((INVALID_PARAMS, format!("at most {MAX_IMAGES} images")));
        }
        let mut lines = Vec::new();
        for data in p.images {
            lines.push(
                crate::attach::image(&self.engine, "editor", data)
                    .map_err(|e| (INVALID_PARAMS, e.0))?,
            );
        }
        if !p.text.trim().is_empty() {
            lines.push(p.text);
        }
        Ok(lines.join("\n\n"))
    }

    /// Une commande `/…` de neo : `Ok(None)` quand elle a répondu, sinon le texte à envoyer au modèle.
    async fn command(
        &self,
        chat: &mut Chat,
        text: String,
    ) -> std::result::Result<Option<String>, (i64, String)> {
        let name = text
            .strip_prefix('/')
            .and_then(|t| t.split_whitespace().next());
        let Some(name) = name.filter(|n| self.is_command(n)) else {
            return Ok(Some(text));
        };
        let switched = name == neo_core::fan_out::keyword();
        let page = Page::default();
        let title = chat.session.title.clone();
        let out = std::mem::replace(&mut chat.out, sink(page.clone()));
        let err = std::mem::replace(&mut chat.err, sink(page.clone()));
        chat.opts.quiet = false;
        let flow = repl::command(chat, text.trim()).await;
        chat.opts.quiet = true;
        chat.out = out;
        chat.err = err;
        let said = String::from_utf8_lossy(&lock(&page.0))
            .trim_end()
            .trim_start_matches('\n')
            .to_owned();
        let id = chat.session.id.0.clone();
        if !said.is_empty() {
            // The columns of a page only line up in a code block.
            let said = format!("```text\n{said}\n```\n");
            self.client.update(&id, chunk("agent_message_chunk", &said));
        }
        if chat.session.title != title {
            self.tell_title(chat);
        }
        if switched {
            self.client.update(
                &id,
                json!({"sessionUpdate": "config_option_update",
                    "configOptions": self.config_options(chat).await}),
            );
        }
        match flow.map_err(internal)? {
            Flow::Send(t) => Ok(Some(t)),
            Flow::Continue | Flow::Quit => Ok(None),
        }
    }

    fn tell_title(&self, chat: &Chat) {
        if let Some(t) = &chat.session.title {
            self.client.update(
                &chat.session.id.0,
                json!({"sessionUpdate": "session_info_update", "title": t}),
            );
        }
    }

    async fn prompt(&self, params: &Value) -> Answer {
        let sid = str_of(params, "sessionId").to_owned();
        let s = self.session(params)?;
        let p = read_prompt(&params["prompt"]).map_err(|e| (INVALID_PARAMS, e))?;
        let text = self.attach(p).await?;
        let mut chat = s.chat.lock().await;
        let cancel = CancellationToken::new();
        *lock(&s.cancel) = Some(cancel.clone());
        let done = self.turn(&sid, &s, &mut chat, text, cancel).await;
        *lock(&s.cancel) = None;
        done
    }

    async fn turn(
        &self,
        sid: &str,
        s: &AcpSession,
        chat: &mut Chat,
        text: String,
        cancel: CancellationToken,
    ) -> Answer {
        let Some(text) = self.command(chat, text).await? else {
            return Ok(json!({"stopReason": "end_turn"}));
        };
        let was_plan = chat.plan_on();
        let title = chat.session.title.clone();
        let mut result = chat
            .run_events(&text, cancel.clone(), &mut |ev| self.show(sid, s, &ev))
            .await
            .map_err(internal)?;
        if result.is_ok() {
            self.follow_subagents(sid, s, chat, &cancel, &mut result)
                .await?;
        }
        // The agent leaves plan mode itself once the plan is approved: tell the editor.
        if was_plan && !chat.plan_on() {
            self.client.update(
                sid,
                json!({"sessionUpdate": "current_mode_update", "currentModeId": "default"}),
            );
        }
        if chat.session.title != title {
            self.tell_title(chat);
        }
        if let Ok(v) = self.engine.state.sessions.context_of(sid).await {
            if let (Some(used), Some(size)) =
                (v["context_used"].as_u64(), v["context_max"].as_u64())
            {
                self.client.update(
                    sid,
                    json!({"sessionUpdate": "usage_update", "used": used, "size": size}),
                );
            }
        }
        match result {
            // Cancelled while the sub-agents were at work: the last turn may have ended well.
            Ok(_) if cancel.is_cancelled() => Ok(json!({"stopReason": "cancelled"})),
            Ok(TurnOutcome::Completed { cut, .. }) => Ok(json!({
                "stopReason": if chat.stopped_by.is_some() {
                    "max_turn_requests"
                } else if cut {
                    "max_tokens"
                } else {
                    "end_turn"
                }
            })),
            Ok(TurnOutcome::Interrupted { .. }) => Ok(json!({"stopReason": "cancelled"})),
            Err(e) => Err(internal(e)),
        }
    }

    /// Tant que des sous-agents travaillent pour la conversation, un tour de plus pour chacun de leurs
    /// rapports, dans le même `session/prompt` : l'éditeur le montre occupé, et « Stop » les arrête.
    async fn follow_subagents(
        &self,
        sid: &str,
        s: &AcpSession,
        chat: &mut Chat,
        cancel: &CancellationToken,
        result: &mut std::result::Result<TurnOutcome, neo_core::AgentError>,
    ) -> std::result::Result<(), (i64, String)> {
        let mut waits = 0;
        while result.is_ok() {
            let mut card = None;
            let report = chat
                .wait_report(cancel, &mut |w| {
                    // A fan-out has its own card; a delegation gets one that says neo waits.
                    if matches!(w, Waiting::Started)
                        && card.is_none()
                        && !self.subagents.running(sid)
                    {
                        waits += 1;
                        let id = format!("wait-{waits}");
                        self.client.update(
                            sid,
                            json!({"sessionUpdate": "tool_call", "toolCallId": id, "kind": "think",
                                "status": "in_progress", "title": "Waiting for the sub-agents"}),
                        );
                        card = Some(id);
                    }
                })
                .await;
            if let Some(id) = card {
                self.client.update(
                    sid,
                    json!({"sessionUpdate": "tool_call_update", "toolCallId": id, "status": "completed"}),
                );
            }
            let Some(report) = report else { break };
            if cancel.is_cancelled() {
                chat.keep_hidden(&report).await.map_err(internal)?;
                continue;
            }
            // La réponse au rapport est un autre paragraphe que ce qui précède.
            self.client.update(
                sid,
                json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "\n\n"}}),
            );
            *result = chat
                .follow(&report, cancel.clone(), &mut |ev| self.show(sid, s, &ev))
                .await
                .map_err(internal)?;
        }
        Ok(())
    }

    /// Un événement du tour, montré à l'éditeur.
    fn show(&self, sid: &str, s: &AcpSession, ev: &AgentEvent) {
        let mut shown = false;
        if let AgentEvent::ToolComplete {
            tool_id,
            name,
            result,
            ..
        } = ev
        {
            shown = self.client.ended(sid, tool_id);
            if let Some(plan) = (name == "todo_list").then(|| plan_of(result)).flatten() {
                self.client.update(sid, plan);
            }
        }
        if let Some(u) = update_for(ev, s.folder.as_deref(), shown) {
            self.client.update(sid, u);
        }
        // Après l'annonce : une carte ou une question qui attend l'appel s'affiche sous lui.
        if let AgentEvent::ToolStart { tool_id, name, .. } = ev {
            self.client.started(sid, tool_id, name);
        }
    }

    async fn handle(self: Arc<Self>, id: Value, method: String, params: Value) {
        let opened = matches!(
            method.as_str(),
            "session/new" | "session/load" | "session/resume"
        );
        let res = match method.as_str() {
            "session/new" => self.new_session(&params).await,
            "session/load" => self.open_session(&params, true).await,
            "session/resume" => self.open_session(&params, false).await,
            "session/list" => self.list_sessions(&params).await,
            "session/close" => self.close_session(&params).await,
            "session/delete" => self.delete_session(&params).await,
            "session/prompt" => self.prompt(&params).await,
            "session/set_mode" => self.set_mode(&params).await,
            "session/set_config_option" => self.set_option(&params).await,
            other => Err((
                NOT_FOUND,
                format!(
                    "method not found: {}",
                    other.chars().take(40).collect::<String>()
                ),
            )),
        };
        match res {
            Ok(v) => {
                let sid = v["sessionId"].as_str().map(str::to_owned);
                reply(self.client.out(), &id, v);
                // The editor knows the session from here on.
                let sid = sid.unwrap_or_else(|| str_of(&params, "sessionId").to_owned());
                if let (true, Ok(s)) = (opened, self.session(&json!({"sessionId": sid}))) {
                    let chat = s.chat.lock().await;
                    self.announce_commands(&chat).await;
                }
            }
            Err((code, msg)) => fail(self.client.out(), &id, code, &msg),
        }
    }

    fn notification(&self, method: &str, params: &Value) {
        if method == "session/cancel" {
            if let Ok(s) = self.session(params) {
                if let Some(c) = lock(&s.cancel).as_ref() {
                    c.cancel();
                }
            }
        }
    }
}

/// Sert le protocole sur `input` et la sortie de `client` jusqu'à la fin de l'entrée. L'`engine` doit avoir été
/// ouvert avec un terminal non interactif ; la façade des cartes est posée ici. Ses outils locaux, s'il en a,
/// passent par `client`.
pub async fn serve(
    engine: Arc<Engine>,
    term: Arc<dyn Terminal>,
    input: impl AsyncBufRead + Unpin + Send + 'static,
    client: Arc<Client>,
    err: Sink,
    opts: AcpOpts,
) -> Result<u8> {
    let layer = &engine.state.sessions;
    if let Some(l) = &layer.local_tools {
        let _ = client.local.set(l.clone());
    }
    layer.interaction.set_front(client.clone());
    let out = client.out().clone();
    let subagents = Arc::new(subagents::Subagents::default());
    subagents.attach(layer, client.clone());
    client.set_timeout(layer.interaction.approval_timeout());
    let acp = Arc::new(Acp {
        engine,
        term,
        client: client.clone(),
        err: err.clone(),
        opts,
        sessions: Mutex::default(),
        subagents,
    });
    let mut lines = input.lines();
    let mut tasks = tokio::task::JoinSet::new();
    while let Ok(Some(line)) = lines.next_line().await {
        if line.trim().is_empty() {
            continue;
        }
        if line.len() > MAX_LINE {
            fail(&out, &Value::Null, -32700, "line too long");
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            fail(&out, &Value::Null, -32700, "parse error");
            continue;
        };
        match (msg.get("method").and_then(Value::as_str), msg.get("id")) {
            // Answered in line: what the editor can do counts from its next message.
            (Some("initialize"), Some(id)) => reply(&out, id, acp.initialize(&msg["params"])),
            (Some(m), Some(id)) => {
                let (a, m, id, p) = (acp.clone(), m.to_owned(), id.clone(), msg["params"].clone());
                tasks.spawn(a.handle(id, m, p));
            }
            (Some(m), None) => acp.notification(m, &msg["params"]),
            (None, Some(id)) => {
                if let Some(id) = id.as_str() {
                    client.pending.resolve(id, msg.clone());
                }
            }
            (None, None) => put(
                &err,
                "neo acp: ignored a message with neither method nor id\n",
            ),
        }
        while tasks.try_join_next().is_some() {}
    }
    // The client closed its side: let the running prompts finish, then leave.
    while tasks.join_next().await.is_some() {}
    Ok(0)
}
