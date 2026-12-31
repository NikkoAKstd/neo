//! Approval and `clarify` cards: the server side of [`TurnInteraction`].
//!
//! Shapes are the recorded ones (`docs/fr/contributing/contract/tier1.md`, "Tours avec
//! outils"): a card is a JSON-RPC request from the server, id `srq-<12 hex>`,
//! method `approval` (params `{session_id, command, pattern_key,
//! pattern_keys, description, allow_permanent, allow_session, request_id,
//! timeout_s, choices}`, `tool_turn.jsonl:18`) or `clarify` (params
//! `{session_id, questions:[{qid,question,choices,multi_select}]}`,
//! `approval_and_clarify.jsonl:17`).
//!
//! Life of a card:
//! - The agent asks ([`ServerInteraction::approve`] / `clarify`). The card is
//!   handed to the turn's event collector (`turn.rs`), which first forwards
//!   every core event already queued, so the card always follows its
//!   `tool.start`, then records it in the turn's [`PendingCards`] and sends
//!   it to the attached connections that announced `server_requests`, under
//!   the sink lock (a `session.resume` sees it exactly when the frame went
//!   out before the attachment).
//! - Delivery: some attached connection can answer -> sent and waited for.
//!   Connections are attached but none can answer (an old app) -> withdrawn
//!   at once, the call is refused (`BLOCKED`, `approval_no_capabilities`).
//!   NO connection attached (the phone is away) -> the card waits: a client
//!   that comes back gets it in the `session.resume` result (never as a
//!   frame, `resume_pending_approval.jsonl:23`).
//! - `approval.respond {session_id, choice, request_id}` resolves it:
//!   `{resolved:1}`, then `request.cancel {reason:"resolved"}` to every
//!   attached connection AFTER that result (`tool_turn.jsonl:20-21`).
//!   Unknown, replayed, foreign (other session) or malformed answers:
//!   `{resolved:0}`, the card stays; an unknown session: 4001
//!   (`approval_stale.jsonl`).
//! - No answer within the timeout (300 s by default, recorded `timeout_s`):
//!   `request.cancel {reason:"timeout"}` and the call is refused (Expired, a
//!   deny). `session.interrupt`: `request.cancel {reason:"interrupted"}`
//!   BEFORE the interrupt result (`interrupt_during_tool.jsonl:41-42`). A
//!   card whose waiting future is dropped (turn cancelled, turn timeout) is
//!   withdrawn the same way. Nothing ever runs without an answer.
//! - `clarify.lock` / `clarify.respond {request_id, question_id?, answer}`
//!   answer one question (`{status:"ok", remaining:[qid…]}`); the last
//!   answer resolves the card. A single question may also be answered by
//!   the response frame itself (`{id:"srq-…", result:{answer}}`, the app's
//!   path). Unknown or already answered: `{status:"expired"}` (not
//!   recorded; the app reads it as "no longer waiting").
//!
//! Bounds: at most [`MAX_CARDS`] cards and [`MAX_CARD_BYTES`] bytes of
//! params per turn (one tool runs at a time, so one card is the norm); the
//! `always` list holds at most [`MAX_ALWAYS_KEYS`] exact `pattern_key`s.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use futures::future::BoxFuture;
use neo_core::approval::learn;
use neo_core::approval::{Ctx as PolicyCtx, Op, Verdict};
use neo_core::{
    ApprovalDecision, ApprovalPolicy, ApprovalSpec, Question, TurnInteraction,
    MAX_PATTERN_KEY_BYTES,
};
use neo_protocol::{server_request_frame, RpcError, RpcId, ServerRequest};
use serde_json::{json, Map, Value};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use neo_store::{CronRunState, Store};

use super::inflight::Inflight;
use super::registry::{SessionRef, SessionRegistry};
use super::{params_object, SessionLayer};
use crate::ws::Ctx;

/// Open cards per turn.
pub const MAX_CARDS: usize = 4;
/// Bytes of card params per turn (a shell command is at most 8 KiB shown,
/// a clarify card at most 8 questions of 8 choices of 2 KiB).
pub const MAX_CARD_BYTES: usize = 256 * 1024;
/// Recorded default `timeout_s` (`approvals.timeout`).
pub const DEFAULT_APPROVAL_TIMEOUT: Duration = Duration::from_secs(300);
/// Exact `pattern_key`s approved for good in this process.
pub const MAX_ALWAYS_KEYS: usize = 64;
/// How long a resolved card waits for the `approval.respond` result to be
/// queued before its `request.cancel` goes out anyway.
const RESPONSE_ORDER_WAIT: Duration = Duration::from_secs(5);

const CHOICES: [&str; 4] = ["once", "session", "always", "deny"];

/// Said while a turn whose card was answered waits for a slot.
const WAITING_SLOT: &str =
    "Answer received. The server is busy: this conversation goes on as soon as a turn ends.";

/// What the user (or the server) did with a card.
pub enum Reply {
    /// `approval.respond`; the future completes once its result is queued.
    Approval(ApprovalDecision, BoxFuture<'static, ()>),
    /// One answer per question, in order.
    Clarify(Vec<String>),
    /// Withdrawn by the server (interrupt, client error frame).
    Withdrawn,
    /// Connections are attached and none can answer cards.
    Undeliverable,
}

/// A card waiting for its answer.
pub struct Card {
    srq_id: String,
    /// `request_id` of an approval card (clarify cards answer by `srq_id`).
    request_id: Option<String>,
    method: &'static str,
    params: Value,
    bytes: usize,
    reply: oneshot::Sender<Reply>,
    /// Clarify only: `(qid, answer)` per question.
    answers: Vec<(String, Option<String>)>,
    opened: tokio::time::Instant,
}

impl Card {
    fn frame(&self) -> String {
        server_request_frame(&ServerRequest {
            id: self.srq_id.clone(),
            method: self.method.to_owned(),
            params: self.params.clone(),
        })
    }

    pub(super) fn answer(self, r: Reply) -> bool {
        self.reply.send(r).is_ok()
    }
}

/// An open card as `session.resume` reports it.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenCard {
    pub id: String,
    pub method: &'static str,
    pub params: Value,
    /// When the card was shown first: its timeout runs from there.
    pub opened: tokio::time::Instant,
}

/// Outcome of a clarify answer.
enum Lock {
    Unknown,
    Remaining(Vec<String>),
    Done(Card, Vec<String>),
}

/// The open cards of one turn (bounded by count and bytes).
#[derive(Default)]
pub struct PendingCards {
    cards: Mutex<Vec<Card>>,
}

impl std::fmt::Debug for PendingCards {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingCards")
            .field("len", &self.lock().len())
            .finish()
    }
}

impl PendingCards {
    fn lock(&self) -> MutexGuard<'_, Vec<Card>> {
        self.cards.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Records a card; gives it back (refused) past [`MAX_CARDS`] or
    /// [`MAX_CARD_BYTES`].
    fn insert(&self, card: Card) -> Option<Card> {
        let mut g = self.lock();
        let used: usize = g.iter().map(|c| c.bytes).sum();
        if g.len() >= MAX_CARDS || used + card.bytes > MAX_CARD_BYTES {
            return Some(card);
        }
        g.push(card);
        None
    }

    /// Whether this card lets the agent use the person's own computer.
    fn is_their_computer(&self, request_id: &str) -> bool {
        self.lock().iter().any(|c| {
            c.request_id.as_deref() == Some(request_id)
                && c.params["pattern_key"]
                    .as_str()
                    .is_some_and(|k| k.starts_with("computer:mine:"))
        })
    }

    /// Does the card `request_id` suggest a rule?
    fn offers_rule(&self, request_id: &str) -> bool {
        self.lock()
            .iter()
            .any(|c| c.request_id.as_deref() == Some(request_id) && c.params.get("rule").is_some())
    }

    pub(super) fn take_approval(&self, request_id: &str) -> Option<Card> {
        let mut g = self.lock();
        let i = g
            .iter()
            .position(|c| c.request_id.as_deref() == Some(request_id))?;
        Some(g.remove(i))
    }

    fn remove(&self, srq_id: &str) -> Option<Card> {
        let mut g = self.lock();
        let i = g.iter().position(|c| c.srq_id == srq_id)?;
        Some(g.remove(i))
    }

    fn remove_clarify(&self, srq_id: &str) -> Option<Card> {
        let mut g = self.lock();
        let i = g
            .iter()
            .position(|c| c.srq_id == srq_id && c.method == "clarify")?;
        Some(g.remove(i))
    }

    fn take_all(&self) -> Vec<Card> {
        std::mem::take(&mut *self.lock())
    }

    fn has(&self, srq_id: &str) -> bool {
        self.lock().iter().any(|c| c.srq_id == srq_id)
    }

    /// The open cards, oldest first.
    pub fn open(&self) -> Vec<OpenCard> {
        self.lock()
            .iter()
            .map(|c| OpenCard {
                id: c.srq_id.clone(),
                method: c.method,
                params: c.params.clone(),
                opened: c.opened,
            })
            .collect()
    }

    /// Answers one question of a clarify card: the one named `qid`, else the
    /// first unanswered one. The last answer takes the card out.
    fn clarify_answer(&self, srq_id: &str, qid: Option<&str>, answer: String) -> Lock {
        let mut g = self.lock();
        let Some(i) = g
            .iter()
            .position(|c| c.srq_id == srq_id && c.method == "clarify")
        else {
            return Lock::Unknown;
        };
        let slot = g[i]
            .answers
            .iter_mut()
            .find(|(q, a)| a.is_none() && qid.is_none_or(|want| want == q));
        match slot {
            Some((_, a)) => *a = Some(answer),
            None => return Lock::Unknown,
        }
        let remaining: Vec<String> = g[i]
            .answers
            .iter()
            .filter(|(_, a)| a.is_none())
            .map(|(q, _)| q.clone())
            .collect();
        if !remaining.is_empty() {
            return Lock::Remaining(remaining);
        }
        let card = g.remove(i);
        let answers = card
            .answers
            .iter()
            .map(|(_, a)| a.clone().unwrap_or_default())
            .collect();
        Lock::Done(card, answers)
    }
}

/// Hands a card to the turn's collector, which publishes it in order.
pub struct Publish(pub(crate) Card);

impl Publish {
    /// The card as a push notification sees it (`None` for any other kind of card).
    pub(crate) fn push_card(&self) -> Option<crate::push::Card> {
        let c = &self.0;
        let text = |v: &Value| v.as_str().unwrap_or("").to_owned();
        match c.method {
            "approval" => Some(crate::push::Card::Approval {
                request_id: c.request_id.clone().unwrap_or_else(|| c.srq_id.clone()),
                description: text(&c.params["description"]),
                command: text(&c.params["command"]),
            }),
            "clarify" => Some(crate::push::Card::Clarify {
                request_id: c.srq_id.clone(),
                question: text(&c.params["questions"][0]["question"]),
            }),
            _ => None,
        }
    }

    /// `(srq id, description)` of an approval card.
    pub(crate) fn approval(&self) -> Option<(String, String)> {
        let c = &self.0;
        (c.method == "approval").then(|| {
            (
                c.srq_id.clone(),
                c.params["description"].as_str().unwrap_or("").to_owned(),
            )
        })
    }
}

/// Publishes a card (called by the turn's collector, see the module doc).
pub(crate) fn publish(session: &SessionRef, inflight: &Inflight, Publish(card): Publish) {
    if card.reply.is_closed() {
        return; // its asker is gone already
    }
    let frame = card.frame();
    let mut slot = Some(card);
    let mut undeliverable = false;
    session.sinks.publish_request(&frame, |attached, capable| {
        let Some(card) = slot.take() else {
            return false;
        };
        if attached > 0 && capable == 0 {
            undeliverable = true;
            slot = Some(card);
            return false;
        }
        slot = inflight.cards.insert(card);
        slot.is_none()
    });
    if let Some(card) = slot {
        card.answer(if undeliverable {
            Reply::Undeliverable
        } else {
            Reply::Withdrawn
        });
    }
}

fn cancel_payload(id: &str, method: &str, reason: &str) -> Value {
    json!({"id": id, "method": method, "reason": reason})
}

/// Withdraws every open card of a turn (`session.interrupt`): a
/// `request.cancel` per card, then the waiting call is told.
pub(crate) fn withdraw_all(session: &SessionRef, inflight: &Inflight, reason: &str) {
    for card in inflight.cards.take_all() {
        session.broadcast(
            "request.cancel",
            cancel_payload(&card.srq_id, card.method, reason),
        );
        card.answer(Reply::Withdrawn);
    }
}

/// How a card ended, for who watches it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardEnd {
    Approved,
    Denied,
    /// A question got its answers.
    Told,
    TimedOut,
    /// The turn stopped, or nobody could be shown the card.
    Withdrawn,
}

/// Who shows the cards of a session somewhere else than on its connections (a thread of Slack or Teams). Called in
/// order for a given card, and must not wait: `params` are those of the card.
pub trait CardWatch: Send + Sync {
    fn opened(&self, card: &str, method: &str, params: &Value);
    fn closed(&self, card: &str, end: CardEnd);
}

type Watchers = Arc<Mutex<HashMap<String, Arc<dyn CardWatch>>>>;

/// The session is watched while this lives.
pub struct WatchGuard {
    watchers: Watchers,
    session: String,
}

impl Drop for WatchGuard {
    fn drop(&mut self) {
        self.watchers
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.session);
    }
}

/// Withdraws its card when the waiting future ends without an answer
/// (dropped by the agent, timed out).
struct CardGuard {
    session: SessionRef,
    inflight: Arc<Inflight>,
    srq_id: String,
    method: &'static str,
    armed: bool,
    watch: Option<Arc<dyn CardWatch>>,
    end: CardEnd,
}

impl CardGuard {
    fn withdraw(&mut self, reason: &str) {
        self.armed = false;
        if self.inflight.cards.remove(&self.srq_id).is_some() {
            self.session.broadcast(
                "request.cancel",
                cancel_payload(&self.srq_id, self.method, reason),
            );
        }
    }
}

impl Drop for CardGuard {
    fn drop(&mut self) {
        if self.armed {
            self.withdraw("interrupted");
        }
        if let Some(w) = &self.watch {
            w.closed(&self.srq_id, self.end);
        }
    }
}

/// How asking ended.
enum Asked {
    /// The reply, the session and the card's `srq-…` id.
    Answered(Reply, SessionRef, String),
    TimedOut,
    Cancelled,
    /// No running turn for the session (cannot happen while the agent asks).
    NoTurn,
}

/// Fills `b` from the OS random source; `false` when it is unusable.
fn os_random(b: &mut [u8]) -> bool {
    getrandom::fill(b).is_ok()
}

/// `n` random bytes from `fill`, in hex. `None` when the source fails: the
/// card's `request_id` is the capability that authorises a run, so it is
/// never derived from anything guessable (the caller refuses instead).
fn random_hex(n: usize, fill: impl FnOnce(&mut [u8]) -> bool) -> Option<String> {
    let mut b = vec![0u8; n];
    if !fill(&mut b) {
        return None;
    }
    Some(b.iter().map(|x| format!("{x:02x}")).collect())
}

neo_core::veiled! {
    /// The server's [`TurnInteraction`]: one instance serves every session.
    pub struct ServerInteraction(InteractionParts);
}

/// The fields of [`ServerInteraction`], used through it.
pub struct InteractionParts {
    registry: SessionRegistry,
    timeout_ms: AtomicU64,
    /// Exact `pattern_key`s approved for good (config seed + `always`
    /// answers of this process), oldest first.
    always: Mutex<VecDeque<String>>,
    /// Politique globale (`approvals.*`, fixée au démarrage) et politiques des sessions (
    /// celle du profil, gelée à la création de la session).
    policies: Arc<crate::policy::SessionPolicies>,
    /// Sessions (id stocké) d'un run sans humain (cron, worker Kanban) : le yolo et le mode `off`
    /// n'y changent rien, `approvals.cron_mode` décide. Compteur : un guard par run.
    unattended: Arc<Mutex<HashMap<String, usize>>>,
    /// Who else shows the cards of a session (stored id).
    watchers: Watchers,
    /// Interface sans connexion (le terminal de `neo`) : quand elle est posée, les cartes
    /// ne passent plus par le registre des sessions, elle répond à leur place (après la
    /// politique et la liste « toujours », qui gardent la main).
    front: Mutex<Option<Arc<dyn TurnInteraction>>>,
    /// Webhooks sortants : `approval.pending` quand une carte attend un humain.
    webhooks: std::sync::OnceLock<Arc<crate::webhooks::Webhooks>>,
    /// Where the rules people made of what they keep accepting are (`neo_core::approval::learn`).
    store: std::sync::OnceLock<neo_store::Store>,
}

/// Marque une session comme run sans humain tant qu'il vit (voir [`ServerInteraction::mark_unattended`]).
#[must_use = "dropping the guard ends the mark"]
pub struct UnattendedGuard {
    map: Arc<Mutex<HashMap<String, usize>>>,
    session: String,
}

impl Drop for UnattendedGuard {
    fn drop(&mut self) {
        let mut g = self.map.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(n) = g.get_mut(&self.session) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                g.remove(&self.session);
            }
        }
    }
}

impl ServerInteraction {
    pub fn new(registry: SessionRegistry) -> ServerInteraction {
        ServerInteraction::veil(InteractionParts {
            registry,
            timeout_ms: AtomicU64::new(DEFAULT_APPROVAL_TIMEOUT.as_millis() as u64),
            always: Mutex::new(VecDeque::new()),
            policies: Arc::default(),
            unattended: Arc::default(),
            watchers: Arc::default(),
            front: Mutex::new(None),
            webhooks: std::sync::OnceLock::new(),
            store: std::sync::OnceLock::new(),
        })
    }

    /// Gives access to the rules people accepted (once, when the server is built).
    pub(super) fn set_store(&self, store: neo_store::Store) {
        let _ = self.store.set(store);
    }

    /// What `spec` counts as for the owner of `session`; `None`: always asked, never counted. Nobody in front of the
    /// screen, a conversation without an owner, or `approvals.suggest_rules: false`: nothing is learned nor applied.
    async fn habit(&self, session: &str, spec: &ApprovalSpec) -> Option<neo_store::ApprovalHabit> {
        let habit = learn::habit(spec)?;
        if self.is_unattended(session)
            || self.policy_for(session).no_rules
            || !self.always_shape(session, spec)
        {
            return None;
        }
        let id = neo_store::SessionId(session.to_owned());
        let rec = self.store.get()?.get_session(&id).await.ok()?;
        let owner = self.store.get()?.session_owner(&id).await.ok()??;
        Some(neo_store::ApprovalHabit {
            owner,
            profile: rec.profile,
            place: habit.place,
            command: habit.text,
        })
    }

    /// Whether an approval that lasts may stand in for this card under the policy of the session.
    fn always_shape(&self, session: &str, spec: &ApprovalSpec) -> bool {
        Op::from_spec(spec).is_none_or(|op| self.policy_for(session).always_applies(&op))
    }

    /// Plugs the outgoing webhooks (once, at startup).
    pub fn set_webhooks(&self, w: Option<Arc<crate::webhooks::Webhooks>>) {
        if let Some(w) = w {
            let _ = self.webhooks.set(w);
        }
    }

    /// Pose l'interface qui répond aux approbations et aux questions (`clarify`) à la place des
    /// cartes WebSocket. Sans elle (le serveur) rien ne change.
    pub fn set_front(&self, front: Arc<dyn TurnInteraction>) {
        *self.front.lock().unwrap_or_else(|p| p.into_inner()) = Some(front);
    }

    fn front(&self) -> Option<Arc<dyn TurnInteraction>> {
        self.front.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Installe la politique d'approbation (`approvals.*`). Au démarrage seulement : les règles de
    /// sécurité ne se changent pas à chaud (et l'agent ne peut pas les éditer).
    pub fn set_policy(&self, policy: ApprovalPolicy) {
        self.policies.set_global_approvals(policy);
    }

    /// La politique GLOBALE (la plus ouverte qu'une session puisse avoir) ; voir
    /// [`ServerInteraction::policy_for`] pour celle d'une session.
    pub fn policy(&self) -> Arc<ApprovalPolicy> {
        Arc::new(self.policies.global().approvals.clone())
    }

    /// Les politiques des sessions (partagées avec la vue des racines des outils).
    pub fn policies(&self) -> Arc<crate::policy::SessionPolicies> {
        self.policies.clone()
    }

    /// La politique d'approbation de la session (id stocké) : celle de son profil si elle en a une
    /// d'installée, sinon la globale.
    pub fn policy_for(&self, stored: &str) -> Arc<ApprovalPolicy> {
        match self.policies.get(stored) {
            Some(p) => Arc::new(p.approvals.clone()),
            None => self.policy(),
        }
    }

    /// La session (id stocké) est celle d'un run sans humain, le temps que le guard vit.
    pub fn mark_unattended(&self, stored: &str) -> UnattendedGuard {
        *self
            .unattended
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(stored.to_owned())
            .or_insert(0) += 1;
        UnattendedGuard {
            map: self.unattended.clone(),
            session: stored.to_owned(),
        }
    }

    /// Shows the cards of the session (stored id) to `watch` too, as long as the guard lives.
    pub fn watch(&self, stored: &str, watch: Arc<dyn CardWatch>) -> WatchGuard {
        self.watchers
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(stored.to_owned(), watch);
        WatchGuard {
            watchers: self.watchers.clone(),
            session: stored.to_owned(),
        }
    }

    fn watcher(&self, stored: &str) -> Option<Arc<dyn CardWatch>> {
        self.watchers
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(stored)
            .cloned()
    }

    pub fn is_unattended(&self, stored: &str) -> bool {
        self.unattended
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains_key(stored)
    }

    /// La politique d'approbation pour cette carte : `Some(décision)` quand elle tranche sans
    /// carte (refus du plancher, ou action acceptée par yolo / mode / liste blanche), `None`
    /// quand la carte doit être posée. Ne regarde que `shell_exec`, `write_file` et `patch_file`.
    pub fn gate(&self, session: &str, spec: &ApprovalSpec) -> Option<ApprovalDecision> {
        let op = Op::from_spec(spec)?;
        let ctx = PolicyCtx {
            yolo: self.registry.yolo(session),
            unattended: self.is_unattended(session),
        };
        match self.policy_for(session).evaluate(&op, ctx) {
            Verdict::Block(why) => Some(ApprovalDecision::Refused(why)),
            Verdict::Allow => Some(ApprovalDecision::Once),
            Verdict::Ask => None,
        }
    }

    /// The registry the cards are looked up in (shared with the session layer).
    pub fn registry(&self) -> &SessionRegistry {
        &self.registry
    }

    /// How long a card waits for an answer (`tools.approval_timeout_s`).
    pub fn set_approval_timeout(&self, d: Duration) {
        let ms = u64::try_from(d.as_millis()).unwrap_or(u64::MAX).max(1);
        self.timeout_ms.store(ms, Ordering::SeqCst);
    }

    pub fn approval_timeout(&self) -> Duration {
        Duration::from_millis(self.timeout_ms.load(Ordering::SeqCst))
    }

    /// Approves these exact `pattern_key`s for good (`tools.allow.always`).
    pub fn allow_always(&self, keys: impl IntoIterator<Item = String>) {
        for k in keys {
            self.remember_always(&k);
        }
    }

    fn always(&self) -> MutexGuard<'_, VecDeque<String>> {
        self.always.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Une approbation « pour de bon » peut-elle dispenser de la carte ? Non pour une installation
    /// de paquets : une carte à chaque fois.
    pub fn always_applies(&self, spec: &ApprovalSpec) -> bool {
        Op::from_spec(spec).is_none_or(|op| self.policy().always_applies(&op))
    }

    /// Comme [`Self::always_applies`] pour une session : sous la politique de son profil (qui peut
    /// exiger une carte pour les paquets), et JAMAIS pour une session dont le profil a sa propre
    /// politique : une approbation « toujours » donnée ailleurs ne dispense pas ses cartes.
    fn always_applies_in(&self, session: &str, spec: &ApprovalSpec) -> bool {
        if self.policies.get(session).is_some_and(|p| p.overridden) {
            return false;
        }
        self.always_shape(session, spec)
    }

    /// Whether an approval given for good stands in for this card in this session: never for a call that read
    /// text from outside.
    pub fn standing(&self, session: &str, spec: &ApprovalSpec) -> bool {
        spec.tainted_by.is_empty()
            && self.is_always(&spec.pattern_key)
            && self.always_applies_in(session, spec)
    }

    /// Whether this exact `pattern_key` is approved for good.
    pub fn is_always(&self, key: &str) -> bool {
        self.always().iter().any(|k| k == key)
    }

    /// Bounded: an over-long key is never remembered; past the cap the
    /// oldest key goes.
    fn remember_always(&self, key: &str) {
        if key.is_empty() || key.len() > MAX_PATTERN_KEY_BYTES {
            return;
        }
        let mut g = self.always();
        if g.iter().any(|k| k == key) {
            return;
        }
        if g.len() >= MAX_ALWAYS_KEYS {
            g.pop_front();
        }
        g.push_back(key.to_owned());
    }

    fn turn_of(&self, stored: &str) -> Option<(SessionRef, Arc<super::seat::Seat>)> {
        let (session, turn) = self.registry.running_by_stored(stored)?;
        Some((session, turn.inflight.seat()?))
    }

    /// The turn of the session starts waiting for a person: its slot serves someone else.
    fn park(&self, stored: &str) {
        if let Some((_, seat)) = self.turn_of(stored) {
            seat.park();
        }
    }

    /// The turn of the session goes on, with a slot. Its screen says so when it has to wait for one. `false`: stopped.
    async fn take_back(&self, stored: &str, cancel: &CancellationToken) -> bool {
        let Some((session, seat)) = self.turn_of(stored) else {
            return true;
        };
        let resume = seat.resume(cancel);
        tokio::pin!(resume);
        tokio::select! {
            biased;
            done = &mut resume => return done,
            _ = std::future::ready(()) => {}
        }
        let say = |kind: &str, text: &str| {
            session.broadcast("status.update", json!({"kind": kind, "text": text}));
        };
        say("waiting_slot", WAITING_SLOT);
        let done = resume.await;
        if done {
            say("slot_taken", "");
        }
        done
    }

    /// Publishes a card through the turn (or, `background`, directly on the
    /// session's background holder: a sub-agent's card, asked outside any
    /// turn) and waits for its fate.
    #[allow(clippy::too_many_arguments)]
    async fn ask(
        &self,
        stored: &str,
        method: &'static str,
        request_id: Option<String>,
        mut params: Value,
        qids: Vec<String>,
        cancel: &CancellationToken,
        background: bool,
        timeout: Duration,
    ) -> Asked {
        let target = if background {
            self.registry.background_by_stored(stored)
        } else {
            self.registry
                .running_by_stored(stored)
                .map(|(s, t)| (s, t.inflight))
        };
        let Some((session, inflight)) = target else {
            return Asked::NoTurn;
        };
        if let Some(m) = params.as_object_mut() {
            let mut with_id = Map::new();
            with_id.insert("session_id".into(), json!(session.runtime_id));
            with_id.append(m);
            *m = with_id;
        }
        // No usable random source: no card (fail closed, see `random_hex`).
        let Some(srq) = random_hex(6, os_random) else {
            return Asked::NoTurn;
        };
        let srq_id = format!("srq-{srq}");
        let (tx, rx) = oneshot::channel();
        let card = Card {
            srq_id: srq_id.clone(),
            request_id,
            method,
            bytes: params.to_string().len(),
            params: params.clone(),
            reply: tx,
            answers: qids.into_iter().map(|q| (q, None)).collect(),
            opened: tokio::time::Instant::now(),
        };
        let mut guard = CardGuard {
            session: session.clone(),
            inflight: inflight.clone(),
            srq_id: srq_id.clone(),
            method,
            armed: true,
            watch: self.watcher(stored),
            end: CardEnd::Withdrawn,
        };
        if let Some(w) = &guard.watch {
            w.opened(&srq_id, method, &params);
        }
        if background {
            // No collector outside a turn: published here, in call order.
            publish(&session, &inflight, Publish(card));
        } else if inflight.publish(Publish(card)).await.is_err() {
            guard.armed = false;
            return Asked::NoTurn;
        }
        // A human is asked: identifiers only (never the command or the arguments).
        if method == "approval" {
            if let Some(w) = self.webhooks.get() {
                w.notify(
                    "approval.pending",
                    json!({"session_id": stored, "card_id": srq_id, "background": background}),
                    None,
                );
            }
        }
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Asked::Cancelled, // the guard withdraws it
            r = rx => {
                guard.armed = false;
                let reply = r.unwrap_or(Reply::Withdrawn);
                guard.end = match &reply {
                    Reply::Approval(ApprovalDecision::Deny, _) => CardEnd::Denied,
                    Reply::Approval(..) => CardEnd::Approved,
                    Reply::Clarify(_) => CardEnd::Told,
                    Reply::Withdrawn | Reply::Undeliverable => CardEnd::Withdrawn,
                };
                Asked::Answered(reply, session, srq_id)
            }
            _ = tokio::time::sleep(timeout) => {
                guard.withdraw("timeout");
                guard.end = CardEnd::TimedOut;
                Asked::TimedOut
            }
        }
    }
}

impl ServerInteraction {
    /// A sub-agent's approval: an ordinary `approval` card on the session
    /// `session` (the parent, stored id), asked outside any turn (recorded:
    /// the card arrives after the parent turn ended,
    /// `subagent_delegate.jsonl:32`). Same choices, timeout, `always` list
    /// and answer path (`approval.respond` of the parent) as a turn's card.
    /// Refused (`Expired`) when the session is not held for sub-agents.
    pub async fn approve_background(
        &self,
        session: &str,
        spec: &ApprovalSpec,
        cancel: &CancellationToken,
    ) -> ApprovalDecision {
        self.approve_on(session, spec, cancel, true, self.approval_timeout())
            .await
    }

    /// A turn's approval, like [`TurnInteraction::approve`], waiting at most
    /// `timeout` instead of `tools.approval_timeout_s` (a cron run waits
    /// `cron.approval_timeout_s`, see [`ParkingInteraction`]). The card's
    /// `timeout_s` says so.
    pub async fn approve_with_timeout(
        &self,
        session: &str,
        spec: &ApprovalSpec,
        cancel: &CancellationToken,
        timeout: Duration,
    ) -> ApprovalDecision {
        self.approve_on(session, spec, cancel, false, timeout).await
    }

    async fn approve_on(
        &self,
        session: &str,
        spec: &ApprovalSpec,
        cancel: &CancellationToken,
        background: bool,
        timeout: Duration,
    ) -> ApprovalDecision {
        // Plancher et politique d'abord : une approbation « pour de bon » ne passe jamais avant.
        if let Some(d) = self.gate(session, spec) {
            return d;
        }
        if self.standing(session, spec) {
            return ApprovalDecision::Once;
        }
        if let Some(front) = self.front() {
            let decision = front.approve(session, spec, cancel).await;
            if decision == ApprovalDecision::Always && spec.allow_permanent {
                self.remember_always(&spec.pattern_key);
            }
            return decision;
        }
        // A rule the person made stands in for the card; short of one, the card suggests it.
        let mut suggested = None;
        if let (Some(h), Some(store)) = (self.habit(session, spec).await, self.store.get()) {
            match store.approval_rule_use(&h).await {
                Ok((true, _)) => return ApprovalDecision::Once,
                Ok((false, times)) if times >= learn::TIMES => {
                    suggested = Some(json!({"command": h.command, "times": times}));
                }
                _ => {}
            }
        }
        let choices: Vec<&str> = CHOICES
            .iter()
            .copied()
            .filter(|c| match *c {
                "session" => spec.allow_session,
                "always" => spec.allow_permanent,
                _ => true,
            })
            .collect();
        // No usable random source: refused without a card (fail closed).
        let Some(request_id) = random_hex(16, os_random) else {
            return ApprovalDecision::Expired;
        };
        // What the eye cannot see is shown on the card; the text that runs is not changed.
        let (shown, hidden) = neo_core::approval::floor::reveal_hidden(&spec.command);
        let description = if hidden {
            format!(
                "{} \u{2014} the text holds characters you cannot see (shown as \u{2039}U+XXXX\u{203a}) or a long run of blanks: read it with care",
                spec.description
            )
        } else {
            spec.description.clone()
        };
        let mut params = json!({
            "command": shown,
            "pattern_key": spec.pattern_key,
            "pattern_keys": [spec.pattern_key],
            "description": description,
            "allow_permanent": spec.allow_permanent,
            "allow_session": spec.allow_session,
            "request_id": request_id,
            "timeout_s": timeout_s(timeout),
            "choices": choices,
        });
        // Only when set (strict taint): the recorded contract of the Python server has no such key.
        if !spec.tainted_by.is_empty() {
            params["tainted_by"] = json!(spec.tainted_by);
        }
        if let Some(rule) = suggested {
            params["rule"] = rule;
        }
        if !background {
            self.park(session);
        }
        let decision = match self
            .ask(
                session,
                "approval",
                Some(request_id),
                params,
                Vec::new(),
                cancel,
                background,
                timeout,
            )
            .await
        {
            Asked::Answered(Reply::Approval(decision, response_queued), s, srq_id) => {
                // The `approval.respond` result goes first, then the
                // withdrawal of the card on every connection, then the tool
                // runs (recorded order, `tool_turn.jsonl:20-22`).
                let _ = tokio::time::timeout(RESPONSE_ORDER_WAIT, response_queued).await;
                s.broadcast(
                    "request.cancel",
                    cancel_payload(&srq_id, "approval", "resolved"),
                );
                if decision == ApprovalDecision::Always && spec.allow_permanent {
                    self.remember_always(&spec.pattern_key);
                }
                if decision != ApprovalDecision::Deny && !background {
                    // Its `tool.complete` says so (recorded `approval` text).
                    if let Some((_, turn)) = self.registry.running_by_stored(session) {
                        turn.inflight.mark_approved(&srq_id);
                    }
                }
                decision
            }
            Asked::Cancelled => ApprovalDecision::Deny,
            // Timed out, withdrawn, or nobody attached can answer: refused.
            _ => ApprovalDecision::Expired,
        };
        // Nothing runs, and the model is told nothing, before the turn has a slot again.
        if !background && !self.take_back(session, cancel).await {
            return ApprovalDecision::Deny; // the turn is being cancelled
        }
        decision
    }
}

#[async_trait::async_trait]
impl TurnInteraction for ServerInteraction {
    async fn resume(&self, session: &str, cancel: &CancellationToken) {
        self.take_back(session, cancel).await;
    }

    async fn approve(
        &self,
        session: &str,
        spec: &ApprovalSpec,
        cancel: &CancellationToken,
    ) -> ApprovalDecision {
        self.approve_on(session, spec, cancel, false, self.approval_timeout())
            .await
    }

    async fn clarify(
        &self,
        session: &str,
        questions: Vec<Question>,
        cancel: &CancellationToken,
    ) -> Result<Vec<String>, String> {
        if let Some(front) = self.front() {
            return front.clarify(session, questions, cancel).await;
        }
        let qids: Vec<String> = questions.iter().map(|q| q.qid.clone()).collect();
        let list: Vec<Value> = questions
            .iter()
            .map(|q| {
                json!({
                    "qid": q.qid,
                    "question": q.question,
                    "choices": q.choices,
                    "multi_select": q.multi_select,
                })
            })
            .collect();
        let params = json!({ "questions": list });
        self.park(session);
        let asked = self
            .ask(
                session,
                "clarify",
                None,
                params,
                qids,
                cancel,
                false,
                self.approval_timeout(),
            )
            .await;
        if !self.take_back(session, cancel).await {
            return Err("the turn was interrupted".into());
        }
        match asked {
            Asked::Answered(Reply::Clarify(answers), _, _) => Ok(answers),
            Asked::Answered(Reply::Undeliverable, _, _) | Asked::NoTurn => {
                Err("the attached client cannot answer questions".into())
            }
            Asked::TimedOut => Err("the user did not answer in time".into()),
            Asked::Cancelled => Err("the turn was interrupted".into()),
            Asked::Answered(_, _, _) => {
                Err("the question was withdrawn before the user answered".into())
            }
        }
    }
}

/// `timeout_s` as shown on a card: whole seconds, at least 1.
fn timeout_s(d: Duration) -> u64 {
    d.as_millis().div_ceil(1000).max(1) as u64
}

/// The interaction of a background run (cron, Kanban, a delegated turn): it reports that it waits ([`ParkedState`],
/// `waiting_approval`, persisted), and a card waits up to `timeout` (`cron.approval_timeout_s`) through
/// [`ServerInteraction::approve_with_timeout`], which gives the slot of the run back meanwhile. An expired card is a
/// refusal (the model is told and goes on); [`ParkingInteraction::expired`] remembers it so the run is recorded as failed.
/// `clarify` is refused at once: nobody is there to answer.
pub struct ParkingInteraction {
    inner: Arc<ServerInteraction>,
    state: Arc<dyn ParkedState>,
    timeout: Duration,
    expired: AtomicBool,
}

/// Where a background run reports that it waits on a card (or goes on): a cron run's row, a
/// Kanban worker's run. Best effort: the row only reports the wait.
#[async_trait::async_trait]
pub trait ParkedState: Send + Sync {
    async fn waiting(&self, waiting: bool);
}

/// [`ParkedState`] of a cron run (`waiting_approval` / `running`).
pub struct CronParked {
    pub store: Store,
    pub run_id: i64,
}

#[async_trait::async_trait]
impl ParkedState for CronParked {
    async fn waiting(&self, waiting: bool) {
        let state = if waiting {
            CronRunState::WaitingApproval
        } else {
            CronRunState::Running
        };
        let _ = self.store.set_run_state(self.run_id, state).await;
    }
}

/// [`ParkedState`] of a Kanban worker's run.
pub struct KanbanParked {
    pub store: Store,
    pub run_id: i64,
}

#[async_trait::async_trait]
impl ParkedState for KanbanParked {
    async fn waiting(&self, waiting: bool) {
        let _ = self.store.kanban_run_waiting(self.run_id, waiting).await;
    }
}

impl ParkingInteraction {
    pub fn new(
        inner: Arc<ServerInteraction>,
        state: Arc<dyn ParkedState>,
        timeout: Duration,
    ) -> ParkingInteraction {
        ParkingInteraction {
            inner,
            state,
            timeout,
            expired: AtomicBool::new(false),
        }
    }

    /// Whether some card of the run went unanswered (or could not be shown).
    pub fn expired(&self) -> bool {
        self.expired.load(Ordering::SeqCst)
    }

    pub fn timeout(&self) -> Duration {
        self.timeout
    }
}

#[async_trait::async_trait]
impl TurnInteraction for ParkingInteraction {
    async fn approve(
        &self,
        session: &str,
        spec: &ApprovalSpec,
        cancel: &CancellationToken,
    ) -> ApprovalDecision {
        // Décidé sans carte (plancher, `cron_mode`, liste blanche) ou approuvé pour de bon : rien
        // à attendre, donc rien à mettre en pause.
        if let Some(d) = self.inner.gate(session, spec) {
            return d;
        }
        if self.inner.standing(session, spec) {
            return ApprovalDecision::Once;
        }
        // The slot first: whoever reads that the run waits can count on it.
        self.inner.park(session);
        self.state.waiting(true).await;
        let decision = self
            .inner
            .approve_with_timeout(session, spec, cancel, self.timeout)
            .await;
        if decision == ApprovalDecision::Expired {
            self.expired.store(true, Ordering::SeqCst);
        }
        // Decided without a card after all: the slot was not taken back yet.
        if !self.inner.take_back(session, cancel).await || cancel.is_cancelled() {
            return ApprovalDecision::Deny;
        }
        self.state.waiting(false).await;
        decision
    }

    async fn resume(&self, session: &str, cancel: &CancellationToken) {
        self.inner.resume(session, cancel).await;
    }

    async fn clarify(
        &self,
        _session: &str,
        _questions: Vec<Question>,
        _cancel: &CancellationToken,
    ) -> Result<Vec<String>, String> {
        Err("nobody can answer questions during a background run (cron or Kanban)".into())
    }
}

/// The answer "stop asking for this": accepts, and makes the rule the card suggests.
const RULE: &str = "rule";

fn decision_of(choice: &str) -> Option<ApprovalDecision> {
    Some(match choice {
        "once" => ApprovalDecision::Once,
        "session" => ApprovalDecision::Session,
        "always" => ApprovalDecision::Always,
        "deny" => ApprovalDecision::Deny,
        _ => return None,
    })
}

/// `approval.respond {session_id, choice, request_id?}` -> `{resolved:0|1}`.
pub(super) async fn respond(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let login = ctx.identity.login.clone();
    answer(&layer, &login, &params, Box::pin(ctx.response_sent())).await
}

/// [`respond`] for `login`, whatever carries it (a socket, or the buttons of a notification: `rest::push`).
/// `sent` resolves once the answer is on its way: the turn goes on after it.
pub(crate) async fn answer(
    layer: &SessionLayer,
    login: &str,
    params: &Value,
    sent: BoxFuture<'static, ()>,
) -> Result<Value, RpcError> {
    let p = params_object(params)?;
    let s = layer.resolve(&p).await?; // unknown session: 4001 (recorded)
    let none = Ok(json!({"resolved": 0}));
    let choice = p.get("choice").and_then(Value::as_str).unwrap_or_default();
    let as_rule = choice == RULE;
    let Some(decision) = decision_of(if as_rule { "once" } else { choice }) else {
        return none;
    };
    // Without a request_id nothing is guessed: an old answer must never
    // approve a newer card.
    let Some(request_id) = p.get("request_id").and_then(Value::as_str) else {
        return none;
    };
    // A person's own computer: they answer, not someone else who can open the conversation.
    let turn = layer.registry.running_turn(&s.runtime_id);
    if as_rule {
        let holders = [
            turn.as_ref().map(|t| t.inflight.clone()),
            layer.registry.background(&s.runtime_id),
        ];
        // Only what the card suggested, and only to the person the rule is for.
        let offered = holders
            .iter()
            .flatten()
            .any(|i| i.cards.offers_rule(request_id));
        if !offered || !is_owner(layer, &s.stored_id, login).await {
            return none;
        }
    }
    if turn.is_some_and(|t| t.inflight.cards.is_their_computer(request_id))
        && !is_owner(layer, &s.stored_id, login).await
    {
        return none;
    }
    // A turn's card, else a sub-agent's (asked outside any turn).
    let card = layer
        .registry
        .running_turn(&s.runtime_id)
        .and_then(|t| t.inflight.cards.take_approval(request_id))
        .or_else(|| {
            layer
                .registry
                .background(&s.runtime_id)
                .and_then(|b| b.cards.take_approval(request_id))
        });
    let Some(card) = card else {
        return none;
    };
    note_answer(layer, &s.stored_id, login, &card, decision, as_rule).await;
    // The waiting call sends `request.cancel` once this result is queued.
    if !card.answer(Reply::Approval(decision, sent)) {
        return none;
    }
    Ok(json!({"resolved": 1}))
}

async fn is_owner(layer: &SessionLayer, stored: &str, login: &str) -> bool {
    let id = neo_store::SessionId(stored.to_owned());
    let owner = layer.store.session_owner(&id).await.ok().flatten();
    owner.is_some_and(|o| o.eq_ignore_ascii_case(login))
}

/// Counts what the owner of the conversation accepts, and makes a rule of it when they ask.
async fn note_answer(
    layer: &SessionLayer,
    stored: &str,
    login: &str,
    card: &Card,
    decision: ApprovalDecision,
    as_rule: bool,
) {
    let word = |k: &str| card.params[k].as_str().unwrap_or_default().to_owned();
    let spec = ApprovalSpec {
        command: word("command"),
        description: word("description"),
        pattern_key: word("pattern_key"),
        allow_session: card.params["allow_session"] == true,
        allow_permanent: card.params["allow_permanent"] == true,
        tainted_by: Vec::new(),
    };
    if card.params.get("tainted_by").is_some() || !is_owner(layer, stored, login).await {
        return;
    }
    let Some(habit) = layer.interaction.habit(stored, &spec).await else {
        return;
    };
    let accepted = decision != ApprovalDecision::Deny;
    let _ = layer.store.approval_answered(&habit, accepted).await;
    if as_rule {
        let _ = layer.store.approval_rule_make(&habit).await;
    }
}

/// The text of an answer: a string, or a list of strings joined by ", ".
fn answer_text(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) => Some(s.clone()),
        Value::Array(a) => {
            let parts: Option<Vec<&str>> = a.iter().map(Value::as_str).collect();
            Some(parts?.join(", "))
        }
        _ => None,
    }
}

/// Finds the turn holding the card `srq_id`, in a session the asker may open: knowing the id of someone else's card
/// is not enough (it then does not exist, as an unknown one).
async fn turn_with_card(layer: &SessionLayer, ctx: &Ctx, srq_id: &str) -> Option<Arc<Inflight>> {
    let (session, turn) = layer
        .registry
        .running_turns()
        .into_iter()
        .find(|(_, t)| t.inflight.cards.has(srq_id))?;
    layer
        .may_open(ctx, &session.stored_id)
        .await
        .then_some(turn.inflight)
}

/// `clarify.lock` / `clarify.respond {request_id, question_id?, answer}`.
pub(super) async fn clarify_lock(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let expired = Ok(json!({"status": "expired"}));
    let (Some(srq_id), Some(answer)) = (
        p.get("request_id").and_then(Value::as_str),
        answer_text(p.get("answer")),
    ) else {
        return expired;
    };
    let qid = p.get("question_id").and_then(Value::as_str);
    let Some(inflight) = turn_with_card(&layer, &ctx, srq_id).await else {
        return expired;
    };
    match inflight.cards.clarify_answer(srq_id, qid, answer) {
        Lock::Unknown => expired,
        Lock::Remaining(r) => Ok(json!({"status": "ok", "remaining": r})),
        Lock::Done(card, answers) => {
            card.answer(Reply::Clarify(answers));
            Ok(json!({"status": "ok", "remaining": []}))
        }
    }
}

/// Answers the first question still open of the card `srq_id`, in the running turn of the session `stored`. The caller
/// checked that the person may open it. The number of questions left; `None`: the card does not wait any more.
pub(crate) fn answer_question(
    layer: &SessionLayer,
    stored: &str,
    srq_id: &str,
    answer: String,
) -> Option<usize> {
    let (_, turn) = layer.registry.running_by_stored(stored)?;
    match turn.inflight.cards.clarify_answer(srq_id, None, answer) {
        Lock::Unknown => None,
        Lock::Remaining(r) => Some(r.len()),
        Lock::Done(card, answers) => {
            card.answer(Reply::Clarify(answers));
            Some(0)
        }
    }
}

/// `request.answer`: answers a card with a request instead of a response frame. `false` when the
/// card is not open any more (`expired`).
pub async fn answer_request(layer: &SessionLayer, ctx: &Ctx, id: &RpcId, result: &Value) -> bool {
    let RpcId::Str(srq_id) = id else {
        return false;
    };
    let Some(inflight) = turn_with_card(layer, ctx, srq_id).await else {
        return false;
    };
    respond_to_card(&inflight, srq_id, Some(result), false);
    true
}

/// A response frame to a card (`{id:"srq-…", result|error}`): the app answers
/// a single clarify question this way (`{answer}`), or every question at
/// once (`{answers:{qid:answer}}`). An error withdraws the card.
///
/// A frame goes through no method, so what the dispatcher checks for `clarify.respond` is checked here.
pub async fn client_response(
    layer: &SessionLayer,
    ctx: &Ctx,
    id: &RpcId,
    result: Option<&Value>,
    failed: bool,
) {
    let RpcId::Str(srq_id) = id else {
        return;
    };
    if let Some(g) = layer.governance.get() {
        let Some(access) = g.access(&ctx.identity.login).await else {
            return;
        };
        ctx.state.set_role(access.role);
    }
    if !crate::roles::ws_allowed(ctx.state.role(), "clarify.respond") {
        return;
    }
    if let Some(inflight) = turn_with_card(layer, ctx, srq_id).await {
        respond_to_card(&inflight, srq_id, result, failed);
    }
}

fn respond_to_card(inflight: &Inflight, srq_id: &str, result: Option<&Value>, failed: bool) {
    if !failed {
        if let Some(a) = answer_text(result.and_then(|r| r.get("answer"))) {
            if let Lock::Done(card, answers) = inflight.cards.clarify_answer(srq_id, None, a) {
                card.answer(Reply::Clarify(answers));
            }
            return;
        }
        if let Some(Value::Object(all)) = result.and_then(|r| r.get("answers")) {
            for (qid, v) in all {
                let Some(a) = answer_text(Some(v)) else {
                    continue;
                };
                if let Lock::Done(card, answers) =
                    inflight.cards.clarify_answer(srq_id, Some(qid), a)
                {
                    card.answer(Reply::Clarify(answers));
                }
            }
            return;
        }
    }
    // Only a clarify card is answered by a response frame: an approval goes
    // through `approval.respond` (its request_id), never this path.
    if let Some(card) = inflight.cards.remove_clarify(srq_id) {
        card.answer(Reply::Withdrawn);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(srq: &str, bytes: usize) -> (Card, oneshot::Receiver<Reply>) {
        let (tx, rx) = oneshot::channel();
        (
            Card {
                srq_id: srq.into(),
                request_id: Some(format!("r{srq}")),
                method: "approval",
                params: json!({}),
                bytes,
                reply: tx,
                answers: Vec::new(),
                opened: tokio::time::Instant::now(),
            },
            rx,
        )
    }

    #[test]
    fn at_most_four_cards_and_bounded_bytes() {
        let p = PendingCards::default();
        let mut keep = Vec::new();
        for i in 0..MAX_CARDS {
            let (c, rx) = card(&format!("s{i}"), 10);
            assert!(p.insert(c).is_none());
            keep.push(rx);
        }
        let (c, _rx) = card("s4", 10);
        assert!(p.insert(c).is_some(), "a fifth card is refused");
        assert_eq!(p.open().len(), MAX_CARDS);
        let q = PendingCards::default();
        let (big, _r1) = card("b", MAX_CARD_BYTES);
        assert!(q.insert(big).is_none());
        let (one, _r2) = card("c", 1);
        assert!(q.insert(one).is_some(), "the byte budget is shared");
        // An answer takes the card out (a replay finds nothing).
        assert!(p.take_approval("rs0").is_some());
        assert!(p.take_approval("rs0").is_none());
        assert!(p.take_approval("nope").is_none());
        // A response frame never answers an approval card.
        assert!(p.remove_clarify("s1").is_none());
        assert!(p.has("s1"));
    }

    #[test]
    fn clarify_answers_fill_questions_until_done() {
        let p = PendingCards::default();
        let (mut c, _rx) = card("q", 10);
        c.method = "clarify";
        c.answers = vec![("a".into(), None), ("b".into(), None)];
        assert!(p.insert(c).is_none());
        assert!(matches!(
            p.clarify_answer("q", Some("b"), "2".into()),
            Lock::Remaining(r) if r == ["a"]
        ));
        assert!(matches!(
            p.clarify_answer("q", Some("b"), "again".into()),
            Lock::Unknown
        ));
        match p.clarify_answer("q", None, "1".into()) {
            Lock::Done(_, answers) => assert_eq!(answers, ["1", "2"]),
            _ => panic!("not done"),
        }
        assert!(matches!(
            p.clarify_answer("q", None, "x".into()),
            Lock::Unknown
        ));
    }

    #[test]
    fn always_list_is_bounded_and_exact() {
        let i = ServerInteraction::new(SessionRegistry::new(4));
        i.allow_always((0..MAX_ALWAYS_KEYS + 1).map(|n| format!("k{n}")));
        assert!(!i.is_always("k0"), "oldest evicted");
        assert!(i.is_always(&format!("k{MAX_ALWAYS_KEYS}")));
        assert!(!i.is_always("k1 "), "exact match only");
        i.allow_always(["x".repeat(MAX_PATTERN_KEY_BYTES + 1)]);
        assert!(!i.is_always(&"x".repeat(MAX_PATTERN_KEY_BYTES + 1)));
    }

    /// The card ids (the `request_id` is what authorises a run) come from
    /// the OS random source only: without it there is no id, never a
    /// time-derived one, and the card is not shown (fail closed).
    #[test]
    fn ids_fail_closed_without_the_os_random_source() {
        assert_eq!(random_hex(16, |_| false), None);
        assert_eq!(random_hex(6, |_| false), None);
        let id = random_hex(16, |b| {
            b.fill(0xab);
            true
        });
        assert_eq!(id.as_deref(), Some("ab".repeat(16).as_str()));
        let real = random_hex(16, os_random).unwrap();
        assert_eq!(real.len(), 32);
        assert!(real.bytes().all(|c| c.is_ascii_hexdigit()));
    }
}
