//! Notifications push pour hermex : l'équivalent côté serveur du plugin `hermex-push` de l'upstream
//! (`uzairansaruzi/hermex-push`).
//!
//! À chaque frontière de tour, le serveur poste des événements SCELLÉS à un relais
//! (`POST {relay}/installs/{clé}/notify`) qui les remet au téléphone par APNs :
//! - une bannière (`reply`, `approval`, `clarify`, `turn_error`) dont le texte n'existe qu'en clair sur
//!   le téléphone : le relais ne voit que du chiffré (AES-256-GCM, clé d'aperçu connue du seul
//!   téléphone) et des identifiants HMAC opaques ;
//! - la progression d'une Live Activity (`running`, `waiting`, `done`, `failed`, nom de l'outil sans
//!   arguments), regroupée à une mise à jour courante toutes les cinq secondes.
//!
//! Le relais est choisi par `HERMEX_PUSH_RELAY_URL` (que l'app écrit par `PUT /api/env`) : sans lui,
//! RIEN n'est envoyé et les points d'accroche ne coûtent qu'une lecture mise en cache. https exigé
//! (http seulement vers la boucle locale), redirections refusées.
//!
//! Ne sont poussés que les tours d'une conversation (source `bot`). Un run cron ou Kanban n'a personne
//! derrière un téléphone : seule une panne (`turn_error`) l'est, parce que rien d'autre ne la montre.
//! Un tour interrompu n'envoie rien ; une réponse que l'agent marque silencieuse non plus.

mod keys;
mod payload;
mod privacy;
mod progress;
pub(crate) mod relay;
pub(crate) mod silence;
pub mod web;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use keys::Keys;
use payload::{notify_event, progress_event, NotifyArgs, Preview, ProgressArgs};
use progress::{ProgressCoalescer, Snapshot};
use relay::{allowed_relay_url, notify_url, Job, RelaySender};

pub const RELAY_URL_ENV: &str = "HERMEX_PUSH_RELAY_URL";
pub const PLATFORM_NAME: &str = "hermex";
/// La version du contrat que ce serveur tient (celle de `hermex-push` qu'il imite) : l'app la lit pour
/// savoir s'il faut proposer une mise à jour du plugin.
pub const CONTRACT_VERSION: &str = "0.7.3";
const RELAY_URL_CACHE: Duration = Duration::from_secs(5);
const MAX_TRACKED_SESSIONS: usize = 4096;
/// Longueur d'une ligne de notification sur le téléphone.
const WEB_BODY_CHARS: usize = 160;

/// Ce que le serveur sait de la session d'un tour.
#[derive(Debug, Clone, Default)]
pub struct SessionMeta {
    /// Le profil (le « bot ») de la session.
    pub profile: String,
    /// Le nom que montre la liste des bots de hermex.
    pub bot_name: String,
    /// Un run cron ou Kanban : personne n'attend sur un téléphone.
    pub automation: bool,
    /// Le tour a duré moins de `QUICK_TURN`: on regardait sans doute encore l'écran, pas de Web Push
    /// pour sa réponse (posé à la fin du tour, jamais à l'ouverture).
    pub quick: bool,
    /// Qui peut voir la conversation sur son téléphone (Web Push). Le relais APNs n'a pas cette notion : ses
    /// clés ne se lisent qu'en administrateur, qui voit toutes les conversations.
    pub audience: web::Audience,
}

/// Une carte posée à l'utilisateur.
#[derive(Debug, Clone)]
pub enum Card {
    Approval {
        request_id: String,
        description: String,
        command: String,
    },
    Clarify {
        request_id: String,
        question: String,
    },
}

/// Comment un tour s'est fini.
pub enum Outcome<'a> {
    Completed { user: &'a str, reply: &'a str },
    Failed { reason: &'a str },
    Interrupted,
}

#[derive(Debug)]
pub enum PairingError {
    /// `HERMEX_PUSH_RELAY_URL` n'est pas réglée : un appairage ne livrerait jamais.
    RelayUnset,
    Keys,
}

struct Tracked {
    meta: SessionMeta,
    seq: u64,
    started: Instant,
}

#[derive(Default)]
struct State {
    progress: ProgressCoalescer,
    sessions: HashMap<String, Tracked>,
    seq: u64,
    keys: Option<Keys>,
    relay: Option<(Instant, Option<String>)>,
    flush_at: Option<f64>,
}

pub struct PushService {
    home: PathBuf,
    state: Mutex<State>,
    sender: RelaySender,
    web: Arc<web::WebPush>,
}

/// Un tour plus court ne vaut pas une notification de fin sur le téléphone.
const QUICK_TURN: Duration = Duration::from_secs(10);

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// Le texte de l'étiquette qui suit le nom du bot dans le titre scellé (anglais : le téléphone refait
/// le titre dans sa langue d'après `kind` et `bot_name`).
fn title_label(kind: &str) -> Option<&'static str> {
    match kind {
        "approval" => Some("Approval needed"),
        "clarify" => Some("Question"),
        "turn_error" => Some("Turn failed"),
        _ => None,
    }
}

/// The buttons of a notification. Approving from a locked screen needs the whole request on it, exactly as it
/// will run: cut, on several lines, or with a character that hides or reorders text, it can only be refused
/// there (or opened).
fn web_answers(kind: &str, description: &str, command: &str) -> Vec<&'static str> {
    if kind != "approval" {
        return Vec::new();
    }
    let tricky = |c: char| {
        c.is_control()
            || matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}' | '\u{feff}')
    };
    let whole = |s: &str| web::clip(s, WEB_BODY_CHARS) == s && !s.chars().any(tricky);
    if !command.is_empty() && whole(command) && whole(description) {
        vec!["once", "deny"]
    } else {
        vec!["deny"]
    }
}

impl PushService {
    pub fn new(home: &Path) -> Arc<PushService> {
        Arc::new(PushService {
            home: home.to_path_buf(),
            state: Mutex::new(State::default()),
            sender: RelaySender::default(),
            web: Arc::new(web::WebPush::new(home)),
        })
    }

    #[cfg(test)]
    pub fn with_sender(home: &Path, sender: RelaySender) -> Arc<PushService> {
        Arc::new(PushService {
            home: home.to_path_buf(),
            state: Mutex::new(State::default()),
            sender,
            web: Arc::new(web::WebPush::new(home)),
        })
    }

    /// Le Web Push de la WebUI installée (abonnements, clé VAPID).
    pub fn web(&self) -> &Arc<web::WebPush> {
        &self.web
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Le relais configuré (`HERMEX_PUSH_RELAY_URL`), relu au plus toutes les cinq secondes pour que
    /// le chemin d'un tour ne lise jamais un fichier. Une valeur non sûre vaut « pas de relais ».
    pub fn relay_url(&self) -> Option<String> {
        {
            let st = self.lock();
            if let Some((at, url)) = &st.relay {
                if at.elapsed() < RELAY_URL_CACHE {
                    return url.clone();
                }
            }
        }
        let url = neo_store::secrets::resolve_secret(&self.home, RELAY_URL_ENV)
            .map(|v| v.trim().trim_end_matches('/').to_owned())
            .filter(|v| !v.is_empty() && allowed_relay_url(v));
        self.lock().relay = Some((Instant::now(), url.clone()));
        url
    }

    /// Oublie l'adresse en cache (l'app vient de l'écrire ou de la retirer).
    pub fn relay_changed(&self) {
        self.lock().relay = None;
    }

    fn keys(&self) -> Option<Keys> {
        let mut st = self.lock();
        if st.keys.is_none() {
            st.keys = keys::load_or_create(&self.home).ok();
        }
        st.keys.clone()
    }

    /// `GET /api/plugins/hermex-push/pairing` : les clés et l'adresse du relais.
    pub fn pairing(&self) -> Result<Value, PairingError> {
        let relay = self.relay_url().ok_or(PairingError::RelayUnset)?;
        let k = self.keys().ok_or(PairingError::Keys)?;
        Ok(json!({
            "relay_url": relay,
            "install_key": k.install_key,
            "preview_key": k.preview_key_b64(),
            "platform": PLATFORM_NAME,
            "payload_version": payload::PAYLOAD_VERSION,
            "plugin_version": CONTRACT_VERSION,
        }))
    }

    // -------------------------------------------------------------- envoi

    fn send(&self, event: Value, on_result: Option<relay::OnResult>) -> bool {
        let (Some(relay), Some(k)) = (self.relay_url(), self.keys()) else {
            return false;
        };
        self.sender.enqueue(Job {
            url: notify_url(&relay, &k.install_key),
            event,
            on_result,
        })
    }

    fn meta(&self, session: &str) -> Option<SessionMeta> {
        self.lock().sessions.get(session).map(|t| t.meta.clone())
    }

    fn emit_progress(self: &Arc<Self>, snap: Option<Snapshot>) {
        let Some(snap) = snap else {
            self.arm_flush();
            return;
        };
        let Some(meta) = self.meta(&snap.session_id) else {
            return;
        };
        if meta.automation {
            return; // cron delivery's business
        }
        if self.relay_url().is_none() {
            return; // la progression n'a de sens que pour une Live Activity (relais APNs)
        }
        let Some(k) = self.keys() else { return };
        let Some(event) = progress_event(
            &k,
            ProgressArgs {
                session_id: &snap.session_id,
                source: "bot",
                is_subagent: false,
                status: snap.status,
                tool: snap.tool.as_deref(),
                tool_calls: snap.tool_calls,
                started_at: snap.started_at as u64,
                now: now_secs() as u64,
            },
        ) else {
            return;
        };
        let this = self.clone();
        let session = snap.session_id.clone();
        self.send(
            event,
            Some(Box::new(move |result| {
                this.progress_answered(&session, result)
            })),
        );
    }

    /// La réponse du relais à une progression livrée : `no_activity` = aucun téléphone n'affiche de
    /// Live Activity pour la session, ses mises à jour courantes se taisent ; toute autre réponse
    /// (y compris `accepted` d'un relais plus ancien) garde le rythme normal.
    fn progress_answered(self: &Arc<Self>, session: &str, result: &str) {
        {
            let mut st = self.lock();
            if result == "no_activity" {
                st.progress.unwatched(session, now_secs());
            } else {
                st.progress.watched(session);
            }
        }
        self.arm_flush();
    }

    /// Programme l'envoi de ce qui est retenu pour quand la plus proche attente finit.
    fn arm_flush(self: &Arc<Self>) {
        let delay = {
            let mut st = self.lock();
            let now = now_secs();
            let Some(delay) = st.progress.flush_delay(now) else {
                return;
            };
            if st.flush_at.is_some_and(|at| at <= now + delay) {
                return;
            }
            st.flush_at = Some(now + delay);
            delay
        };
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            self.lock().flush_at = None;
            return;
        };
        let this = self.clone();
        handle.spawn(async move {
            tokio::time::sleep(Duration::from_secs_f64(delay)).await;
            this.flush_progress();
        });
    }

    pub fn flush_progress(self: &Arc<Self>) {
        let due = {
            let mut st = self.lock();
            st.flush_at = None;
            st.progress.due(now_secs())
        };
        for snap in due {
            self.emit_progress(Some(snap));
        }
        self.arm_flush();
    }

    #[allow(clippy::too_many_arguments)]
    fn notify(
        self: &Arc<Self>,
        kind: &str,
        session: &str,
        event_ref: &str,
        subtitle: &str,
        body: &str,
        request_id: &str,
        markdown: bool,
    ) {
        let Some(meta) = self.meta(session) else {
            return;
        };
        self.notify_meta(
            meta, kind, session, event_ref, subtitle, body, request_id, markdown,
        );
    }

    /// A banner outside any running turn: the agent did something on its own (a skill it wrote)
    /// that the user should know. `profile` and `bot_name` come from the conversation.
    pub fn announce(
        self: &Arc<Self>,
        session: &str,
        profile: &str,
        audience: web::Audience,
        body: &str,
    ) {
        let meta = SessionMeta {
            profile: profile.to_owned(),
            bot_name: String::new(),
            automation: false,
            quick: false,
            audience,
        };
        let unique = format!(
            "note-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        );
        self.notify_meta(meta, "reply", session, &unique, "", body, "", true);
    }

    #[allow(clippy::too_many_arguments)]
    fn notify_meta(
        self: &Arc<Self>,
        meta: SessionMeta,
        kind: &str,
        session: &str,
        event_ref: &str,
        subtitle: &str,
        body: &str,
        request_id: &str,
        markdown: bool,
    ) {
        // Automation: only a failed run deserves a banner.
        if meta.automation && kind != "turn_error" {
            return;
        }
        let name = if !meta.bot_name.is_empty() {
            meta.bot_name.clone()
        } else if !meta.profile.is_empty() && meta.profile != "default" {
            meta.profile.clone()
        } else {
            "Neo".to_owned()
        };
        let title = match title_label(kind) {
            Some(label) => format!("{name} \u{b7} {label}"),
            None => name.clone(),
        };
        let title = title.as_str();
        if self.web.active() && !(kind == "reply" && meta.quick) {
            let answers = web_answers(kind, subtitle, body);
            let text = |s: &str| {
                web::clip(
                    &if markdown {
                        payload::plain(s)
                    } else {
                        s.to_owned()
                    },
                    WEB_BODY_CHARS,
                )
            };
            let lines = [text(subtitle), text(body)];
            let body = lines
                .iter()
                .filter(|l| !l.is_empty())
                .cloned()
                .collect::<Vec<_>>()
                .join("\n");
            self.web.send(
                web::Message {
                    answers,
                    request: request_id.to_owned(),
                    title: name.clone(),
                    body,
                    tag: format!("neo-{session}"),
                    session: session.to_owned(),
                    kind: kind.to_owned(),
                },
                &meta.audience,
            );
        }
        if self.relay_url().is_none() {
            return;
        }
        let Some(k) = self.keys() else { return };
        let profile = if meta.profile == "default" {
            ""
        } else {
            &meta.profile
        };
        let preview = Preview {
            title,
            subtitle,
            body,
            profile,
            request_id,
            bot_name: &name,
            markdown,
        }
        .value();
        let Some(event) = notify_event(
            &k,
            NotifyArgs {
                kind,
                session_id: session,
                event_ref,
                source: "bot",
                is_subagent: false,
                preview: Some(preview),
                now: now_secs() as u64,
            },
        ) else {
            return;
        };
        self.send(event, None);
    }

    // -------------------------------------------------------------- points d'accroche

    /// Y a-t-il quelqu'un à prévenir (relais réglé, ou téléphone abonné) ?
    pub fn listening(&self) -> bool {
        self.relay_url().is_some() || self.web.active()
    }

    /// Un tour commence. Sans relais, rien n'est suivi.
    pub fn turn_started(self: &Arc<Self>, session: &str, meta: SessionMeta) {
        if !self.listening() {
            return;
        }
        let snap = {
            let mut st = self.lock();
            st.seq += 1;
            let seq = st.seq;
            st.sessions.insert(
                session.to_owned(),
                Tracked {
                    meta,
                    seq,
                    started: Instant::now(),
                },
            );
            while st.sessions.len() > MAX_TRACKED_SESSIONS {
                let Some(oldest) = st
                    .sessions
                    .iter()
                    .min_by_key(|(_, t)| t.seq)
                    .map(|(k, _)| k.clone())
                else {
                    break;
                };
                st.sessions.remove(&oldest);
            }
            st.progress.turn_started(session, now_secs())
        };
        self.emit_progress(snap);
    }

    pub fn tool_started(self: &Arc<Self>, session: &str, tool: &str) {
        let snap = {
            let mut st = self.lock();
            if !st.sessions.contains_key(session) {
                return;
            }
            st.progress.tool_started(session, tool, now_secs())
        };
        self.emit_progress(snap);
    }

    /// Un outil a fini : si la session attendait une réponse (carte), elle reprend.
    pub fn tool_finished(self: &Arc<Self>, session: &str) {
        let snap = {
            let mut st = self.lock();
            if !st.sessions.contains_key(session) {
                return;
            }
            st.progress.resumed(session, now_secs())
        };
        self.emit_progress(snap);
    }

    /// A message the agent writes to the user's own phone (`send_message` tool, target `push`): a
    /// `reply` banner of the running conversation turn, sealed like every other. `Err` says why
    /// nothing was sent. Only a conversation turn can do it (a scheduled run has nobody to read it).
    pub fn agent_message(self: &Arc<Self>, session: &str, body: &str) -> Result<(), &'static str> {
        if self.relay_url().is_none() {
            return Err("no push relay is configured on this server (HERMEX_PUSH_RELAY_URL)");
        }
        match self.meta(session) {
            None => return Err("no phone is paired with this conversation turn"),
            Some(m) if m.automation => {
                return Err(
                    "a scheduled run cannot message the user: its reply is delivered by its job",
                )
            }
            Some(_) => {}
        }
        if self.keys().is_none() {
            return Err("the phone is not paired yet");
        }
        let unique = format!(
            "msg-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        );
        self.notify("reply", session, &unique, "", body, "", true);
        Ok(())
    }

    /// Une carte attend l'utilisateur : la Live Activity passe à `waiting`, et une bannière part.
    pub fn card(self: &Arc<Self>, session: &str, card: Card) {
        let snap = {
            let mut st = self.lock();
            if !st.sessions.contains_key(session) {
                return;
            }
            st.progress.waiting(session, now_secs())
        };
        self.emit_progress(snap);
        match card {
            // The command is shell, not markdown: flattening `*.md` or `__pycache__` would show a
            // different command than the one waiting for approval.
            Card::Approval {
                request_id,
                description,
                command,
            } => self.notify(
                "approval",
                session,
                &request_id,
                &description,
                &command,
                &request_id,
                false,
            ),
            Card::Clarify {
                request_id,
                question,
            } => self.notify(
                "clarify",
                session,
                &request_id,
                "",
                &question,
                &request_id,
                true,
            ),
        }
    }

    /// Un tour finit : la progression part, puis la bannière de la réponse ou de l'échec.
    pub fn turn_ended(self: &Arc<Self>, session: &str, outcome: Outcome<'_>, event_ref: &str) {
        let (snap, known) = {
            let mut st = self.lock();
            let known = st.sessions.contains_key(session);
            let failed = matches!(outcome, Outcome::Failed { .. });
            (st.progress.turn_ended(session, now_secs(), failed), known)
        };
        if !known {
            return;
        }
        {
            let mut st = self.lock();
            if let Some(t) = st.sessions.get_mut(session) {
                t.meta.quick = t.started.elapsed() < QUICK_TURN;
            }
        }
        self.emit_progress(snap);
        match outcome {
            Outcome::Interrupted => {}
            Outcome::Failed { reason } => {
                let body = if reason.trim().is_empty() {
                    "The agent stopped without finishing."
                } else {
                    reason
                };
                self.notify("turn_error", session, event_ref, "", body, "", true);
            }
            Outcome::Completed { user, reply } => {
                if !silence::is_intentional_silence(reply) {
                    self.notify(
                        "reply",
                        session,
                        event_ref,
                        user,
                        &silence::strip_trailing_marker(reply),
                        "",
                        true,
                    );
                }
            }
        }
        self.lock().sessions.remove(session);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_a_relay_nothing_is_tracked_or_sent() {
        let home = tempfile::tempdir().unwrap();
        let svc = PushService::new(home.path());
        assert!(svc.relay_url().is_none());
        svc.turn_started("s", SessionMeta::default());
        assert!(svc.lock().sessions.is_empty());
        assert!(matches!(svc.pairing(), Err(PairingError::RelayUnset)));
    }

    #[test]
    fn a_request_is_approved_from_the_screen_only_when_all_of_it_shows() {
        let of = |d: &str, c: &str| web_answers("approval", d, c);
        assert_eq!(of("Run a command", "rm -rf build"), ["once", "deny"]);
        let long = "x ".repeat(WEB_BODY_CHARS);
        for (d, c) in [
            ("Run a command", long.as_str()),
            (long.as_str(), "ls"),
            ("Run a command", "ls\nrm -rf /"),
            ("Run a command", "ls  ;  rm"),
            ("Run a command", "ls \u{202e}fr- mr"),
            ("Run a command", ""),
        ] {
            assert_eq!(of(d, c), ["deny"], "{c:?}");
        }
        assert!(web_answers("clarify", "", "Which one?").is_empty());
    }

    #[test]
    fn an_unsafe_relay_address_counts_as_no_relay() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(
            home.path().join(".env"),
            format!("{RELAY_URL_ENV}=http://relay.example.com\n"),
        )
        .unwrap();
        let svc = PushService::new(home.path());
        assert!(
            svc.relay_url().is_none(),
            "plain http to a remote host is refused"
        );
    }

    #[test]
    fn the_pairing_carries_the_keys_the_address_and_the_contract_version() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(
            home.path().join(".env"),
            format!("{RELAY_URL_ENV}=https://relay.example.com\n"),
        )
        .unwrap();
        let svc = PushService::new(home.path());
        let p = svc.pairing().unwrap();
        assert_eq!(p["relay_url"], "https://relay.example.com");
        assert_eq!(p["platform"], "hermex");
        assert_eq!(p["payload_version"], 1);
        assert_eq!(p["plugin_version"], CONTRACT_VERSION);
        assert_eq!(p["install_key"].as_str().unwrap().len(), 64);
        let key = base64::Engine::decode(
            &base64::engine::general_purpose::STANDARD,
            p["preview_key"].as_str().unwrap(),
        )
        .unwrap();
        assert_eq!(key.len(), 32);
        // Stable: asking again gives the same keys.
        assert_eq!(svc.pairing().unwrap()["install_key"], p["install_key"]);
    }

    /// Un service de push de pacotille sur la boucle locale : il compte les requêtes reçues.
    async fn counting_push_service() -> (String, Arc<std::sync::atomic::AtomicUsize>) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/push", l.local_addr().unwrap());
        let n = Arc::new(AtomicUsize::new(0));
        let hits = n.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = l.accept().await else {
                    return;
                };
                let hits = hits.clone();
                tokio::spawn(async move {
                    let mut b = [0u8; 8192];
                    let _ = s.read(&mut b).await;
                    hits.fetch_add(1, Ordering::SeqCst);
                    let _ = s
                        .write_all(b"HTTP/1.1 201 Created\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
                        .await;
                });
            }
        });
        (url, n)
    }

    #[tokio::test]
    async fn a_phone_is_notified_of_a_card_but_not_of_a_quick_reply() {
        use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
        use base64::Engine;
        use std::sync::atomic::Ordering;
        let home = tempfile::tempdir().unwrap();
        let svc = PushService::new(home.path());
        let (url, hits) = counting_push_service().await;
        // No relay is set: only the Web Push subscriber can be reached.
        assert!(svc.relay_url().is_none());
        let rng = ring::rand::SystemRandom::new();
        let k = ring::agreement::EphemeralPrivateKey::generate(&ring::agreement::ECDH_P256, &rng)
            .unwrap();
        svc.web()
            .subscribe(
                &url,
                &B64.encode(k.compute_public_key().unwrap().as_ref()),
                &B64.encode([3u8; 16]),
                "en",
                "ann",
            )
            .unwrap();
        let meta = SessionMeta {
            profile: "default".into(),
            bot_name: "Neo".into(),
            automation: false,
            quick: false,
            audience: web::Audience::Everyone,
        };
        svc.turn_started("s1", meta.clone());
        assert_eq!(
            svc.lock().sessions.len(),
            1,
            "a Web Push subscriber is enough to track a turn"
        );
        svc.card(
            "s1",
            Card::Approval {
                request_id: "r1".into(),
                description: "Run a command".into(),
                command: "ls -la".into(),
            },
        );
        for _ in 0..50 {
            if hits.load(Ordering::SeqCst) >= 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "the approval reaches the phone"
        );
        // The turn ends within seconds: the reply is not worth a notification.
        svc.turn_ended(
            "s1",
            Outcome::Completed {
                user: "hi",
                reply: "hello",
            },
            "t1",
        );
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        // A failure always is.
        svc.turn_started("s2", meta);
        svc.turn_ended("s2", Outcome::Failed { reason: "boom" }, "t2");
        for _ in 0..50 {
            if hits.load(Ordering::SeqCst) >= 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        assert!(
            !home.path().join("plugin-data/hermex-push").exists(),
            "no relay: no APNs keys are made"
        );
    }

    async fn settle(hits: &std::sync::atomic::AtomicUsize, want: usize) -> usize {
        use std::sync::atomic::Ordering;
        for _ in 0..50 {
            if hits.load(Ordering::SeqCst) >= want {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        // One more than expected would show here.
        tokio::time::sleep(Duration::from_millis(150)).await;
        hits.load(Ordering::SeqCst)
    }

    #[tokio::test]
    async fn a_phone_only_shows_the_conversations_its_owner_may_be_told_of() {
        use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
        use base64::Engine;
        let home = tempfile::tempdir().unwrap();
        let svc = PushService::new(home.path());
        let store = neo_store::Store::open(&home.path().join("t.db")).unwrap();
        let cfg = neo_store::config::Config {
            data_dir: home.path().to_path_buf(),
            ..Default::default()
        };
        let gov = crate::governance::Governance::new(store, Arc::new(cfg));
        svc.web().set_governance(gov.clone());
        let rng = ring::rand::SystemRandom::new();
        let mut phones = Vec::new();
        for login in ["alice@example.com", "bob@example.com", ""] {
            let (url, hits) = counting_push_service().await;
            let k =
                ring::agreement::EphemeralPrivateKey::generate(&ring::agreement::ECDH_P256, &rng)
                    .unwrap();
            svc.web()
                .subscribe(
                    &url,
                    &B64.encode(k.compute_public_key().unwrap().as_ref()),
                    &B64.encode([3u8; 16]),
                    "en",
                    login,
                )
                .unwrap();
            phones.push(hits);
        }
        let fail = |id: &str, audience: web::Audience| {
            svc.turn_started(
                id,
                SessionMeta {
                    audience,
                    ..Default::default()
                },
            );
            svc.turn_ended(id, Outcome::Failed { reason: "boom" }, id);
        };
        // Alice's conversation: her phone alone, whatever the case of the login.
        fail("s1", web::Audience::Person("Alice@Example.com".into()));
        assert_eq!(settle(&phones[0], 1).await, 1);
        assert_eq!(settle(&phones[1], 0).await, 0);
        assert_eq!(settle(&phones[2], 0).await, 0);
        // Nobody's: the phones whose person is known.
        fail("s2", web::Audience::Known);
        assert_eq!(settle(&phones[0], 2).await, 2);
        assert_eq!(settle(&phones[1], 1).await, 1);
        assert_eq!(settle(&phones[2], 0).await, 0);
        // No isolation: every phone, those from before the logins were kept too.
        fail("s3", web::Audience::Everyone);
        assert_eq!(settle(&phones[2], 1).await, 1);
        assert_eq!(settle(&phones[1], 2).await, 2);
        // An access that was withdrawn stops at once.
        gov.set_disabled("bob@example.com", true).await.unwrap();
        fail("s4", web::Audience::Everyone);
        fail("s5", web::Audience::Person("bob@example.com".into()));
        fail("s6", web::Audience::Nobody);
        assert_eq!(settle(&phones[2], 2).await, 2);
        assert_eq!(settle(&phones[1], 2).await, 2);
        // Erasing someone's data forgets their phones.
        svc.web().forget_person("ALICE@example.com").unwrap();
        assert_eq!(svc.web().count(), 2);
    }
}
