//! Envoi au relais, en tâche de fond. Les points d'accroche tournent sur le chemin d'un tour : ils ne
//! font que mettre en file ; une tâche envoie, une requête à la fois, avec un délai court et peu de
//! reprises (aucune pour une progression que la suivante remplace). Rien n'est conservé sur disque.
//!
//! La clé d'installation voyage dans le chemin de l'URL : le relais exige https (http seulement vers
//! la boucle locale), les redirections sont refusées (elles rejoueraient la clé vers un autre hôte), et
//! ni l'URL, ni le corps, ni une réponse n'entrent jamais dans un journal.

use std::sync::OnceLock;
use std::time::Duration;

use serde_json::Value;
use tokio::sync::mpsc;
use url::Url;

const QUEUE_LIMIT: usize = 256;
const TIMEOUT: Duration = Duration::from_secs(10);
/// Délais avant chaque reprise d'une erreur réseau ou 5xx (4 essais, environ 23 s).
pub const RETRY_DELAYS: [Duration; 3] = [
    Duration::from_secs(2),
    Duration::from_secs(6),
    Duration::from_secs(15),
];
/// Le relais répond `{"result": "<mot>"}`.
const RESULT_BODY_LIMIT: usize = 4096;

/// https partout, ou http vers la boucle locale seulement : la clé d'installation est dans l'URL.
pub fn allowed_relay_url(text: &str) -> bool {
    let Ok(u) = Url::parse(text.trim()) else {
        return false;
    };
    if u.username() != "" || u.password().is_some() || u.query().is_some() || u.fragment().is_some()
    {
        return false;
    }
    match (u.scheme(), u.host_str()) {
        ("https", Some(h)) => !h.is_empty(),
        ("http", Some(h)) => matches!(h, "127.0.0.1" | "localhost" | "[::1]" | "::1"),
        _ => false,
    }
}

pub fn notify_url(relay: &str, install_key: &str) -> String {
    format!(
        "{}/installs/{install_key}/notify",
        relay.trim().trim_end_matches('/')
    )
}

/// Appelé avec le mot du relais après un 2xx.
pub type OnResult = Box<dyn FnOnce(&str) + Send>;

pub struct Job {
    pub url: String,
    pub event: Value,
    pub on_result: Option<OnResult>,
}

pub struct RelaySender {
    tx: OnceLock<mpsc::Sender<Job>>,
    delays: Vec<Duration>,
}

impl Default for RelaySender {
    fn default() -> Self {
        RelaySender::with_delays(RETRY_DELAYS.to_vec())
    }
}

impl RelaySender {
    pub fn with_delays(delays: Vec<Duration>) -> RelaySender {
        RelaySender {
            tx: OnceLock::new(),
            delays,
        }
    }

    /// Met un événement en file ; `false` si elle est pleine (il est alors abandonné) ou si aucun
    /// exécuteur tokio n'est là pour l'envoyer.
    pub fn enqueue(&self, job: Job) -> bool {
        let tx = match self.tx.get() {
            Some(tx) => tx,
            None => {
                let Ok(handle) = tokio::runtime::Handle::try_current() else {
                    return false;
                };
                let (tx, rx) = mpsc::channel(QUEUE_LIMIT);
                let delays = self.delays.clone();
                handle.spawn(drain(rx, delays));
                self.tx.get_or_init(|| tx)
            }
        };
        tx.try_send(job).is_ok()
    }
}

fn client() -> Option<reqwest::Client> {
    neo_core::outbound::client_builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(TIMEOUT)
        .user_agent(concat!("neo-push/", env!("CARGO_PKG_VERSION")))
        .build()
        .ok()
}

fn is_replaceable(event: &Value) -> bool {
    event["kind"] == "progress" && !matches!(event["status"].as_str(), Some("done" | "failed"))
}

/// Les mots du relais sont courts ; tout le reste est ignoré.
fn result_word(body: &[u8]) -> String {
    let slice = &body[..body.len().min(RESULT_BODY_LIMIT)];
    serde_json::from_slice::<Value>(slice)
        .ok()
        .and_then(|v| v["result"].as_str().map(str::to_owned))
        .unwrap_or_default()
}

async fn drain(mut rx: mpsc::Receiver<Job>, delays: Vec<Duration>) {
    let Some(client) = client() else { return };
    while let Some(job) = rx.recv().await {
        deliver(&client, job, &delays).await;
    }
}

async fn deliver(client: &reqwest::Client, job: Job, delays: &[Duration]) {
    let kind = job.event["kind"].as_str().unwrap_or("?").to_owned();
    let Ok(body) = serde_json::to_vec(&job.event) else {
        return;
    };
    let retries: &[Duration] = if is_replaceable(&job.event) {
        &[]
    } else {
        delays
    };
    let mut reason = String::new();
    for attempt in 0..=retries.len() {
        let sent = client
            .post(&job.url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body.clone())
            .send()
            .await;
        match sent {
            Ok(resp) => {
                let status = resp.status();
                if status.is_success() {
                    let bytes = resp.bytes().await.unwrap_or_default();
                    if let Some(f) = job.on_result {
                        f(&result_word(&bytes));
                    }
                    return;
                }
                // A rejection is final; only a server error is worth another try.
                if status.is_client_error() {
                    eprintln!(
                        "push: the relay rejected a {kind} event (HTTP {})",
                        status.as_u16()
                    );
                    return;
                }
                reason = format!("HTTP {}", status.as_u16());
            }
            // Never the error itself: it names the URL, which carries the install key.
            Err(e) => {
                reason = if e.is_timeout() {
                    "timeout"
                } else {
                    "network error"
                }
                .to_owned();
            }
        }
        if let Some(wait) = retries.get(attempt) {
            tokio::time::sleep(*wait).await;
        }
    }
    eprintln!("push: the relay is unreachable for a {kind} event ({reason})");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_or_loopback_http_may_carry_an_install_key() {
        for ok in [
            "https://relay.example.com",
            "https://relay.example.com/base/",
            "http://127.0.0.1:8080",
            "http://localhost:9",
        ] {
            assert!(allowed_relay_url(ok), "{ok}");
        }
        for bad in [
            "http://relay.example.com",
            "ftp://relay.example.com",
            "https://user:pw@relay.example.com",
            "https://relay.example.com/?k=v",
            "https://relay.example.com/#x",
            "relay.example.com",
            "",
            "https://",
        ] {
            assert!(!allowed_relay_url(bad), "{bad}");
        }
    }

    #[test]
    fn the_notify_url_drops_trailing_slashes() {
        assert_eq!(
            notify_url("https://r.example.com//", "abc"),
            "https://r.example.com/installs/abc/notify"
        );
    }

    #[test]
    fn the_result_word_is_read_from_the_relay_json_only() {
        assert_eq!(result_word(br#"{"result":"no_activity"}"#), "no_activity");
        assert_eq!(result_word(b"<html>"), "");
        assert_eq!(result_word(br#"{"result":5}"#), "");
    }

    #[test]
    fn only_routine_progress_is_replaceable() {
        let p = |s: &str| serde_json::json!({"kind": "progress", "status": s});
        assert!(is_replaceable(&p("running")) && is_replaceable(&p("waiting")));
        assert!(!is_replaceable(&p("done")) && !is_replaceable(&p("failed")));
        assert!(!is_replaceable(&serde_json::json!({"kind": "reply"})));
    }
}
