//! `desktop`: a screen of its own (Xvfb) where an agent opens programs, looks, clicks and types. The server
//! offers it as the target `desktop` of its `computer` tool.
//!
//! Like the browser, it runs in the daemon's isolation: one cgroup for the display and every program started in
//! it, an empty network namespace whose only way out is the filtering proxy, an empty home removed with it. The
//! programs see the workspace of the conversation, as its commands do. Nothing of the person's own computer, of
//! its accounts or of its clipboard is there.
//!
//! One desktop per conversation, closed on request, when idle, with its workspace and with the server's
//! connection. Who agreed to what is the server's business.

mod apps;
mod number;

use std::io::Read;
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use base64::Engine;
use neo_core::netpolicy::NetSettings;
use neo_desktop::x11::{xauthority, Access, X11};
use neo_desktop::{act, settled, Action, Screen, View};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use self::number::Number;
use super::cgroup::{CgroupLimits, Delegation};
use super::confined::{self, Confined, Plan, PrivateDir};
use super::netproxy::{Dialer, Resolver};
use super::server::{CallCtx, ExecCall};
use super::shell::{SHELL_LANG, SHELL_PATH};
use super::slots::{Asked, Slots};
use super::workspace::{Stop, WorkspaceRoot};
use super::{browser, net, Output};

pub use crate::desktop::{NAME, SIZES};

const XVFB: &str = "/usr/bin/Xvfb";
/// Desktops open at once.
const MAX_OPEN: usize = 2;
/// One desktop: 2 GiB (an office suite and a browser), 512 tasks, two CPUs.
const LIMITS: CgroupLimits = CgroupLimits {
    memory_max: 2 * 1024 * 1024 * 1024,
    pids_max: 512,
    cpu_percent: 200,
};
const HOME_PREFIX: &str = "neo-desktop-";
const START_TIMEOUT: Duration = Duration::from_secs(15);
/// How long a program gets to show a window.
const OPEN_MAX: Duration = Duration::from_secs(25);
/// How long the screen gets to stop changing after an action.
const SETTLE_MIN: Duration = Duration::from_millis(250);
const SETTLE_MAX: Duration = Duration::from_millis(1800);
const WAIT_MAX: u64 = 15;

/// Missing Xvfb: what the person must do.
pub const NO_DISPLAY: &str =
    "no Xvfb on the tool daemon's machine: install it (Debian: `apt install xvfb`), with the \
     programs the agent may use";

/// LibreOffice without its tip of the day and its news: windows of a first start, on a profile that is always new.
const LIBREOFFICE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<oor:items xmlns:oor="http://openoffice.org/2001/registry" xmlns:xs="http://www.w3.org/2001/XMLSchema">
<item oor:path="/org.openoffice.Office.Common/Misc"><prop oor:name="ShowTipOfTheDay" oor:op="fuse"><value>false</value></prop></item>
<item oor:path="/org.openoffice.Office.Common/Misc"><prop oor:name="FirstRun" oor:op="fuse"><value>false</value></prop></item>
<item oor:path="/org.openoffice.Setup/Product"><prop oor:name="WhatsNew" oor:op="fuse"><value>false</value></prop></item>
</oor:items>
"#;

/// Starts the display, then one program per line read: the path of its script.
const LAUNCHER: &str = r#"exec 4>&1 >/dev/null
/usr/bin/Xvfb ":$3" -displayfd 4 -screen 0 "$1"x24 -nolisten tcp -auth "$2" -dpi 96 -noreset </dev/null &
exec 4>&-
while read -r f; do /bin/sh "$f" </dev/null & done"#;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    op: String,
    /// `act`: what to do on the screen.
    act: Option<Action>,
    /// `act`: by the person, who watches the screen: no picture is sent back.
    #[serde(default)]
    quick: bool,
    app: Option<String>,
    file: Option<String>,
    window: Option<u64>,
    seconds: Option<u64>,
    /// `frame`: the last picture the watcher has.
    seen: Option<String>,
    conversation: String,
    net: Option<NetSettings>,
    site_policy: Option<super::web::SiteArg>,
    /// One of [`SIZES`].
    size: Option<String>,
    idle_s: Option<u64>,
}

/// A running desktop. Dropping it stops every one of its processes, then removes its home.
struct Live {
    confined: Confined,
    screen: Arc<Mutex<X11>>,
    /// Another connection, for those who watch: they do not wait for the agent's actions.
    _watch: Arc<Mutex<X11>>,
    launcher: tokio::process::ChildStdin,
    /// What the agent saw last: its coordinates are in it.
    view: Option<View>,
    folder: PathBuf,
    started: u32,
    home: PrivateDir,
    /// Last: given back once the display is stopped.
    number: Number,
}

type Slot = super::slots::Slot<Live>;
type Watchers = Mutex<Vec<(String, Weak<Mutex<X11>>)>>;

pub struct DesktopRunner {
    root: Arc<WorkspaceRoot>,
    slots: Slots<Live>,
    apps: Vec<PathBuf>,
    watchers: Watchers,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn failure(message: impl Into<String>) -> Output {
    Output {
        ok: false,
        content: message.into(),
        truncated: false,
    }
}

/// Removes the homes a previous daemon left.
pub fn sweep_homes() {
    confined::sweep(HOME_PREFIX);
}

/// A string as one word of `/bin/sh`.
fn quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Runs `f`, which blocks, with the screen.
async fn with<T: Send + 'static>(
    screen: &Arc<Mutex<X11>>,
    f: impl FnOnce(&mut X11) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let screen = screen.clone();
    tokio::task::spawn_blocking(move || f(&mut lock(&screen)))
        .await
        .map_err(|_| "internal error".to_string())?
}

fn picture(view: &View) -> String {
    base64::engine::general_purpose::STANDARD.encode(&view.jpeg)
}

/// The windows and the pointer, for the model and the person.
fn state(x: &mut X11) -> Result<Value, String> {
    let front = x.focused()?.map(|w| w.id);
    let windows: Vec<Value> = x
        .windows()?
        .into_iter()
        .take(30)
        .map(|w| {
            json!({"id": w.id, "app": w.app, "title": w.title, "front": Some(w.id) == front,
                   "x": w.x, "y": w.y, "w": w.w, "h": w.h})
        })
        .collect();
    let p = x.pointer()?;
    Ok(json!({"windows": windows, "pointer": [p.x, p.y]}))
}

impl DesktopRunner {
    pub fn new(root: Arc<WorkspaceRoot>, cgroups: Option<Delegation>) -> DesktopRunner {
        DesktopRunner {
            root,
            slots: Slots::new("desktop", MAX_OPEN, cgroups),
            apps: apps::FOLDERS.iter().map(PathBuf::from).collect(),
            watchers: Watchers::default(),
        }
    }

    pub fn with_network_ceiling(mut self, ceiling: NetSettings) -> DesktopRunner {
        self.slots.set_ceiling(ceiling);
        self
    }

    /// Test seam only: no cgroup, homes in `homes`, programs of `apps`, and the names and connections of the
    /// proxy are the test's. The daemon never calls it.
    #[doc(hidden)]
    pub fn unconfined_for_tests(
        mut self,
        homes: PathBuf,
        apps: PathBuf,
        resolver: Arc<dyn Resolver>,
        dialer: Arc<dyn Dialer>,
    ) -> DesktopRunner {
        self.slots.unconfine(homes, resolver, dialer);
        self.apps = vec![apps];
        self
    }

    pub fn any_open(&self) -> bool {
        self.slots.any_open()
    }

    pub fn close_workspace(&self, workspace: &str) {
        self.slots.close_workspace(workspace);
    }

    pub fn close_connection(&self, connection: u64) {
        self.slots.close_connection(connection);
    }

    pub async fn exec(&self, call: ExecCall, ctx: CallCtx) -> Result<Output, String> {
        let args: Args = match serde_json::from_value(call.args) {
            Ok(a) => a,
            Err(e) => return Ok(failure(format!("invalid arguments: {e}"))),
        };
        let key = format!("{}/{}", call.session_id, args.conversation);
        let asked = Asked {
            workspace: &call.session_id,
            connection: call.connection,
            net: args.net.as_ref(),
            sites: args.site_policy.as_ref(),
        };
        let r = tokio::select! {
            r = self.run(&key, &asked, &args) => r,
            _ = ctx.cancel.cancelled() => Err("interrupted".to_string()),
        };
        Ok(match r {
            Ok(v) => Output {
                ok: true,
                content: v.to_string(),
                truncated: false,
            },
            Err(m) => failure(m),
        })
    }

    async fn run(&self, key: &str, asked: &Asked<'_>, a: &Args) -> Result<Value, String> {
        match a.op.as_str() {
            "close" => {
                let was = self.slots.close(key);
                let text = if was { "closed" } else { "no desktop was open" };
                return Ok(json!({"message": text}));
            }
            "apps" => {
                let all: Vec<Value> = self
                    .list()
                    .await?
                    .iter()
                    .map(|a| json!({"id": a.id, "name": a.name, "about": a.about}))
                    .collect();
                return Ok(json!({"apps": all}));
            }
            "check" => {
                // The daemon's own state (the server's diagnostic): starts one, and stops it.
                let slot = self.slots.make(asked)?;
                self.launch(&slot, asked.workspace, a).await?;
                return Ok(json!({"message": "ready", "apps": self.list().await?.len()}));
            }
            "frame" => return self.frame(key, a).await,
            _ => {}
        }
        let slot = match self.slots.current(key, asked)? {
            Some(s) => s,
            None if a.op == "open" => {
                let idle = Duration::from_secs(a.idle_s.unwrap_or(900).clamp(30, 7200));
                self.slots.add(key, asked, idle)?
            }
            None => {
                return Err(
                    "no desktop is open: open a program first (action \"open\", with `app`)".into(),
                )
            }
        };
        slot.touch();
        let mut live = slot.live.lock().await;
        let mut r = self
            .on_screen(key, asked.workspace, &slot, &mut live, a)
            .await;
        slot.touch();
        let gone = match live.as_ref() {
            None => true,
            Some(l) => with(&l.screen, |x| x.size()).await.is_err(),
        };
        if gone {
            if let Some(l) = live.take() {
                r = Err(if l.confined.out_of_memory() {
                    "the desktop used too much memory: it was closed".into()
                } else {
                    "the desktop stopped: open the program again".into()
                });
            }
            self.slots.forget(key, &slot);
        }
        r
    }

    async fn on_screen(
        &self,
        key: &str,
        workspace: &str,
        slot: &Slot,
        live: &mut Option<Live>,
        a: &Args,
    ) -> Result<Value, String> {
        if a.op == "open" {
            // Everything that can be refused is, before a display is started.
            let wanted = a.app.as_deref().ok_or("`app` is required")?;
            let all = self.list().await?;
            let app = apps::find(&all, wanted)?;
            let file = match a.file.as_deref() {
                Some(f) => Some(self.file(workspace, f).await?),
                None => None,
            };
            let command = app.command(file.as_deref())?;
            if live.is_none() {
                let l = self.launch(slot, workspace, a).await?;
                let mut w = lock(&self.watchers);
                w.retain(|(k, s)| k != key && s.strong_count() > 0);
                w.push((key.to_string(), Arc::downgrade(&l._watch)));
                drop(w);
                *live = Some(l);
            }
            let l = live.as_mut().ok_or("internal error")?;
            let shown = l.open(app, command).await?;
            let mut v = l
                .look(Duration::from_millis(600), Duration::from_secs(4))
                .await?;
            if !shown {
                let said = l.confined.last_error();
                v["message"] = json!(format!(
                    "{} has shown no window yet{}",
                    app.name,
                    if said.is_empty() {
                        String::new()
                    } else {
                        format!(" (it wrote: {said})")
                    }
                ));
            }
            return Ok(v);
        }
        let l = live
            .as_mut()
            .ok_or("no desktop is open: open a program first (action \"open\", with `app`)")?;
        match a.op.as_str() {
            "screenshot" => return l.look(Duration::ZERO, Duration::from_millis(600)).await,
            "wait" => {
                let s = a.seconds.unwrap_or(2).clamp(1, WAIT_MAX);
                tokio::time::sleep(Duration::from_secs(s)).await;
            }
            "act" => {
                let action = a.act.clone().ok_or("`act` is required")?;
                action.check()?;
                l.act(action, a.quick).await?;
                if a.quick {
                    return Ok(json!({"message": "done"}));
                }
            }
            "focus" | "close_window" => {
                let id = a.window.ok_or("`window` is required")?;
                let close = a.op == "close_window";
                with(&l.screen, move |x| {
                    if !x.windows()?.iter().any(|w| w.id == id) {
                        return Err("no such window (a screenshot lists them)".into());
                    }
                    if close {
                        x.close(id)
                    } else {
                        x.focus(id)
                    }
                })
                .await?;
            }
            _ => return Err("unknown action".into()),
        }
        l.look(SETTLE_MIN, SETTLE_MAX).await
    }

    /// What a watcher sees, without waiting for the agent. Watching does not keep a desktop open.
    async fn frame(&self, key: &str, a: &Args) -> Result<Value, String> {
        let watch = lock(&self.watchers)
            .iter()
            .find(|(k, _)| k == key)
            .and_then(|(_, w)| w.upgrade());
        let Some(watch) = watch else {
            return Ok(json!({"open": false}));
        };
        let seen = a.seen.clone();
        with(&watch, move |x| {
            use std::hash::{DefaultHasher, Hash, Hasher};
            let frame = x.capture()?;
            let mut h = DefaultHasher::new();
            frame.rgb.hash(&mut h);
            let tag = format!("{:016x}", h.finish());
            let mut v = state(x)?;
            v["open"] = json!(true);
            v["tag"] = json!(tag);
            if seen.as_deref() != Some(tag.as_str()) {
                let size = (frame.width, frame.height);
                let view = View::new(frame, size)?;
                v["size"] = json!([view.width, view.height]);
                v["image"] = json!(picture(&view));
            }
            Ok(v)
        })
        .await
    }

    async fn list(&self) -> Result<Vec<apps::App>, String> {
        let folders = self.apps.clone();
        tokio::task::spawn_blocking(move || apps::list(&folders, SHELL_PATH))
            .await
            .map_err(|_| "internal error".to_string())
    }

    /// A file of the workspace as a program started in it can open it.
    async fn file(&self, workspace: &str, path: &str) -> Result<String, String> {
        let (root, ws, rel) = (self.root.clone(), workspace.to_string(), path.to_string());
        let homes = self.slots.folders.clone();
        tokio::task::spawn_blocking(move || {
            let w = root.workspace(&ws).map_err(|e| e.to_string())?;
            let (folder, name) = rel
                .rsplit_once('/')
                .map_or(("", rel.as_str()), |(d, n)| (d, n));
            let lock = Path::new(folder).join(format!(".~lock.{name}#"));
            let lock = lock.to_string_lossy();
            if let Ok((text, _)) = w.read_whole(&lock, 4096) {
                if left_behind(&String::from_utf8_lossy(&text), &homes, &host_name()) {
                    let _ = w.remove_file(&lock, &Stop::none());
                }
            }
            match w.stamp(&rel) {
                Ok(Some(_)) => Ok(format!("./{}", rel.trim_start_matches("./"))),
                Ok(None) => Err(format!("{rel}: no such file in the workspace")),
                Err(e) => Err(format!("{rel}: {e}")),
            }
        })
        .await
        .map_err(|_| "internal error".to_string())?
    }

    async fn launch(&self, slot: &Slot, workspace: &str, a: &Args) -> Result<Live, String> {
        if !Path::new(XVFB).exists() {
            return Err(NO_DISPLAY.into());
        }
        let size = a.size.as_deref().unwrap_or(SIZES[0]);
        if !SIZES.contains(&size) {
            return Err(format!(
                "the size of the desktop is one of {}",
                SIZES.join(", ")
            ));
        }
        let failed = |e: std::io::Error| format!("cannot prepare the desktop: {e}");
        let folder = self
            .root
            .cwd_dir(workspace, None)
            .map_err(|e| format!("cannot open the workspace: {e}"))?;
        let at = {
            use std::os::fd::AsRawFd;
            std::fs::read_link(format!("/proc/self/fd/{}", folder.as_raw_fd())).map_err(failed)?
        };
        let home = PrivateDir::create(&self.slots.folders, HOME_PREFIX).map_err(failed)?;
        let mut cookie = [0u8; 16];
        std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut cookie))
            .map_err(failed)?;
        furnish(home.path(), &at, &cookie).map_err(failed)?;

        let number = Number::take()?;
        let h = home.path();
        let mut command = tokio::process::Command::new("/bin/sh");
        command
            .args(["-c", LAUNCHER, "desktop", size])
            .arg(h.join(".Xauthority"))
            .arg(number.0.to_string())
            .env_clear()
            .env("PATH", SHELL_PATH)
            .env("HOME", h)
            .env("TMPDIR", h.join("tmp"))
            .env("XDG_RUNTIME_DIR", h.join("run"))
            .env("XAUTHORITY", h.join(".Xauthority"))
            .env("LANG", SHELL_LANG)
            .env("GDK_BACKEND", "x11")
            .env("QT_QPA_PLATFORM", "xcb")
            .env("LIBGL_ALWAYS_SOFTWARE", "1")
            .env("NO_AT_BRIDGE", "1")
            // No session bus: the programs of a desktop do not talk to those of another.
            .env("DBUS_SESSION_BUS_ADDRESS", "disabled:")
            .env(neo_core::SANDBOX_ENV, "1")
            .envs(net::proxy_env())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let mut confined = Confined::start(Plan {
            what: "the desktop",
            tag: "desk",
            command,
            folder: folder.as_fd(),
            cgroups: self.slots.cgroups.as_ref(),
            limits: &LIMITS,
            proxy: slot.proxy.clone(),
        })?;
        let (Some(launcher), Some(out)) =
            (confined.child.stdin.take(), confined.child.stdout.take())
        else {
            return Err("internal error".into());
        };
        // It writes its number once it is ready.
        let mut ready = String::new();
        let read = async { BufReader::new(out).read_line(&mut ready).await };
        let started = tokio::time::timeout(START_TIMEOUT, read).await;
        if !matches!(started, Ok(Ok(_))) || ready.trim() != number.0.to_string() {
            tokio::time::sleep(Duration::from_millis(100)).await;
            return Err(format!(
                "the display did not start ({})",
                confined.last_error()
            ));
        }
        let socket = number::socket(number.0);
        let (screen, watch) = tokio::task::spawn_blocking(move || {
            let access = Access {
                socket: &socket,
                cookie: &cookie,
            };
            let screens = (X11::open(Some(&access))?, X11::open(Some(&access))?);
            let (tx, rx) = std::sync::mpsc::channel();
            let of_wm = socket.clone();
            // It ends with the display.
            std::thread::spawn(move || {
                let access = Access {
                    socket: &of_wm,
                    cookie: &cookie,
                };
                let _ = neo_desktop::wm::run(&access, || {
                    let _ = tx.send(());
                });
            });
            rx.recv_timeout(START_TIMEOUT)
                .map_err(|_| "the window manager did not start".to_string())?;
            Ok::<_, String>(screens)
        })
        .await
        .map_err(|_| "internal error".to_string())??;
        Ok(Live {
            confined,
            screen: Arc::new(Mutex::new(screen)),
            _watch: Arc::new(Mutex::new(watch)),
            launcher,
            view: None,
            folder: at,
            started: 0,
            home,
            number,
        })
    }
}

fn host_name() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .unwrap_or_default()
        .trim()
        .to_owned()
}

/// Whether this lock of LibreOffice was left by a desktop that is closed (its programs are stopped at once, and leave
/// their locks): the file would be said to be in use for ever. The lock names the machine and the profile of its
/// owner, which is in the home of the desktop; that of a person, or of another machine, is never touched.
fn left_behind(lock: &str, homes: &Path, host: &str) -> bool {
    let Some(at) = lock.find(HOME_PREFIX) else {
        return false;
    };
    let id: String = lock[at + HOME_PREFIX.len()..]
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '-')
        .collect();
    !host.is_empty()
        && lock.split(',').any(|f| f == host)
        && !id.is_empty()
        && !homes.join(format!("{HOME_PREFIX}{id}")).exists()
}

/// The home of a new desktop: the common folders are the workspace, so that programs save there.
fn furnish(home: &Path, workspace: &Path, cookie: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    for d in ["tmp", "run", ".config"] {
        let d = home.join(d);
        std::fs::create_dir(&d)?;
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700))?;
    }
    std::fs::write(home.join(".Xauthority"), xauthority(cookie))?;
    let at = workspace
        .to_string_lossy()
        .replace(['"', '\\', '$', '`'], "");
    let dirs: String = [
        "DESKTOP",
        "DOWNLOAD",
        "DOCUMENTS",
        "MUSIC",
        "PICTURES",
        "VIDEOS",
    ]
    .iter()
    .map(|d| format!("XDG_{d}_DIR=\"{at}\"\n"))
    .collect();
    std::fs::write(home.join(".config/user-dirs.dirs"), dirs)?;
    let office = home.join(".config/libreoffice/4/user");
    std::fs::create_dir_all(&office)?;
    std::fs::write(office.join("registrymodifications.xcu"), LIBREOFFICE)
}

impl Live {
    /// Starts a program, and waits for its window. `false` when none came.
    async fn open(&mut self, app: &apps::App, mut command: Vec<String>) -> Result<bool, String> {
        if app.is_chromium() {
            let profile = self.home.path().join("chromium");
            browser::write_preferences(&profile)
                .map_err(|e| format!("cannot prepare the profile of the browser: {e}"))?;
            command.splice(1..1, browser::quiet_arguments(&profile));
        }
        let before: Vec<u64> = with(&self.screen, |x| {
            Ok(x.windows()?.into_iter().map(|w| w.id).collect())
        })
        .await?;
        self.started += 1;
        let script = self.home.path().join(format!("start-{}.sh", self.started));
        let line: Vec<String> = command.iter().map(|w| quoted(w)).collect();
        let text = format!(
            "cd {}\nexport DISPLAY=:{}\nexec {}\n",
            quoted(&self.folder.to_string_lossy()),
            self.number.0,
            line.join(" ")
        );
        std::fs::write(&script, text).map_err(|e| format!("cannot start {}: {e}", app.name))?;
        self.launcher
            .write_all(format!("{}\n", script.display()).as_bytes())
            .await
            .map_err(|_| "the desktop stopped".to_string())?;
        let start = Instant::now();
        while start.elapsed() < OPEN_MAX {
            tokio::time::sleep(Duration::from_millis(200)).await;
            let now = with(&self.screen, |x| x.windows()).await?;
            if now.iter().any(|w| !before.contains(&w.id)) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn act(&mut self, action: Action, quick: bool) -> Result<(), String> {
        // The person's own clicks are on the live picture, which is the size of the screen: only the size of a
        // view matters there.
        let view = match self.view.take() {
            Some(v) => v,
            None if quick => {
                with(&self.screen, |x| {
                    let f = x.capture()?;
                    let size = (f.width, f.height);
                    View::new(f, size)
                })
                .await?
            }
            None => {
                return Err(
                    "take a screenshot first: the coordinates are those of the last one".into(),
                )
            }
        };
        let (view, r) = with(&self.screen, move |x| {
            let r = act(x, &view, &action);
            Ok((view, r))
        })
        .await?;
        self.view = Some(view);
        r
    }

    /// A new picture, once the screen is quiet, and what is on it.
    async fn look(&mut self, min: Duration, max: Duration) -> Result<Value, String> {
        let (view, mut v) = with(&self.screen, move |x| {
            let frame = settled(x, min, max)?;
            let size = (frame.width, frame.height);
            Ok((View::new(frame, size)?, state(x)?))
        })
        .await?;
        v["size"] = json!([view.width, view.height]);
        v["image"] = json!(picture(&view));
        self.view = Some(view);
        Ok(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_lock_of_a_closed_desktop_is_removed() {
        let homes = tempfile::tempdir().unwrap();
        std::fs::create_dir(homes.path().join("neo-desktop-12-3")).unwrap();
        let of = |host: &str, home: &str| {
            format!(",neo-tools,{host},24.12.2026 20:05,file:///tmp/{home}/.config/4;")
        };
        let left = |l: String| left_behind(&l, homes.path(), "box");
        assert!(left(of("box", "neo-desktop-12-4")));
        assert!(!left(of("box", "neo-desktop-12-3")), "that desktop is open");
        assert!(!left(of("elsewhere", "neo-desktop-12-4")));
        assert!(!left(of("box", "home/camille")));
    }
}
