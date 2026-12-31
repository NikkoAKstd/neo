//! A Microsoft to test against: the token of the app, the keys, and the Bot Connector with one team made for tests.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::State;
use axum::http::{Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use http_body_util::BodyExt;
use serde_json::{json, Value};

use crate::microsoft::public_key;

pub const APP: &str = "11111111-2222-3333-4444-555555555555";
pub const TENANT: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
pub const PERSON: &str = "99999999-0000-0000-0000-000000000001";
pub const TEAM: &str = "19:team@thread.tacv2";
pub const CHANNEL: &str = "19:channel@thread.tacv2";
pub const SECRET: &str = "hush";
/// The conversation of the person with the app.
pub const PRIVATE: &str = "a:person";
const BEARER: &str = "Bearer connector";

#[derive(Default)]
struct Inside {
    /// Activity id to its conversation.
    activities: BTreeMap<String, String>,
    conversations: Vec<String>,
    count: usize,
    /// What is in the OneDrive of the person.
    drive: Vec<Vec<u8>>,
}

#[derive(Clone)]
pub struct Double {
    pub base: String,
    inside: Arc<Mutex<Inside>>,
}

/// What Teams refuses in an activity.
fn bad(v: &Value, private: bool) -> bool {
    // The cards of the files only exist in a private chat.
    let file = |x: &Value| {
        let c = &x["content"];
        let named = x["name"].as_str().is_some_and(|n| !n.is_empty());
        let ok = match x["contentType"].as_str() {
            Some("application/vnd.microsoft.teams.card.file.consent") => {
                c["sizeInBytes"].as_u64().is_some_and(|n| n > 0) && c["acceptContext"].is_object()
            }
            Some("application/vnd.microsoft.teams.card.file.info") => {
                x["contentUrl"].is_string() && c["uniqueId"].is_string()
            }
            _ => false,
        };
        private && named && ok
    };
    let card = |c: &Value| {
        c["type"] == "AdaptiveCard"
            && matches!(c["version"].as_str(), Some("1.2" | "1.3" | "1.4" | "1.5"))
            && c["body"].is_array()
            && c["refresh"]["userIds"]
                .as_array()
                .is_none_or(|u| (1..=60).contains(&u.len()))
    };
    v.to_string().len() > 80_000
        || match v["type"].as_str() {
            Some("typing") => false,
            Some("message") => match v["attachments"].as_array() {
                Some(a) => a.iter().any(|x| {
                    let adaptive = x["contentType"] == "application/vnd.microsoft.card.adaptive";
                    !(file(x) || adaptive && card(&x["content"]))
                }),
                None => v["text"].as_str().is_none_or(str::is_empty),
            },
            _ => true,
        }
}

fn no(status: u16, code: &str) -> (u16, Value) {
    (status, json!({"error": {"code": code, "message": code}}))
}

impl Double {
    pub async fn start() -> Double {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let d = Double {
            base: format!("http://{}", listener.local_addr().unwrap()),
            inside: Arc::default(),
        };
        let app = Router::new().fallback(called).with_state(d.clone());
        tokio::spawn(async move { axum::serve(listener, app).await });
        d
    }

    /// What is left in the conversations.
    pub fn left(&self) -> usize {
        self.inside.lock().unwrap().activities.len()
    }

    /// The last file put in the OneDrive of the person.
    pub fn given(&self) -> Option<Vec<u8>> {
        self.inside.lock().unwrap().drive.last().cloned()
    }

    /// OneDrive: the address holds its own right, and a token of something else is refused.
    fn drive(&self, put: bool, auth: bool, range: &str, body: &[u8]) -> Response {
        if auth {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        if !put {
            return "The total is 42.".into_response();
        }
        if body.is_empty() || range != format!("bytes 0-{}/{}", body.len() - 1, body.len()) {
            return StatusCode::BAD_REQUEST.into_response();
        }
        self.inside.lock().unwrap().drive.push(body.to_vec());
        StatusCode::CREATED.into_response()
    }

    fn connector(&self, method: &str, path: &str, v: &Value) -> (u16, Value) {
        let mut g = self.inside.lock().unwrap();
        g.count += 1;
        let id = format!("17000000{:05}", g.count);
        let parts: Vec<&str> = path.split('/').collect();
        match (method, parts.as_slice()) {
            ("GET", ["v3", "teams", team]) if *team == TEAM => {
                (200, json!({"id": TEAM, "name": "neo test"}))
            }
            ("GET", ["v3", "conversations", c, "pagedmembers"]) if *c == CHANNEL => (
                200,
                json!({"members": [{"id": "29:person", "aadObjectId": PERSON, "name": "Test Person"}]}),
            ),
            ("POST", ["v3", "conversations"]) => {
                if v["isGroup"] != true
                    || v["channelData"]["channel"]["id"] != CHANNEL
                    || bad(&v["activity"], false)
                {
                    return no(400, "BadSyntax");
                }
                let c = format!("{CHANNEL};messageid={id}");
                g.conversations.push(c.clone());
                g.activities.insert(id.clone(), c.clone());
                (201, json!({"id": c, "activityId": id}))
            }
            (m, ["v3", "conversations", c, "activities", rest @ ..]) => {
                if *c != PRIVATE && !g.conversations.iter().any(|x| x == c) {
                    return no(404, "ConversationNotFound");
                }
                match (m, rest) {
                    ("POST" | "PUT", _) if bad(v, *c == PRIVATE) => no(400, "BadSyntax"),
                    ("POST", []) => {
                        if v["type"] != "typing" {
                            g.activities.insert(id.clone(), (*c).to_owned());
                        }
                        (201, json!({"id": id}))
                    }
                    ("PUT", [a]) if g.activities.contains_key(*a) => (200, json!({"id": a})),
                    ("DELETE", [a]) if g.activities.remove(*a).is_some() => (200, Value::Null),
                    _ => no(404, "ActivityNotFoundInConversation"),
                }
            }
            _ => no(404, "NotFound"),
        }
    }
}

async fn called(State(d): State<Double>, req: Request<Body>) -> Response {
    let (method, path) = (req.method().to_string(), req.uri().path().to_owned());
    let auth = req
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let range = req.headers().get("content-range");
    let range = range
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let body = req.into_body().collect().await.unwrap().to_bytes();
    if path.starts_with("/drive/") {
        return d.drive(method == "PUT", auth.is_some(), &range, &body);
    }
    if path == "/keys" {
        return Json(json!({"keys": [public_key("published", "msteams")]})).into_response();
    }
    if path == format!("/login/{TENANT}/oauth2/v2.0/token") {
        let form: BTreeMap<String, String> =
            url::form_urlencoded::parse(&body).into_owned().collect();
        let is = |k: &str, v: &str| form.get(k).is_some_and(|x| x == v);
        let ok = is("grant_type", "client_credentials")
            && is("client_id", APP)
            && is("scope", "https://api.botframework.com/.default");
        return match (ok, is("client_secret", SECRET)) {
            (true, true) => {
                Json(json!({"access_token": "connector", "expires_in": 3600})).into_response()
            }
            (true, false) => {
                let v = json!({"error": "invalid_client", "error_codes": [7_000_215], "correlation_id": "corr-1"});
                (StatusCode::UNAUTHORIZED, Json(v)).into_response()
            }
            _ => (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": "invalid_request"})),
            )
                .into_response(),
        };
    }
    let Some(rest) = path.strip_prefix("/service/") else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if auth.as_deref() != Some(BEARER) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let rest = percent_encoding::percent_decode_str(rest)
        .decode_utf8_lossy()
        .into_owned();
    let v = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let (status, v) = d.connector(&method, &rest, &v);
    let id = format!("cv-{}", d.inside.lock().unwrap().count);
    (
        StatusCode::from_u16(status).unwrap(),
        [("ms-cv", id)],
        Json(v),
    )
        .into_response()
}
