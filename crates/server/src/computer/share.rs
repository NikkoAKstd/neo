//! The computers people lend to their own conversations (`neo computer share`): one per login, for as long as the
//! connection it was announced on is open.
//!
//! The server asks by an event, the computer answers by a call. What may be seen and touched there is checked there
//! (`neo_desktop::lend`); here, that only the conversations of the person who lends reach it, one at a time.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use neo_protocol::events::{event_frame, event_params};
use neo_tools::web_search::{clip_bytes, strip_hidden_keep_lines};
use serde_json::{json, Value};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::ws::Emitter;

/// A long wait, a person who has the mouse, a screen that settles.
const ANSWER_MAX: Duration = Duration::from_secs(90);
/// A conversation that has used the computer keeps it for this long.
const KEPT: Duration = Duration::from_secs(300);
/// The picture of a screen, base64 (`neo_desktop::VIEW_MAX`).
const PICTURE_MAX: usize = 1024 * 1024;
const WINDOWS_MAX: usize = 40;

type Answer = Result<Value, String>;

struct Share {
    conn: u64,
    name: String,
    emitter: Emitter,
    waiting: Option<(u64, oneshot::Sender<Answer>)>,
    /// The conversation that uses it, when it last did, and what it saw.
    user: Option<(String, Instant)>,
    look: Value,
}

#[derive(Default)]
struct Table {
    /// By login, in lower case.
    by: HashMap<String, Share>,
    next: u64,
}

#[derive(Default)]
pub struct Shares(Mutex<Table>);

/// The place an action touches, as the conversation saw it last.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct There {
    pub computer: String,
    pub app: String,
}

/// Ends a request that nobody waits for any more: the computer stops what it was doing.
struct Asking<'a> {
    shares: &'a Shares,
    login: String,
    id: u64,
}

impl Drop for Asking<'_> {
    fn drop(&mut self) {
        let mut g = self.shares.lock();
        let Some(s) = g.by.get_mut(&self.login) else {
            return;
        };
        if s.waiting.as_ref().is_some_and(|(id, _)| *id == self.id) {
            s.waiting = None;
            let _ = s
                .emitter
                .emit(frame("computer.stop", json!({"id": self.id})));
        }
    }
}

fn frame(kind: &str, payload: Value) -> String {
    event_frame(event_params(kind, Some("computer"), payload))
}

fn clean(s: &str, max: usize) -> String {
    clip_bytes(&strip_hidden_keep_lines(s).replace(['\n', '\r'], " "), max)
}

/// What a computer answered, kept to what is expected of it.
fn read(mut v: Value) -> Answer {
    let bad = || "the computer gave an unreadable answer".to_string();
    let image = v["image"].as_str().ok_or_else(bad)?;
    let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=');
    if image.is_empty() || image.len() > PICTURE_MAX || !image.bytes().all(plain) {
        return Err(bad());
    }
    let windows: Vec<Value> = v["windows"]
        .as_array()
        .ok_or_else(bad)?
        .iter()
        .take(WINDOWS_MAX)
        .map(|w| {
            let text = |k: &str| clean(w[k].as_str().unwrap_or(""), 200);
            json!({"id": w["id"].as_u64(), "app": text("app"), "title": text("title"), "at": w["at"],
                   "front": w["front"] == true, "refused": w["refused"].is_string()})
        })
        .collect();
    let mut out = json!({"image": v["image"].take(), "windows": windows});
    for k in ["size", "pointer"] {
        out[k] = json!([v[k][0].as_i64(), v[k][1].as_i64()]);
    }
    if let Some(m) = v["message"].as_str() {
        out["message"] = json!(clean(m, 300));
    }
    Ok(out)
}

/// The program at `(x, y)` in what was seen, or the one that gets the keys.
fn app_at(look: &Value, at: Option<(i64, i64)>) -> Option<&Value> {
    let all = look["windows"].as_array()?;
    match at {
        None => all.iter().find(|w| w["front"] == true),
        Some((x, y)) => all.iter().find(|w| {
            let e = |i: usize| w["at"][i].as_i64().unwrap_or(0);
            (e(0)..e(2)).contains(&x) && (e(1)..e(3)).contains(&y)
        }),
    }
}

impl Shares {
    fn lock(&self) -> MutexGuard<'_, Table> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// `login` lends the computer at the other end of `emitter`. What is returned takes it back when dropped.
    pub fn open(
        self: &Arc<Self>,
        login: &str,
        name: &str,
        emitter: Emitter,
    ) -> Result<Lending, String> {
        let login = login.to_lowercase();
        let mut g = self.lock();
        if let Some(s) = g.by.get(&login).filter(|s| !s.emitter.is_closed()) {
            return Err(format!(
                "you already share {:?}: stop it there first (Ctrl-C)",
                s.name
            ));
        }
        let conn = emitter.conn_id();
        let name = clean(name, 60);
        let share = Share {
            conn,
            name: if name.trim().is_empty() {
                "computer".into()
            } else {
                name
            },
            emitter,
            waiting: None,
            user: None,
            look: Value::Null,
        };
        g.by.insert(login.clone(), share);
        Ok(Lending {
            shares: self.clone(),
            login,
            conn,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.lock().by.values().all(|s| s.emitter.is_closed())
    }

    /// The answer of the computer to the request `id`.
    pub fn answer(&self, login: &str, conn: u64, id: u64, answer: Answer) -> bool {
        let mut g = self.lock();
        let Some(s) =
            g.by.get_mut(&login.to_lowercase())
                .filter(|s| s.conn == conn)
        else {
            return false;
        };
        if s.waiting.as_ref().is_none_or(|(n, _)| *n != id) {
            return false;
        }
        s.waiting
            .take()
            .is_some_and(|(_, tx)| tx.send(answer).is_ok())
    }

    /// What `session` would touch: at a point, in a window by its number, or where the keys go. `Err`: why not.
    pub fn there(
        &self,
        session: &str,
        points: &[(i64, i64)],
        window: Option<u64>,
    ) -> Result<There, String> {
        let g = self.lock();
        let s = g
            .by
            .values()
            .find(|s| s.user.as_ref().is_some_and(|(u, _)| u == session) && !s.look.is_null())
            .ok_or("take a screenshot of the person's computer first (action \"screenshot\")")?;
        let w = match window {
            Some(id) => s.look["windows"]
                .as_array()
                .and_then(|a| a.iter().find(|w| w["id"].as_u64() == Some(id)))
                .ok_or("no such window (a screenshot lists them)")?,
            None => app_at(&s.look, points.first().copied()).ok_or(if points.is_empty() {
                "no window gets the keys: click in one first"
            } else {
                "there is no window at this place"
            })?,
        };
        if w["refused"] == true {
            return Err("this window is black in the picture: the person does not lend it".into());
        }
        Ok(There {
            computer: s.name.clone(),
            app: w["app"].as_str().unwrap_or("").to_owned(),
        })
    }

    /// Has the computer of `login` do `order` for `session`.
    pub async fn ask(
        &self,
        login: &str,
        session: &str,
        mut order: Value,
        cancel: &CancellationToken,
    ) -> Answer {
        let login = login.to_lowercase();
        let (tx, rx) = oneshot::channel();
        let id = {
            let mut g = self.lock();
            g.next += 1;
            let id = g.next;
            let there = g.by.get_mut(&login).filter(|s| !s.emitter.is_closed());
            let s = there.ok_or(
                "the person shares no computer now: ask them to run `neo computer share` on theirs, and do not retry \
                 before they say it is done",
            )?;
            let other = |(u, t): &(String, Instant)| u != session && t.elapsed() < KEPT;
            if s.waiting.is_some() || s.user.as_ref().is_some_and(other) {
                return Err(format!(
                    "another conversation of the person is using their computer: it is free again {} s after its last \
                     action. Tell the person, and do not retry before",
                    KEPT.as_secs()
                ));
            }
            if s.user.as_ref().is_none_or(|(u, _)| u != session) {
                s.look = Value::Null;
            }
            s.user = Some((session.to_owned(), Instant::now()));
            order["id"] = json!(id);
            order["conversation"] = json!(session);
            s.emitter
                .emit(frame("computer.request", order))
                .map_err(|_| "the person's computer is not reachable")?;
            s.waiting = Some((id, tx));
            id
        };
        let _asking = Asking {
            shares: self,
            login: login.clone(),
            id,
        };
        let got = tokio::select! {
            _ = cancel.cancelled() => return Err("interrupted".into()),
            got = tokio::time::timeout(ANSWER_MAX, rx) => got,
        };
        let v = match got {
            Err(_) => return Err("the person's computer did not answer in time".into()),
            Ok(Err(_)) => return Err("the person stopped sharing their computer".into()),
            Ok(Ok(Err(m))) => return Err(clip_bytes(&strip_hidden_keep_lines(&m), 600)),
            Ok(Ok(Ok(v))) => read(v)?,
        };
        if let Some(s) = self.lock().by.get_mut(&login) {
            s.user = Some((session.to_owned(), Instant::now()));
            s.look = json!({"windows": v["windows"]});
        }
        Ok(v)
    }
}

/// Held by the connection: dropped with it.
pub struct Lending {
    shares: Arc<Shares>,
    login: String,
    conn: u64,
}

impl Lending {
    pub fn name(&self) -> String {
        self.shares
            .lock()
            .by
            .get(&self.login)
            .map_or_else(String::new, |s| s.name.clone())
    }
}

impl Drop for Lending {
    fn drop(&mut self) {
        let mut g = self.shares.lock();
        if g.by.get(&self.login).is_some_and(|s| s.conn == self.conn) {
            g.by.remove(&self.login);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_kept_to_what_is_expected() {
        let v = json!({"image": "AAAA", "size": [10, 20, 30], "pointer": [1, "x"], "extra": 1,
            "windows": [{"id": 3, "app": "Gedit\u{202e}", "title": "a\nb", "at": [0, 0, 5, 5], "front": true, "z": 1}]});
        let r = read(v).unwrap();
        assert_eq!(r["size"], json!([10, 20]));
        assert_eq!(r["pointer"], json!([1, null]));
        assert_eq!(
            r["windows"][0],
            json!({"id": 3, "app": "Gedit", "title": "a b", "at": [0, 0, 5, 5], "front": true, "refused": false})
        );
        assert!(r.get("extra").is_none());
        for bad in [
            json!({"windows": []}),
            json!({"windows": [], "image": "\"><"}),
            json!({"image": "AAAA"}),
        ] {
            assert!(read(bad).is_err());
        }
    }

    #[test]
    fn a_point_is_in_the_front_most_window() {
        let look = json!({"windows": [
            {"app": "a", "at": [0, 0, 10, 10], "front": true},
            {"app": "b", "at": [5, 5, 50, 50], "front": false},
        ]});
        let app = |at| app_at(&look, at).map(|w| w["app"].clone());
        assert_eq!(app(Some((7, 7))), Some(json!("a")));
        assert_eq!(app(Some((12, 7))), Some(json!("b")));
        assert_eq!(app(Some((60, 7))), None);
        assert_eq!(app(None), Some(json!("a")));
    }
}
