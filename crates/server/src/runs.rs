//! Durable runs: what a turn of the native agent is about to do and did, so that one cut short by the
//! server can be inspected, reconciled and gone on with (see `docs/runs.md`).
//!
//! The rules, all of which fail towards not running:
//! - the server never calls a tool again by itself, and never resumes a run by itself;
//! - a `neo` process that runs turns of its own holds a lock while it lives: its runs are not taken for
//!   cut short until it is gone (see [`Runs::own`]);
//! - a call is marked `dispatched`, durably, before its tool is invoked; no journal, no call;
//! - a call dispatched and not finished is `unknown_outcome` (unless it only reads): the run cannot be
//!   resumed until a person has said whether it happened;
//! - resuming is an ordinary turn of the same session: its frozen tool set and permissions, the same
//!   approval cards (approvals remembered in memory are gone after a restart), plan mode restored.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use neo_core::journal::{replay_safe, CallIntent, CallOutcome, RunJournal};
use neo_store::{
    MessageRecord, NewMessage, NewRun, Role, RunRecord, RunStatus, SessionId, StepRecord,
    StepStatus, Store, StoreError,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::log::Logger;
use crate::methods::turn::INTERRUPTED_PLACEHOLDER;

/// Rows of a session read to recover or resume a run.
const HISTORY_ROWS: u32 = 500;
/// Longest note a person may attach to a reconciliation, in bytes.
pub const MAX_NOTE_BYTES: usize = 2000;
/// Runs followed back along `resumed_from`.
const MAX_CHAIN: usize = 8;
/// The folder of the data directory where the processes that run turns of their own hold their lock.
const PROCESSES: &str = "run-owners";

const UNKNOWN_RESULT: &str = "error: outcome unknown. The server stopped while this call was \
     running: it may or may not have taken effect. Check the actual state before doing it again.";
const READ_RESULT: &str = "error: the server stopped while this call was running. It only reads: \
     it can be called again.";
const NOT_RUN_RESULT: &str = "error: not run. The server stopped before this call was started.";

const DONE_BY_PERSON: &str = "the person checked that this exact call already happened before the \
     interruption, so it was not run again";
const DONE_BEFORE: &str = "this exact call already succeeded before the interruption (its result \
     is above), so it was not run again. If running it a second time is really intended, call it \
     once more";

/// What a turn ran under, kept with its run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunContext {
    /// Login that owns the session (`None`: the server's own).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    pub profile: String,
    pub model: String,
    /// Plan mode was on: resuming turns it on again (it is not kept across a restart otherwise).
    #[serde(default)]
    pub plan_mode: bool,
    /// The `neo` process that runs the turn, when it is not the server (a terminal, an editor).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<String>,
}

/// A process that runs turns of its own: its lock says it is still there.
struct Process {
    /// `<folder>-<random>`: the data folder it locks in, then the process.
    id: String,
    path: PathBuf,
    /// Held locked as long as this process lives.
    _lock: File,
}

/// The mark of this data folder, written once. It tells a lock that is gone from a lock that was
/// never here (another machine on the same database).
fn folder_mark(folder: &Path, make: bool) -> Option<String> {
    let path = folder.join("folder");
    let read = || {
        std::fs::read_to_string(&path)
            .ok()
            .filter(|m| !m.is_empty() && m.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    if let Some(mark) = read() {
        return Some(mark);
    }
    if !make {
        return None;
    }
    // Written aside and linked: nobody reads half a mark, and the first to come wins.
    let aside = folder.join(format!("folder.{}", new_run_id()));
    std::fs::write(&aside, new_run_id()).ok()?;
    let _ = std::fs::hard_link(&aside, &path);
    let _ = std::fs::remove_file(&aside);
    read()
}

impl Process {
    fn new(data_dir: &Path) -> io::Result<Process> {
        let folder = data_dir.join(PROCESSES);
        std::fs::create_dir_all(&folder)?;
        let mark = folder_mark(&folder, true).ok_or_else(|| io::Error::other("no folder mark"))?;
        let id = format!("{mark}-{}", new_run_id());
        let path = folder.join(&id);
        let lock = File::options().write(true).create_new(true).open(&path)?;
        lock.try_lock().map_err(|e| match e {
            TryLockError::Error(e) => e,
            TryLockError::WouldBlock => io::Error::from(io::ErrorKind::WouldBlock),
        })?;
        Ok(Process {
            id,
            path,
            _lock: lock,
        })
    }
}

/// Whether the process `id` of `data_dir` is gone. Unknown (another data folder, or another machine
/// sharing the database) counts as still there.
fn gone(data_dir: &Path, id: &str) -> bool {
    let folder = data_dir.join(PROCESSES);
    let Some((mark, process)) = id.split_once('-') else {
        return false;
    };
    if folder_mark(&folder, false).as_deref() != Some(mark)
        || process.is_empty()
        || !process.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return false;
    }
    match File::options().write(true).open(folder.join(id)) {
        Ok(file) => file.try_lock().is_ok(),
        // It removed its lock on its way out.
        Err(e) => e.kind() == io::ErrorKind::NotFound,
    }
}

/// Which `neo` process wrote what, and whether it is still there. Shared by the run journal and the
/// workflows.
pub struct Owners {
    /// This start of neo, told from the ones before and after it.
    instance: String,
    /// The data folder, where the locks of the processes are.
    data_dir: OnceLock<PathBuf>,
    /// This process, when it is not the server.
    process: OnceLock<Process>,
}

impl Default for Owners {
    fn default() -> Owners {
        Owners {
            instance: new_run_id(),
            data_dir: OnceLock::new(),
            process: OnceLock::new(),
        }
    }
}

impl Owners {
    /// The id of this start of neo.
    pub fn instance(&self) -> &str {
        &self.instance
    }

    /// What to write beside something of this process; `None`: the server.
    pub fn mine(&self) -> Option<String> {
        self.process.get().map(|p| p.id.clone())
    }

    /// Whether what `process` wrote may be taken for cut short (`None`: the server wrote it, which
    /// only the server itself may say, at its start).
    pub fn is_gone(&self, process: Option<&str>) -> bool {
        match process {
            None => self.process.get().is_none(),
            Some(id) => self.data_dir.get().is_some_and(|d| gone(d, id)),
        }
    }
}

/// How a turn ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunEnd {
    Completed,
    Failed,
    /// The person stopped it.
    Cancelled,
    /// The server stopped it.
    Interrupted,
}

#[derive(Debug, thiserror::Error)]
pub enum RunError {
    #[error("no such run")]
    NotFound,
    #[error("{0}")]
    Refused(&'static str),
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// A claimed resume: the prompt of the turn to start.
#[derive(Debug)]
pub struct Resume {
    pub prompt: String,
    pub plan_mode: bool,
    /// The status to give back if the turn cannot start.
    from: RunStatus,
}

/// Calls of the runs being gone on with that must not run again.
#[derive(Debug, Default)]
struct Guarded {
    from: String,
    /// `(tool, digest)` a person checked: refused.
    checked_done: HashSet<(String, String)>,
    /// `(tool, digest)` that succeeded: refused once.
    done_before: HashSet<(String, String)>,
}

#[derive(Debug, Default)]
struct Active {
    /// `None`: the run could not be written, so nothing with an effect runs.
    id: Option<String>,
    guarded: Guarded,
}

pub struct Runs {
    store: Store,
    /// The run of each session whose turn is going on.
    active: Mutex<HashMap<String, Active>>,
    /// Resumes claimed whose turn has not begun.
    claimed: Mutex<HashMap<String, Guarded>>,
    log: Logger,
    owners: Arc<Owners>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn canonical(v: &Value, out: &mut String) {
    match v {
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            out.push('{');
            for k in keys {
                out.push_str(&Value::String(k.clone()).to_string());
                out.push(':');
                canonical(&m[k], out);
                out.push(',');
            }
            out.push('}');
        }
        Value::Array(a) => {
            out.push('[');
            for x in a {
                canonical(x, out);
                out.push(',');
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}

/// SHA-256 of the arguments, whatever the order of their keys.
pub fn args_digest(args: &Value) -> String {
    let mut text = String::new();
    canonical(args, &mut text);
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn new_run_id() -> String {
    let mut bytes = [0u8; 16];
    // An id only has to be unique, and the time is enough when the OS has no randomness.
    if getrandom::fill(&mut bytes).is_err() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        bytes = now.to_be_bytes();
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The ids of the calls of an assistant row.
fn call_ids(row: &MessageRecord) -> Vec<String> {
    row.tool_calls_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .and_then(|v| v.as_array().cloned())
        .map(|calls| {
            calls
                .iter()
                .filter_map(|c| c["id"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

impl Runs {
    pub fn new(store: Store, log: Logger) -> Arc<Runs> {
        Arc::new(Runs {
            store,
            active: Mutex::new(HashMap::new()),
            claimed: Mutex::new(HashMap::new()),
            log,
            owners: Arc::default(),
        })
    }

    /// Where the processes that run turns leave their locks.
    pub fn in_folder(&self, data_dir: &Path) {
        let _ = self.owners.data_dir.set(data_dir.to_owned());
    }

    pub fn owners(&self) -> Arc<Owners> {
        self.owners.clone()
    }

    /// This process runs turns of its own (the terminal, an editor): the runs it writes are its own,
    /// and nobody takes them for cut short while it lives. Without the lock they are written as the
    /// server's, which only its next start looks at.
    pub fn own(&self, data_dir: &Path) {
        self.in_folder(data_dir);
        if self.owners.process.get().is_some() {
            return;
        }
        match Process::new(data_dir) {
            Ok(p) => {
                let _ = self.owners.process.set(p);
            }
            Err(e) => self
                .log
                .warn(&format!("runs: cannot lock {} ({e})", data_dir.display())),
        }
    }

    /// A turn of `session` starts. Returns its run id.
    pub async fn begin(
        &self,
        session: &str,
        user_row_id: i64,
        resumable: bool,
        context: &RunContext,
    ) -> Option<String> {
        let guarded = lock(&self.claimed).remove(session).unwrap_or_default();
        let id = new_run_id();
        let context = RunContext {
            process: self.owners.mine(),
            ..context.clone()
        };
        let written = self
            .store
            .run_begin(NewRun {
                id: id.clone(),
                session: SessionId(session.to_owned()),
                resumable,
                context: serde_json::to_string(&context).unwrap_or_default(),
                user_row_id,
                resumed_from: (!guarded.from.is_empty()).then(|| guarded.from.clone()),
            })
            .await;
        let id = match written {
            Ok(()) => Some(id),
            Err(e) => {
                self.log.warn(&format!(
                    "runs: cannot write the run of a turn ({e}); its tools with effects will not run"
                ));
                None
            }
        };
        lock(&self.active).insert(
            session.to_owned(),
            Active {
                id: id.clone(),
                guarded,
            },
        );
        id
    }

    /// The run that the turn going on in `session` goes on with.
    pub fn resumed_from(&self, session: &str) -> Option<String> {
        lock(&self.active)
            .get(session)
            .map(|a| a.guarded.from.clone())
            .filter(|f| !f.is_empty())
    }

    /// The turn of `session` is over.
    pub async fn end(&self, session: &str, how: RunEnd) {
        let Some(Active { id: Some(id), .. }) = lock(&self.active).remove(session) else {
            return;
        };
        if let Err(e) = self.close(&id, session, how).await {
            // The run stays `running`: the next start of the server recovers it.
            self.log.warn(&format!("runs: cannot close run {id} ({e})"));
        }
    }

    async fn close(&self, id: &str, session: &str, how: RunEnd) -> Result<(), StoreError> {
        let Some((_, steps)) = self.store.run_get(id).await? else {
            return Ok(());
        };
        let mut unknown = false;
        for s in &steps {
            unknown |= s.status == StepStatus::UnknownOutcome;
            // Left open by a turn that failed or panicked in the middle of a call.
            let (from, to) = match s.status {
                StepStatus::Pending => (StepStatus::Pending, StepStatus::NotRun),
                StepStatus::Dispatched if s.replay_safe => {
                    (StepStatus::Dispatched, StepStatus::Interrupted)
                }
                StepStatus::Dispatched => {
                    unknown = true;
                    (StepStatus::Dispatched, StepStatus::UnknownOutcome)
                }
                _ => continue,
            };
            self.store.run_set_step(id, s.seq, from, to, None).await?;
        }
        let status = match how {
            RunEnd::Completed => RunStatus::Completed,
            RunEnd::Cancelled => RunStatus::Cancelled,
            RunEnd::Failed | RunEnd::Interrupted if unknown => RunStatus::NeedsReconciliation,
            RunEnd::Failed => RunStatus::Failed,
            RunEnd::Interrupted => RunStatus::Interrupted,
        };
        let tail = self.tail(session).await?;
        self.store
            .run_set_status(id, RunStatus::Running, status, tail)
            .await?;
        Ok(())
    }

    async fn tail(&self, session: &str) -> Result<Option<i64>, StoreError> {
        let (rows, _) = self
            .store
            .last_messages(&SessionId(session.to_owned()), 1)
            .await?;
        Ok(rows.last().map(|r| r.id))
    }

    /// At the start of the server, before any turn: the runs left `running` by a previous server, or
    /// by a `neo` process that is gone. Writes the results their calls are missing, so that the
    /// conversation says what is known, and resumes nothing. Returns how many need a person to
    /// reconcile them.
    pub async fn recover(&self) -> usize {
        if let Ok(n @ 1..) = self.store.runs_reopen_unresumed().await {
            self.log.info(&format!(
                "runs: {n} resume(s) that never started, the turns can be gone on with again"
            ));
        }
        self.recover_where(None, true).await
    }

    /// The runs of `neo` processes that are gone, at any time and only theirs: a run of the server
    /// may be going on. `session`: those of one conversation.
    pub async fn recover_gone(&self, session: Option<&str>) -> usize {
        self.recover_where(session, false).await
    }

    async fn recover_where(&self, session: Option<&str>, servers: bool) -> usize {
        let left = match self.store.runs_left_running().await {
            Ok(left) => left,
            Err(e) => {
                self.log
                    .warn(&format!("runs: cannot read the interrupted runs ({e})"));
                return 0;
            }
        };
        let (mut total, mut unknown) = (0usize, 0usize);
        for run in left {
            if session.is_some_and(|s| s != run.session_id) {
                continue;
            }
            let context: RunContext = serde_json::from_str(&run.context).unwrap_or_default();
            let ours = match &context.process {
                None => servers,
                Some(id) => self.owners.is_gone(Some(id)),
            };
            if !ours {
                continue;
            }
            match self.recover_one(&run).await {
                Ok(RunStatus::Completed) => {}
                Ok(status) => {
                    total += 1;
                    unknown += usize::from(status == RunStatus::NeedsReconciliation);
                }
                Err(e) => {
                    self.log
                        .warn(&format!("runs: cannot recover run {} ({e})", run.id));
                    continue;
                }
            }
            if let (Some(id), Some(dir)) = (&context.process, self.owners.data_dir.get()) {
                let _ = std::fs::remove_file(dir.join(PROCESSES).join(id));
            }
        }
        if total > 0 {
            self.log.info(&format!(
                "runs: {total} turn(s) cut short by a previous stop, {unknown} with a call of \
                 unknown outcome; nothing is resumed by itself"
            ));
        }
        unknown
    }

    async fn recover_one(&self, run: &RunRecord) -> Result<RunStatus, StoreError> {
        let session = SessionId(run.session_id.clone());
        let Some((_, mut steps)) = self.store.run_get(&run.id).await? else {
            return Ok(RunStatus::Completed);
        };
        let (rows, _) = self.store.last_messages(&session, HISTORY_ROWS).await?;
        let turn: Vec<&MessageRecord> = rows.iter().filter(|r| r.id > run.user_row_id).collect();

        // Results already stored, in order, by call id (a provider may reuse an id between rounds).
        let mut stored: HashMap<&str, VecDeque<bool>> = HashMap::new();
        for r in &turn {
            if let (Role::Tool, Some(id)) = (r.role, r.tool_call_id.as_deref()) {
                stored.entry(id).or_default().push_back(r.interrupted);
            }
        }
        for s in &mut steps {
            let result = stored
                .get_mut(s.call_id.as_str())
                .and_then(VecDeque::pop_front);
            let to = match (s.status, result) {
                (StepStatus::Pending, _) => StepStatus::NotRun,
                // Stored before the crash, settled after it.
                (StepStatus::Dispatched, Some(false)) => StepStatus::Succeeded,
                (StepStatus::Dispatched, _) if s.replay_safe => StepStatus::Interrupted,
                (StepStatus::Dispatched, _) => StepStatus::UnknownOutcome,
                _ => continue,
            };
            self.store
                .run_set_step(&run.id, s.seq, s.status, to, None)
                .await?;
            s.status = to;
        }

        // The calls of the last reply that have no result row.
        let mut open: Vec<String> = Vec::new();
        for r in &turn {
            match r.role {
                Role::Assistant if r.tool_calls_json.is_some() => open = call_ids(r),
                Role::Tool => open.retain(|id| Some(id.as_str()) != r.tool_call_id.as_deref()),
                _ => open.clear(),
            }
        }
        let wrote_results = !open.is_empty();
        for call in open {
            let status = steps
                .iter()
                .rev()
                .find(|s| s.call_id == call)
                .map(|s| s.status);
            let text = match status {
                Some(StepStatus::UnknownOutcome) => UNKNOWN_RESULT,
                Some(StepStatus::Interrupted) => READ_RESULT,
                _ => NOT_RUN_RESULT,
            };
            self.store
                .append_message(
                    &session,
                    NewMessage {
                        role: Role::Tool,
                        content: text.to_owned(),
                        tool_calls_json: None,
                        tool_call_id: Some(call),
                        interrupted: true,
                        display_kind: None,
                    },
                )
                .await?;
        }
        // Like an interrupted turn: a hidden reply closes it, so the next prompt is well formed.
        if wrote_results || turn.last().is_some_and(|r| r.role == Role::Tool) {
            self.store
                .append_message(
                    &session,
                    NewMessage {
                        role: Role::Assistant,
                        content: INTERRUPTED_PLACEHOLDER.to_owned(),
                        tool_calls_json: None,
                        tool_call_id: None,
                        interrupted: true,
                        display_kind: Some("hidden".to_owned()),
                    },
                )
                .await?;
        }

        let answered = !wrote_results
            && turn.last().is_some_and(|r| {
                r.role == Role::Assistant && r.tool_calls_json.is_none() && !r.interrupted
            });
        let status = if steps.iter().any(|s| s.status == StepStatus::UnknownOutcome) {
            RunStatus::NeedsReconciliation
        } else if answered {
            RunStatus::Completed
        } else {
            RunStatus::Interrupted
        };
        let tail = self.tail(&run.session_id).await?;
        self.store
            .run_set_status(&run.id, RunStatus::Running, status, tail)
            .await?;
        Ok(status)
    }

    /// The runs of a session, the newest first, with their calls.
    pub async fn list(
        &self,
        session: &str,
        limit: u32,
    ) -> Result<Vec<(RunRecord, Vec<StepRecord>)>, RunError> {
        let mut out = Vec::new();
        for run in self
            .store
            .runs_of_session(&SessionId(session.to_owned()), limit)
            .await?
        {
            if let Some(full) = self.store.run_get(&run.id).await? {
                out.push(full);
            }
        }
        Ok(out)
    }

    /// The run `id` of `session`; another session's run does not exist.
    async fn of(&self, session: &str, id: &str) -> Result<(RunRecord, Vec<StepRecord>), RunError> {
        match self.store.run_get(id).await? {
            Some(full) if full.0.session_id == session => Ok(full),
            _ => Err(RunError::NotFound),
        }
    }

    /// A person checked a call of unknown outcome: `happened` or not. Returns the status of the run,
    /// which can be resumed once no call is left unknown.
    pub async fn reconcile(
        &self,
        session: &str,
        id: &str,
        seq: i64,
        happened: bool,
        note: Option<String>,
    ) -> Result<RunStatus, RunError> {
        if note.as_ref().is_some_and(|n| n.len() > MAX_NOTE_BYTES) {
            return Err(RunError::Refused("note too long"));
        }
        let (run, _) = self.of(session, id).await?;
        let to = if happened {
            StepStatus::ReconciledDone
        } else {
            StepStatus::ReconciledNotDone
        };
        if !self
            .store
            .run_set_step(id, seq, StepStatus::UnknownOutcome, to, note)
            .await?
        {
            return Err(RunError::Refused(
                "this call is not waiting to be reconciled",
            ));
        }
        let (_, steps) = self.of(session, id).await?;
        let left = steps.iter().any(|s| s.status == StepStatus::UnknownOutcome);
        if !left && run.status == RunStatus::NeedsReconciliation {
            self.store
                .run_set_status(id, run.status, RunStatus::Interrupted, None)
                .await?;
            return Ok(RunStatus::Interrupted);
        }
        Ok(run.status)
    }

    /// Gives up a run that was cut short: nothing will be gone on with.
    pub async fn abandon(&self, session: &str, id: &str) -> Result<(), RunError> {
        let (run, _) = self.of(session, id).await?;
        if !matches!(
            run.status,
            RunStatus::Interrupted | RunStatus::NeedsReconciliation | RunStatus::Failed
        ) || !self
            .store
            .run_set_status(id, run.status, RunStatus::Abandoned, None)
            .await?
        {
            return Err(RunError::Refused("this run is not waiting for anything"));
        }
        Ok(())
    }

    /// Claims the resume of a run: at most one caller gets it. The caller starts a turn with the
    /// returned prompt, or gives the claim back with [`Runs::release`].
    pub async fn claim_resume(&self, session: &str, id: &str) -> Result<Resume, RunError> {
        let (run, steps) = self.of(session, id).await?;
        match run.status {
            RunStatus::Interrupted | RunStatus::Failed => {}
            RunStatus::NeedsReconciliation => {
                return Err(RunError::Refused(
                    "reconcile the calls of unknown outcome first",
                ))
            }
            _ => return Err(RunError::Refused("this run cannot be resumed")),
        }
        if !run.resumable {
            return Err(RunError::Refused(
                "a scheduled or Kanban run is not resumed by hand: its own scheduler runs it again",
            ));
        }
        if self.tail(session).await? != run.tail_row_id {
            return Err(RunError::Refused(
                "the conversation changed since this run stopped",
            ));
        }
        let guarded = self.guarded(&run, &steps).await?;
        if !self
            .store
            .run_set_status(id, run.status, RunStatus::Resumed, None)
            .await?
        {
            return Err(RunError::Refused("this run is already being resumed"));
        }
        let context: RunContext = serde_json::from_str(&run.context).unwrap_or_default();
        lock(&self.claimed).insert(session.to_owned(), guarded);
        Ok(Resume {
            prompt: resume_prompt(&steps),
            plan_mode: context.plan_mode,
            from: run.status,
        })
    }

    /// The turn of a claimed resume could not start: the run is as before.
    pub async fn release(&self, session: &str, id: &str, resume: Resume) {
        lock(&self.claimed).remove(session);
        // Left `resumed`, the run could not be gone on with any more: worth more than one try. If the
        // database stays unusable, the next start of the server reopens it (see `recover`).
        for wait_ms in [0, 200, 1_000] {
            tokio::time::sleep(Duration::from_millis(wait_ms)).await;
            if self
                .store
                .run_set_status(id, RunStatus::Resumed, resume.from, None)
                .await
                .is_ok()
            {
                return;
            }
        }
    }

    async fn guarded(&self, run: &RunRecord, steps: &[StepRecord]) -> Result<Guarded, StoreError> {
        let mut guarded = Guarded {
            from: run.id.clone(),
            ..Guarded::default()
        };
        let mut note = |steps: &[StepRecord]| {
            for s in steps {
                let Some(digest) = &s.args_digest else {
                    continue;
                };
                let key = (s.tool.clone(), digest.clone());
                match s.status {
                    StepStatus::ReconciledDone => {
                        guarded.checked_done.insert(key);
                    }
                    StepStatus::Succeeded if !s.replay_safe => {
                        guarded.done_before.insert(key);
                    }
                    _ => {}
                }
            }
        };
        note(steps);
        let mut parent = run.resumed_from.clone();
        for _ in 0..MAX_CHAIN {
            let Some(id) = parent else { break };
            let Some((run, steps)) = self.store.run_get(&id).await? else {
                break;
            };
            note(&steps);
            parent = run.resumed_from;
        }
        Ok(guarded)
    }

    fn active_run(&self, session: &str) -> Option<Option<String>> {
        lock(&self.active).get(session).map(|a| a.id.clone())
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // A clean exit leaves no lock behind: in its own folder, a missing lock says it is gone.
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The hidden prompt of a resumed turn: what is known about the calls that did not finish.
fn resume_prompt(steps: &[StepRecord]) -> String {
    let mut out = String::from(
        "[Resume of a turn that was cut short] Your previous turn stopped before it finished. The \
         results above are kept: do not repeat a call that succeeded.",
    );
    for s in steps {
        let what = match s.status {
            StepStatus::ReconciledDone => "the person checked: it DID happen. Do not run it again",
            StepStatus::ReconciledNotDone => {
                "the person checked: it did NOT happen. Run it again if it is still needed"
            }
            StepStatus::NotRun => "it was never started",
            StepStatus::Interrupted => "it was cut short; it only reads",
            _ => continue,
        };
        out.push_str(&format!("\n- `{}` (call {}): {what}.", s.tool, s.call_id));
        if let Some(note) = &s.note {
            out.push_str(&format!(" The person's note: {note}"));
        }
    }
    out.push_str("\nGo on with the request from where it stopped.");
    out
}

#[async_trait]
impl RunJournal for Runs {
    async fn intent(&self, session: &str, calls: &[CallIntent]) -> Result<(), String> {
        let Some(Some(run)) = self.active_run(session) else {
            return Ok(());
        };
        let calls = calls
            .iter()
            .map(|c| (c.call_id.clone(), c.name.clone(), replay_safe(&c.name)))
            .collect();
        self.store.run_add_steps(&run, calls).await.map_err(|e| {
            self.log
                .warn(&format!("runs: cannot write the calls of run {run} ({e})"));
            "the run journal cannot be written".to_owned()
        })
    }

    async fn permits(&self, session: &str, name: &str, args: &Value) -> Result<(), String> {
        if replay_safe(name) {
            return Ok(());
        }
        let mut active = lock(&self.active);
        let Some(run) = active.get_mut(session) else {
            return Ok(());
        };
        let key = (name.to_owned(), args_digest(args));
        if run.guarded.checked_done.contains(&key) {
            return Err(DONE_BY_PERSON.to_owned());
        }
        if run.guarded.done_before.remove(&key) {
            return Err(DONE_BEFORE.to_owned());
        }
        Ok(())
    }

    async fn dispatched(
        &self,
        session: &str,
        call_id: &str,
        name: &str,
        args: &Value,
    ) -> Result<(), String> {
        let safe = replay_safe(name);
        let digest = args_digest(args);
        // Not a journaled turn (no server turn around it).
        let Some(run) = self.active_run(session) else {
            return Ok(());
        };
        let written = match &run {
            Some(run) => self
                .store
                .run_dispatch_step(run, call_id, name, &digest, safe)
                .await
                .unwrap_or(false),
            None => false,
        };
        if written || safe {
            Ok(())
        } else {
            Err("the run journal cannot be written".to_owned())
        }
    }

    async fn settled(&self, session: &str, call_id: &str, outcome: CallOutcome) {
        let Some(Some(run)) = self.active_run(session) else {
            return;
        };
        let status = match outcome {
            CallOutcome::Succeeded => Some(StepStatus::Succeeded),
            CallOutcome::Failed => Some(StepStatus::Failed),
            CallOutcome::Interrupted => None,
        };
        if let Err(e) = self.store.run_settle_step(&run, call_id, status).await {
            self.log
                .warn(&format!("runs: cannot settle a call of run {run} ({e})"));
        }
    }
}
