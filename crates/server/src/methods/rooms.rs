//! Le moteur des salons de bots (Group Chat de hermex) : un message de l'utilisateur fait
//! répondre les membres qu'il vise, qui peuvent ensuite faire intervenir d'autres membres. Le stockage
//! et le cycle de vie sont dans `groups.rs`.
//!
//! Déroulé d'un `groups.send` accepté : le message est déjà dans le journal (`message.user`). Une
//! DISCUSSION commence, en tours :
//! - **tour 0** : les membres visés par le message, tous en même temps ;
//! - **tours suivants** : les membres qu'une réponse d'un autre membre a CITÉS (`@handle`) et qui n'ont
//!   pas parlé depuis cette citation ; la discussion s'arrête quand plus personne n'est cité, après
//!   [`MAX_ROUNDS`] tours ou [`MAX_MEMBER_MESSAGES`] tours de membres.
//!
//! Pour chaque membre d'un tour :
//! 1. il attend sa place (une file par membre, et au plus `rooms.max_concurrent_turns` tours de salon à la fois sur
//!    tout le serveur : chaque tour est un appel au modèle) ;
//! 2. si un message plus récent de l'utilisateur est arrivé dans le même fil, son tour est abandonné
//!    (`turn.cancelled`, `superseded_by_newer_user_event`) : le nouveau message devient la discussion
//!    courante. Un tour déjà commencé n'est pas interrompu ;
//! 3. sa session CACHÉE `Group: <room_id>` (dans son profil) est retrouvée ou créée (hermex ne l'ouvre
//!    jamais) ;
//! 4. un tour complet lui est joué SANS humain, avec ce qui s'est dit dans le salon depuis son dernier tour ;
//! 5. sa réponse est écrite (`message.member`) puis un `turn.settled` (invisible, il date ce que le membre a
//!    vu), ou un `turn.failed` / `turn.cancelled` visible si le tour échoue ou est interrompu.
//!
//! Qui est visé : `@handle` (casse ignorée, ponctuation finale retirée) désigne un membre ; un message
//! sans mention vaut pour tout le salon, et `@all` / `@everyone` aussi (comportement `everyone`
//! d'upstream).
//!
//! Approbations : un membre qui demande l'accord d'un outil (selon `approvals.mode`) pose une CARTE sur
//! sa session cachée ; elle apparaît dans `groups.state` (`pending_actions`, `kind: approval`) et se
//! résout par `groups.approve` (`once` ou `deny`). Sans réponse après `tools.approval_timeout_s`, elle
//! est refusée. `clarify` est refusé aussitôt : personne ne peut répondre dans un salon.
//!
//! Arrêt : `groups.stop` annule tout ce qui attend et interrompt les tours en cours du salon ; un tour
//! qui n'avait pas commencé est abandonné (`turn.cancelled`), et aucun tour suivant ne part.
//!
//! Reprise : une tâche est identifiée (`task_id`, `execution_generation`). Après un redémarrage, un message
//! d'un membre visé que le serveur n'a pas fini (aucun événement de fin) est « indéterminé » : `groups.state`
//! propose `retry` (`pending_actions`, `kind: retry`), qui rejoue ce tour sous la génération suivante.
//!
//! Écarts assumés :
//! - Pas de fils au sens d'upstream au-delà de ce qui précède : `thread_id` est recopié sur les réponses.
//! - Seuls les tours 0 sont repris après un redémarrage (les tours suivants, nés de citations, sont
//!   perdus) ; un message plus vieux que 24 h n'est plus proposé. Pas de `groups.discard` (upstream ne
//!   l'offre que sur une passerelle « canonique » : 4127) : le seul moyen d'écarter une action en
//!   attente est de la relancer, ou de `groups.stop` (qui écarte tout ce qui précède).
//! - `groups.continue` : une discussion qui atteint son plafond écrit un `room.activity` `bounded` ; Continue (cinq au
//!   plus par discussion) écrit `room.continued` et la reprend avec un budget neuf, là où elle s'était arrêtée.
//! - `NO_REPLY` (seul, casse ignorée) ou une réponse vide : le membre ne dit rien (`passed`).
//! - Pendant qu'une carte attend, le tour garde sa place parmi les tours simultanés : autant de cartes sans
//!   réponse que de places bloquent les salons jusqu'à leur délai.
//! - Coût : un message à un salon de N membres lance N tours de modèle (et ses outils), plus ceux des
//!   membres cités ; au plus `rooms.max_member_messages` tours par message de l'utilisateur, et
//!   `rooms.max_turns_per_day` tours par 24 h sur tout le serveur (0 : sans limite).
//!
//! Rétention : supprimer un salon supprime aussi les sessions cachées `Group: <room_id>` de ses membres
//! (quand plus aucun de leurs tours ne tourne) ; un balayage unique par démarrage supprime celles des
//! salons disparus que d'anciens arrêts brutaux auraient laissées.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use neo_core::{ApprovalDecision, ApprovalSpec, Question, TurnInteraction};
use neo_store::rooms::{Room, RoomEvent};
use neo_store::rooms_config::RoomsSettings;
use neo_store::{SessionPatch, StoreError};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::{oneshot, Semaphore};
use tokio_util::sync::CancellationToken;

use super::approvals::{Reply, ServerInteraction};
use super::limiter::Priority;
use super::prompt::{start_cron_turn, Background};
use super::seat::Seat;
use super::turn::BackgroundTurn;
use super::{SessionLayer, Terminal};
use crate::tracing::Why;

/// Longueur d'une réponse de membre gardée dans le journal.
const MAX_REPLY_BYTES: usize = 64 * 1024;
const TRUNCATED: &str = "\n\n[Reply truncated.]";
/// Événements relus après un message de l'utilisateur pour savoir s'il a été dépassé dans son fil.
const SUPERSEDE_WINDOW: u32 = 200;
/// Messages du salon montrés au membre, au plus, et leur taille totale.
const DELTA_MESSAGES: usize = 30;
const DELTA_BYTES: usize = 12 * 1024;
/// Événements relus pour retrouver ce que le membre n'a pas vu.
const WINDOW: i64 = 200;
const NO_REPLY: &str = "NO_REPLY";
const GATEWAY_ID: &str = "neo";
/// Un message plus vieux n'est plus proposé à la reprise après un redémarrage.
const RETRY_MAX_AGE_MS: i64 = 24 * 60 * 60 * 1000;
/// Messages de l'utilisateur regardés pour la reprise (les plus récents).
const RETRY_MESSAGES: usize = 10;

// ----------------------------------------------------------------------------- membres et mentions

/// Un membre figé à la création du salon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Member {
    pub member_id: String,
    pub profile: String,
    pub handle: String,
    pub display_name: Option<String>,
    pub index: usize,
}

pub(super) fn members_of(room: &Room) -> Vec<Member> {
    room.members
        .iter()
        .enumerate()
        .filter_map(|(index, m)| {
            let text = |k: &str| m.get(k).and_then(Value::as_str).map(str::to_owned);
            Some(Member {
                member_id: text("member_id")?,
                profile: text("profile")?,
                handle: text("handle")?,
                display_name: text("display_name"),
                index,
            })
        })
        .collect()
}

/// À qui un message s'adresse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Audience {
    /// Ces membres (au moins un), dans l'ordre du salon.
    Members(Vec<usize>),
    /// Tout le salon (`@all`, `@everyone`, ou aucune mention).
    Everyone,
}

/// Les `@mentions` d'un texte : `@handle` sans la ponctuation finale (`@coder.` désigne `coder`).
fn mentions(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find('@') {
        let after = &rest[at + 1..];
        let starts = after
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric());
        let len = after
            .char_indices()
            .find(|(_, c)| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '-')))
            .map_or(after.len(), |(i, _)| i);
        if starts {
            let token = after[..len].trim_end_matches(['.', '_', ':', '-']);
            if !token.is_empty() {
                out.push(token.to_lowercase());
            }
        }
        rest = &after[len.min(after.len())..];
    }
    out
}

pub(super) fn audience(text: &str, members: &[Member]) -> Audience {
    let named = mentions(text);
    if named.iter().any(|m| m == "all" || m == "everyone") {
        return Audience::Everyone;
    }
    let hit: Vec<usize> = members
        .iter()
        .filter(|m| named.contains(&m.handle.to_lowercase()))
        .map(|m| m.index)
        .collect();
    if hit.is_empty() {
        Audience::Everyone
    } else {
        Audience::Members(hit)
    }
}

// ----------------------------------------------------------------------------- invite

fn is_no_reply(text: &str) -> bool {
    let t = text.trim();
    t.is_empty() || t.eq_ignore_ascii_case(NO_REPLY)
}

fn label(m: &Member) -> String {
    match &m.display_name {
        Some(d) => format!("@{} ({d})", m.handle),
        None => format!("@{}", m.handle),
    }
}

/// Le texte du tour d'un membre : qui il est, qui est là, et ce qui s'est dit depuis son dernier tour.
pub(super) fn build_prompt(
    room: &Room,
    me: &Member,
    workspace: Option<&str>,
    delta: &[(String, String)],
) -> String {
    let members = members_of(room)
        .iter()
        .map(label)
        .collect::<Vec<_>>()
        .join(", ");
    let mut s = format!(
        "You are {} in the Group Chat \"{}\". Members: {members}.\n\
         What you write here is posted to the whole room, so write it for everyone and keep it \
         short. To bring another member in, mention them with their @handle, and only when you need \
         them to answer. If the message needs nothing from you, reply with exactly {NO_REPLY}.\n\n\
         New in the room:\n",
        label(me),
        room.name,
    );
    if let Some(w) = workspace {
        s.push_str(&format!(
            "The room works in the shared workspace \"{w}\": your file and shell tools act on its \
             files, the same ones the other members see. Put what the others need in files there \
             and say where in your message.\n\n"
        ));
    }
    for (who, text) in delta {
        s.push_str(&format!("[{who}] {text}\n"));
    }
    s
}

/// Les messages du salon que ce membre n'a pas encore vus, du plus ancien au plus récent : après son
/// dernier tour terminé (réglé, échoué ou interrompu), sans ses propres réponses, bornés.
pub(super) fn unseen(
    events: &[RoomEvent],
    members: &[Member],
    me: &Member,
) -> Vec<(String, String)> {
    // What the member had seen when its last turns began: the newest `seen_seq` of its finished turns
    // (an older terminal event without one counts for the message it answered).
    let seq_of = |event_id: &str| {
        events
            .iter()
            .find(|e| e.event_id == event_id)
            .map(|e| e.seq)
    };
    let seen = events
        .iter()
        .filter(|e| {
            matches!(
                e.kind.as_str(),
                "turn.settled" | "turn.failed" | "turn.cancelled"
            ) && e.payload["member_id"] == me.member_id.as_str()
        })
        .filter_map(|e| {
            e.payload["seen_seq"]
                .as_i64()
                .or_else(|| e.payload["discussion_event_id"].as_str().and_then(seq_of))
        })
        .max()
        .unwrap_or(0);
    let mut lines: Vec<(String, String)> = events
        .iter()
        .filter(|e| e.seq > seen)
        .filter_map(|e| match e.kind.as_str() {
            "message.user" => {
                // A message posted by a trigger (scheduled job, Kanban) says where it comes from.
                let who = match e.payload["trigger"].as_str() {
                    Some(t) => format!("Automatic message ({t})"),
                    None => "User".to_owned(),
                };
                Some((who, e.payload["text"].as_str()?.to_owned()))
            }
            "message.member" if e.payload["member_id"] != me.member_id.as_str() => {
                let id = e.payload["member_id"].as_str()?;
                let who = members
                    .iter()
                    .find(|m| m.member_id == id)
                    .map_or_else(|| id.to_owned(), |m| format!("@{}", m.handle));
                Some((who, e.payload["text"].as_str()?.to_owned()))
            }
            _ => None,
        })
        .collect();
    if lines.len() > DELTA_MESSAGES {
        lines.drain(..lines.len() - DELTA_MESSAGES);
    }
    // Over the byte budget the oldest go first; the newest line (the question) always stays.
    let mut total: usize = lines.iter().map(|(a, b)| a.len() + b.len()).sum();
    while total > DELTA_BYTES && lines.len() > 1 {
        let (a, b) = lines.remove(0);
        total -= a.len() + b.len();
    }
    lines
}

/// Les membres qu'une réponse d'un AUTRE membre a cités et qui n'ont pas parlé depuis (comme upstream :
/// `replies` est l'ensemble des réponses de la discussion, dans l'ordre du journal).
pub(super) fn cited(members: &[Member], replies: &[RoomEvent]) -> Vec<usize> {
    let mut cited_at: HashMap<&str, i64> = HashMap::new();
    let mut spoke_at: HashMap<&str, i64> = HashMap::new();
    for r in replies {
        let Some(speaker) = r.payload["member_id"].as_str() else {
            continue;
        };
        spoke_at.insert(speaker, r.seq);
        let names = mentions(r.payload["text"].as_str().unwrap_or(""));
        for m in members {
            if m.member_id != speaker && names.contains(&m.handle.to_lowercase()) {
                cited_at.insert(m.member_id.as_str(), r.seq);
            }
        }
    }
    members
        .iter()
        .filter(|m| {
            cited_at
                .get(m.member_id.as_str())
                .is_some_and(|c| spoke_at.get(m.member_id.as_str()).copied().unwrap_or(0) <= *c)
        })
        .map(|m| m.index)
        .collect()
}

fn short_id(prefix: &str, parts: &[&str]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p.as_bytes());
        h.update([0]);
    }
    let hex: String = h
        .finalize()
        .iter()
        .take(12)
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("{prefix}:{hex}")
}

fn truncate_reply(text: &str) -> String {
    if text.len() <= MAX_REPLY_BYTES {
        return text.to_owned();
    }
    let mut end = MAX_REPLY_BYTES - TRUNCATED.len();
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{TRUNCATED}", &text[..end])
}

// ----------------------------------------------------------------------------- exécution

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    Queued,
    Running,
    /// Un arrêt a été demandé : la tâche finit d'être annulée.
    Stopping,
}

/// Un tour de membre, en attente ou en cours.
#[derive(Debug, Clone)]
pub struct Task {
    id: u64,
    pub member_id: String,
    /// Identité stable du tour (message, membre, tour de discussion) : ne change pas à la reprise.
    pub task_id: String,
    /// 1 la première fois, +1 à chaque reprise (`groups.retry`).
    pub generation: u32,
    pub state: TaskState,
    /// La session cachée du membre, une fois retrouvée.
    sid: Option<String>,
}

/// Ce que le serveur fait pour les salons en ce moment (en mémoire : rien ne survit à un redémarrage).
pub struct RoomRuntime {
    tasks: Mutex<HashMap<String, Vec<Task>>>,
    next: AtomicU64,
    slots: Arc<Semaphore>,
    /// Une file par (salon, membre) : ses tours se jouent dans l'ordre des messages.
    queues: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Compte les arrêts demandés par salon : un tour né avant un arrêt ne démarre pas après.
    stops: Mutex<HashMap<String, u64>>,
    /// Quand ce processus a démarré (ms) : un message plus ancien, sans fin, est « indéterminé ».
    started_ms: AtomicI64,
    /// Les limites de `config.yaml` (`rooms:`).
    limits: RoomsSettings,
    /// Le balayage des sessions cachées de salons disparus a eu lieu.
    swept: std::sync::atomic::AtomicBool,
    /// Messages postés par des déclencheurs dans la dernière heure, par salon.
    trigger_posts: Mutex<HashMap<String, std::collections::VecDeque<std::time::Instant>>>,
    /// Messages acceptés dont les tours ne sont pas encore nés, par salon.
    admitted: Arc<Mutex<HashMap<String, usize>>>,
}

/// La place d'un message accepté ([`RoomRuntime::admit`]), rendue quand ses tours la prennent ou qu'il n'en a pas.
pub(super) struct Admission {
    admitted: Arc<Mutex<HashMap<String, usize>>>,
    room_id: String,
}

impl Drop for Admission {
    fn drop(&mut self) {
        let mut all = self.admitted.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(n) = all.get_mut(&self.room_id) {
            *n -= 1;
            if *n == 0 {
                all.remove(&self.room_id);
            }
        }
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

impl Default for RoomRuntime {
    fn default() -> Self {
        RoomRuntime::with_limits(&RoomsSettings::default())
    }
}

impl RoomRuntime {
    pub fn with_limits(limits: &RoomsSettings) -> RoomRuntime {
        RoomRuntime {
            tasks: Mutex::new(HashMap::new()),
            next: AtomicU64::new(1),
            slots: Arc::new(Semaphore::new(limits.max_concurrent_turns)),
            queues: Mutex::new(HashMap::new()),
            stops: Mutex::new(HashMap::new()),
            started_ms: AtomicI64::new(now_ms()),
            limits: limits.clone(),
            swept: std::sync::atomic::AtomicBool::new(false),
            trigger_posts: Mutex::new(HashMap::new()),
            admitted: Arc::default(),
        }
    }

    /// Un déclencheur peut-il encore poster dans ce salon (`rooms.max_trigger_posts_per_hour`) ? Compte le
    /// message s'il passe.
    pub fn allow_trigger(&self, room_id: &str) -> bool {
        let hour = std::time::Duration::from_secs(3600);
        let now = std::time::Instant::now();
        let mut all = self
            .trigger_posts
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let q = all.entry(room_id.to_owned()).or_default();
        while q.front().is_some_and(|t| now.duration_since(*t) >= hour) {
            q.pop_front();
        }
        if q.len() >= self.limits.max_trigger_posts_per_hour {
            return false;
        }
        q.push_back(now);
        true
    }

    pub fn limits(&self) -> &RoomsSettings {
        &self.limits
    }

    /// Les tours de membres en cours sur tout le serveur.
    fn running_total(&self) -> usize {
        self.tasks()
            .values()
            .flatten()
            .filter(|t| t.state == TaskState::Running)
            .count()
    }

    /// Oublie ce que le runtime garde d'un salon supprimé (files, arrêts).
    pub fn forget_room(&self, room_id: &str) {
        let prefix = format!("{room_id}/");
        self.queues
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|k, _| !k.starts_with(&prefix));
        self.stops
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(room_id);
    }

    /// Tests only: everything written so far counts as written before this (re)start.
    #[doc(hidden)]
    pub fn mark_restart(&self) {
        self.started_ms.store(now_ms(), Ordering::SeqCst);
    }

    fn tasks(&self) -> std::sync::MutexGuard<'_, HashMap<String, Vec<Task>>> {
        self.tasks.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Messages en attente ou en cours dans ce salon, ceux dont les tours vont naître compris.
    pub fn pending(&self, room_id: &str) -> usize {
        let admitted = self.admitted.lock().unwrap_or_else(PoisonError::into_inner);
        self.pending_with(&admitted, room_id)
    }

    fn pending_with(&self, admitted: &HashMap<String, usize>, room_id: &str) -> usize {
        self.tasks().get(room_id).map_or(0, Vec::len) + admitted.get(room_id).unwrap_or(&0)
    }

    /// Une place pour un message de plus (`rooms.max_pending_per_room`), ou `None`. Vérifier et réserver se font d'un
    /// coup : entre l'accusé d'un message et la naissance de ses tours, un autre ne peut pas passer la limite.
    pub(super) fn admit(&self, room_id: &str) -> Option<Admission> {
        let mut admitted = self.admitted.lock().unwrap_or_else(PoisonError::into_inner);
        if self.pending_with(&admitted, room_id) >= self.limits.max_pending_per_room {
            return None;
        }
        *admitted.entry(room_id.to_owned()).or_default() += 1;
        Some(Admission {
            admitted: self.admitted.clone(),
            room_id: room_id.to_owned(),
        })
    }

    /// `(en attente, en cours, en arrêt)` pour ce salon.
    pub fn counts(&self, room_id: &str) -> (usize, usize, usize) {
        let t = self.tasks();
        let rows = t.get(room_id).map(Vec::as_slice).unwrap_or(&[]);
        let n = |s: TaskState| rows.iter().filter(|r| r.state == s).count();
        (
            n(TaskState::Queued),
            n(TaskState::Running),
            n(TaskState::Stopping),
        )
    }

    /// Les tâches de ce salon, en attente ou en cours.
    pub fn live(&self, room_id: &str) -> Vec<Task> {
        self.tasks().get(room_id).cloned().unwrap_or_default()
    }

    /// Les membres qui travaillent maintenant dans ce salon.
    pub fn working(&self, room_id: &str) -> Vec<String> {
        self.live(room_id)
            .into_iter()
            .filter(|t| t.state == TaskState::Running)
            .map(|t| t.member_id)
            .collect()
    }

    fn has_task(&self, room_id: &str, task_id: &str) -> bool {
        self.tasks()
            .get(room_id)
            .is_some_and(|v| v.iter().any(|t| t.task_id == task_id))
    }

    fn enter(&self, room_id: &str, member_id: &str, task_id: &str, generation: u32) -> u64 {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        self.tasks()
            .entry(room_id.to_owned())
            .or_default()
            .push(Task {
                id,
                member_id: member_id.to_owned(),
                task_id: task_id.to_owned(),
                generation,
                state: TaskState::Queued,
                sid: None,
            });
        id
    }

    fn update(&self, room_id: &str, id: u64, f: impl FnOnce(&mut Task)) {
        if let Some(t) = self
            .tasks()
            .get_mut(room_id)
            .and_then(|v| v.iter_mut().find(|t| t.id == id))
        {
            f(t);
        }
    }

    /// Une tâche qui obtient sa place passe en cours, sauf si un arrêt l'a déjà prise.
    fn running(&self, room_id: &str, id: u64) {
        self.update(room_id, id, |t| {
            if t.state == TaskState::Queued {
                t.state = TaskState::Running;
            }
        });
    }

    fn leave(&self, room_id: &str, id: u64) {
        let mut t = self.tasks();
        if let Some(v) = t.get_mut(room_id) {
            v.retain(|t| t.id != id);
            if v.is_empty() {
                t.remove(room_id);
            }
        }
    }

    fn queue(&self, key: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.queues
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(key.to_owned())
            .or_default()
            .clone()
    }

    fn stop_epoch(&self, room_id: &str) -> u64 {
        self.stops
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(room_id)
            .copied()
            .unwrap_or(0)
    }

    /// Arrête le salon : tout ce qui attend sera abandonné, les tours en cours sont interrompus.
    /// Rend le nombre de tâches touchées.
    pub fn request_stop(&self, layer: &SessionLayer, room_id: &str) -> usize {
        *self
            .stops
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(room_id.to_owned())
            .or_insert(0) += 1;
        // Every task is marked first; the turns that already run are interrupted after the lock.
        let (touched, sessions) = {
            let mut t = self.tasks();
            let Some(rows) = t.get_mut(room_id) else {
                return 0;
            };
            let mut sessions = Vec::new();
            for r in rows.iter_mut() {
                if r.state == TaskState::Running {
                    sessions.extend(r.sid.clone());
                }
                r.state = TaskState::Stopping;
            }
            (rows.len(), sessions)
        };
        for sid in &sessions {
            if let Ok(s) = layer.registry.ensure(sid) {
                super::session::interrupt_turn(layer, &s);
            }
        }
        touched
    }
}

/// Les cartes d'approbation ouvertes des tâches en cours : une action en attente par carte.
pub(super) fn approval_actions(layer: &SessionLayer, room_id: &str) -> Vec<Value> {
    let mut out = Vec::new();
    for t in layer.rooms.live(room_id) {
        if t.state != TaskState::Running {
            continue;
        }
        let Some(sid) = &t.sid else { continue };
        let Some((session, _)) = layer.registry.running_by_stored(sid) else {
            continue;
        };
        for card in super::lifecycle::open_cards(layer, &session.runtime_id) {
            if card.method != "approval" {
                continue;
            }
            let mut approval = card.params;
            if let Some(m) = approval.as_object_mut() {
                m.remove("session_id");
            }
            let request_id = approval["request_id"].as_str().unwrap_or("").to_owned();
            out.push(json!({
                "kind": "approval",
                "member_id": t.member_id,
                "task_id": t.task_id,
                "execution_generation": t.generation,
                "request_id": request_id,
                "approval": approval,
            }));
        }
    }
    out
}

/// Pourquoi un `groups.approve` ne peut pas être appliqué.
#[derive(Debug, PartialEq, Eq)]
pub enum ApproveError {
    /// La tâche n'est plus celle que l'action nommait (une reprise est passée par là).
    Stale,
    /// Aucune carte ouverte pour cette demande.
    NotPending,
}

/// Répond à la carte `request_id` du tour en cours de `member_id` / `task_id` (`once` ou `deny`).
pub(super) fn approve(
    layer: &SessionLayer,
    room_id: &str,
    member_id: &str,
    task_id: &str,
    generation: u32,
    request_id: &str,
    allow: bool,
) -> Result<(), ApproveError> {
    let task = layer
        .rooms
        .live(room_id)
        .into_iter()
        .find(|t| t.member_id == member_id && t.task_id == task_id)
        .ok_or(ApproveError::NotPending)?;
    if task.generation != generation {
        return Err(ApproveError::Stale);
    }
    let sid = task.sid.ok_or(ApproveError::NotPending)?;
    let (_, turn) = layer
        .registry
        .running_by_stored(&sid)
        .ok_or(ApproveError::NotPending)?;
    let card = turn
        .inflight
        .cards
        .take_approval(request_id)
        .ok_or(ApproveError::NotPending)?;
    let decision = if allow {
        ApprovalDecision::Once
    } else {
        ApprovalDecision::Deny
    };
    // Nobody waits on a response frame here: the answer is final at once.
    if card.answer(Reply::Approval(decision, Box::pin(async {}))) {
        Ok(())
    } else {
        Err(ApproveError::NotPending)
    }
}

/// Un tour que le serveur n'a pas fini : proposé à la reprise.
#[derive(Debug, Clone)]
pub(super) struct Indeterminate {
    pub member: Member,
    pub user_event: RoomEvent,
    pub task_id: String,
    /// La tentative en cours (1 + reprises déjà faites) : celle que l'action nomme.
    pub generation: u32,
}

fn is_terminal(e: &RoomEvent) -> bool {
    matches!(
        e.kind.as_str(),
        "turn.settled" | "turn.failed" | "turn.cancelled" | "message.member"
    )
}

/// Les tours 0 interrompus par un redémarrage : un message de l'utilisateur d'avant ce démarrage, plus
/// récent que le dernier arrêt, dont un membre visé n'a aucun événement de fin et ne travaille pas.
pub(super) async fn indeterminate(layer: &SessionLayer, room: &Room) -> Vec<Indeterminate> {
    let rt = &layer.rooms;
    let latest = layer
        .store
        .get_room(&room.room_id, false)
        .await
        .map_or(0, |r| r.latest_seq);
    let events = layer
        .store
        .read_room_events(
            &room.room_id,
            (latest - WINDOW).max(0),
            WINDOW as u32,
            false,
        )
        .await
        .map(|p| p.events)
        .unwrap_or_default();
    let stopped_at = events
        .iter()
        .filter(|e| e.kind == "room.stop_requested")
        .map(|e| e.seq)
        .max()
        .unwrap_or(0);
    let (now, started) = (now_ms(), rt.started_ms.load(Ordering::SeqCst));
    let members = members_of(room);
    let users: Vec<&RoomEvent> = events
        .iter()
        .filter(|e| e.kind == "message.user" && e.seq > stopped_at)
        .filter(|e| {
            let at = (e.created_at * 1000.0) as i64;
            at < started && now - at < RETRY_MAX_AGE_MS
        })
        .collect();
    let mut out = Vec::new();
    for user in users.iter().rev().take(RETRY_MESSAGES) {
        let text = user.payload["text"].as_str().unwrap_or("");
        let targets: Vec<usize> = match audience(text, &members) {
            Audience::Members(ix) => ix,
            Audience::Everyone => (0..members.len()).collect(),
        };
        for member in targets.iter().filter_map(|i| members.get(*i)) {
            let task_id = short_id("task", &[&user.event_id, &member.member_id, "0"]);
            let done = events.iter().any(|e| {
                is_terminal(e)
                    && e.payload["discussion_event_id"] == user.event_id.as_str()
                    && e.payload["member_id"] == member.member_id.as_str()
                    && e.payload["round_index"].as_i64() == Some(0)
            });
            if done || rt.has_task(&room.room_id, &task_id) {
                continue;
            }
            let retries = events
                .iter()
                .filter(|e| e.kind == "task.retried" && e.payload["task_id"] == task_id.as_str())
                .count() as u32;
            out.push(Indeterminate {
                member: member.clone(),
                user_event: (*user).clone(),
                task_id,
                generation: 1 + retries,
            });
        }
    }
    out
}

/// Rejoue un tour indéterminé sous la génération suivante. `Ok(false)` : cette reprise était déjà faite.
pub(super) async fn retry(
    layer: &Arc<SessionLayer>,
    room: &Room,
    item: &Indeterminate,
) -> Result<bool, StoreError> {
    let next = item.generation + 1;
    let (_, again) = layer
        .store
        .append_room_event(
            &room.room_id,
            &short_id("tr", &[&item.task_id, &next.to_string()]),
            "task.retried",
            gateway_actor(),
            json!({
                "task_id": item.task_id,
                "member_id": item.member.member_id,
                "discussion_event_id": item.user_event.event_id,
                "round_index": 0,
                "execution_generation": next,
            }),
        )
        .await?;
    if again {
        return Ok(false);
    }
    let thread = item.user_event.payload["thread_id"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    let (layer, room, member, user) = (
        layer.clone(),
        room.clone(),
        item.member.clone(),
        item.user_event.clone(),
    );
    tokio::spawn(async move {
        let members = members_of(&room);
        run_member(&layer, &room, &members, &member, &user, &thread, 0, next).await;
    });
    Ok(true)
}

/// Le reçu d'une reprise (`groups.retry`).
pub(super) fn retry_receipt(room_id: &str, item: &Indeterminate, thread_id: &str) -> Value {
    json!({
        "room_id": room_id,
        "task_id": item.task_id,
        "thread_id": thread_id,
        "turn_id": short_id("turn", &[&item.user_event.event_id, &item.member.member_id, "0"]),
        "status": "queued",
        "execution_generation": item.generation + 1,
        "cancel_generation": 0,
    })
}

/// Ce qu'un tour de membre a donné.
enum Outcome {
    Said(String),
    Passed,
    Failed(String),
    Cancelled,
    /// A newer message of the user in the same thread took over: this turn never started.
    Superseded,
    /// The room was stopped before this turn began.
    Stopped,
}

fn coordinates(
    user_event: &RoomEvent,
    m: &Member,
    thread_id: &str,
    round: usize,
    generation: u32,
) -> Value {
    let r = round.to_string();
    json!({
        "member_id": m.member_id,
        "member_index": m.index,
        "round_index": round,
        "thread_id": thread_id,
        "task_id": short_id("task", &[&user_event.event_id, &m.member_id, &r]),
        "turn_id": short_id("turn", &[&user_event.event_id, &m.member_id, &r]),
        "discussion_event_id": user_event.event_id,
        "execution_generation": generation,
    })
}

fn merged(base: &Value, extra: Value) -> Value {
    let mut v = base.clone();
    if let (Some(o), Value::Object(e)) = (v.as_object_mut(), extra) {
        o.extend(e);
    }
    v
}

fn member_actor(m: &Member) -> Value {
    let mut a = json!({"kind": "member", "id": m.member_id, "profile": m.profile});
    if let Some(d) = &m.display_name {
        a["display_name"] = json!(d);
    }
    a
}

fn gateway_actor() -> Value {
    json!({"kind": "gateway", "id": GATEWAY_ID})
}

/// Poste `text` dans le salon `room_id` au nom d'un déclencheur (`source` : `cron:<tâche>`, `kanban:<tableau>`) :
/// un `message.user` d'acteur `trigger`, puis la discussion comme pour un message de l'utilisateur. Refuse un
/// salon éteint, supprimé ou plein, et au-delà de `rooms.max_trigger_posts_per_hour`.
pub async fn post_trigger(
    layer: &Arc<SessionLayer>,
    room_id: &str,
    source: &str,
    text: &str,
) -> Result<(), String> {
    if !layer.rooms.limits().enabled {
        return Err("rooms are turned off".into());
    }
    let text: String = text.trim().chars().take(MAX_TRIGGER_CHARS).collect();
    if text.is_empty() {
        return Err("nothing to post".into());
    }
    let room = layer
        .store
        .get_room(room_id, false)
        .await
        .map_err(|_| format!("room {room_id} does not exist"))?;
    if room.disbanded_at.is_some() {
        return Err(format!("room {room_id} is disbanded"));
    }
    let Some(place) = layer.rooms.admit(room_id) else {
        return Err("too many messages are waiting in the room".into());
    };
    if !layer.rooms.allow_trigger(room_id) {
        return Err("rooms.max_trigger_posts_per_hour reached for this room".into());
    }
    static N: AtomicU64 = AtomicU64::new(0);
    let event_id = short_id(
        "trigger",
        &[
            source,
            &now_ms().to_string(),
            &N.fetch_add(1, Ordering::Relaxed).to_string(),
        ],
    );
    let (event, _) = layer
        .store
        .append_room_event(
            room_id,
            &event_id,
            "message.user",
            json!({"kind": "trigger", "id": source}),
            json!({"text": text, "thread_id": "main", "trigger": source}),
        )
        .await
        .map_err(|_| "the message could not be written".to_string())?;
    tokio::spawn(dispatch(layer.clone(), room, event, place));
    Ok(())
}

/// Longueur d'un message de déclencheur gardé dans le journal.
const MAX_TRIGGER_CHARS: usize = 20_000;

/// Joue ce qui suit l'acceptation d'un `message.user` : la discussion, tour après tour.
pub(super) async fn dispatch(
    layer: Arc<SessionLayer>,
    room: Room,
    user_event: RoomEvent,
    place: Admission,
) {
    let members = members_of(&room);
    let text = user_event.payload["text"].as_str().unwrap_or("");
    let targets: Vec<usize> = match audience(text, &members) {
        Audience::Members(ix) => ix,
        Audience::Everyone => (0..members.len()).collect(),
    };
    discuss(
        layer,
        room,
        user_event,
        Vec::new(),
        0,
        targets,
        0,
        Some(place),
    )
    .await;
}

/// `groups.continue` : une discussion arrêtée à son plafond reprend avec un budget neuf, là où elle
/// s'était arrêtée (les membres cités qui n'ont pas encore parlé depuis leur citation).
pub(super) async fn resume(
    layer: Arc<SessionLayer>,
    room: Room,
    user_event: RoomEvent,
    replies: Vec<RoomEvent>,
    grant: u32,
) {
    let members = members_of(&room);
    let start = 1 + replies
        .iter()
        .filter_map(|r| r.payload["round_index"].as_u64())
        .max()
        .map_or(0, |n| n as usize);
    let targets = cited(&members, &replies);
    discuss(
        layer, room, user_event, replies, start, targets, grant, None,
    )
    .await;
}

/// The member messages of one discussion, from the room's log (oldest first).
pub(super) async fn discussion_replies(
    layer: &Arc<SessionLayer>,
    room_id: &str,
    discussion_event_id: &str,
) -> Vec<RoomEvent> {
    let mut out = Vec::new();
    let mut since = 0i64;
    for _ in 0..100 {
        let Ok(page) = layer
            .store
            .read_room_events(room_id, since, neo_store::rooms::MAX_LOG_LIMIT, false)
            .await
        else {
            break;
        };
        out.extend(page.events.into_iter().filter(|e| {
            e.kind == "message.member" && e.payload["discussion_event_id"] == discussion_event_id
        }));
        if !page.has_more {
            break;
        }
        since = page.cursor;
    }
    out
}

/// Rounds of a discussion in an open room: far beyond anything that ends by itself, never a real cap.
const OPEN_ROUNDS: usize = 1_000_000;

/// The rounds of one discussion, from `start_round`, with a fresh budget. `grant` is how many
/// Continues the discussion had (0 for the first run); a run that stops at its cap with members
/// still cited writes a `room.activity` of status `bounded`, which is what Continue answers. `place` is
/// the message's admission, held until its first turns count for themselves.
#[allow(clippy::too_many_arguments)]
async fn discuss(
    layer: Arc<SessionLayer>,
    room: Room,
    user_event: RoomEvent,
    mut replies: Vec<RoomEvent>,
    start_round: usize,
    mut targets: Vec<usize>,
    grant: u32,
    mut place: Option<Admission>,
) {
    let members = members_of(&room);
    let thread_id = user_event.payload["thread_id"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    let epoch = layer.rooms.stop_epoch(&room.room_id);
    let mut turns = 0usize;
    let mut bounded = false;
    let mut limits = layer.rooms.limits().clone();
    // The room's own discussion length, when it chose one (within the same allowed ranges). An OPEN room
    // has no cap on turns: a discussion ends when nobody is cited any more, at Stop, or at its time limit.
    let mut deadline = None;
    let mut timed_out = false;
    if let Ok(s) = layer.store.room_settings(&room.room_id).await {
        if s.open {
            limits.max_rounds = OPEN_ROUNDS;
            limits.max_member_messages = usize::MAX / 2;
        } else {
            limits.max_rounds = s.rounds.unwrap_or(limits.max_rounds);
            limits.max_member_messages = s.member_messages.unwrap_or(limits.max_member_messages);
        }
        deadline = s
            .duration_s
            .map(|d| std::time::Instant::now() + std::time::Duration::from_secs(d));
    }
    let last_round = start_round + limits.max_rounds;
    for round in start_round..last_round {
        // The time limit is checked between rounds: a turn that runs is never cut.
        if deadline.is_some_and(|d| std::time::Instant::now() >= d) && !targets.is_empty() {
            bounded = true;
            timed_out = true;
            break;
        }
        // The discussion's budget: never more member turns than the cap, whoever is cited.
        let allowed = limits.max_member_messages.saturating_sub(turns);
        if targets.len() > allowed {
            targets.truncate(allowed);
            bounded = true;
        }
        if targets.is_empty() || layer.rooms.stop_epoch(&room.room_id) != epoch {
            break;
        }
        turns += targets.len();
        let turn_layer = &layer;
        let (room_ref, members_ref, user_ref, thread_ref) =
            (&room, &members, &user_event, &thread_id);
        let turns_of_round =
            futures::future::join_all(targets.iter().filter_map(|i| members.get(*i)).map(
                |member| async move {
                    run_member(
                        turn_layer,
                        room_ref,
                        members_ref,
                        member,
                        user_ref,
                        thread_ref,
                        round,
                        1,
                    )
                    .await
                },
            ));
        // Polled after the turns, which enter the room's list before their first wait.
        let (results, ()) = futures::join!(turns_of_round, async { drop(place.take()) });
        replies.extend(results.into_iter().flatten());
        replies.sort_by_key(|r| r.seq);
        targets = cited(&members, &replies);
        if round + 1 == last_round && !targets.is_empty() {
            bounded = true;
        }
    }
    if bounded && layer.rooms.stop_epoch(&room.room_id) == epoch {
        let _ = layer
            .store
            .append_room_event(
                &room.room_id,
                &short_id("dbound", &[&user_event.event_id, &grant.to_string()]),
                "room.activity",
                gateway_actor(),
                json!({
                    "status": "bounded",
                    "reason": if timed_out { "duration" } else { "limit" },
                    "discussion_event_id": user_event.event_id,
                    "thread_id": thread_id,
                }),
            )
            .await;
    }
}

/// Un tour de membre ; rend sa réponse (`message.member`) si elle a parlé.
#[allow(clippy::too_many_arguments)]
async fn run_member(
    layer: &Arc<SessionLayer>,
    room: &Room,
    members: &[Member],
    me: &Member,
    user_event: &RoomEvent,
    thread_id: &str,
    round: usize,
    generation: u32,
) -> Option<RoomEvent> {
    let rt = &layer.rooms;
    let round_s = round.to_string();
    let task_id = short_id("task", &[&user_event.event_id, &me.member_id, &round_s]);
    let epoch = rt.stop_epoch(&room.room_id);
    let task = rt.enter(&room.room_id, &me.member_id, &task_id, generation);
    // In line behind this member's earlier messages, then for a place among the server's turns.
    let queue = rt.queue(&format!("{}/{}", room.room_id, me.member_id));
    let _line = queue.lock().await;
    let Ok(_slot) = rt.slots.clone().acquire_owned().await else {
        rt.leave(&room.room_id, task);
        return None;
    };
    rt.running(&room.room_id, task);

    let (outcome, seen_seq) = if rt.stop_epoch(&room.room_id) != epoch {
        (Outcome::Stopped, 0)
    } else if superseded(layer, room, user_event, thread_id).await {
        (Outcome::Superseded, 0)
    } else if let Some(over) = over_budget(layer).await {
        (Outcome::Failed(over), 0)
    } else {
        play(layer, room, members, me, task, epoch).await
    };
    let base = merged(
        &coordinates(user_event, me, thread_id, round, generation),
        json!({"seen_seq": seen_seq}),
    );
    let store = &layer.store;
    // A retry writes its own terminal events: the first attempt left none.
    let tag = if generation > 1 {
        format!("{round_s}.{generation}")
    } else {
        round_s.clone()
    };
    let terminal_id = |kind: &str| short_id(kind, &[&user_event.event_id, &me.member_id, &tag]);
    let mut said = None;
    match outcome {
        Outcome::Said(text) => {
            let message_id = short_id("mm", &[&user_event.event_id, &me.member_id, &tag]);
            said = store
                .append_room_event(
                    &room.room_id,
                    &message_id,
                    "message.member",
                    member_actor(me),
                    merged(&base, json!({"text": text})),
                )
                .await
                .ok()
                .map(|(e, _)| e);
            if said.is_some() {
                let _ = store
                    .append_room_event(
                        &room.room_id,
                        &terminal_id("ts"),
                        "turn.settled",
                        gateway_actor(),
                        merged(
                            &base,
                            json!({"message_event_id": message_id, "passed": false}),
                        ),
                    )
                    .await;
            }
        }
        Outcome::Passed => {
            let _ = store
                .append_room_event(
                    &room.room_id,
                    &terminal_id("ts"),
                    "turn.settled",
                    gateway_actor(),
                    merged(&base, json!({"message_event_id": null, "passed": true})),
                )
                .await;
        }
        Outcome::Failed(error) => {
            let _ = store
                .append_room_event(
                    &room.room_id,
                    &terminal_id("tf"),
                    "turn.failed",
                    gateway_actor(),
                    merged(
                        &base,
                        json!({"error": error, "reason_code": "member_turn_failed"}),
                    ),
                )
                .await;
        }
        Outcome::Cancelled | Outcome::Superseded | Outcome::Stopped => {
            let reason = match outcome {
                Outcome::Superseded => "superseded_by_newer_user_event",
                Outcome::Stopped => "room_stopped",
                _ => "member turn cancelled",
            };
            let _ = store
                .append_room_event(
                    &room.room_id,
                    &terminal_id("tc"),
                    "turn.cancelled",
                    gateway_actor(),
                    merged(&base, json!({"reason": reason})),
                )
                .await;
        }
    }
    rt.leave(&room.room_id, task);
    said
}

/// `rooms.max_turns_per_day` atteint : le texte du `turn.failed`. Les tours qui tournent comptent déjà.
async fn over_budget(layer: &Arc<SessionLayer>) -> Option<String> {
    let max = layer.rooms.limits().max_turns_per_day;
    if max == 0 {
        return None;
    }
    let since = now_ms() - 24 * 60 * 60 * 1000;
    let done = layer
        .store
        .count_room_turns_since(since)
        .await
        .unwrap_or(0)
        .max(0) as usize;
    // This turn is already counted among the running ones.
    (done + layer.rooms.running_total() > max as usize).then(|| {
        format!("The limit of {max} Group Chat turns per day is reached (rooms.max_turns_per_day).")
    })
}

/// Un message plus récent de l'utilisateur est-il arrivé dans le même fil ?
async fn superseded(
    layer: &Arc<SessionLayer>,
    room: &Room,
    user_event: &RoomEvent,
    thread_id: &str,
) -> bool {
    layer
        .store
        .read_room_events(&room.room_id, user_event.seq, SUPERSEDE_WINDOW, false)
        .await
        .is_ok_and(|p| {
            p.events.iter().any(|e| {
                e.kind == "message.user" && e.payload["thread_id"].as_str() == Some(thread_id)
            })
        })
}

/// L'interaction d'un tour de salon : les approbations posent une carte sur la session du membre (le
/// salon la montre, `groups.approve` la résout) ; les questions sont refusées, personne ne répond.
struct RoomInteraction(Arc<ServerInteraction>);

#[async_trait::async_trait]
impl TurnInteraction for RoomInteraction {
    async fn approve(
        &self,
        session: &str,
        spec: &ApprovalSpec,
        cancel: &CancellationToken,
    ) -> ApprovalDecision {
        TurnInteraction::approve(&*self.0, session, spec, cancel).await
    }

    async fn resume(&self, session: &str, cancel: &CancellationToken) {
        self.0.resume(session, cancel).await;
    }

    async fn clarify(
        &self,
        _session: &str,
        _questions: Vec<Question>,
        _cancel: &CancellationToken,
    ) -> Result<Vec<String>, String> {
        Err("nobody can answer questions in a Group Chat".into())
    }
}

/// Le tour du membre, de la session cachée à sa réponse, et ce que le salon contenait quand il a
/// commencé (`seen_seq`).
async fn play(
    layer: &Arc<SessionLayer>,
    room: &Room,
    members: &[Member],
    me: &Member,
    task: u64,
    epoch: u64,
) -> (Outcome, i64) {
    let failed = |why: &str| (Outcome::Failed(why.to_owned()), 0);
    let sid = match member_session(layer, room, me).await {
        Ok(id) => id,
        Err(why) => return failed(why),
    };
    layer
        .rooms
        .update(&room.room_id, task, |t| t.sid = Some(sid.clone()));
    let latest = layer
        .store
        .get_room(&room.room_id, false)
        .await
        .map(|r| r.latest_seq)
        .unwrap_or(0);
    let events = layer
        .store
        .read_room_events(
            &room.room_id,
            (latest - WINDOW).max(0),
            WINDOW as u32,
            false,
        )
        .await
        .map(|p| p.events)
        .unwrap_or_default();
    let workspace = layer
        .store
        .room_workspace(&room.room_id)
        .await
        .ok()
        .flatten();
    if let Some(w) = &workspace {
        // The member's hidden session works in the room's shared workspace (its profile must be the
        // owner or a member: otherwise the session simply keeps its own workspace).
        let _ = layer.store.set_session_workspace(&sid, Some(w)).await;
    }
    apply_settings(layer, &room.room_id, &sid).await;
    let prompt = build_prompt(
        room,
        me,
        workspace.as_deref(),
        &unseen(&events, members, me),
    );

    // A room is read by several people: nobody's personal accounts are used in it.
    if let Some(g) = layer.governance.get() {
        g.mark_shared_turn(&sid, true);
    }
    let (done, ended) = oneshot::channel();
    let interaction: Arc<dyn TurnInteraction> =
        Arc::new(RoomInteraction(layer.interaction.clone()));
    let turn = BackgroundTurn {
        interaction,
        seat: Arc::new(Seat::new(layer.limiter.clone(), Priority::Resumed)),
        done,
        max_duration: None,
        tap: None,
    };
    // A stop that came while the session was being prepared: nothing starts.
    if layer.rooms.stop_epoch(&room.room_id) != epoch {
        return (Outcome::Stopped, latest);
    }
    match start_cron_turn(layer, &sid, &prompt, turn, Why::of("room")).await {
        Background::Started => {}
        Background::Busy | Background::Gone => return failed("The server is busy. Try again."),
    }
    // A stop between the check and the start finds the turn through its session.
    if layer.rooms.stop_epoch(&room.room_id) != epoch {
        if let Ok(s) = layer.registry.ensure(&sid) {
            super::session::interrupt_turn(layer, &s);
        }
    }
    let shutdown = layer.supervisor.turn_token();
    let terminal = tokio::select! {
        r = ended => r.ok(),
        _ = shutdown.cancelled() => None,
    };
    let outcome = match terminal {
        Some(Terminal::Complete { text, .. }) if is_no_reply(&text) => Outcome::Passed,
        Some(Terminal::Complete { text, .. }) => Outcome::Said(truncate_reply(text.trim())),
        Some(Terminal::Error(message)) => Outcome::Failed(message),
        Some(Terminal::Interrupted { .. }) | None => Outcome::Cancelled,
    };
    (outcome, latest)
}

/// Les réglages du salon (effort, vitesse, mode d'approbation) sur la session cachée d'un membre, avant son
/// tour. Sans réglage choisi, la session retrouve ses défauts (un réglage retiré se retire aussi).
async fn apply_settings(layer: &Arc<SessionLayer>, room_id: &str, sid: &str) {
    use neo_core::ApprovalMode;
    let Ok(s) = layer.store.room_settings(room_id).await else {
        return;
    };
    let id = neo_store::SessionId(sid.to_owned());
    let _ = layer
        .store
        .set_session_reasoning_effort(&id, s.effort.as_deref())
        .await;
    let _ = layer.store.set_session_fast(&id, s.fast).await;
    let mode = match s.approval.as_deref() {
        Some("manual") => Some(ApprovalMode::Manual),
        Some("smart") => Some(ApprovalMode::Smart),
        Some("off") => Some(ApprovalMode::Off),
        _ => None,
    };
    let _ = layer.registry.set_approval_override(sid, mode);
}

/// Le titre de la session cachée d'un membre dans un salon.
pub(super) fn session_title(room_id: &str) -> String {
    format!("Group: {room_id}")
}

/// Supprime les sessions cachées `Group: <room_id>` des membres, quand plus aucun tour du salon ne
/// tourne (un arrêt a été demandé : on attend qu'ils finissent, au plus une minute).
pub(super) async fn cleanup_sessions(layer: Arc<SessionLayer>, room: Room) {
    for _ in 0..600 {
        if layer.rooms.pending(&room.room_id) == 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let title = session_title(&room.room_id);
    for member in members_of(&room) {
        let Ok(found) = layer
            .store
            .sessions_titled(Some(&member.profile), &title, true, 5)
            .await
        else {
            continue;
        };
        for s in found {
            let _ = super::lifecycle::delete_stored_session(&layer, &s.id.0).await;
        }
    }
    let _ = layer.store.set_room_workspace(&room.room_id, None).await;
    let _ = layer
        .store
        .set_room_settings(&room.room_id, Default::default())
        .await;
    layer.rooms.forget_room(&room.room_id);
}

/// Une fois par démarrage : supprime les sessions cachées de salons qui n'existent plus ou sont
/// supprimés (un arrêt brutal pendant la suppression d'un salon les aurait laissées).
pub(super) async fn sweep_orphans(layer: Arc<SessionLayer>) {
    if layer.rooms.swept.swap(true, Ordering::SeqCst) {
        return;
    }
    let prefix = session_title("");
    let Ok(sessions) = layer.store.sessions_titled_with_prefix(&prefix).await else {
        return;
    };
    for (id, title, _profile) in sessions {
        let room_id = title.strip_prefix(&prefix).unwrap_or("");
        let alive = !room_id.is_empty() && layer.store.get_room(room_id, false).await.is_ok();
        if !alive {
            let _ = super::lifecycle::delete_stored_session(&layer, &id).await;
        }
    }
}

/// La session cachée `Group: <room_id>` du membre : retrouvée par son titre, sinon créée.
async fn member_session(
    layer: &Arc<SessionLayer>,
    room: &Room,
    me: &Member,
) -> Result<String, &'static str> {
    let title = session_title(&room.room_id);
    let found = layer
        .store
        .sessions_titled(Some(&me.profile), &title, true, 1)
        .await
        .map_err(|_| "The member's session could not be read.")?;
    if let Some(s) = found.into_iter().next() {
        return Ok(s.id.0);
    }
    let rec = layer
        .new_session(Some(&me.profile), None, None)
        .await
        .map_err(|_| "The member's session could not be created.")?;
    layer
        .store
        .update_session_flags(
            &rec.id,
            SessionPatch {
                title: Some(Some(title)),
                hidden: Some(true),
                ..Default::default()
            },
        )
        .await
        .map_err(|e: StoreError| {
            let _ = e;
            "The member's session could not be prepared."
        })?;
    Ok(rec.id.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(i: usize, handle: &str, name: Option<&str>) -> Member {
        Member {
            member_id: format!("m{i}"),
            profile: format!("p{i}"),
            handle: handle.to_owned(),
            display_name: name.map(str::to_owned),
            index: i,
        }
    }

    fn crew() -> Vec<Member> {
        vec![
            member(0, "neo", Some("Neo")),
            member(1, "Coder", None),
            member(2, "ops.team", None),
        ]
    }

    #[test]
    fn a_mention_names_one_member_whatever_its_case_or_trailing_punctuation() {
        let m = crew();
        for text in [
            "@coder do it",
            "hey @CODER, do it",
            "ask @coder.",
            "@Coder: go",
            "(@coder)",
        ] {
            assert_eq!(audience(text, &m), Audience::Members(vec![1]), "{text}");
        }
        // A dot inside a handle is part of it.
        assert_eq!(audience("@ops.team look", &m), Audience::Members(vec![2]));
        assert_eq!(
            audience("@neo @coder both", &m),
            Audience::Members(vec![0, 1])
        );
    }

    #[test]
    fn no_mention_an_unknown_one_or_all_means_everyone() {
        let m = crew();
        for text in [
            "hello",
            "mail me at a@b.com",
            "@nobody hi",
            "@all hi",
            "@Everyone hi",
            "@coder and @all",
        ] {
            assert_eq!(audience(text, &m), Audience::Everyone, "{text}");
        }
        assert_eq!(audience("@", &m), Audience::Everyone);
    }

    #[test]
    fn the_prompt_says_who_the_member_is_and_what_is_new() {
        let room = Room {
            room_id: "r".into(),
            name: "Comms".into(),
            members: vec![
                json!({"member_id": "m0", "profile": "p0", "handle": "neo", "display_name": "Neo"}),
                json!({"member_id": "m1", "profile": "p1", "handle": "coder"}),
            ],
            authority_gateway_id: GATEWAY_ID.into(),
            authority_epoch: 1,
            revision: 1,
            created_at: 0.0,
            updated_at: 0.0,
            disbanded_at: None,
            latest_seq: 0,
        };
        let me = members_of(&room)[1].clone();
        let p = build_prompt(&room, &me, None, &[("User".into(), "@coder fix it".into())]);
        assert!(
            p.contains("You are @coder in the Group Chat \"Comms\""),
            "{p}"
        );
        assert!(p.contains("Members: @neo (Neo), @coder."), "{p}");
        assert!(p.contains("exactly NO_REPLY"));
        assert!(p.trim_end().ends_with("[User] @coder fix it"), "{p}");
    }

    fn event(seq: i64, id: &str, kind: &str, payload: Value) -> RoomEvent {
        RoomEvent {
            room_id: "r".into(),
            seq,
            event_id: id.into(),
            kind: kind.into(),
            actor: json!({}),
            authority_epoch: 1,
            payload,
            created_at: 0.0,
        }
    }

    #[test]
    fn a_member_sees_what_was_said_since_its_last_finished_turn_and_not_its_own_words() {
        let m = crew();
        let me = &m[1];
        let events = vec![
            event(1, "u1", "message.user", json!({"text": "first"})),
            event(
                2,
                "mm1",
                "message.member",
                json!({"member_id": "m1", "text": "my answer"}),
            ),
            event(
                3,
                "ts1",
                "turn.settled",
                json!({"member_id": "m1", "discussion_event_id": "u1"}),
            ),
            event(4, "x", "room.renamed", json!({"name": "N"})),
            event(
                5,
                "mm2",
                "message.member",
                json!({"member_id": "m0", "text": "neo speaks"}),
            ),
            event(6, "u2", "message.user", json!({"text": "second"})),
        ];
        // Its last settled turn answered u1 (seq 1): everything after is new, minus its own replies.
        let lines = unseen(&events, &m, me);
        assert_eq!(
            lines,
            [
                ("@neo".to_owned(), "neo speaks".to_owned()),
                ("User".to_owned(), "second".to_owned())
            ]
        );
        // Another member that never spoke sees the whole conversation.
        let all = unseen(&events, &m, &m[0]);
        assert_eq!(all.len(), 3, "{all:?}");
    }

    #[test]
    fn what_a_member_is_shown_is_bounded_and_the_newest_line_always_stays() {
        let m = crew();
        let big = "x".repeat(8 * 1024);
        let events: Vec<RoomEvent> = (1..=5)
            .map(|i| event(i, &format!("u{i}"), "message.user", json!({"text": big})))
            .collect();
        let lines = unseen(&events, &m, &m[0]);
        assert!(lines.len() <= 2, "{}", lines.len());
        assert_eq!(lines.last().unwrap().1.len(), big.len());
        let many: Vec<RoomEvent> = (1..=100)
            .map(|i| {
                event(
                    i,
                    &format!("u{i}"),
                    "message.user",
                    json!({"text": format!("n{i}")}),
                )
            })
            .collect();
        let lines = unseen(&many, &m, &m[0]);
        assert_eq!(lines.len(), DELTA_MESSAGES);
        assert_eq!(lines.last().unwrap().1, "n100");
    }

    fn said(seq: i64, member: &str, text: &str) -> RoomEvent {
        event(
            seq,
            &format!("mm{seq}"),
            "message.member",
            json!({"member_id": member, "text": text}),
        )
    }

    #[test]
    fn a_member_is_cited_by_another_until_it_speaks_again() {
        let m = crew();
        // m0 cites coder (m1) and ops.team (m2), and itself; the citation of itself does not count.
        let replies = vec![said(
            2,
            "m0",
            "@coder and @ops.team, thoughts? (@neo noted)",
        )];
        assert_eq!(cited(&m, &replies), [1, 2]);
        // Once coder has spoken after the citation it is no longer waited for.
        let replies = vec![said(2, "m0", "@coder?"), said(3, "m1", "here")];
        assert!(cited(&m, &replies).is_empty());
        // A later citation brings it back.
        let replies = vec![
            said(2, "m0", "@coder?"),
            said(3, "m1", "here"),
            said(4, "m2", "@coder again"),
        ];
        assert_eq!(cited(&m, &replies), [1]);
        // @all in a member's reply is not a citation, and nobody is cited without a mention.
        assert!(cited(&m, &[said(2, "m0", "@all hi"), said(3, "m1", "hello")]).is_empty());
    }

    #[test]
    fn what_a_member_had_seen_is_the_seq_its_turns_recorded() {
        let m = crew();
        let me = &m[1];
        let events = vec![
            event(1, "u1", "message.user", json!({"text": "q"})),
            event(
                2,
                "mm1",
                "message.member",
                json!({"member_id": "m0", "text": "a"}),
            ),
            event(
                3,
                "ts1",
                "turn.settled",
                json!({"member_id": "m1", "discussion_event_id": "u1", "seen_seq": 2}),
            ),
            event(
                4,
                "mm2",
                "message.member",
                json!({"member_id": "m0", "text": "b"}),
            ),
        ];
        // It saw up to seq 2 when its turn began: only "b" is new, though "a" came after the question.
        assert_eq!(
            unseen(&events, &m, me),
            [("@neo".to_owned(), "b".to_owned())]
        );
    }

    #[test]
    fn no_reply_is_case_insensitive_and_alone() {
        assert!(is_no_reply("NO_REPLY") && is_no_reply("  no_reply \n") && is_no_reply("   "));
        assert!(!is_no_reply("NO_REPLY because I disagree"));
    }

    #[test]
    fn a_long_reply_is_cut_on_a_character_boundary() {
        let long = "é".repeat(MAX_REPLY_BYTES);
        let cut = truncate_reply(&long);
        assert!(cut.len() <= MAX_REPLY_BYTES);
        assert!(cut.ends_with(TRUNCATED));
        assert_eq!(truncate_reply("short"), "short");
    }

    #[tokio::test]
    async fn the_runtime_counts_queued_and_running_tasks_per_room() {
        let rt = RoomRuntime::default();
        let a = rt.enter("r1", "m1", "t1", 1);
        let b = rt.enter("r1", "m2", "t2", 1);
        rt.enter("r2", "m1", "t3", 1);
        assert_eq!((rt.counts("r1"), rt.pending("r1")), ((2, 0, 0), 2));
        rt.running("r1", a);
        assert_eq!(rt.counts("r1"), (1, 1, 0));
        assert_eq!(rt.working("r1"), ["m1"]);
        rt.leave("r1", a);
        rt.leave("r1", b);
        assert_eq!((rt.counts("r1"), rt.pending("r2")), ((0, 0, 0), 1));
    }

    #[test]
    fn a_message_holds_its_place_before_its_turns_exist() {
        let rt = RoomRuntime::with_limits(&RoomsSettings {
            max_pending_per_room: 1,
            ..Default::default()
        });
        let place = rt.admit("r1").expect("the room is free");
        assert_eq!(rt.pending("r1"), 1);
        assert!(rt.admit("r1").is_none(), "accepted but not started yet");
        assert!(rt.admit("r2").is_some(), "each room has its own places");
        let turn = rt.enter("r1", "m1", "t1", 1);
        drop(place);
        assert!(rt.admit("r1").is_none(), "its turn counts now");
        rt.leave("r1", turn);
        assert!(rt.admit("r1").is_some());
        assert_eq!(rt.pending("r1"), 0);
    }
}
