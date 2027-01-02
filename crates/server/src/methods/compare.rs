//! `compare.start|get|keep|close` et les événements `compare.update` et `compare.delta` : une même
//! question posée à deux ou trois modèles, côte à côte, puis la conversation continue avec la réponse
//! choisie. Extension de ce serveur (rien de tel chez hermes-agent).
//!
//! - Chaque modèle reçoit l'invite système, les échanges visibles de la conversation puis la question,
//!   **sans outil** : comparer ne lance rien et n'écrit rien, ni fichier ni message.
//! - Il répond seul : pas de modèle de secours (une réponse serait celle d'un autre).
//! - Rien n'entre dans la conversation avant `compare.keep`, qui y écrit la question et la réponse
//!   gardée et fait de son modèle celui de la session. Si la conversation a avancé entre-temps, il refuse.
//! - Les jetons comptent pour la session et pour les plafonds du jour, chacun au prix de son modèle.
//! - L'état est **en mémoire**, une comparaison par session : un redémarrage du serveur la perd.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use neo_core::llm::ChatMessage;
use neo_protocol::{codes, RpcError};
use neo_store::{NewMessage, Role, SessionId, Spent, StoreError, MAX_MESSAGE_BYTES};
use serde_json::{json, Map, Value};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::events::emit_global;
use super::registry::{BeginError, SessionRef};
use super::side::{side_slot, snapshot};
use super::{invalid_params, params_object, session_not_found, store_error, SessionLayer};
use crate::limits::Slot;
use crate::ws::Ctx;

/// Modèles comparés à la fois.
const MODELS: std::ops::RangeInclusive<usize> = 2..=3;
/// Comparaisons gardées en mémoire ; au-delà, la plus ancienne qui ne travaille plus est oubliée.
const MAX_KEPT: usize = 64;
/// Temps laissé à un modèle pour répondre.
const ANSWER_FOR: Duration = Duration::from_secs(600);
/// `text` manquant (même code que `prompt.btw`).
const TEXT_REQUIRED: i64 = 4012;
/// La conversation a avancé, ou la réponse n'est pas prête.
const CANNOT_KEEP: i64 = 4008;

/// Ajouté à l'invite système : elle décrit des outils que ces réponses n'ont pas.
const NOTICE: &str =
    "[system notice] No tool is available for this reply: answer in plain text, from what you know \
     and from the conversation. Do not write tool calls.";

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Default)]
struct Answer {
    model: String,
    text: String,
    done: bool,
    /// The model reached its output limit: `text` is incomplete.
    cut: bool,
    error: Option<String>,
    seconds: f64,
    input: u32,
    output: u32,
    /// Dollars ; `None` : ni montant facturé, ni tarif connu.
    usd: Option<f64>,
}

impl Answer {
    fn json(&self) -> Value {
        json!({
            "model": self.model,
            "text": self.text,
            "status": match (&self.error, self.done) {
                (Some(_), _) => "error",
                (None, true) => "done",
                (None, false) => "running",
            },
            "error": self.error,
            "cut": self.cut,
            "seconds": self.seconds,
            "input_tokens": self.input,
            "output_tokens": self.output,
            "cost_usd": self.usd,
        })
    }
}

/// Une comparaison.
#[derive(Debug)]
pub struct Compare {
    id: String,
    question: String,
    /// Le dernier message de la conversation au départ (`None` : aucun).
    after: Option<i64>,
    answers: Mutex<Vec<Answer>>,
    stop: CancellationToken,
}

impl Compare {
    fn answers(&self) -> MutexGuard<'_, Vec<Answer>> {
        self.answers.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn json(&self) -> Value {
        json!({
            "compare_id": self.id,
            "question": self.question,
            "answers": self.answers().iter().map(Answer::json).collect::<Vec<_>>(),
        })
    }

    fn working(&self) -> bool {
        self.answers().iter().any(|a| !a.done)
    }
}

/// Les comparaisons en mémoire, par session stockée.
#[derive(Debug, Default)]
pub struct Compares {
    map: Mutex<HashMap<String, (u64, Arc<Compare>)>>,
}

impl Compares {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, (u64, Arc<Compare>)>> {
        self.map.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn get(&self, stored: &str) -> Option<Arc<Compare>> {
        self.lock().get(stored).map(|(_, c)| c.clone())
    }

    /// Range `c` ; celle que la session avait est arrêtée.
    fn put(&self, stored: &str, n: u64, c: Arc<Compare>) {
        let mut g = self.lock();
        if !g.contains_key(stored) && g.len() >= MAX_KEPT {
            let oldest = g
                .iter()
                .filter(|(_, (_, c))| !c.working())
                .min_by_key(|(_, (n, _))| *n)
                .map(|(k, _)| k.clone());
            if let Some(k) = oldest {
                g.remove(&k);
            }
        }
        if let Some((_, old)) = g.insert(stored.to_owned(), (n, c)) {
            old.stop.cancel();
        }
    }

    /// Arrête et oublie la comparaison de la session.
    pub fn forget(&self, stored: &str) -> bool {
        match self.lock().remove(stored) {
            Some((_, c)) => {
                c.stop.cancel();
                true
            }
            None => false,
        }
    }
}

fn refuse(code: i64, message: impl Into<String>) -> RpcError {
    RpcError::new(code, message)
}

fn question(p: &Map<String, Value>) -> Result<String, RpcError> {
    match p.get("text").and_then(Value::as_str).map(str::trim) {
        Some(t) if !t.is_empty() && t.len() <= MAX_MESSAGE_BYTES && !t.contains('\0') => {
            Ok(t.to_owned())
        }
        _ => Err(refuse(TEXT_REQUIRED, "text required")),
    }
}

/// Les modèles demandés, vérifiés : permis au profil, distincts, et capables de répondre seuls (ni le
/// routage automatique, qui choisit pour vous, ni un harnais externe, qui a ses propres outils).
async fn models(
    layer: &SessionLayer,
    id: &SessionId,
    profile: &str,
    p: &Map<String, Value>,
) -> Result<Vec<String>, RpcError> {
    let asked: Vec<&str> = p
        .get("models")
        .and_then(Value::as_array)
        .map(|l| l.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if !MODELS.contains(&asked.len()) {
        return Err(invalid_params("models: two or three model names"));
    }
    let cfg = layer.mcfg();
    let allowed =
        crate::aux_model::session_allowed(&layer.store, &cfg, &layer.profiles, id, profile).await;
    let known = cfg.effective_models();
    let mut out: Vec<String> = Vec::new();
    let mut ids: Vec<String> = Vec::new();
    for name in asked {
        if name.trim().is_empty() || name.len() > super::config::MAX_MODEL_BYTES {
            return Err(invalid_params("invalid model name"));
        }
        let name = crate::aux_model::pick_session_model(&cfg, allowed.as_deref(), name)
            .map_err(|e| refuse(codes::INVALID_PARAMS, e.to_string()))?;
        let alias = known
            .contains_key(&name)
            .then(|| name.clone())
            .or_else(|| {
                known
                    .iter()
                    .find(|(_, m)| m.model == name)
                    .map(|(a, _)| a.clone())
            })
            .unwrap_or_else(|| name.clone());
        if cfg.concrete_model(&alias) != alias || cfg.require_background(&alias).is_err() {
            return Err(refuse(
                codes::INVALID_PARAMS,
                format!("{name} cannot be compared: choose a model that answers by itself"),
            ));
        }
        let real = known
            .get(&alias)
            .map_or_else(|| alias.clone(), |m| format!("{}/{}", m.provider, m.model));
        if ids.contains(&real) {
            return Err(invalid_params("choose different models"));
        }
        ids.push(real);
        out.push(name);
    }
    Ok(out)
}

/// `compare.start {session_id, text, models}` → l'état (`compare_id`, `question`, `answers`). Les
/// réponses arrivent par `compare.delta` puis `compare.update`.
pub(super) async fn start(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let text = question(&p)?;
    if layer.watchdog.over_limit() {
        layer.log_watchdog_refusal();
        return Err(refuse(codes::OVERLOADED, crate::stats::OVERLOADED_MESSAGE));
    }
    let s = layer.resolve(&p).await?;
    if layer.registry.running_turn(&s.runtime_id).is_some() {
        return Err(refuse(codes::SESSION_BUSY, "session busy"));
    }
    let id = SessionId(s.stored_id.clone());
    let (rec, mut messages, after) = snapshot(&layer, &s.stored_id).await?;
    let models = models(&layer, &id, &rec.profile, &p).await?;
    // Comparing does not use personal keys yet, and a required one is never replaced by the shared one.
    let config = layer.root_config();
    let declared = config.effective_models();
    if let Some(m) = models.iter().find(|m| {
        let provider = declared.get(*m).map(|d| d.provider.as_str());
        crate::model_keys::providers(config)
            .iter()
            .any(|(name, required)| *required && Some(name.as_str()) == provider)
    }) {
        return Err(refuse(
            codes::INVALID_PARAMS,
            format!("{m} needs your own API key: it cannot be compared yet"),
        ));
    }
    if let Some(why) = layer.agent.daily_exhausted(&s.stored_id).await {
        return Err(refuse(codes::OVERLOADED, why));
    }
    let slots: Vec<Slot> = models
        .iter()
        .map(|_| side_slot(&layer, &ctx.identity.login))
        .collect::<Result<_, _>>()?;
    let effort = layer
        .store
        .session_reasoning_effort(&id)
        .await
        .unwrap_or_default();
    match messages.first_mut() {
        Some(m) if m.role == "system" => m.content = format!("{}\n\n{NOTICE}", m.content),
        _ => messages.insert(0, super::side::plain("system", NOTICE.to_owned())),
    }
    messages.push(super::side::plain("user", text.clone()));

    let n = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let compare = Arc::new(Compare {
        id: format!("cmp_{n}"),
        question: text,
        after,
        answers: Mutex::new(
            models
                .iter()
                .map(|m| Answer {
                    model: m.clone(),
                    ..Answer::default()
                })
                .collect(),
        ),
        stop: layer.supervisor.turn_token(),
    });
    layer.compares.put(&s.stored_id, n, compare.clone());
    s.sinks.attach(ctx.emitter());
    let out = compare.json();
    s.broadcast("compare.update", out.clone());
    for ((index, model), slot) in models.into_iter().enumerate().zip(slots) {
        let task = One {
            layer: layer.clone(),
            session: s.clone(),
            compare: compare.clone(),
            index,
            model,
            effort: effort.clone(),
            _slot: slot,
        };
        tokio::spawn(task.run(messages.clone()));
    }
    Ok(out)
}

/// La réponse d'un des modèles.
struct One {
    layer: Arc<SessionLayer>,
    session: SessionRef,
    compare: Arc<Compare>,
    index: usize,
    model: String,
    effort: Option<String>,
    _slot: Slot,
}

impl One {
    async fn run(self, messages: Vec<ChatMessage>) {
        let (tx, mut rx) = mpsc::channel::<String>(64);
        let answer = async {
            tokio::select! {
                biased;
                _ = self.compare.stop.cancelled() => None,
                r = tokio::time::timeout(
                    ANSWER_FOR,
                    self.layer.agent.stream_text(&self.model, messages, self.effort.clone(), tx),
                ) => Some(r.unwrap_or_else(|_| Err("no answer in time".to_owned()))),
            }
        };
        let show = async {
            // Longueur déjà envoyée, en unités UTF-16 (celles du navigateur) : un client qui vient de
            // lire l'état sait ainsi quels morceaux il a déjà.
            let mut at = 0usize;
            while let Some(d) = rx.recv().await {
                self.compare.answers()[self.index].text.push_str(&d);
                let payload = json!({
                    "compare_id": self.compare.id,
                    "index": self.index,
                    "at": at,
                    "text": d,
                });
                at += d.encode_utf16().count();
                self.session.broadcast("compare.delta", payload);
            }
        };
        let (answer, ()) = tokio::join!(answer, show);
        // Fermée, remplacée, ou une réponse gardée : personne n'attend plus celle-ci.
        let Some(answer) = answer else { return };
        let mut spent = None;
        {
            let mut all = self.compare.answers();
            let a = &mut all[self.index];
            a.done = true;
            match answer {
                Ok(r) => {
                    a.text = r.text;
                    a.cut = r.cut;
                    a.seconds = (r.elapsed.as_secs_f64() * 10.0).round() / 10.0;
                    a.input = r.prompt;
                    a.output = r.completion;
                    if r.prompt + r.completion > 0 || r.cost_nusd > 0 {
                        let s = Spent {
                            input: r.prompt.into(),
                            output: r.completion.into(),
                            cached: r.cached.into(),
                            cost_nusd: r.cost_nusd,
                        };
                        let price = self.layer.mcfg().model_price(&self.model);
                        a.usd = neo_store::ledger_usd(price, &s);
                        spent = Some(s);
                    }
                }
                Err(why) => a.error = Some(why),
            }
        }
        if let Some(spent) = spent {
            let _ = self
                .layer
                .store
                .record_compare_usage(
                    &SessionId(self.session.stored_id.clone()),
                    &self.model,
                    spent,
                )
                .await;
        }
        if !self.compare.stop.is_cancelled() {
            self.session
                .broadcast("compare.update", self.compare.json());
        }
    }
}

/// `compare.get {session_id}` → `{compare}` : l'état en cours, `null` s'il n'y en a pas.
pub(super) async fn get(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = layer.resolve(&p).await?;
    let c = layer.compares.get(&s.stored_id);
    Ok(json!({ "compare": c.map(|c| c.json()) }))
}

fn asked(p: &Map<String, Value>) -> Result<&str, RpcError> {
    p.get("compare_id")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid_params("compare_id required"))
}

/// `compare.close {session_id, compare_id}` → `{closed}` : les réponses en cours s'arrêtent, rien n'est gardé.
pub(super) async fn close(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = layer.resolve(&p).await?;
    let id = asked(&p)?;
    let closed = layer.compares.get(&s.stored_id).is_some_and(|c| c.id == id)
        && layer.compares.forget(&s.stored_id);
    if closed {
        s.broadcast("compare.closed", json!({ "compare_id": id }));
    }
    Ok(json!({ "closed": closed }))
}

/// `compare.keep {session_id, compare_id, index}` → `{model}` : la question et cette réponse entrent
/// dans la conversation, qui continue avec ce modèle.
pub(super) async fn keep(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = layer.resolve(&p).await?;
    let gone = || refuse(CANNOT_KEEP, "this comparison is no longer open");
    let id = asked(&p)?;
    let index = p.get("index").and_then(Value::as_u64).unwrap_or(u64::MAX);
    // Aucun tour ne part, et rien d'autre ne s'écrit, tant que la garde est tenue.
    let guard = match layer.registry.begin_delete(&s.stored_id) {
        Ok(g) => g,
        Err(BeginError::Busy) => return Err(refuse(codes::SESSION_BUSY, "session busy")),
        Err(BeginError::Unknown) => return Err(session_not_found()),
    };
    let compare = layer
        .compares
        .get(&s.stored_id)
        .filter(|c| c.id == id)
        .ok_or_else(gone)?;
    let answer = usize::try_from(index)
        .ok()
        .and_then(|i| compare.answers().get(i).cloned())
        .ok_or_else(|| invalid_params("invalid index"))?;
    if !answer.done || answer.error.is_some() {
        return Err(refuse(CANNOT_KEEP, "this answer is not ready"));
    }
    let stored = SessionId(s.stored_id.clone());
    let (_, _, last) = snapshot(&layer, &s.stored_id).await?;
    if last != compare.after {
        return Err(refuse(
            CANNOT_KEEP,
            "the conversation has moved on since this comparison",
        ));
    }
    let row = |role, content: &str| NewMessage {
        role,
        content: content.to_owned(),
        tool_calls_json: None,
        tool_call_id: None,
        interrupted: false,
        display_kind: None,
    };
    let asked = layer
        .store
        .append_message(&stored, row(Role::User, &compare.question))
        .await
        .map_err(store_error)?;
    let written = async {
        let mut answer_row = row(Role::Assistant, &answer.text);
        answer_row.display_kind = answer.cut.then(|| neo_core::DISPLAY_CUT.to_owned());
        layer.store.append_message(&stored, answer_row).await?;
        layer.store.set_session_model(&stored, &answer.model).await
    };
    if let Err(e) = written.await {
        // Jamais une question sans sa réponse.
        let _: Result<_, StoreError> = layer.store.truncate_from_rank(&stored, asked.rank).await;
        return Err(store_error(e));
    }
    layer.compares.forget(&s.stored_id);
    drop(guard);
    if let Some(title) = super::turn::auto_title(&compare.question) {
        super::turn::set_auto_title(&layer, &s, title, compare.question.clone()).await;
    }
    super::config::broadcast_info(&layer, &s).await;
    s.broadcast("compare.kept", json!({ "compare_id": id, "index": index }));
    emit_global(&ctx, "sessions.changed");
    Ok(json!({ "model": answer.model }))
}
