//! Search by meaning in the documents (`semantic`, off by default), in addition to the search by words.
//!
//! The tools daemon has the documents and no network; this module has the model and the vectors. For a search:
//!
//! 1. the daemon lists the documents this session may search in this folder. Only their vectors are looked at: the
//!    rights are applied before anything is ranked;
//! 2. the question goes to the model, and the closest passages of these documents are given to the daemon (`near`),
//!    which merges them with its own ranking by words.
//!
//! Whatever goes wrong (no answer, too slow, another model, not indexed yet), the words answer and the result says so.
//!
//! The index is made in the background, folder by folder, with the rights of the session that searched there. One row
//! per document: a stop loses at most one document. Each pass follows the documents that changed and drops those that
//! are gone.
//!
//! What an administrator keeps out ([`rules`]) is taken off the listing, the one place both the searches and the index
//! go through: nothing of it is read for the model, sent, or compared. It is still found by its words, which stay here.

mod rules;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::sync::{mpsc, Notify};
use tokio_util::sync::CancellationToken;

use neo_store::config::{Config, PROVIDER_KIND_OPENAI};
use neo_store::semantic_config::SemanticSettings;
use neo_store::{SemanticDoc, SemanticFolder, Spent, Store, StoreError};
use neo_tools::client::{ToolClient, WorkspaceRoute};
use neo_tools::daemon::workspace::FsError;
use neo_tools::wire::Limits;

use rules::Rules;

/// Bytes of one answer of the daemon.
const ROOM: usize = 256 * 1024;
/// Passages in one request to the model, and the bytes of their texts.
const BATCH: usize = 32;
const BATCH_BYTES: usize = 32 * 1024;
/// A request of the index waits longer than a search does.
const INDEX_TIMEOUT: Duration = Duration::from_secs(120);
/// Between two passes, when nothing asks for one.
const PERIOD: Duration = Duration::from_secs(10 * 60);
/// After a failure of the model, searches do not wait for it during this time.
const REST: Duration = Duration::from_secs(30);
/// Bytes of an answer of the model.
const ANSWER_MAX: usize = 32 * 1024 * 1024;
/// Passages given to the daemon for one search.
const NEAR: usize = 30;
/// Documents whose vectors are in memory at the same time during a search.
const AT_ONCE: usize = 50;
/// What searches the folders of the machine for a project: no conversation, and no workspace of its own.
const MACHINE: &str = "fs-host";

static CALLS: AtomicU64 = AtomicU64::new(0);

/// The documents, as `session` sees them.
#[async_trait::async_trait]
pub trait Documents: Send + Sync {
    async fn ask(&self, session: &str, args: Value) -> Result<Value, String>;

    /// The workspace `session` searches in. `None`: unknown.
    async fn workspace(&self, session: &str) -> Option<WorkspaceRoute>;
}

#[async_trait::async_trait]
impl Documents for ToolClient {
    async fn ask(&self, session: &str, args: Value) -> Result<Value, String> {
        let limits = Limits {
            timeout_s: 60,
            max_output: ROOM,
        };
        let id = format!("semantic-{}", CALLS.fetch_add(1, Ordering::Relaxed));
        let (tx, _rx) = mpsc::channel(1);
        let out = self
            .exec(session, &id, "search_files", args, limits, tx)
            .await
            .map_err(|e| e.to_string())?;
        serde_json::from_str(&out.content).map_err(|_| "unreadable answer".to_owned())
    }

    async fn workspace(&self, session: &str) -> Option<WorkspaceRoute> {
        self.route_of(session).await.ok()
    }
}

/// A document of a listing.
struct Listed {
    name: String,
    identity: String,
    place: String,
}

/// The documents of a folder, once the rules have been applied.
#[derive(Default)]
struct Listing {
    kept: Vec<Listed>,
    /// Never read for the model.
    left_out: Vec<Listed>,
    /// Places of `left_out` the index must hold nothing of, whoever searches there.
    forbidden: Vec<String>,
}

/// Where the text goes.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    url: String,
    host: String,
    local: bool,
}

/// What the last pass came to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Last {
    /// Documents still without vectors.
    waiting: u64,
    budget: bool,
    problem: Option<String>,
    /// Documents kept out for where they are.
    left_out: u64,
}

#[derive(Default)]
struct State {
    last: Last,
    down_until: Option<Instant>,
    working: bool,
    /// End of the last pass, seconds.
    looked_at: Option<i64>,
}

pub struct Semantic {
    settings: SemanticSettings,
    rules: Arc<Rules>,
    signature: String,
    config: Arc<Config>,
    home: PathBuf,
    store: Store,
    documents: Arc<dyn Documents>,
    redact: neo_core::redact::RedactFn,
    http: reqwest::Client,
    state: Mutex<State>,
    wake: Notify,
    /// Held to write vectors. The number changes when the index is erased: what was being read then is not written.
    erased: tokio::sync::Mutex<u64>,
}

/// Where the model of `settings` is, allowed or not.
fn place(config: &Config, settings: &SemanticSettings) -> Result<Target, String> {
    let provider = config
        .effective_providers()
        .remove(&settings.provider)
        .ok_or("semantic.provider is not a declared provider")?;
    if provider.kind != PROVIDER_KIND_OPENAI {
        return Err("semantic.provider must be of the kind openai-compatible".into());
    }
    let base = provider.base_url.trim_end_matches('/');
    let url = reqwest::Url::parse(base).map_err(|_| "the provider has no valid address")?;
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let local = bare == "localhost"
        || bare
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    Ok(Target {
        url: format!("{base}/embeddings"),
        host,
        local,
    })
}

/// Where `settings` sends the text, or why it sends nothing. There is no other model to fall back on.
fn target(config: &Config, settings: &SemanticSettings) -> Result<Target, String> {
    let t = place(config, settings)?;
    let host = &t.host;
    if !t.local && settings.local_only {
        return Err(format!(
            "{host} is not this machine, and semantic.local_only allows no other"
        ));
    }
    if !t.local && !settings.send_to.trim().eq_ignore_ascii_case(host) {
        return Err(format!(
            "the text of the documents would go to {host}: semantic.send_to must name it"
        ));
    }
    Ok(t)
}

/// What is kept out, as an administrator wrote it.
fn scope(settings: &SemanticSettings) -> Value {
    json!({
        "local_only": settings.local_only,
        "exclude": settings.exclude,
        "exclude_workspaces": settings.exclude_workspaces,
        "exclude_marked": settings.exclude_marked,
    })
}

/// What the `semantic` of `config` would do once running: which model, where the text would go, what is kept out.
/// Nothing is called.
pub fn outlook(config: &Config) -> Value {
    let settings = &config.semantic;
    let place = place(config, settings).ok();
    json!({
        "enabled": settings.enabled,
        "provider": settings.provider,
        "model": settings.model,
        "host": place.as_ref().map(|t| &t.host),
        "local": place.as_ref().map(|t| t.local),
        "problem": target(config, settings).err(),
        "scope": scope(settings),
    })
}

/// A vector brought to length 1, then to signed bytes: a quarter of the room, and the same order.
fn small(v: &[f32]) -> Vec<u8> {
    let norm = v
        .iter()
        .map(|x| x * x)
        .sum::<f32>()
        .sqrt()
        .max(f32::MIN_POSITIVE);
    v.iter()
        .map(|x| ((x / norm) * 127.0).round().clamp(-127.0, 127.0) as i8 as u8)
        .collect()
}

/// How close two vectors are, from -1 to 1.
fn closeness(query: &[i8], passage: &[u8]) -> f32 {
    let dot: i32 = query
        .iter()
        .zip(passage)
        .map(|(a, b)| i32::from(*a) * i32::from(*b as i8))
        .sum();
    dot as f32 / (127.0 * 127.0)
}

/// The passages worth giving, best first. Models put everything between, say, 0.7 and 0.9, each its own way: what
/// counts is to stand out from the other passages, not a fixed closeness.
fn stand_out(mut all: Vec<(f32, u64)>) -> Vec<u64> {
    let n = all.len() as f32;
    let mean = all.iter().map(|x| x.0).sum::<f32>() / n.max(1.0);
    let spread = (all.iter().map(|x| (x.0 - mean).powi(2)).sum::<f32>() / n.max(1.0)).sqrt();
    all.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let best = all.first().map_or(0.0, |x| x.0);
    // Few passages: nothing to compare with, the order alone.
    let floor = if n < 20.0 {
        f32::MIN
    } else {
        (mean + 1.5 * spread).max(best - 3.0 * spread)
    };
    let mut seen = HashSet::new();
    all.retain(|x| x.0 >= floor && seen.insert(x.1));
    all.truncate(NEAR);
    all.into_iter().map(|x| x.1).collect()
}

impl Semantic {
    /// `None` while `semantic.enabled` is false.
    pub fn new(
        config: Arc<Config>,
        home: PathBuf,
        store: Store,
        documents: Arc<dyn Documents>,
        redact: neo_core::redact::RedactFn,
    ) -> Option<Arc<Self>> {
        let settings = config.semantic.clone();
        settings.enabled.then(|| {
            // The key never follows a redirection.
            let http =
                neo_core::outbound::client_builder().redirect(reqwest::redirect::Policy::none());
            // What is said to stay on this machine does not go through the proxy of the environment.
            let http = match target(&config, &settings) {
                Ok(t) if t.local => http.no_proxy(),
                _ => http,
            };
            let http = http.build().unwrap_or_default();
            Arc::new(Self {
                signature: settings.signature(),
                rules: Arc::new(Rules::new(&settings)),
                settings,
                config,
                home,
                store,
                documents,
                redact,
                http,
                state: Mutex::default(),
                wake: Notify::new(),
                erased: tokio::sync::Mutex::default(),
            })
        })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The vectors of `texts`, in their order. `profile` pays.
    async fn vectors(
        &self,
        texts: Vec<String>,
        timeout: Duration,
        profile: &str,
    ) -> Result<Vec<Vec<f32>>, String> {
        let target = target(&self.config, &self.settings)?;
        let key = self
            .config
            .provider_bearer(&self.home, &self.settings.provider)
            .await
            .map_err(|_| "the provider gives no key")?;
        let extras = self
            .config
            .provider_extras(&self.home, &self.settings.provider)
            .ok_or("a secret of the provider is missing")?;
        let texts: Vec<String> = texts.iter().map(|t| (self.redact)(t)).collect();
        let count = texts.len();
        let guess: usize = texts.iter().map(|t| t.len() / 4 + 1).sum();
        let mut ask = self
            .http
            .post(&target.url)
            .timeout(timeout)
            .query(&extras.query)
            .headers(neo_tools::extra_headers(&extras.headers))
            .header("Content-Type", "application/json")
            .body(
                json!({"model": self.settings.model, "input": texts, "encoding_format": "float"})
                    .to_string(),
            );
        if let Some(k) = key.filter(|k| !k.trim().is_empty()) {
            ask = ask.bearer_auth(k);
        }
        // The text of an error could hold what was sent: only its kind is told.
        let lost = |e: reqwest::Error| match e.is_timeout() {
            true => format!("{} did not answer in time", target.host),
            false => format!("{} cannot be reached", target.host),
        };
        let mut answer = ask.send().await.map_err(lost)?;
        let status = answer.status();
        if !status.is_success() {
            return Err(format!("{} answered HTTP {}", target.host, status.as_u16()));
        }
        let mut body = Vec::new();
        while let Some(part) = answer.chunk().await.map_err(lost)? {
            if body.len() + part.len() > ANSWER_MAX {
                return Err(format!("{} answered too much", target.host));
            }
            body.extend_from_slice(&part);
        }
        let unreadable = || format!("{} answered something else than vectors", target.host);
        let v: Value = serde_json::from_slice(&body).map_err(|_| unreadable())?;
        let mut out: Vec<Vec<f32>> = vec![Vec::new(); count];
        for (i, row) in v["data"].as_array().into_iter().flatten().enumerate() {
            let at = row["index"].as_u64().map_or(i, |n| n as usize);
            let numbers = row["embedding"].as_array().into_iter().flatten();
            let numbers: Option<Vec<f32>> = numbers.map(|n| n.as_f64().map(|n| n as f32)).collect();
            *out.get_mut(at).ok_or_else(unreadable)? = numbers.ok_or_else(unreadable)?;
        }
        let dims = out.first().map_or(0, Vec::len);
        let good = |x: &Vec<f32>| x.len() == dims && x.iter().all(|n| n.is_finite());
        if dims == 0 || dims > 8192 || !out.iter().all(good) {
            return Err(unreadable());
        }
        let tokens = v["usage"]["total_tokens"].as_u64().filter(|n| *n > 0);
        let tokens = tokens.unwrap_or(guess as u64);
        let spent = Spent {
            input: tokens,
            // Dollars for a million tokens are thousands of nano-dollars for one.
            cost_nusd: (tokens as f64 * self.settings.usd_per_million * 1000.0).round() as u64,
            ..Spent::default()
        };
        let name = self.settings.ledger_name();
        // A spending that is not recorded must not lose the vectors that were paid.
        let _ = self.store.ledger_add(profile, &name, spent).await;
        Ok(out)
    }

    async fn list(&self, session: &str, search: &Value) -> Result<Listing, String> {
        let mut args = json!({"target": "documents", "pattern": "", "index": "list"});
        for k in ["path", "file_glob", "hroots"] {
            if let Some(v) = search.get(k) {
                args[k] = v.clone();
            }
        }
        // The folders of the machine do not belong to the workspace of a session: they go by their own name.
        let (known, closed) = match self.rules.by_workspace() && session != MACHINE {
            true => {
                let route = self.documents.workspace(session).await;
                let closed = self.rules.keeps_out_workspace(route.as_ref());
                (route.is_some(), closed)
            }
            false => (true, false),
        };
        let mut out = Listing::default();
        loop {
            let got = self.documents.ask(session, args.clone()).await?;
            for row in got["documents"].as_array().into_iter().flatten() {
                if let [Some(name), Some(identity), Some(place)] =
                    [0, 1, 2].map(|i| row[i].as_str().map(str::to_owned))
                {
                    let by_path = self.rules.keeps_out(&name);
                    // A folder of the machine may be searched from elsewhere too.
                    if by_path || (closed && known && !name.starts_with('@')) {
                        out.forbidden.push(place.clone());
                    }
                    let to = match by_path || closed {
                        true => &mut out.left_out,
                        false => &mut out.kept,
                    };
                    to.push(Listed {
                        name,
                        identity,
                        place,
                    });
                }
            }
            match got["next"].as_u64() {
                Some(n) if n > args["offset"].as_u64().unwrap_or(0) => args["offset"] = n.into(),
                _ => return Ok(out),
            }
        }
    }

    async fn profile_of(&self, session: &str) -> String {
        let id = neo_store::SessionId(session.to_owned());
        let found = self.store.get_session(&id).await.ok().map(|s| s.profile);
        found.unwrap_or_else(|| neo_store::profile::DEFAULT_PROFILE.to_owned())
    }

    /// The passages closest to the question among the documents this session may search, and what to say about it.
    async fn closest(
        &self,
        session: &str,
        args: &Value,
    ) -> Result<(Vec<u64>, Option<String>), String> {
        let question = args["pattern"].as_str().unwrap_or_default().trim();
        if question.is_empty() {
            return Ok((Vec::new(), None));
        }
        target(&self.config, &self.settings)?;
        if self.state().down_until.is_some_and(|t| t > Instant::now()) {
            return Err("its model did not answer a moment ago".into());
        }
        let asked = vec![format!("{}{question}", self.settings.query_prefix)];
        let wait = Duration::from_millis(self.settings.timeout_ms);
        let profile = self.profile_of(session).await;
        let unlisted = |_| "the documents could not be listed".to_owned();
        let (listed, vector) = if self.rules.by_place() {
            // Where everything is kept out, the question itself does not leave.
            let listed = self.list(session, args).await.map_err(unlisted)?;
            if listed.kept.is_empty() {
                self.used(session, args).await;
                let out = listed.left_out.len();
                return Ok((Vec::new(), told(0, 0, out)));
            }
            (Ok(listed), self.vectors(asked, wait, &profile).await)
        } else {
            tokio::join!(
                self.list(session, args),
                self.vectors(asked, wait, &profile)
            )
        };
        self.state().down_until = vector.is_err().then(|| Instant::now() + REST);
        let Listing {
            kept: listed,
            left_out,
            ..
        } = listed.map_err(unlisted)?;
        let vector = small(&vector?[0]);
        let vector: Vec<i8> = vector.into_iter().map(|b| b as i8).collect();
        let mut all: Vec<(f32, u64)> = Vec::new();
        let (mut with, mut other, mut out) = (0, false, left_out.len());
        for some in listed.chunks(AT_ONCE) {
            let ids = some.iter().map(|d| d.identity.clone()).collect();
            let docs = self
                .store
                .semantic_docs(&self.signature, &self.rules.stamp, ids);
            for d in docs
                .await
                .map_err(|_| "its index could not be read".to_owned())?
            {
                if d.marked {
                    (with, out) = (with + 1, out + 1);
                    continue;
                }
                if d.dims != vector.len() && !d.ids.is_empty() {
                    other = true;
                    continue;
                }
                with += 1;
                let ids = d.ids.chunks_exact(8).map(id_of);
                let vectors = d.vectors.chunks_exact(d.dims);
                all.extend(ids.zip(vectors).map(|(id, v)| (closeness(&vector, v), id)));
            }
        }
        let missing = listed.len().saturating_sub(with);
        self.used(session, args).await;
        if other {
            self.another_model().await;
        }
        if missing > 0 {
            self.wake.notify_one();
        }
        Ok((stand_out(all), told(missing, listed.len(), out)))
    }

    /// The index follows the folder of this search from now on.
    async fn used(&self, session: &str, args: &Value) {
        let folder = SemanticFolder {
            session: session.to_owned(),
            path: args["path"].as_str().unwrap_or(".").to_owned(),
            grants: args.get("hroots").map(Value::to_string),
        };
        let _ = self.store.semantic_folder_used(folder).await;
    }

    /// Another model answers under the same name: nothing of the former one can be compared.
    async fn another_model(&self) {
        let _ = self.store.semantic_clear(Some("")).await;
    }

    /// Follows the folders until the server stops.
    pub async fn run(self: Arc<Self>, shutdown: CancellationToken) {
        let _ = self.store.semantic_clear(Some(&self.signature)).await;
        loop {
            tokio::select! {
                () = shutdown.cancelled() => return,
                () = self.pass() => {}
            }
            tokio::select! {
                () = shutdown.cancelled() => return,
                () = self.wake.notified() => {}
                () = tokio::time::sleep(PERIOD) => {}
            }
        }
    }

    /// Looks at every folder once: vectors for what is new, none for what is gone.
    pub async fn pass(&self) {
        self.state().working = true;
        let last = self.pass_inner().await.unwrap_or_else(|e| Last {
            problem: Some(e.to_string()),
            ..Last::default()
        });
        let mut s = self.state();
        s.working = false;
        s.looked_at = Some(crate::app::now_secs());
        s.last = last;
    }

    async fn pass_inner(&self) -> Result<Last, StoreError> {
        let mut last = Last::default();
        let epoch = *self.erased.lock().await;
        let pass = self.store.semantic_pass().await?;
        let mut everywhere = true;
        let mut done: HashSet<String> = HashSet::new();
        let mut left_out: HashSet<String> = HashSet::new();
        for f in self.store.semantic_folders().await? {
            let (session, path) = (f.session, f.path);
            let id = neo_store::SessionId(session.clone());
            if !crate::methods::is_internal(&session)
                && matches!(
                    self.store.get_session(&id).await,
                    Err(StoreError::NotFound(_))
                )
            {
                self.store.semantic_folder_gone(&session, &path).await?;
                continue;
            }
            let mut folder = json!({"path": path});
            if let Some(g) = f.grants.and_then(|g| serde_json::from_str(&g).ok()) {
                folder["hroots"] = g;
            }
            let listed = match self.list(&session, &folder).await {
                Ok(l) => l,
                Err(why) if self.is_gone(&session, &folder, &why).await => {
                    self.store.semantic_folder_gone(&session, &path).await?;
                    continue;
                }
                Err(_) => {
                    // The folder may only be out of reach for now: its vectors stay.
                    everywhere = false;
                    continue;
                }
            };
            self.store.semantic_forget(listed.forbidden).await?;
            left_out.extend(listed.left_out.into_iter().map(|d| d.identity));
            let listed = listed.kept;
            let ids = listed.iter().map(|d| d.identity.clone()).collect();
            let known = self
                .store
                .semantic_known(&self.signature, &self.rules.stamp, ids, pass)
                .await?;
            let profile = self.profile_of(&session).await;
            for d in listed {
                if known.contains(&d.identity) || !done.insert(d.identity.clone()) {
                    continue;
                }
                last.waiting += 1;
                if last.problem.is_some() || last.budget || self.store.semantic_paused().await? {
                    continue;
                }
                let mark = Mark { pass, epoch };
                match self.index(&session, &folder, &d, &profile, mark).await {
                    Ok(true) => last.waiting -= 1,
                    Ok(false) => {}
                    Err(Stop::Budget) => last.budget = true,
                    Err(Stop::Model(why)) => last.problem = Some(why),
                }
            }
        }
        if everywhere {
            self.store.semantic_sweep(pass).await?;
        }
        last.left_out = left_out.len() as u64;
        Ok(last)
    }

    /// Whether a folder that could not be listed for `why` is no longer there, though what holds it answers.
    async fn is_gone(&self, session: &str, folder: &Value, why: &str) -> bool {
        let path = folder["path"].as_str().unwrap_or(".");
        let top = match path.starts_with('@') {
            true => path.split('/').next().unwrap_or(path),
            false => ".",
        };
        if top == path || !why.contains(&FsError::NotFound.to_string()) {
            return false;
        }
        let mut above = folder.clone();
        above["path"] = top.into();
        self.list(session, &above).await.is_ok()
    }

    /// The vectors of one document. `false`: not this time (still being read, just gone).
    async fn index(
        &self,
        session: &str,
        folder: &Value,
        d: &Listed,
        profile: &str,
        mark: Mark,
    ) -> Result<bool, Stop> {
        let mut passages: Vec<(u64, String)> = Vec::new();
        let mut args = folder.clone();
        args["target"] = "documents".into();
        args["pattern"] = "".into();
        args["index"] = "texts".into();
        args["document"] = d.name.as_str().into();
        loop {
            let Ok(got) = self.documents.ask(session, args.clone()).await else {
                return Ok(false);
            };
            if got["late"] == true || got["identity"] != d.identity.as_str() {
                return Ok(false);
            }
            for row in got["passages"].as_array().into_iter().flatten() {
                let id = row[0]
                    .as_str()
                    .and_then(|s| u64::from_str_radix(s, 16).ok());
                if let (Some(id), Some(text)) = (id, row[1].as_str()) {
                    passages.push((id, text.to_owned()));
                }
            }
            match got["next"].as_u64() {
                Some(n) if n > args["offset"].as_u64().unwrap_or(0) => args["offset"] = n.into(),
                _ => break,
            }
        }
        let rules = self.rules.clone();
        let looked = tokio::task::spawn_blocking(move || {
            let marked = rules.marked(passages.iter().map(|p| p.1.as_str()));
            (marked, passages)
        });
        let Ok((marked, passages)) = looked.await else {
            return Ok(false);
        };
        if marked {
            let nothing = SemanticDoc {
                identity: d.identity.clone(),
                dims: 1,
                ids: Vec::new(),
                vectors: Vec::new(),
                marked: true,
            };
            return Ok(self.keep(&d.place, nothing, mark).await);
        }
        // What did not change in the document keeps its vector.
        let former = self.store.semantic_at(&self.signature, &d.place).await;
        let mut have: HashMap<u64, Vec<u8>> = HashMap::new();
        let mut dims = 0;
        if let Some(f) = former.ok().flatten().filter(|f| !f.ids.is_empty()) {
            dims = f.dims;
            let vectors = f.vectors.chunks_exact(f.dims.max(1)).map(<[u8]>::to_vec);
            have.extend(f.ids.chunks_exact(8).map(id_of).zip(vectors));
        }
        let mut new: Vec<&(u64, String)> = Vec::new();
        let mut asked: HashSet<u64> = HashSet::new();
        new.extend(
            passages
                .iter()
                .filter(|p| !have.contains_key(&p.0) && asked.insert(p.0)),
        );
        let mut rest = new.as_slice();
        while !rest.is_empty() {
            if *self.erased.lock().await != mark.epoch {
                return Ok(false);
            }
            let name = self.settings.ledger_name();
            let max = self.settings.max_tokens_per_day;
            let used = self.store.ledger_tokens_today(&name).await.unwrap_or(0);
            if max > 0 && used >= max {
                return Err(Stop::Budget);
            }
            let mut bytes = 0;
            let fits = rest.iter().take(BATCH).take_while(|p| {
                bytes += p.1.len();
                bytes <= BATCH_BYTES
            });
            let (now, later) = rest.split_at(fits.count().max(1));
            rest = later;
            let prefix = &self.settings.document_prefix;
            let texts = now.iter().map(|p| format!("{prefix}{}", p.1)).collect();
            let got = self.vectors(texts, INDEX_TIMEOUT, profile).await;
            let got = got.map_err(Stop::Model)?;
            if dims != got[0].len() {
                if dims != 0 {
                    self.another_model().await;
                    return Ok(false);
                }
                dims = got[0].len();
            }
            have.extend(now.iter().map(|p| p.0).zip(got.iter().map(|v| small(v))));
        }
        let doc = SemanticDoc {
            identity: d.identity.clone(),
            // A document without text has a row too: it is not read again at each pass.
            dims: dims.max(1),
            ids: passages.iter().flat_map(|p| p.0.to_be_bytes()).collect(),
            vectors: passages
                .iter()
                .flat_map(|p| have[&p.0].iter().copied())
                .collect(),
            marked: false,
        };
        Ok(self.keep(&d.place, doc, mark).await)
    }

    /// Writes a document in the index, unless it was erased since `mark`.
    async fn keep(&self, place: &str, doc: SemanticDoc, mark: Mark) -> bool {
        let erased = self.erased.lock().await;
        *erased == mark.epoch
            && self
                .store
                .semantic_put(&self.signature, &self.rules.stamp, place, doc, mark.pass)
                .await
                .is_ok()
    }

    /// Drops every vector and every folder, and pauses the index: it is made again, once resumed, from the next searches.
    pub async fn erase(&self) -> Result<(), StoreError> {
        let mut erased = self.erased.lock().await;
        self.store.semantic_pause(true).await?;
        *erased += 1;
        self.store.semantic_clear(None).await?;
        drop(erased);
        let mut s = self.state();
        (s.last.waiting, s.last.left_out) = (0, 0);
        Ok(())
    }

    /// For who may read the folder `path` through `session`: where its text goes, and how much of it is indexed.
    pub async fn folder(&self, session: &str, path: &str) -> Result<Value, StoreError> {
        let target = target(&self.config, &self.settings);
        let mut v = json!({
            "enabled": true,
            "model": self.settings.model,
            "host": target.as_ref().ok().map(|t| &t.host),
            "local": target.as_ref().ok().map(|t| t.local),
            "paused": self.store.semantic_paused().await?,
        });
        let Ok(listed) = self.list(session, &json!({"path": path})).await else {
            return Ok(v);
        };
        let (kept, out) = (listed.kept.len(), listed.left_out.len());
        let ids = listed.kept.into_iter().map(|d| d.identity).collect();
        let count = self
            .store
            .semantic_count(&self.signature, &self.rules.stamp, ids);
        let (indexed, marked) = count.await?;
        v["documents"] = (kept + out).into();
        v["indexed"] = indexed.into();
        v["left_out"] = (out as u64 + marked).into();
        Ok(v)
    }

    pub async fn pause(&self, paused: bool) -> Result<(), StoreError> {
        self.store.semantic_pause(paused).await?;
        if !paused {
            self.wake.notify_one();
        }
        Ok(())
    }

    /// What the settings show.
    pub async fn status(&self) -> Result<Value, StoreError> {
        let rules = &self.rules.stamp;
        let totals = self.store.semantic_totals(&self.signature, rules).await?;
        let name = self.settings.ledger_name();
        let target = target(&self.config, &self.settings);
        let (last, working, looked_at) = {
            let s = self.state();
            (s.last.clone(), s.working, s.looked_at)
        };
        let problem = target.as_ref().err().cloned().or(last.problem);
        let target = target.ok();
        Ok(json!({
            "enabled": true,
            "provider": self.settings.provider,
            "model": self.settings.model,
            "host": target.as_ref().map(|t| &t.host),
            "local": target.as_ref().map(|t| t.local),
            "paused": self.store.semantic_paused().await?,
            "working": working,
            "documents": totals.documents,
            "passages": totals.passages,
            "bytes": totals.bytes,
            "waiting": last.waiting,
            "left_out": last.left_out + totals.marked,
            "looked_at": looked_at,
            "scope": scope(&self.settings),
            "budget_reached": last.budget,
            "tokens_today": self.store.ledger_tokens_today(&name).await?,
            "max_tokens_per_day": self.settings.max_tokens_per_day,
            "problem": problem,
        }))
    }
}

/// The pass a document is read in, and the index it is for.
#[derive(Clone, Copy)]
struct Mark {
    pass: i64,
    epoch: u64,
}

/// What a search says of the documents it did not compare: counts, never a name.
fn told(missing: usize, of: usize, out: usize) -> Option<String> {
    let missing = (missing > 0).then(|| {
        format!("by words only for {missing} of {of} documents: not indexed by meaning yet")
    });
    let out = (out > 0).then(|| {
        let s = if out == 1 { "" } else { "s" };
        format!("by words only for {out} document{s} the administrator keeps out of the search by meaning")
    });
    let all: Vec<String> = missing.into_iter().chain(out).collect();
    (!all.is_empty()).then(|| all.join("; "))
}

/// Why the index stops until the next pass.
enum Stop {
    Budget,
    Model(String),
}

fn id_of(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0, |id, b| (id << 8) | u64::from(*b))
}

#[async_trait::async_trait]
impl neo_tools::proxy::ByMeaning for Semantic {
    async fn rank(&self, session_id: &str, args: &mut Value) -> Option<String> {
        match self.closest(session_id, args).await {
            Ok((near, said)) => {
                let near: Vec<String> = near.iter().map(|id| format!("{id:016x}")).collect();
                args["near"] = json!(near);
                said
            }
            Err(why) => Some(format!(
                "by words only: the search by meaning was not used, {why}"
            )),
        }
    }
}
