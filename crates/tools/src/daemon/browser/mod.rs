//! `browser`: a real Chromium the agent opens pages in, reads, clicks and types.
//!
//! It runs HERE, in the daemon's isolation, never in the server, which holds the secrets:
//! - its processes are in their own cgroup and in an empty network namespace; the only way out is
//!   the filtering proxy, which judges every host of every request (page, redirect, image, script,
//!   WebSocket) on its name (`web.policy`, `tools.network`) and on ALL its addresses, which must be
//!   public. Nothing here depends on the page or on the browser behaving;
//! - Chromium keeps its own sandbox; without it, it does not start;
//! - the profile is created empty and removed with the browser: no account, cookie or password of
//!   the person is ever in it. Downloads, file choosers and extensions are off;
//! - the model names an action and an element number, never a script or a protocol command.
//!
//! One browser per conversation, closed on request, when idle, with its workspace and with the
//! server's connection. The server decides what needs an approval and sends what the person was
//! shown (`on_site`, `element`): an action is refused if the page is not that one any more.

mod cdp;
mod launch;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use neo_core::netpolicy::NetSettings;
use serde::Deserialize;
use serde_json::{json, Value};

use self::cdp::{lock, Tab, TABS_MAX};
use self::launch::Chromium;
use super::cgroup::Delegation;
use super::netproxy::{Dialer, Proxy, Resolver};
use super::server::{CallCtx, ExecCall};
use super::slots::{Asked, Slots};
use super::workspace::{Stop, WorkspaceRoot};
use super::Output;

pub use self::launch::{find_program, sweep_profiles};
pub(in crate::daemon) use self::launch::{quiet_arguments, write_preferences};

pub use crate::browser::{KEYS, NAME};

const PAGE_JS: &str = include_str!("page.js");
/// Browsers open at once (each may take 1 GiB).
const MAX_OPEN: usize = 2;
const START_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a page gets to load, then to stop asking for things.
const LOAD_MAX: Duration = Duration::from_secs(20);
const QUIET_MAX: Duration = Duration::from_secs(4);
const QUIET_FOR: Duration = Duration::from_millis(400);
/// Tallest full-page capture, in pixels.
const FULL_MAX: f64 = 6000.0;
const TYPE_MAX: usize = 20_000;
const CHARS_MAX: usize = 40_000;
const VIEW: (u32, u32) = (1280, 900);

/// Missing Chromium: what the person must do.
pub const NO_BROWSER: &str = "no Chromium on the tool daemon's machine: install it (Debian: `apt \
     install chromium`), or give its path with `neo-toolrunner --browser PATH`";
const CHANGED: &str = "the page changed since it was last read: read it again (action \"read\")";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    action: String,
    url: Option<String>,
    #[serde(rename = "ref")]
    element_ref: Option<u64>,
    text: Option<String>,
    option: Option<String>,
    key: Option<String>,
    to: Option<String>,
    offset: Option<usize>,
    #[serde(default)]
    submit: bool,
    #[serde(default)]
    append: bool,
    #[serde(default)]
    accept: bool,
    #[serde(default)]
    full: bool,
    // Below: set by the server, never by the model.
    conversation: String,
    net: Option<NetSettings>,
    site_policy: Option<super::web::SiteArg>,
    /// The host the person was shown on the card.
    on_site: Option<String>,
    /// The element the person was shown on the card.
    element: Option<String>,
    max_chars: Option<usize>,
    idle_s: Option<u64>,
}

struct Live {
    chromium: Chromium,
    /// The document whose element numbers the model knows: (target, document).
    read: Option<(String, u64)>,
}

type Slot = super::slots::Slot<Live>;

pub struct BrowserRunner {
    root: Arc<WorkspaceRoot>,
    program: Option<PathBuf>,
    slots: Slots<Live>,
}

fn failure(message: impl Into<String>) -> Output {
    Output {
        ok: false,
        content: message.into(),
        truncated: false,
    }
}

impl BrowserRunner {
    pub fn new(root: Arc<WorkspaceRoot>, cgroups: Option<Delegation>) -> BrowserRunner {
        BrowserRunner {
            root,
            program: find_program(),
            slots: Slots::new("browser", MAX_OPEN, cgroups),
        }
    }

    pub fn with_network_ceiling(mut self, ceiling: NetSettings) -> BrowserRunner {
        self.slots.set_ceiling(ceiling);
        self
    }

    pub fn with_program(mut self, program: PathBuf) -> BrowserRunner {
        self.program = Some(program);
        self
    }

    /// Test seam only: no cgroup, profiles in `profiles`, and the names and connections of the proxy are the test's. The
    /// daemon never calls it.
    #[doc(hidden)]
    pub fn unconfined_for_tests(
        mut self,
        profiles: PathBuf,
        resolver: Arc<dyn Resolver>,
        dialer: Arc<dyn Dialer>,
    ) -> BrowserRunner {
        self.slots.unconfine(profiles, resolver, dialer);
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
        let run = async {
            if args.action == "close" {
                let was = self.slots.close(&key);
                let text = if was { "closed" } else { "no browser was open" };
                return Ok(json!({"message": text}));
            }
            if args.action == "check" {
                // The daemon's own state (the server's diagnostic): starts one, and stops it.
                let slot = self.slots.make(&asked)?;
                self.launch(&slot).await?;
                return Ok(json!({"message": "ready"}));
            }
            let slot = self.slot(&key, &asked, &args)?;
            slot.touch();
            let mut live = slot.live.lock().await;
            let r = self.act(&call.session_id, &slot, &mut live, &args).await;
            slot.touch();
            let r = match (r, live.as_ref()) {
                // It died under us: say why, and start afresh next time.
                (Err(_), Some(l)) if l.chromium.cdp.closed.is_cancelled() => {
                    Err(if l.chromium.out_of_memory() {
                        "the page used too much memory: the browser was closed".to_string()
                    } else {
                        "the browser stopped: open the page again".to_string()
                    })
                }
                (r, _) => r,
            };
            let gone = live
                .as_ref()
                .is_none_or(|l| l.chromium.cdp.closed.is_cancelled());
            if gone {
                *live = None;
                self.slots.forget(&key, &slot);
            }
            r
        };
        let r = tokio::select! {
            r = run => r,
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

    /// The browser of this conversation, or a place for one.
    fn slot(&self, key: &str, asked: &Asked<'_>, args: &Args) -> Result<Arc<Slot>, String> {
        if self.program.is_none() {
            return Err(NO_BROWSER.into());
        }
        if let Some(s) = self.slots.current(key, asked)? {
            return Ok(s);
        }
        if args.action != "open" {
            return Err("no page is open: open one first (action \"open\", with its url)".into());
        }
        let idle = Duration::from_secs(args.idle_s.unwrap_or(600).clamp(30, 3600));
        self.slots.add(key, asked, idle)
    }

    async fn act(
        &self,
        session: &str,
        slot: &Slot,
        live: &mut Option<Live>,
        a: &Args,
    ) -> Result<Value, String> {
        if a.action == "open" {
            let url = a.url.as_deref().ok_or("`url` is required")?;
            let url = judge(&slot.proxy, url).await?;
            if live.is_none() {
                *live = Some(self.launch(slot).await?);
            }
            let l = live.as_mut().ok_or("internal error")?;
            l.begin(a);
            l.navigate(&url).await?;
            return l.report(a, None).await;
        }
        let l = live
            .as_mut()
            .ok_or("no page is open: open one first (action \"open\", with its url)")?;
        l.begin(a);
        match a.action.as_str() {
            "read" => {}
            "click" => {
                let who = l.click(a).await?;
                l.settle().await?;
                return l.report(a, Some(who)).await;
            }
            "type" => {
                let who = l.type_text(a).await?;
                if a.submit {
                    l.key("Enter").await?;
                }
                l.settle().await?;
                return l.report(a, Some(who)).await;
            }
            "choose" => {
                let who = l
                    .on_element(
                        a,
                        "choose",
                        json!({"option": a.option.as_deref().ok_or("`option` is required")?}),
                    )
                    .await?["who"]
                    .take();
                l.settle().await?;
                return l.report(a, who.as_str().map(str::to_string)).await;
            }
            "press" => {
                l.same_site(a).await?;
                l.key(a.key.as_deref().ok_or("`key` is required")?).await?;
                l.settle().await?;
            }
            "scroll" => {
                let to = a.to.as_deref().unwrap_or("down");
                if !matches!(to, "up" | "down" | "top" | "bottom") {
                    return Err("`to` is up, down, top or bottom".into());
                }
                l.eval("scroll", json!({"to": to})).await?;
                l.settle().await?;
            }
            "back" => l.back().await?,
            "screenshot" => {
                let png = l.capture(a.full).await?;
                let v = l.eval("snapshot", json!({})).await?;
                let path = self.save(session, png).await?;
                return Ok(json!({"url": v["url"], "title": v["title"], "path": path}));
            }
            _ => return Err("unknown action".into()),
        }
        l.report(a, None).await
    }

    async fn launch(&self, slot: &Slot) -> Result<Live, String> {
        let program = self.program.as_deref().ok_or(NO_BROWSER)?;
        let chromium = launch::start(
            program,
            &self.slots.folders,
            self.slots.cgroups.as_ref(),
            slot.proxy.clone(),
        )?;
        let ready = async {
            let c = &chromium.cdp;
            c.call(None, "Target.setDiscoverTargets", json!({"discover": true}))
                .await?;
            c.call(
                None,
                "Browser.setDownloadBehavior",
                json!({"behavior": "deny"}),
            )
            .await?;
            let t = c
                .call(None, "Target.createTarget", json!({"url": "about:blank"}))
                .await?;
            Ok::<String, String>(t["targetId"].as_str().unwrap_or("").to_string())
        };
        let target = match tokio::time::timeout(START_TIMEOUT, ready).await {
            Ok(Ok(t)) => t,
            _ => {
                // What it wrote before dying may still be on its way.
                tokio::time::sleep(Duration::from_millis(100)).await;
                return Err(chromium.start_error());
            }
        };
        let l = Live {
            chromium,
            read: None,
        };
        l.attach(&target).await?;
        Ok(l)
    }

    async fn save(&self, session: &str, png: Vec<u8>) -> Result<String, String> {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let path = format!("browser/page-{secs}.png");
        let (root, session, rel) = (self.root.clone(), session.to_string(), path.clone());
        tokio::task::spawn_blocking(move || {
            root.workspace(&session)
                .and_then(|w| w.write_atomic(&rel, &png, &Stop::none()))
        })
        .await
        .map_err(|_| "internal error".to_string())?
        .map_err(|e| format!("the screenshot could not be saved: {e}"))?;
        Ok(path)
    }
}

/// An address the model gave: http(s), and a host the proxy would let through (the refusal then
/// says why, where the page would only fail to load).
async fn judge(proxy: &Proxy, url: &str) -> Result<String, String> {
    let u = url::Url::parse(url.trim()).map_err(|_| "this is not a valid URL".to_string())?;
    if !matches!(u.scheme(), "http" | "https") {
        return Err("refused: only http and https pages can be opened".into());
    }
    if !u.username().is_empty() || u.password().is_some() {
        return Err("refused: no user name or password in a URL".into());
    }
    let host = u.host_str().ok_or("this is not a valid URL")?;
    let port = u.port_or_known_default().unwrap_or(443);
    proxy
        .authorize(host, port)
        .await
        .map_err(|r| format!("refused: {}", r.text()))?;
    Ok(u.to_string())
}

/// Keys the model may press: `(key, code, virtual key code, text)`.
fn key_of(name: &str) -> Option<(&'static str, &'static str, u32, &'static str)> {
    Some(match name.to_ascii_lowercase().as_str() {
        "enter" => ("Enter", "Enter", 13, "\r"),
        "tab" => ("Tab", "Tab", 9, ""),
        "escape" | "esc" => ("Escape", "Escape", 27, ""),
        "backspace" => ("Backspace", "Backspace", 8, ""),
        "delete" => ("Delete", "Delete", 46, ""),
        "space" => (" ", "Space", 32, " "),
        "arrowup" | "up" => ("ArrowUp", "ArrowUp", 38, ""),
        "arrowdown" | "down" => ("ArrowDown", "ArrowDown", 40, ""),
        "arrowleft" | "left" => ("ArrowLeft", "ArrowLeft", 37, ""),
        "arrowright" | "right" => ("ArrowRight", "ArrowRight", 39, ""),
        "pageup" => ("PageUp", "PageUp", 33, ""),
        "pagedown" => ("PageDown", "PageDown", 34, ""),
        "home" => ("Home", "Home", 36, ""),
        "end" => ("End", "End", 35, ""),
        _ => return None,
    })
}

impl Live {
    fn begin(&self, a: &Args) {
        let mut s = lock(&self.chromium.cdp.state);
        s.dialogs.clear();
        s.accept = a.accept;
    }

    /// The current page: (target, protocol session, document).
    fn page(&self) -> Result<(String, String, u64), String> {
        let mut s = lock(&self.chromium.cdp.state);
        let t = s
            .current()
            .ok_or("the page closed itself: open another one")?;
        if t.crashed {
            return Err("the page crashed: open it again".into());
        }
        Ok((t.target.clone(), t.session.clone(), t.document))
    }

    async fn send(&self, method: &str, params: Value) -> Result<Value, String> {
        let (_, session, _) = self.page()?;
        self.chromium.cdp.call(Some(&session), method, params).await
    }

    async fn attach(&self, target: &str) -> Result<(), String> {
        let c = &self.chromium.cdp;
        let r = c
            .call(
                None,
                "Target.attachToTarget",
                json!({"targetId": target, "flatten": true}),
            )
            .await?;
        let session = r["sessionId"].as_str().ok_or("internal error")?.to_string();
        let old = {
            let mut s = lock(&c.state);
            s.opened.retain(|t| t != target);
            s.tabs.push(Tab {
                target: target.to_string(),
                session: session.clone(),
                ..Tab::default()
            });
            (s.tabs.len() > TABS_MAX).then(|| s.tabs.remove(0).target)
        };
        for (m, p) in [
            ("Page.enable", json!({})),
            ("Network.enable", json!({})),
            ("Inspector.enable", json!({})),
            (
                "Page.setInterceptFileChooserDialog",
                json!({"enabled": true}),
            ),
            (
                "Emulation.setDeviceMetricsOverride",
                json!({"width": VIEW.0, "height": VIEW.1, "deviceScaleFactor": 1, "mobile": false}),
            ),
        ] {
            c.call(Some(&session), m, p).await?;
        }
        if let Some(t) = old {
            let _ = c
                .call(None, "Target.closeTarget", json!({"targetId": t}))
                .await;
        }
        Ok(())
    }

    /// Runs one operation of `page.js` in the isolated world of the current document.
    async fn eval(&self, op: &str, arg: Value) -> Result<Value, String> {
        let expression = format!("{}({}, {arg})", PAGE_JS.trim_end(), json!(op));
        for again in [true, false] {
            let (target, session, _) = self.page()?;
            let known = lock(&self.chromium.cdp.state)
                .current()
                .and_then(|t| t.world);
            let world = match known {
                Some(w) => w,
                None => {
                    let r = self
                        .chromium
                        .cdp
                        .call(
                            Some(&session),
                            "Page.createIsolatedWorld",
                            json!({"frameId": target, "worldName": "neo"}),
                        )
                        .await?;
                    let w = r["executionContextId"].as_i64().ok_or("internal error")?;
                    if let Some(t) = lock(&self.chromium.cdp.state).current() {
                        t.world = Some(w);
                    }
                    w
                }
            };
            let r = self
                .chromium
                .cdp
                .call(
                    Some(&session),
                    "Runtime.evaluate",
                    json!({"expression": expression, "contextId": world, "returnByValue": true,
                           "timeout": 10_000}),
                )
                .await;
            match r {
                Ok(mut r) if r["exceptionDetails"].is_null() => {
                    return Ok(r["result"]["value"].take())
                }
                Ok(r) => {
                    let m = r["exceptionDetails"]["exception"]["description"]
                        .as_str()
                        .unwrap_or("the page could not be read");
                    return Err(m.lines().next().unwrap_or("").chars().take(200).collect());
                }
                // The document changed between the two commands.
                Err(e) if again && !self.chromium.cdp.closed.is_cancelled() => {
                    let _ = e;
                    if let Some(t) = lock(&self.chromium.cdp.state).current() {
                        t.world = None;
                    }
                }
                Err(e) => return Err(e),
            }
        }
        Err("the page could not be read".into())
    }

    async fn navigate(&self, url: &str) -> Result<(), String> {
        if let Some(t) = lock(&self.chromium.cdp.state).current() {
            t.status = None;
        }
        let r = self.send("Page.navigate", json!({"url": url})).await?;
        if let Some(e) = r["errorText"].as_str() {
            return Err(match e {
                "net::ERR_ABORTED" => {
                    "this address is a file to download, not a page: use web_fetch".into()
                }
                "net::ERR_TUNNEL_CONNECTION_FAILED" => {
                    "the page could not be reached (refused or unreachable, possibly after a \
                     redirect)"
                        .into()
                }
                e => format!("the page could not be opened ({e})"),
            });
        }
        self.settle().await
    }

    async fn back(&self) -> Result<(), String> {
        let h = self.send("Page.getNavigationHistory", json!({})).await?;
        let at = h["currentIndex"].as_u64().unwrap_or(0) as usize;
        let before = at.checked_sub(1).map(|i| &h["entries"][i]);
        match before {
            Some(e) if e["url"] != "about:blank" => {
                self.send("Page.navigateToHistoryEntry", json!({"entryId": e["id"]}))
                    .await?;
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            _ => {
                // A window a page opened: back is the page that opened it.
                let (target, _, _) = self.page()?;
                {
                    let mut s = lock(&self.chromium.cdp.state);
                    if s.tabs.len() < 2 {
                        return Err("there is no previous page".into());
                    }
                    s.tabs.pop();
                }
                self.chromium
                    .cdp
                    .call(None, "Target.closeTarget", json!({"targetId": target}))
                    .await?;
            }
        }
        self.settle().await
    }

    /// Waits for the page to be loaded and quiet, within limits; follows a window it opened.
    async fn settle(&self) -> Result<(), String> {
        tokio::time::sleep(Duration::from_millis(150)).await;
        let start = Instant::now();
        let mut quiet = Instant::now();
        let mut loaded: Option<Instant> = None;
        loop {
            let opened = lock(&self.chromium.cdp.state).opened.pop();
            if let Some(t) = opened {
                self.attach(&t).await?;
                loaded = None;
                quiet = Instant::now();
            }
            let (loading, busy) = {
                let mut s = lock(&self.chromium.cdp.state);
                let t = s
                    .current()
                    .ok_or("the page closed itself: open another one")?;
                (t.loading, !t.requests.is_empty())
            };
            if self.chromium.cdp.closed.is_cancelled() {
                return Err("the browser stopped".into());
            }
            if loading || busy {
                quiet = Instant::now();
            }
            if loading {
                loaded = None;
            } else if loaded.is_none() {
                // A window that was opened a moment ago may not have said it is loading.
                if self.eval("where", json!({})).await?["ready"] == true {
                    loaded = Some(Instant::now());
                }
            }
            let done =
                loaded.is_some_and(|l| quiet.elapsed() >= QUIET_FOR || l.elapsed() >= QUIET_MAX);
            if done || start.elapsed() >= LOAD_MAX {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// The page is still on the site the person was shown.
    async fn same_site(&self, a: &Args) -> Result<(), String> {
        let now = self.eval("where", json!({})).await?;
        if a.on_site.is_none() || a.on_site.as_deref() != now["host"].as_str() {
            return Err(
                "the page is not on the site it was on any more: read it again (action \
                        \"read\")"
                    .into(),
            );
        }
        Ok(())
    }

    /// An operation on the element the model named, if it is still the one it read about.
    async fn on_element(&self, a: &Args, op: &str, mut arg: Value) -> Result<Value, String> {
        let r = a.element_ref.ok_or("`ref` is required")?;
        self.same_site(a).await?;
        let (target, _, document) = self.page()?;
        if self.read.as_ref() != Some(&(target, document)) {
            return Err(CHANGED.into());
        }
        arg["ref"] = json!(r);
        arg["element"] = json!(a.element);
        let v = self.eval(op, arg).await?;
        match v["error"].as_str() {
            Some("gone") => Err(CHANGED.into()),
            Some(e) => Err(e.to_string()),
            None => Ok(v),
        }
    }

    async fn click(&self, a: &Args) -> Result<String, String> {
        let p = self.on_element(a, "point", json!({})).await?;
        for (kind, buttons) in [("mouseMoved", 0), ("mousePressed", 1), ("mouseReleased", 0)] {
            self.send(
                "Input.dispatchMouseEvent",
                json!({"type": kind, "x": p["x"], "y": p["y"], "buttons": buttons,
                       "button": if kind == "mouseMoved" { "none" } else { "left" },
                       "clickCount": if kind == "mouseMoved" { 0 } else { 1 }}),
            )
            .await?;
        }
        Ok(p["who"].as_str().unwrap_or("").to_string())
    }

    async fn type_text(&self, a: &Args) -> Result<String, String> {
        let text = a.text.as_deref().ok_or("`text` is required")?;
        if text.len() > TYPE_MAX {
            return Err(format!("`text` is too long ({TYPE_MAX} bytes at most)"));
        }
        let v = self
            .on_element(a, "focus", json!({"append": a.append, "text": text}))
            .await?;
        if v["done"] != true {
            if text.is_empty() {
                self.key("Delete").await?;
            } else {
                self.send("Input.insertText", json!({"text": text})).await?;
            }
        }
        Ok(v["who"].as_str().unwrap_or("").to_string())
    }

    async fn key(&self, name: &str) -> Result<(), String> {
        let (key, code, vk, text) =
            key_of(name).ok_or_else(|| format!("`key` is one of {}", KEYS.join(", ")))?;
        for kind in ["keyDown", "keyUp"] {
            let mut p = json!({"type": kind, "key": key, "code": code,
                               "windowsVirtualKeyCode": vk, "nativeVirtualKeyCode": vk});
            if kind == "keyDown" && !text.is_empty() {
                p["text"] = json!(text);
            }
            self.send("Input.dispatchKeyEvent", p).await?;
        }
        Ok(())
    }

    async fn capture(&self, full: bool) -> Result<Vec<u8>, String> {
        let mut p = json!({"format": "png"});
        if full {
            let m = self.send("Page.getLayoutMetrics", json!({})).await?;
            let h = m["cssContentSize"]["height"].as_f64().unwrap_or(0.0);
            p["captureBeyondViewport"] = json!(true);
            p["clip"] = json!({"x": 0, "y": 0, "width": VIEW.0, "scale": 1,
                               "height": h.clamp(f64::from(VIEW.1), FULL_MAX)});
        }
        let r = self.send("Page.captureScreenshot", p).await?;
        base64::engine::general_purpose::STANDARD
            .decode(r["data"].as_str().unwrap_or(""))
            .ok()
            .filter(|b| !b.is_empty())
            .ok_or_else(|| "the screenshot is empty".into())
    }

    /// What the page shows now, and what happened on the way.
    async fn report(&mut self, a: &Args, who: Option<String>) -> Result<Value, String> {
        let mut v = self.eval("snapshot", json!({})).await?;
        let (target, _, document) = self.page()?;
        self.read = Some((target, document));
        let all = v["text"].as_str().unwrap_or("").to_string();
        let total = all.chars().count();
        let max = a.max_chars.unwrap_or(20_000).clamp(1000, CHARS_MAX);
        let from = a.offset.unwrap_or(0).min(total);
        let text: String = all.chars().skip(from).take(max).collect();
        let end = from + text.chars().count();
        v["text"] = json!(text);
        v["from"] = json!(from);
        v["end"] = json!(end);
        v["total"] = json!(total);
        let mut s = lock(&self.chromium.cdp.state);
        v["dialogs"] = json!(s.dialogs);
        v["windows"] = json!(s.tabs.len());
        if let Some(t) = s.current() {
            v["status"] = json!(t.status);
            v["loading"] = json!(t.loading);
        }
        if let Some(w) = who {
            v["element"] = json!(w);
        }
        Ok(v)
    }
}
