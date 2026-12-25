//! The control channel of one Chromium: the DevTools protocol on a pair of pipes
//! (`--remote-debugging-pipe`), never on a port another process could reach.
//!
//! Messages are JSON objects separated by a zero byte. One task reads them: an answer goes to the
//! call that waits for it, an event updates [`State`] (which page is current, is it loading, which
//! dialogs opened). Nothing here is offered to the model: it only ever names the actions of
//! [`super`].

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

/// Longest message accepted (a screenshot in base64 is the largest).
const MESSAGE_MAX: usize = 64 * 1024 * 1024;
/// How long one command may take.
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
/// Pages kept open: a page that opens more loses its oldest ones.
pub const TABS_MAX: usize = 6;
/// Dialogs remembered between two actions.
const DIALOGS_MAX: usize = 5;

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One page (a tab, or a window a page opened).
#[derive(Debug, Default)]
pub struct Tab {
    pub target: String,
    /// The protocol session attached to it.
    pub session: String,
    pub loading: bool,
    pub requests: HashSet<String>,
    /// Goes up with every document of the main frame: element numbers belong to one document.
    pub document: u64,
    /// The isolated world of the current document.
    pub world: Option<i64>,
    /// HTTP status of the current document.
    pub status: Option<i64>,
    pub crashed: bool,
}

#[derive(Debug, Default)]
pub struct State {
    /// The last one is the current page.
    pub tabs: Vec<Tab>,
    /// Windows opened by a page, not attached yet.
    pub opened: Vec<String>,
    /// What the dialogs of the page said, since the last action.
    pub dialogs: Vec<String>,
    /// Answer "OK" to a confirmation (asked by the action under way).
    pub accept: bool,
}

impl State {
    fn by_session(&mut self, session: &str) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.session == session)
    }

    pub fn current(&mut self) -> Option<&mut Tab> {
        self.tabs.last_mut()
    }
}

pub struct Cdp {
    out: mpsc::UnboundedSender<Vec<u8>>,
    pending: Pending,
    next: Arc<AtomicU64>,
    pub state: Arc<Mutex<State>>,
    /// The browser is gone.
    pub closed: CancellationToken,
}

fn frame(id: u64, session: Option<&str>, method: &str, params: Value) -> Vec<u8> {
    let mut m = json!({"id": id, "method": method, "params": params});
    if let Some(s) = session {
        m["sessionId"] = json!(s);
    }
    let mut v = m.to_string().into_bytes();
    v.push(0);
    v
}

impl Cdp {
    pub fn start(
        mut to: impl AsyncWrite + Unpin + Send + 'static,
        mut from: impl AsyncRead + Unpin + Send + 'static,
    ) -> Cdp {
        let (out, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let pending: Pending = Arc::default();
        let state: Arc<Mutex<State>> = Arc::default();
        let closed = CancellationToken::new();
        let next = Arc::new(AtomicU64::new(1));
        let gone = closed.clone();
        tokio::spawn(async move {
            loop {
                let m = tokio::select! {
                    m = rx.recv() => m,
                    _ = gone.cancelled() => None,
                };
                let Some(m) = m else { return };
                if to.write_all(&m).await.is_err() || to.flush().await.is_err() {
                    return;
                }
            }
        });
        let (p, s, c, o, n) = (
            pending.clone(),
            state.clone(),
            closed.clone(),
            // Weak: the reader must not keep the writer alive once the browser is dropped.
            out.downgrade(),
            next.clone(),
        );
        tokio::spawn(async move {
            let mut buf: Vec<u8> = Vec::new();
            let mut chunk = vec![0u8; 64 * 1024];
            'read: loop {
                let got = tokio::select! {
                    r = from.read(&mut chunk) => r,
                    _ = c.cancelled() => break,
                };
                let got = match got {
                    Ok(n) if n > 0 => n,
                    _ => break,
                };
                let mut rest = &chunk[..got];
                while let Some(end) = rest.iter().position(|b| *b == 0) {
                    buf.extend_from_slice(&rest[..end]);
                    rest = &rest[end + 1..];
                    if let Ok(v) = serde_json::from_slice::<Value>(&buf) {
                        if let Some((session, method, params)) = receive(v, &p, &s) {
                            let id = n.fetch_add(1, Ordering::Relaxed);
                            if let Some(o) = o.upgrade() {
                                let _ = o.send(frame(id, Some(&session), method, params));
                            }
                        }
                    }
                    buf.clear();
                }
                if buf.len() + rest.len() > MESSAGE_MAX {
                    break 'read;
                }
                buf.extend_from_slice(rest);
            }
            c.cancel();
            // Whoever waits for an answer will not get one.
            lock(&p).clear();
        });
        Cdp {
            out,
            pending,
            next,
            state,
            closed,
        }
    }

    pub async fn call(
        &self,
        session: Option<&str>,
        method: &str,
        params: Value,
    ) -> Result<Value, String> {
        const GONE: &str = "the browser stopped";
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        lock(&self.pending).insert(id, tx);
        if self.closed.is_cancelled() || self.out.send(frame(id, session, method, params)).is_err()
        {
            lock(&self.pending).remove(&id);
            return Err(GONE.to_string());
        }
        match tokio::time::timeout(COMMAND_TIMEOUT, rx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Err(GONE.to_string()),
            Err(_) => {
                lock(&self.pending).remove(&id);
                Err("the page does not answer".to_string())
            }
        }
    }
}

impl Drop for Cdp {
    fn drop(&mut self) {
        self.closed.cancel();
    }
}

/// Handles one message; `Some` is a command to send at once (the answer to a dialog, which blocks
/// the page until it comes).
fn receive(
    mut v: Value,
    pending: &Pending,
    state: &Mutex<State>,
) -> Option<(String, &'static str, Value)> {
    if let Some(id) = v.get("id").and_then(Value::as_u64) {
        let tx = lock(pending).remove(&id)?;
        let r = match v.get("error") {
            Some(e) => Err(e["message"]
                .as_str()
                .unwrap_or("the browser refused a command")
                .to_string()),
            None => Ok(v["result"].take()),
        };
        let _ = tx.send(r);
        return None;
    }
    let session = v["sessionId"].as_str().unwrap_or("").to_string();
    let method = v["method"].as_str().unwrap_or("").to_string();
    let p = v["params"].take();
    let text = |k: &str| p[k].as_str().unwrap_or("").to_string();
    let mut s = lock(state);
    match method.as_str() {
        "Target.targetCreated" => {
            let info = &p["targetInfo"];
            let opener = info["openerId"].as_str().unwrap_or("");
            if info["type"] == "page" && s.tabs.iter().any(|t| t.target == opener) {
                if let Some(id) = info["targetId"].as_str() {
                    s.opened.push(id.to_string());
                }
            }
        }
        "Target.targetDestroyed" => {
            let id = text("targetId");
            s.tabs.retain(|t| t.target != id);
            s.opened.retain(|t| *t != id);
        }
        "Page.frameStartedLoading" => {
            if let Some(t) = s.by_session(&session) {
                if t.target == text("frameId") {
                    t.loading = true;
                }
            }
        }
        "Page.frameStoppedLoading" => {
            if let Some(t) = s.by_session(&session) {
                if t.target == text("frameId") {
                    t.loading = false;
                }
            }
        }
        "Page.frameNavigated" if p["frame"]["parentId"].is_null() => {
            if let Some(t) = s.by_session(&session) {
                t.document += 1;
                t.world = None;
                t.crashed = false;
                t.requests.clear();
            }
        }
        "Network.requestWillBeSent" => {
            if let Some(t) = s.by_session(&session) {
                // The document of a frame may end in another process, which does not tell this one.
                if p["type"] != "Document" || t.target == text("frameId") {
                    t.requests.insert(text("requestId"));
                }
            }
        }
        "Network.responseReceived" => {
            if let Some(t) = s.by_session(&session) {
                if p["type"] == "Document" && t.target == text("frameId") {
                    t.status = p["response"]["status"].as_i64();
                }
            }
        }
        "Network.loadingFinished" | "Network.loadingFailed" => {
            if let Some(t) = s.by_session(&session) {
                t.requests.remove(&text("requestId"));
            }
        }
        "Inspector.targetCrashed" => {
            if let Some(t) = s.by_session(&session) {
                t.crashed = true;
                t.loading = false;
            }
        }
        "Page.javascriptDialogOpening" => {
            let kind = text("type");
            // A message only waits to be read. A question is refused unless the action, which the
            // person approved with it, said to accept it.
            let accept = matches!(kind.as_str(), "alert" | "beforeunload") || s.accept;
            if s.dialogs.len() < DIALOGS_MAX && kind != "beforeunload" {
                let said: String = text("message").chars().take(300).collect();
                let answer = match (kind.as_str(), accept) {
                    ("alert", _) => "",
                    (_, true) => " (answered: OK)",
                    (_, false) => " (answered: Cancel)",
                };
                s.dialogs.push(format!("{kind}: {said}{answer}"));
            }
            return Some((
                session,
                "Page.handleJavaScriptDialog",
                json!({"accept": accept}),
            ));
        }
        _ => {}
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> Mutex<State> {
        Mutex::new(State {
            tabs: vec![Tab {
                target: "T".into(),
                session: "S".into(),
                ..Tab::default()
            }],
            ..State::default()
        })
    }

    fn event(s: &Mutex<State>, method: &str, params: Value) -> Option<Value> {
        let v = json!({"method": method, "sessionId": "S", "params": params});
        receive(v, &Pending::default(), s).map(|(_, _, p)| p)
    }

    #[test]
    fn a_question_is_refused_unless_the_action_accepts_it() {
        let s = state();
        let ask = json!({"type": "confirm", "message": "Delete?"});
        let m = "Page.javascriptDialogOpening";
        assert_eq!(event(&s, m, ask.clone()).unwrap()["accept"], false);
        lock(&s).accept = true;
        assert_eq!(event(&s, m, ask).unwrap()["accept"], true);
        lock(&s).accept = false;
        let told = json!({"type": "alert", "message": "Saved"});
        assert_eq!(event(&s, m, told).unwrap()["accept"], true);
        assert_eq!(
            lock(&s).dialogs,
            [
                "confirm: Delete? (answered: Cancel)",
                "confirm: Delete? (answered: OK)",
                "alert: Saved"
            ]
        );
    }

    #[test]
    fn only_a_window_opened_by_a_followed_page_is_followed() {
        let s = state();
        let m = "Target.targetCreated";
        let made = |id: &str, kind: &str, opener: &str| json!({"targetInfo": {"targetId": id, "type": kind, "openerId": opener}});
        event(&s, m, made("A", "page", "T"));
        event(&s, m, made("B", "page", "other"));
        event(&s, m, made("C", "worker", "T"));
        assert_eq!(lock(&s).opened, ["A"]);
        event(&s, "Target.targetDestroyed", json!({"targetId": "A"}));
        event(&s, "Target.targetDestroyed", json!({"targetId": "T"}));
        assert!(lock(&s).opened.is_empty() && lock(&s).tabs.is_empty());
    }

    #[test]
    fn a_new_document_forgets_the_world_of_the_previous_one() {
        let s = state();
        lock(&s).current().unwrap().world = Some(7);
        let m = "Page.frameNavigated";
        event(&s, m, json!({"frame": {"id": "sub", "parentId": "T"}}));
        assert_eq!(lock(&s).current().unwrap().world, Some(7));
        event(&s, m, json!({"frame": {"id": "T"}}));
        let mut g = lock(&s);
        let t = g.current().unwrap();
        assert_eq!((t.world, t.document), (None, 1));
    }
}
