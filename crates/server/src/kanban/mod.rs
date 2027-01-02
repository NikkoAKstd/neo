//! Kanban : la boucle qui lance les workers.
//!
//! `KanbanDispatcher::run` (lancée par `main` avec les autres tâches de fond, arrêtée par
//! `shutdown`) fait, à chaque tour (réveillée par `POST /dispatch`, par un outil `kanban_*` ou,
//! sinon, toutes les `kanban.tick_s` secondes) :
//!
//! 1. reprise des tâches `running` sans worker dans ce processus (aucune n'est comptée comme un
//!    échec) ; au démarrage, toutes celles de la base : un `running` laissé par un processus mort
//!    repart `ready`, son run est `interrupted` (« interrompu par redémarrage ») ;
//! 2. avec `auto_decompose` (réglages d'orchestration) : décomposition des tâches `triage`
//!    ([`triage`]), au plus `kanban.auto_decompose_per_tick` par tour ;
//! 3. prise des tâches `ready` assignées (priorité puis ancienneté), dans la limite de
//!    `kanban.max_concurrent` workers : la tâche passe `running`, un run s'ouvre, une session du
//!    profil assigné est créée (`source = 'kanban'`, `cwd` = espace de travail de la tâche) et un tour
//!    d'agent tourne en arrière-plan (même mécanique qu'un run cron : `start_cron_turn`, créneau
//!    `Background`, [`ParkingInteraction`] pour les approbations, qui apparaissent comme celles d'un
//!    run cron sur la session du worker).
//!
//! Fin d'un tour (le run doit encore être « courant », sinon rien n'est écrit : un `reclaim`, un
//! changement de statut ou un outil `kanban_*` du worker est passé avant) :
//! - réponse complète : `done`, `result` = dernier texte de l'assistant, `summary` = son début ;
//! - erreur du tour ou durée max dépassée (`max_runtime_seconds` de la tâche, sinon
//!   `kanban.max_runtime_s`) : échec compté ; la tâche repart `ready` après `kanban.retry_delay_s`,
//!   et à `kanban.max_failures` échecs de suite elle est `blocked` (événement `gave_up`) ;
//! - carte d'approbation expirée ou tour interrompu par un utilisateur : `blocked` (il faut une
//!   décision humaine), sans compter un échec ;
//! - arrêt du serveur : la tâche repart `ready`, run `interrupted`, sans échec.
//!
//! `reclaim`, `reassign`, un changement de statut ou `terminate` d'une tâche qui tourne interrompent
//! son tour ([`KanbanDispatcher::interrupt_task`]).
//!
//! Écarts assumés :
//! - un worker est un tour d'agent dans CE processus, pas un sous-processus : pas de `worker_pid`,
//!   pas de SIGTERM, pas de bail (`claim_expires`) ; le battement de cœur est écrit par la boucle
//!   toutes les `kanban.heartbeat_s` secondes (sans événement), les outils en écrivent avec événement ;
//! - pas de voie `review` (un worker de revue) ni de garde de relance (`respawn guard`) : seul le
//!   délai `retry_delay_s` espace les reprises ;
//! - `reasoning_effort` d'une tâche est enregistré mais le cœur ne le transmet pas au modèle ;
//! - pas de plafond par profil : seulement `max_concurrent` (et deux tours à la fois dans le processus).

pub mod attachments;
pub mod context;
pub mod diagnostics;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use neo_store::config::Config;
use neo_store::{
    FailureVerdict, KanbanClaim, KanbanRun, KanbanTask, NewSession, StatusChange, Store, StoreError,
};
use tokio::sync::{oneshot, Notify};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::methods::{
    start_cron_turn, Background, BackgroundTurn, KanbanParked, ParkingInteraction, Priority, Seat,
    SessionLayer, Terminal,
};
use crate::tracing::Why;

/// Error of a run interrupted by a restart.
pub const INTERRUPTED_BY_RESTART: &str = "interrupted by a server restart";
/// Error of a run interrupted by a clean shutdown.
pub const INTERRUPTED_BY_SHUTDOWN: &str = "interrupted by a server shutdown";
/// Longest `result` kept for a task (the store caps it at 64 KiB).
const MAX_RESULT_CHARS: usize = 60_000;
/// Longest `summary` taken from the final answer.
const SUMMARY_CHARS: usize = 600;
/// Ready tasks looked at per tick.
const READY_WINDOW: u32 = 200;
/// How long a stopped worker's turn is waited for.
const STOP_GRACE: Duration = Duration::from_secs(15);
/// Grace added to the turn's own bound so that the dispatcher's timeout fires first.
const TURN_GRACE: Duration = Duration::from_secs(60);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// What the dispatcher and the agent's `kanban_*` tools share: the wake-up of the loop.
#[derive(Default)]
pub struct KanbanHub {
    wake: Notify,
    nudges: AtomicU64,
}

impl KanbanHub {
    /// Asks the dispatcher to look at the boards now.
    pub fn nudge(&self) {
        self.nudges.fetch_add(1, Ordering::Relaxed);
        self.wake.notify_one();
    }

    /// Nudges received so far (for tests and diagnostics).
    pub fn nudges(&self) -> u64 {
        self.nudges.load(Ordering::Relaxed)
    }
}

struct ActiveRun {
    run_id: i64,
    stop: CancellationToken,
}

/// Removes a worker from the active set when its task ends, whatever the exit path.
struct ActiveGuard {
    d: Arc<KanbanDispatcher>,
    task: String,
}

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        lock(&self.d.active).remove(&self.task);
        // A slot is free: look at the boards again.
        self.d.hub.nudge();
    }
}

/// How a worker's turn ended, for the task.
enum Ended {
    Completed(String),
    Failed(String),
    TimedOut(u64),
    /// A person has to decide (approval expired, turn interrupted from the session).
    NeedsHuman(String),
    /// Stopped by a reclaim, reassign, status change or terminate: the store is already up to date.
    Stopped,
    Shutdown,
}

pub struct KanbanDispatcher {
    pub(crate) store: Store,
    pub(crate) layer: Arc<SessionLayer>,
    /// Réglages `kanban.*` en vigueur : ceux du démarrage, puis ceux que l'outil `config` recharge
    /// à chaud (voir [`KanbanDispatcher::apply_settings`]).
    settings: std::sync::RwLock<neo_store::config::KanbanDispatchSettings>,
    hub: Arc<KanbanHub>,
    shutdown: CancellationToken,
    running: AtomicBool,
    active: Mutex<HashMap<String, ActiveRun>>,
    /// Tasks that failed recently: not started again before the instant.
    cooldown: Mutex<HashMap<String, tokio::time::Instant>>,
    approval_timeout_ms: AtomicU64,
    retry_delay_ms: AtomicU64,
    /// Loop iterations so far (test seam).
    ticks: AtomicU64,
    pub(crate) triage: triage::AutoState,
}

impl KanbanDispatcher {
    pub fn new(
        store: Store,
        layer: Arc<SessionLayer>,
        config: Arc<Config>,
        hub: Arc<KanbanHub>,
        shutdown: CancellationToken,
    ) -> KanbanDispatcher {
        let k = &config.kanban;
        KanbanDispatcher {
            store,
            layer,
            hub,
            shutdown,
            running: AtomicBool::new(false),
            active: Mutex::new(HashMap::new()),
            cooldown: Mutex::new(HashMap::new()),
            approval_timeout_ms: AtomicU64::new(k.approval_timeout_s.saturating_mul(1000)),
            retry_delay_ms: AtomicU64::new(k.retry_delay_s.saturating_mul(1000)),
            ticks: AtomicU64::new(0),
            triage: triage::AutoState::default(),
            settings: std::sync::RwLock::new(config.kanban.clone()),
        }
    }

    /// Is a loop starting workers for ready tasks? True from the loop's start (after the recovery
    /// of orphans) to its end; false with `kanban.dispatch: false`.
    pub fn active(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    /// Asks the dispatcher to look at the boards now.
    pub fn nudge(&self) {
        self.hub.nudge();
    }

    /// Nudges received so far (for tests and diagnostics).
    pub fn nudges(&self) -> u64 {
        self.hub.nudges()
    }

    pub fn hub(&self) -> &Arc<KanbanHub> {
        &self.hub
    }

    /// Workers running now.
    pub fn running_workers(&self) -> usize {
        lock(&self.active).len()
    }

    /// Loop iterations so far (test seam).
    pub fn ticks(&self) -> u64 {
        self.ticks.load(Ordering::SeqCst)
    }

    /// How long a worker's approval card waits (`kanban.approval_timeout_s`; a test seam).
    pub fn set_approval_timeout(&self, d: Duration) {
        let ms = u64::try_from(d.as_millis()).unwrap_or(u64::MAX).max(1);
        self.approval_timeout_ms.store(ms, Ordering::SeqCst);
    }

    fn approval_timeout(&self) -> Duration {
        Duration::from_millis(self.approval_timeout_ms.load(Ordering::SeqCst))
    }

    /// Les réglages `kanban.*` en vigueur (copie).
    pub fn kanban(&self) -> neo_store::config::KanbanDispatchSettings {
        self.settings
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Recharge à chaud les réglages `kanban.*`, SAUF `dispatch` (il démarre ou non la boucle :
    /// au prochain démarrage). Prend effet au prochain tour de boucle ou au prochain worker ;
    /// un worker déjà lancé garde son battement de cœur.
    pub fn apply_settings(&self, new: &neo_store::config::KanbanDispatchSettings) {
        let mut next = new.clone();
        let mut w = self.settings.write().unwrap_or_else(|p| p.into_inner());
        next.dispatch = w.dispatch;
        self.approval_timeout_ms.store(
            next.approval_timeout_s.saturating_mul(1000),
            Ordering::SeqCst,
        );
        self.retry_delay_ms
            .store(next.retry_delay_s.saturating_mul(1000), Ordering::SeqCst);
        *w = next;
    }

    /// Delay before a failed task is started again (a test seam).
    pub fn set_retry_delay(&self, d: Duration) {
        let ms = u64::try_from(d.as_millis()).unwrap_or(u64::MAX);
        self.retry_delay_ms.store(ms, Ordering::SeqCst);
    }

    /// Interrupts the worker of `task`, if one runs here. Call it AFTER the store change that takes
    /// the task away from it (the worker's late writes are then refused). `true`: one was stopped.
    pub fn interrupt_task(&self, task: &str) -> bool {
        match lock(&self.active).get(task) {
            Some(a) => {
                a.stop.cancel();
                true
            }
            None => false,
        }
    }

    /// The task whose worker runs the run `run_id`, if it runs here.
    pub fn task_of_run(&self, run_id: i64) -> Option<String> {
        lock(&self.active)
            .iter()
            .find(|(_, a)| a.run_id == run_id)
            .map(|(t, _)| t.clone())
    }

    // ------------------------------------------------------------------ loop

    /// The loop. Returns when `shutdown` is cancelled, once the workers have wound down.
    pub async fn run(self: Arc<Self>) {
        let log = &self.layer.log;
        if !self.kanban().dispatch {
            log.info("kanban: dispatcher disabled (kanban.dispatch is false)");
            self.shutdown.cancelled().await;
            return;
        }
        match self
            .store
            .kanban_recover_orphans(INTERRUPTED_BY_RESTART, &[])
            .await
        {
            Ok(v) if !v.is_empty() => {
                log.info(&format!(
                    "kanban: {} interrupted task(s) put back to ready",
                    v.len()
                ));
            }
            Ok(_) => {}
            Err(_) => log.warn("kanban: recovery of interrupted tasks failed"),
        }
        log.info(&format!(
            "kanban: dispatcher enabled (at most {} worker(s), blocks after {} failures)",
            self.kanban().max_concurrent,
            self.kanban().max_failures
        ));
        self.running.store(true, Ordering::SeqCst);
        let mut workers: JoinSet<()> = JoinSet::new();
        loop {
            self.tick(&mut workers).await;
            let tick = Duration::from_secs(self.kanban().tick_s);
            tokio::select! {
                _ = self.shutdown.cancelled() => break,
                _ = self.hub.wake.notified() => {}
                _ = tokio::time::sleep(tick) => {}
                // Reaps finished workers (their slot is already free: the guard says so).
                Some(_) = workers.join_next(), if !workers.is_empty() => {}
            }
        }
        self.running.store(false, Ordering::SeqCst);
        // The turns wind down with the shutdown; each worker puts its task back to ready.
        while workers.join_next().await.is_some() {}
    }

    /// One look at the boards.
    pub async fn tick(self: &Arc<Self>, workers: &mut JoinSet<()>) {
        self.ticks.fetch_add(1, Ordering::SeqCst);
        if self.shutdown.is_cancelled() || self.layer.draining() {
            return;
        }
        self.reap_lost_workers().await;
        if let Ok(st) = self.store.kanban_settings().await {
            if st.auto_decompose {
                self.auto_decompose(workers).await;
            }
            self.dispatch_ready(workers, &st.default_assignee).await;
        }
    }

    /// `running` tasks that no worker of this process carries (it died): back to `ready`.
    async fn reap_lost_workers(&self) {
        let Ok(running) = self.store.kanban_with_status("running", 500).await else {
            return;
        };
        let keep: Vec<String> = lock(&self.active).keys().cloned().collect();
        if running.iter().all(|t| keep.contains(&t.id)) {
            return;
        }
        if let Ok(ids) = self
            .store
            .kanban_recover_orphans("worker lost", &keep)
            .await
        {
            if !ids.is_empty() {
                self.layer.log.warn(&format!(
                    "kanban: {} task(s) without a worker put back to ready",
                    ids.len()
                ));
            }
        }
    }

    async fn dispatch_ready(self: &Arc<Self>, workers: &mut JoinSet<()>, default_assignee: &str) {
        let max = self.kanban().max_concurrent;
        if lock(&self.active).len() >= max {
            return;
        }
        let Ok(ready) = self.store.kanban_ready(READY_WINDOW).await else {
            return;
        };
        for t in ready {
            if lock(&self.active).len() >= max {
                break;
            }
            if self.shutdown.is_cancelled() {
                break;
            }
            let assignee = match t.assignee.clone().filter(|a| !a.trim().is_empty()) {
                Some(a) => a,
                None => {
                    // Upstream's `default_assignee`: an unassigned ready task goes to it when it exists.
                    let d = default_assignee.trim();
                    if d.is_empty()
                        || !self.layer.profiles.exists(d)
                        || !self
                            .store
                            .kanban_fill_assignee(&t.id, d)
                            .await
                            .unwrap_or(false)
                    {
                        continue;
                    }
                    d.to_owned()
                }
            };
            if lock(&self.active).contains_key(&t.id) || self.cooling_down(&t.id) {
                continue;
            }
            let claim = match self.store.kanban_claim(&t.id, &assignee).await {
                Ok(Some(c)) => c,
                Ok(None) => continue,
                Err(_) => {
                    self.layer.log.warn("kanban: a task could not be claimed");
                    continue;
                }
            };
            let stop = CancellationToken::new();
            lock(&self.active).insert(
                t.id.clone(),
                ActiveRun {
                    run_id: claim.run.id,
                    stop: stop.clone(),
                },
            );
            let guard = ActiveGuard {
                d: self.clone(),
                task: t.id.clone(),
            };
            let me = self.clone();
            workers.spawn(async move {
                let _guard = guard;
                me.work(claim, stop).await;
            });
        }
    }

    fn cooling_down(&self, task: &str) -> bool {
        let mut g = lock(&self.cooldown);
        match g.get(task) {
            Some(until) if *until > tokio::time::Instant::now() => true,
            Some(_) => {
                g.remove(task);
                false
            }
            None => false,
        }
    }

    // ---------------------------------------------------------------- worker

    /// A worker's whole life: session, turn, outcome written to the task.
    async fn work(self: &Arc<Self>, claim: KanbanClaim, stop: CancellationToken) {
        let KanbanClaim { task, run } = claim;
        // A task works for its owner: none of it runs once their account is closed or they may only read.
        let refused = match (&task.owner, self.layer.governance.get()) {
            (Some(owner), Some(gov)) => {
                let agent = task.assignee.as_deref().unwrap_or("default");
                match crate::task_owner::cannot_work(gov, owner).await {
                    None if !gov.may_use_kanban(owner).await => {
                        Some("its owner may not use the Kanban board")
                    }
                    None if !gov.may_use_agent(owner, agent).await => {
                        Some("its owner may not use its agent")
                    }
                    why => why,
                }
            }
            _ => None,
        };
        let ended = match refused {
            Some(why) => Ended::NeedsHuman(why.to_owned()),
            None => self.execute(&task, &run, &stop).await,
        };
        self.settle(&task, &run, ended).await;
    }

    async fn settle(&self, task: &KanbanTask, run: &KanbanRun, ended: Ended) {
        let log = &self.layer.log;
        let st = &self.store;
        let limit = i64::from(self.kanban().max_failures);
        let res = match ended {
            Ended::Completed(text) => {
                let full: String = text.chars().take(MAX_RESULT_CHARS).collect();
                let summary: String = full.trim().chars().take(SUMMARY_CHARS).collect();
                let change = StatusChange {
                    result: Some(full),
                    summary: Some(summary),
                    ..Default::default()
                };
                match st.kanban_end_run_as(&task.id, run.id, "done", change).await {
                    Ok(_) => {
                        self.layer.notify_webhook(
                            "kanban.task_done",
                            serde_json::json!({"task_id": task.id, "run_id": run.id, "status": "done"}),
                            Some(&task.title),
                        );
                        Ok(())
                    }
                    // The rules refuse (a parent was reopened meanwhile): a failure like another.
                    Err(StoreError::Conflict(m)) => self.fail(task, run, "failed", &m, limit).await,
                    Err(e) => Err(e),
                }
            }
            Ended::Failed(msg) => self.fail(task, run, "failed", &msg, limit).await,
            Ended::TimedOut(s) => {
                let msg = format!("exceeded the maximum runtime of {s} s");
                self.fail(task, run, "timed_out", &msg, limit).await
            }
            Ended::NeedsHuman(reason) => st
                .kanban_end_run_as(
                    &task.id,
                    run.id,
                    "blocked",
                    StatusChange {
                        reason: Some(reason),
                        ..Default::default()
                    },
                )
                .await
                .map(|_| {
                    self.layer.notify_webhook(
                        "kanban.task_blocked",
                        serde_json::json!({"task_id": task.id, "run_id": run.id, "status": "blocked"}),
                        Some(&task.title),
                    );
                }),
            Ended::Stopped => Ok(()),
            Ended::Shutdown => st
                .kanban_release_run(&task.id, run.id, INTERRUPTED_BY_SHUTDOWN)
                .await
                .map(|_| ()),
        };
        if res.is_err() {
            // Fixed text and the task id (generated here), never the error.
            log.warn(&format!(
                "kanban: the outcome of task {} was not recorded",
                task.id
            ));
        }
    }

    async fn fail(
        &self,
        task: &KanbanTask,
        run: &KanbanRun,
        outcome: &str,
        error: &str,
        limit: i64,
    ) -> neo_store::Result<()> {
        let verdict = self
            .store
            .kanban_fail_run(&task.id, run.id, outcome, error, limit)
            .await?;
        if let Some(FailureVerdict::GaveUp { .. }) = verdict {
            self.layer.notify_webhook(
                "kanban.task_blocked",
                serde_json::json!({"task_id": task.id, "run_id": run.id, "status": "blocked"}),
                Some(&task.title),
            );
        }
        if let Some(FailureVerdict::Retry { .. }) = verdict {
            let d = Duration::from_millis(self.retry_delay_ms.load(Ordering::SeqCst));
            if !d.is_zero() {
                lock(&self.cooldown).insert(task.id.clone(), tokio::time::Instant::now() + d);
            }
        }
        Ok(())
    }

    /// The effective model of the worker (see `aux_model::resolve_model_for`): the task's override
    /// when it names a declared model (by name, or by provider model id) that the profile may use,
    /// else `routing.kanban`, else the profile's model. A refused override fails the run.
    async fn model_for(
        &self,
        profile: &str,
        _profile_model: &str,
        task: &KanbanTask,
    ) -> Result<String, String> {
        let want = task
            .model_override
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty());
        let provider = task
            .provider_override
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty());
        self.layer
            .model_for_work("kanban", profile, want.map(|w| (w, provider)), false)
            .await
            .map(|c| c.model)
            .map_err(|e| match e {
                crate::aux_model::ModelError::Unknown => {
                    "the model of the task is not declared in config.yaml".to_owned()
                }
                crate::aux_model::ModelError::NotAllowed => {
                    "the model of the task is not allowed for the profile".to_owned()
                }
            })
    }

    /// Creates the worker's session (recorded on the run) and returns its stored id.
    ///
    /// `profile_model`: run on the model the profile chats with, not on the routed one (the
    /// retry of a worker whose routed model the provider key may not use).
    async fn open_session(
        &self,
        task: &KanbanTask,
        run: &KanbanRun,
        profile_model: bool,
    ) -> Result<String, String> {
        let layer = &self.layer;
        let assignee = task.assignee.as_deref().unwrap_or("default");
        let choice = layer
            .choose_profile(Some(assignee))
            .map_err(|_| "the assigned profile does not exist".to_owned())?;
        // The worker runs under the permissions of ITS profile (never the global ones).
        let policy = layer.resolve_policy(&choice.name).map_err(|e| e.message)?;
        let model = if profile_model {
            choice.model.clone()
        } else {
            self.model_for(&choice.name, &choice.model, task).await?
        };
        // What the agents remember about the owner only enters a run that only they read.
        let remembers = task
            .owner
            .as_deref()
            .filter(|_| task.results == neo_store::RESULTS_OWNER);
        let (system_prompt, mut tool_names) = layer.frozen_for(true, &choice.name, remembers).await;
        tool_names.extend(crate::kanban::tools::worker_tool_names(layer));
        let cwd = task.workspace_path.clone().filter(|p| !p.trim().is_empty());
        let rec = layer
            .store
            .create_session_in_profile(
                NewSession {
                    model,
                    system_prompt: format!(
                        "{}\n\n{}\n\n{}",
                        choice.system_prompt(system_prompt),
                        context::WORKER_GUIDANCE,
                        crate::system_prompt::started_line()
                    ),
                    tools_json: serde_json::to_string(&tool_names)
                        .unwrap_or_else(|_| "[]".to_owned()),
                    mcp_tools_json: layer.frozen_mcp_tools_json(&choice.name).await,
                    cwd,
                },
                &choice.name,
            )
            .await
            .map_err(|_| "the worker session could not be created".to_owned())?;
        layer
            .freeze_policy(&rec.id, policy.as_ref())
            .await
            .map_err(|_| "the permissions of the worker could not be frozen".to_owned())?;
        let title: String = format!("kanban \u{b7} {}", task.title)
            .chars()
            .take(200)
            .collect();
        let _ = layer.store.set_title(&rec.id, title.trim()).await;
        match self
            .store
            .kanban_bind_session(&task.id, run.id, &rec.id.0)
            .await
        {
            Ok(true) => Ok(rec.id.0),
            // The task was taken away while the session was made: nothing to run.
            _ => Err("the task is no longer this worker's".to_owned()),
        }
    }

    async fn prompt_for(&self, task: &KanbanTask, run: &KanbanRun) -> String {
        let st = &self.store;
        let comments = st
            .kanban_recent_comments(&task.id, 30)
            .await
            .unwrap_or_default();
        let attachments = st.kanban_attachments(&task.id).await.unwrap_or_default();
        let detail = st.kanban_detail(&task.id).await.ok();
        let prior: Vec<KanbanRun> = detail
            .as_ref()
            .map(|d| d.runs.iter().filter(|r| r.id != run.id).cloned().collect())
            .unwrap_or_default();
        let mut parents = Vec::new();
        for pid in detail
            .as_ref()
            .map(|d| d.parents.clone())
            .unwrap_or_default()
        {
            if let Ok(p) = st.kanban_get_task(&pid).await {
                // What only its owner reads never enters the run of another, even through a link.
                let private = p.owner.is_some() && p.results != neo_store::RESULTS_TEAM;
                if p.status == "done" && (!private || p.owner == task.owner) {
                    parents.push(context::ParentResult {
                        id: p.id,
                        title: p.title,
                        text: p.result.or(p.latest_summary),
                        ended_at: p.completed_at,
                    });
                }
            }
        }
        context::worker_prompt(
            task,
            &comments,
            &prior,
            &parents,
            &attachments,
            crate::app::now_secs(),
        )
    }

    /// Where a worker comes from, for its trace: the attempt before it, else the call that created the
    /// task. A task a person made, taken for the first time, comes from nowhere.
    async fn origin(&self, task: &KanbanTask) -> Why {
        let id = format!("kanban:{}", task.id);
        let by_agent = task
            .created_by
            .as_deref()
            .is_some_and(|by| by == "orchestrator" || by.starts_with("worker:"));
        let known = by_agent || matches!(self.store.segment_last(None, &id).await, Ok(Some(_)));
        let mut why = match known {
            true => Why::after("task", id.clone()).since(task.created_at),
            false => Why::of("task"),
        };
        why.work = Some(id);
        why
    }

    /// Runs the task. A worker runs on `routing.kanban` (or `routing.default`), which is not always
    /// the model the person chats with with this profile: when the provider refuses THAT model's key
    /// (HTTP 403) and the task did not pin a model itself, the run is retried once on the profile's
    /// own model, the one a conversation with the assigned agent uses.
    async fn execute(
        self: &Arc<Self>,
        task: &KanbanTask,
        run: &KanbanRun,
        stop: &CancellationToken,
    ) -> Ended {
        let first = self.execute_once(task, run, stop, false).await;
        let Ended::Failed(msg) = &first else {
            return first;
        };
        if !msg.contains("(HTTP 403)") || !self.retry_on_profile_model(task).await {
            return first;
        }
        match self.execute_once(task, run, stop, true).await {
            Ended::Failed(m) => Ended::Failed(format!("{m} (after the first attempt: {msg})")),
            other => other,
        }
    }

    /// Whether a second attempt on the profile's own model is possible: no model pinned by the
    /// task, and the routed model is another one.
    async fn retry_on_profile_model(&self, task: &KanbanTask) -> bool {
        let pinned = |o: &Option<String>| o.as_deref().is_some_and(|m| !m.trim().is_empty());
        if pinned(&task.model_override) {
            return false;
        }
        let assignee = task.assignee.as_deref().unwrap_or("default");
        let Ok(choice) = self.layer.choose_profile(Some(assignee)) else {
            return false;
        };
        match self.model_for(&choice.name, &choice.model, task).await {
            Ok(routed) => routed != choice.model,
            Err(_) => false,
        }
    }

    async fn execute_once(
        self: &Arc<Self>,
        task: &KanbanTask,
        run: &KanbanRun,
        stop: &CancellationToken,
        profile_model: bool,
    ) -> Ended {
        let layer = &self.layer;
        let stored = match self.open_session(task, run, profile_model).await {
            Ok(s) => s,
            Err(m) => return Ended::Failed(m),
        };
        let prompt = self.prompt_for(task, run).await;
        let max = Duration::from_secs(
            task.max_runtime_seconds
                .and_then(|s| u64::try_from(s).ok())
                .filter(|s| *s > 0)
                .unwrap_or(self.kanban().max_runtime_s),
        );

        // Pas d'humain : le yolo et le mode `off` n'y changent rien (`approvals.cron_mode` décide).
        let _unattended = layer.interaction.mark_unattended(&stored);
        let seat = Arc::new(Seat::new(layer.limiter.clone(), Priority::Background));
        let parking = Arc::new(ParkingInteraction::new(
            layer.interaction.clone(),
            Arc::new(KanbanParked {
                store: self.store.clone(),
                run_id: run.id,
            }),
            self.approval_timeout(),
        ));
        let (done, mut ended) = oneshot::channel();
        let turn = BackgroundTurn {
            interaction: parking.clone(),
            seat: seat.clone(),
            done,
            max_duration: Some(max + TURN_GRACE),
            tap: None,
        };
        match start_cron_turn(layer, &stored, &prompt, turn, self.origin(task).await).await {
            Background::Started => {}
            // The server stopped between the claim and the start: not the task's fault.
            Background::Busy | Background::Gone if self.shutdown.is_cancelled() => {
                return Ended::Shutdown;
            }
            Background::Busy | Background::Gone => {
                return Ended::Failed(
                    "the worker could not start (server busy or shutting down)".into(),
                )
            }
        }

        let begun = tokio::time::Instant::now();
        let mut due = begun + max;
        let mut beat = tokio::time::interval(Duration::from_secs(self.kanban().heartbeat_s));
        beat.tick().await; // the claim just wrote one
        let (mut stopped, mut timed_out) = (false, false);
        let terminal = loop {
            tokio::select! {
                r = &mut ended => break r.ok(),
                _ = beat.tick() => {
                    let _ = self.store.kanban_heartbeat(&task.id, Some(run.id), None, false).await;
                }
                // The turn winds down with the server (the supervisor drains it for at most
                // DRAIN_GRACE); one that never ran is not waited for for ever.
                _ = self.shutdown.cancelled() => {
                    let grace = crate::methods::supervisor::DRAIN_GRACE + Duration::from_secs(1);
                    match tokio::time::timeout(grace, &mut ended).await {
                        Ok(r) => break r.ok(),
                        Err(_) => break None,
                    }
                }
                _ = stop.cancelled(), if !stopped => {
                    stopped = true;
                    layer.interrupt_stored(&stored);
                    // The turn ends by itself; a stuck one is not waited for for ever.
                    match tokio::time::timeout(STOP_GRACE, &mut ended).await {
                        Ok(r) => break r.ok(),
                        Err(_) => break None,
                    }
                }
                _ = tokio::time::sleep_until(due), if !timed_out => {
                    // Time parked on an approval card does not count.
                    let next = begun + max + seat.waited();
                    if tokio::time::Instant::now() < next {
                        due = next;
                    } else {
                        timed_out = true;
                        layer.interrupt_stored(&stored);
                    }
                }
            }
        };
        if stopped {
            return Ended::Stopped;
        }
        match terminal {
            _ if self.shutdown.is_cancelled() => Ended::Shutdown,
            None => Ended::Shutdown,
            Some(Terminal::Complete { text, .. }) => {
                if parking.expired() {
                    Ended::NeedsHuman(format!(
                        "approval expired: no answer within {} s",
                        parking.timeout().as_secs()
                    ))
                } else {
                    Ended::Completed(text)
                }
            }
            Some(Terminal::Interrupted { .. }) if timed_out => Ended::TimedOut(max.as_secs()),
            Some(Terminal::Interrupted { .. }) => {
                Ended::NeedsHuman("the worker was interrupted from its session".into())
            }
            Some(Terminal::Error(m)) if timed_out => {
                let _ = m;
                Ended::TimedOut(max.as_secs())
            }
            // Name the model that failed: a worker runs on `routing.kanban` or its profile's model,
            // which is not always the one the person chats with.
            Some(Terminal::Error(m)) => {
                let model = layer
                    .store
                    .get_session(&neo_store::SessionId(stored.clone()))
                    .await
                    .map(|r| r.model)
                    .unwrap_or_default();
                if model.is_empty() {
                    Ended::Failed(m)
                } else {
                    Ended::Failed(format!("{m} [model: {model}]"))
                }
            }
        }
    }
}

/// Takes out of a board archive what the tasks `private` produced.
pub fn redact_archive(data: &mut serde_json::Value, private: &std::collections::HashSet<&str>) {
    let hidden = |v: &serde_json::Value| v.as_str().is_some_and(|id| private.contains(id));
    if let Some(tasks) = data["tasks"].as_array_mut() {
        for t in tasks {
            if hidden(&t["id"]) {
                for key in [
                    "result",
                    "latest_summary",
                    "last_failure_error",
                    "block_reason",
                ] {
                    if t.get(key).is_some() {
                        t[key] = serde_json::Value::Null;
                    }
                }
            }
        }
    }
    for list in ["comments", "runs", "events"] {
        if let Some(rows) = data[list].as_array_mut() {
            rows.retain(|r| !hidden(&r["task_id"]));
        }
    }
}

pub mod tools;
pub mod triage;
pub mod worklog;
