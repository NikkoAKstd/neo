//! Server-side client of the engine daemon (`neo-toolrunner --engine`): one unix-socket connection
//! per run of an external harness (one turn).
//!
//! [`start`] connects, sends `EngineStart` and waits for the daemon's answer; the [`EngineRun`] then
//! yields the harness' stdout lines and, last, its exit. Dropping the run (or [`EngineRun::stop`])
//! stops the process: the daemon kills a run whose connection closes.

use std::path::Path;
use std::time::Duration;

use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::unix::OwnedWriteHalf;
use tokio::net::UnixStream;
use tokio::sync::{mpsc, Mutex};
use tokio::task::JoinHandle;

use crate::wire::{encode, read_frame, Request, Response, MAX_FRAME};

pub use crate::wire::{EngineCwd, EngineLimits};

/// How long the daemon gets to answer a start.
const START_WAIT: Duration = Duration::from_secs(15);
/// Lines waiting for the reader (the daemon is held back by the socket past that).
const LINE_QUEUE: usize = 64;

/// What to run.
#[derive(Debug, Clone)]
pub struct EngineSpec {
    /// `^[a-z0-9][a-z0-9_-]{0,31}$`, a label of the run.
    pub run: String,
    /// A bare program name, resolved by the daemon.
    pub program: String,
    pub args: Vec<String>,
    /// The harness' variables, secrets included. Never logged.
    pub env: std::collections::BTreeMap<String, String>,
    pub cwd: EngineCwd,
    pub stdin: Option<String>,
    pub limits: EngineLimits,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineExit {
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub stderr_tail: String,
    pub dropped_lines: u64,
    pub timed_out: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineEvent {
    Line(String),
    /// The last event of a run.
    Exited(EngineExit),
    /// The connection to the daemon was lost: the process is stopped.
    Lost,
}

pub struct EngineRun {
    events: mpsc::Receiver<EngineEvent>,
    writer: std::sync::Arc<Mutex<OwnedWriteHalf>>,
    run: String,
    reader: JoinHandle<()>,
}

/// Starts a run. `Err` is the daemon's refusal code (`engine_bad_cwd`, `engine_limit`, ...), or
/// `engine_unavailable` when the socket does not answer.
pub async fn start(socket: &Path, spec: EngineSpec) -> Result<EngineRun, String> {
    // The slot of the previous run is freed a moment after its end: a busy daemon is retried briefly.
    let mut last = String::new();
    for attempt in 0..BUSY_RETRIES {
        if attempt > 0 {
            tokio::time::sleep(BUSY_PAUSE).await;
        }
        match start_once(socket, spec.clone()).await {
            Err(code) if code == "busy_connection" => last = code,
            other => return other,
        }
    }
    Err(last)
}

const BUSY_RETRIES: u32 = 10;
const BUSY_PAUSE: Duration = Duration::from_millis(100);

async fn start_once(socket: &Path, spec: EngineSpec) -> Result<EngineRun, String> {
    let stream = tokio::time::timeout(START_WAIT, UnixStream::connect(socket))
        .await
        .map_err(|_| "engine_unavailable".to_string())?
        .map_err(|_| "engine_unavailable".to_string())?;
    let (rd, mut wr) = stream.into_split();
    let run = spec.run.clone();
    let frame = encode(&Request::EngineStart {
        run: spec.run,
        program: spec.program,
        args: spec.args,
        env: spec.env,
        cwd: spec.cwd,
        stdin: spec.stdin,
        limits: spec.limits,
    })
    .map_err(|_| "engine_bad_request".to_string())?;
    wr.write_all(&frame)
        .await
        .map_err(|_| "engine_unavailable".to_string())?;
    let mut rd = BufReader::with_capacity(64 * 1024, rd);
    let mut buf = Vec::new();
    // First answer: started, or refused.
    tokio::time::timeout(START_WAIT, async {
        loop {
            match read_frame(&mut rd, &mut buf, MAX_FRAME).await {
                Ok(true) => {}
                _ => return Err("engine_unavailable".to_string()),
            }
            match Response::parse(&buf) {
                Ok(Response::EngineStarted { .. }) => return Ok(()),
                Ok(Response::EngineError { code, .. }) => return Err(code),
                Ok(Response::Error { code, .. }) => return Err(code),
                _ => {}
            }
        }
    })
    .await
    .map_err(|_| "engine_unavailable".to_string())??;
    let (tx, events) = mpsc::channel(LINE_QUEUE);
    let reader = tokio::spawn(async move {
        let mut buf = Vec::new();
        loop {
            match read_frame(&mut rd, &mut buf, MAX_FRAME).await {
                Ok(true) => {}
                _ => {
                    let _ = tx.send(EngineEvent::Lost).await;
                    return;
                }
            }
            match Response::parse(&buf) {
                Ok(Response::EngineLine { line, .. }) => {
                    if tx.send(EngineEvent::Line(line)).await.is_err() {
                        return;
                    }
                }
                Ok(Response::EngineExited {
                    code,
                    signal,
                    stderr_tail,
                    dropped_lines,
                    timed_out,
                    ..
                }) => {
                    let _ = tx
                        .send(EngineEvent::Exited(EngineExit {
                            code,
                            signal,
                            stderr_tail,
                            dropped_lines,
                            timed_out,
                        }))
                        .await;
                    return;
                }
                _ => {}
            }
        }
    });
    Ok(EngineRun {
        events,
        writer: std::sync::Arc::new(Mutex::new(wr)),
        run,
        reader,
    })
}

impl EngineRun {
    /// The next event; `None` once the run is over (after `Exited` or `Lost`).
    pub async fn next(&mut self) -> Option<EngineEvent> {
        self.events.recv().await
    }

    /// Asks the daemon to stop the process (`SIGTERM`, then kill); the end still arrives as `Exited`.
    pub fn stop(&self) {
        let (writer, run) = (self.writer.clone(), self.run.clone());
        tokio::spawn(async move {
            if let Ok(f) = encode(&Request::EngineStop { run }) {
                let _ = writer.lock().await.write_all(&f).await;
            }
        });
    }
}

impl Drop for EngineRun {
    fn drop(&mut self) {
        // Closing the connection stops the process.
        self.reader.abort();
    }
}
