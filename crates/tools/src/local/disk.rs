//! The plain host: files of the disk, commands under `/bin/sh` in a session of their own.

use std::path::Path;
use std::process::Stdio;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::mpsc;

use super::proc::{own_session, Family, LOOK_EVERY};
use super::{Exit, Host, Ran, ReadError, Run};

#[derive(Debug, Clone, Default)]
pub struct Disk {
    /// Variables a command does not get: the keys this process works with. `NEO_*` never pass.
    pub hidden: Vec<String>,
    /// Commands are kept to these folders, without network (see [`crate::sandbox`]).
    pub confine: Option<std::sync::Arc<crate::sandbox::Sandbox>>,
}

/// Stops a command when its call ends, whatever the way: also when its future is dropped.
struct Running {
    family: std::sync::Arc<Family>,
    /// Its session, and the group it leads.
    group: Option<i32>,
    /// The command ended by itself: only its group goes with it. A program it detached on purpose stays, as
    /// from a terminal.
    ended: bool,
}

impl Drop for Running {
    fn drop(&mut self) {
        if !self.ended {
            self.family.stop_now();
        }
        if let Some(group) = self.group {
            // SAFETY: a plain system call on the group created for this child.
            unsafe {
                libc::killpg(group, libc::SIGKILL);
            }
        }
    }
}

/// Takes from `command` the settings of neo (`NEO_*`) and the variables of `hidden`.
pub(super) fn without_keys(command: &mut std::process::Command, hidden: &[String]) {
    for (name, _) in std::env::vars_os() {
        let shown = name.to_string_lossy();
        if shown.starts_with("NEO_") || hidden.iter().any(|h| *h == shown) {
            command.env_remove(&name);
        }
    }
}

/// Start and end of an output, the middle dropped past `max` bytes.
pub struct Ends {
    max: usize,
    head: Vec<u8>,
    tail: std::collections::VecDeque<u8>,
    dropped: usize,
}

impl Ends {
    pub fn new(max: usize) -> Ends {
        Ends {
            max,
            head: Vec::new(),
            tail: std::collections::VecDeque::new(),
            dropped: 0,
        }
    }

    pub fn push(&mut self, data: &[u8]) {
        let half = self.max / 2;
        let room = half.saturating_sub(self.head.len()).min(data.len());
        self.head.extend_from_slice(&data[..room]);
        self.tail.extend(&data[room..]);
        let over = self.tail.len().saturating_sub(half);
        self.tail.drain(..over);
        self.dropped += over;
    }

    /// The text, and whether something was dropped.
    pub fn finish(self) -> (String, bool) {
        let tail: Vec<u8> = self.tail.into();
        if self.dropped == 0 {
            let all = [self.head, tail].concat();
            return (String::from_utf8_lossy(&all).into_owned(), false);
        }
        let text = format!(
            "{}\n[… {} bytes left out …]\n{}",
            String::from_utf8_lossy(&self.head),
            self.dropped,
            String::from_utf8_lossy(&tail)
        );
        (text, true)
    }
}

async fn pump(mut from: impl AsyncRead + Unpin, to: mpsc::Sender<Vec<u8>>) {
    let mut buf = vec![0u8; 8192];
    while let Ok(n) = from.read(&mut buf).await {
        if n == 0 || to.send(buf[..n].to_vec()).await.is_err() {
            return;
        }
    }
}

/// Writes next to the file then renames, so a reader never sees half of it; its permissions are kept.
fn replace(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let tmp = path.with_file_name(format!(".{name}.neo-{}", std::process::id()));
    let done = (|| {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(text.as_bytes())?;
        if let Ok(m) = std::fs::metadata(path) {
            f.set_permissions(m.permissions())?;
        }
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

#[async_trait::async_trait]
impl Host for Disk {
    async fn read_text(&self, _session: &str, path: &Path) -> Result<String, ReadError> {
        match tokio::fs::read(path).await {
            Ok(data) => String::from_utf8(data)
                .map_err(|_| ReadError::Other("the file is not valid UTF-8 text".into())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(ReadError::NotFound),
            Err(e) => Err(ReadError::Other(format!("the file could not be read: {e}"))),
        }
    }

    async fn write_text(&self, _session: &str, path: &Path, text: &str) -> Result<(), String> {
        let (path, text) = (path.to_owned(), text.to_owned());
        tokio::task::spawn_blocking(move || replace(&path, &text))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| format!("the file could not be written: {e}"))
    }

    async fn run(&self, run: Run<'_>) -> Result<Ran, String> {
        let mut command = tokio::process::Command::new("/bin/sh");
        without_keys(command.as_std_mut(), &self.hidden);
        command
            .arg("-c")
            .arg(run.command)
            .current_dir(run.cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        own_session(command.as_std_mut());
        let family = Family::mark(command.as_std_mut());
        if let Some(sandbox) = &self.confine {
            // Refused rather than run unconfined.
            sandbox.apply(command.as_std_mut())?;
        }
        let mut child = command
            .spawn()
            .map_err(|e| format!("the command could not start: {e}"))?;
        family.started(child.id());
        let mut running = Some(Running {
            family: family.clone(),
            group: child.id().map(|id| id as i32),
            ended: false,
        });
        let mut look = tokio::time::interval(LOOK_EVERY);
        look.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let (tx, mut rx) = mpsc::channel::<Vec<u8>>(16);
        if let Some(o) = child.stdout.take() {
            tokio::spawn(pump(o, tx.clone()));
        }
        if let Some(e) = child.stderr.take() {
            tokio::spawn(pump(e, tx));
        }
        let mut out = Ends::new(run.max_output);
        let deadline = tokio::time::sleep(run.timeout);
        tokio::pin!(deadline);
        let mut open = true;
        let mut status = None;
        let exit = loop {
            if let (false, Some(s)) = (open, &status) {
                break Exit::clone(s);
            }
            tokio::select! {
                biased;
                () = run.cancel.cancelled() => break Exit::Cancelled,
                () = &mut deadline => break Exit::TimedOut,
                _ = look.tick() => family.look(),
                chunk = rx.recv(), if open => match chunk {
                    Some(c) => {
                        out.push(&c);
                        let _ = run.progress.try_send(String::from_utf8_lossy(&c).into_owned());
                    }
                    None => open = false,
                },
                s = child.wait(), if status.is_none() => {
                    let s = s.map_err(|e| e.to_string())?;
                    status = Some(match s.code() {
                        Some(c) => Exit::Code(c),
                        None => {
                            use std::os::unix::process::ExitStatusExt;
                            Exit::Signal(s.signal().unwrap_or(0).to_string())
                        }
                    });
                    // What it left behind goes with it, so its pipes close.
                    if let Some(mut r) = running.take() {
                        r.ended = true;
                    }
                }
            }
        };
        if matches!(exit, Exit::Cancelled | Exit::TimedOut) {
            family.stop().await;
        }
        drop(running);
        while let Ok(c) = rx.try_recv() {
            out.push(&c);
        }
        let (output, truncated) = out.finish();
        Ok(Ran {
            output,
            truncated,
            exit,
        })
    }
}
