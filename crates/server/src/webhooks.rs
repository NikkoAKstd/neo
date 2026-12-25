//! Webhooks sortants, d'après `agent/outbound_webhooks.py` d'upstream : des notifications
//! d'événements POSTées vers des URL déclarées par l'HUMAIN (`webhooks.targets`, au plancher de
//! l'outil `config`).
//!
//! - **Corps** : JSON borné, identifiants et statuts seulement (`event`, `delivery_id`, `timestamp`,
//!   `data`) ; jamais de secret ni de contenu de conversation. Un extrait (200 caractères, secrets
//!   expurgés) n'est ajouté que pour une cible avec `include_excerpt: true`.
//! - **Signature** : HMAC-SHA256 du corps brut avec le secret de la variable `secret_env`
//!   (`X-Neo-Signature-256: sha256=<hex>`, comme upstream). Un secret déclaré mais absent :
//!   la livraison est abandonnée (jamais envoyée non signée par accident).
//! - **Réseau** : https seulement, politique SSRF de `web_fetch` (hôte déclaré seul joignable,
//!   adresses publiques, résolution épinglée), aucune redirection suivie.
//! - **File** : bornée (`queue_size`) ; un trop-plein abandonne la nouvelle livraison. Livraisons
//!   concurrentes bornées. Retries à backoff (1 s, 2 s, 4 s… plafonné à 8 s) pour un 5xx, un 429,
//!   une erreur réseau ou un délai ; un 4xx est abandonné tout de suite.
//! - **Journal** : l'identifiant de la cible, l'événement, l'HÔTE et une classe d'échec ; jamais
//!   l'URL complète, le corps, les en-têtes ni le secret.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use neo_store::config::read_secret;
use neo_store::service_config::{WebhookSettings, WebhookTarget};
use neo_tools::daemon::web::fetch::{post_json_with, Policy, Resolver, SystemResolver};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::{mpsc, Semaphore};

use crate::log::Logger;

const CONCURRENT: usize = 4;
const MAX_BACKOFF: Duration = Duration::from_secs(8);
pub const EXCERPT_CHARS: usize = 200;

/// HMAC-SHA256 (RFC 2104) en hexadécimal.
pub fn hmac_sha256_hex(key: &[u8], msg: &[u8]) -> String {
    const B: usize = 64;
    let mut k = [0u8; B];
    if key.len() > B {
        k[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha256::new();
    inner.update(k.map(|b| b ^ 0x36));
    inner.update(msg);
    let mut outer = Sha256::new();
    outer.update(k.map(|b| b ^ 0x5c));
    outer.update(inner.finalize());
    outer
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[derive(Debug, Default)]
pub struct WebhookStats {
    pub delivered: AtomicU64,
    pub abandoned: AtomicU64,
    pub retried: AtomicU64,
    pub queue_dropped: AtomicU64,
}

struct Delivery {
    target: usize,
    event: String,
    delivery_id: String,
    body: String,
}

struct Inner {
    cfg: WebhookSettings,
    home: PathBuf,
    log: Logger,
    stats: WebhookStats,
    https_only: bool,
    policies: Vec<Policy>,
    resolver: Arc<dyn Resolver>,
    backoff: Duration,
    tx: OnceLock<mpsc::Sender<Delivery>>,
    inflight: AtomicU64,
    idle: tokio::sync::Notify,
}

#[derive(Clone)]
pub struct Webhooks(Arc<Inner>);

fn delivery_id() -> String {
    let mut b = [0u8; 12];
    if getrandom::fill(&mut b).is_err() {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        for (i, x) in b.iter_mut().enumerate() {
            *x = (t >> (8 * (i % 16))) as u8;
        }
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn target_host(t: &WebhookTarget) -> String {
    neo_store::service_config::service_url_host(&t.url).unwrap_or_else(|_| "?".into())
}

impl Webhooks {
    /// Le service de production d'une config validée ; `None` sans cible (rien ne sort).
    pub fn from_config(
        cfg: &WebhookSettings,
        home: &std::path::Path,
        log: Logger,
    ) -> Option<Webhooks> {
        if cfg.targets.is_empty() {
            return None;
        }
        let policies = cfg
            .targets
            .iter()
            .map(|t| Policy::strict_for_hosts(vec![target_host(t)]))
            .collect();
        Some(Webhooks(Arc::new(Inner {
            cfg: cfg.clone(),
            home: home.to_path_buf(),
            log,
            stats: WebhookStats::default(),
            https_only: true,
            policies,
            resolver: Arc::new(SystemResolver),
            backoff: Duration::from_secs(1),
            tx: OnceLock::new(),
            inflight: AtomicU64::new(0),
            idle: tokio::sync::Notify::new(),
        })))
    }

    /// Politique, résolveur et backoff donnés, http permis (tests avec un serveur local).
    #[doc(hidden)]
    pub fn for_tests(
        cfg: &WebhookSettings,
        home: &std::path::Path,
        log: Logger,
        policy: Policy,
        backoff: Duration,
    ) -> Webhooks {
        Webhooks(Arc::new(Inner {
            cfg: cfg.clone(),
            home: home.to_path_buf(),
            log,
            stats: WebhookStats::default(),
            https_only: false,
            policies: cfg.targets.iter().map(|_| policy.clone()).collect(),
            resolver: Arc::new(SystemResolver),
            backoff,
            tx: OnceLock::new(),
            inflight: AtomicU64::new(0),
            idle: tokio::sync::Notify::new(),
        }))
    }

    pub fn stats(&self) -> &WebhookStats {
        &self.0.stats
    }

    /// Notifie `event` aux cibles qui l'ont demandé. Ne bloque jamais. `data` : identifiants et
    /// statuts ; `excerpt` : jamais envoyé sauf aux cibles `include_excerpt`.
    pub fn notify(&self, event: &str, data: Value, excerpt: Option<&str>) {
        let i = &self.0;
        for (n, t) in i.cfg.targets.iter().enumerate() {
            if !t.events.iter().any(|e| e == event) {
                continue;
            }
            let id = delivery_id();
            let mut doc = json!({
                "event": event,
                "delivery_id": id,
                "timestamp": crate::clock::now_secs_f64() as u64,
                "data": data,
            });
            if t.include_excerpt {
                if let Some(x) = excerpt {
                    let clean = crate::agent_tools::redact::redact_derived(x);
                    let short: String = clean
                        .chars()
                        .map(|c| if c.is_control() { ' ' } else { c })
                        .take(EXCERPT_CHARS)
                        .collect();
                    doc["excerpt"] = json!(short);
                }
            }
            let mut body = doc.to_string();
            if body.len() > i.cfg.max_body_bytes {
                // Trop grand : on ne garde que l'enveloppe.
                body = json!({
                    "event": event, "delivery_id": id, "timestamp": doc["timestamp"],
                    "truncated": true,
                })
                .to_string();
            }
            i.inflight.fetch_add(1, Ordering::SeqCst);
            let job = Delivery {
                target: n,
                event: event.to_owned(),
                delivery_id: id,
                body,
            };
            if self.sender().try_send(job).is_err() {
                i.inflight.fetch_sub(1, Ordering::SeqCst);
                i.stats.queue_dropped.fetch_add(1, Ordering::Relaxed);
                i.log.warn(&format!(
                    "webhook queue full: dropped event={event} target={}",
                    t.id
                ));
            }
        }
    }

    fn sender(&self) -> &mpsc::Sender<Delivery> {
        self.0.tx.get_or_init(|| {
            let (tx, mut rx) = mpsc::channel::<Delivery>(self.0.cfg.queue_size.max(1));
            let me = self.clone();
            let sem = Arc::new(Semaphore::new(CONCURRENT));
            tokio::spawn(async move {
                while let Some(job) = rx.recv().await {
                    let Ok(permit) = sem.clone().acquire_owned().await else {
                        break;
                    };
                    let me = me.clone();
                    tokio::spawn(async move {
                        me.deliver(job).await;
                        drop(permit);
                    });
                }
            });
            tx
        })
    }

    /// Attend (au plus `timeout`) que toutes les livraisons en cours se terminent.
    pub async fn flush(&self, timeout: Duration) -> bool {
        let wait = async {
            while self.0.inflight.load(Ordering::SeqCst) > 0 {
                let n = self.0.idle.notified();
                if self.0.inflight.load(Ordering::SeqCst) == 0 {
                    break;
                }
                let _ = tokio::time::timeout(Duration::from_millis(50), n).await;
            }
        };
        tokio::time::timeout(timeout, wait).await.is_ok()
    }

    async fn deliver(&self, job: Delivery) {
        let i = &self.0;
        let t = &i.cfg.targets[job.target];
        let host = target_host(t);
        let mut headers = vec![
            ("x-neo-event".to_owned(), job.event.clone()),
            ("x-neo-delivery".to_owned(), job.delivery_id.clone()),
        ];
        if !t.secret_env.is_empty() {
            match read_secret(&i.home, &t.secret_env) {
                Some(s) if !s.is_empty() => {
                    let sig = hmac_sha256_hex(s.as_bytes(), job.body.as_bytes());
                    headers.push(("x-neo-signature-256".into(), format!("sha256={sig}")));
                }
                _ => {
                    self.abandon(t, &job, &host, "secret_missing");
                    return;
                }
            }
        }
        let mut attempt = 0u32;
        let mut wait = i.backoff;
        loop {
            attempt += 1;
            let r = post_json_with(
                &t.url,
                &headers,
                job.body.clone(),
                i.cfg.timeout_s,
                1024,
                i.https_only,
                &i.policies[job.target],
                i.resolver.as_ref(),
            )
            .await;
            let (class, retry) = match &r {
                Ok(o) if (200..300).contains(&o.status) => {
                    i.stats.delivered.fetch_add(1, Ordering::Relaxed);
                    i.log.info(&format!(
                        "webhook delivered target={} event={} host={host} attempt={attempt}",
                        t.id, job.event
                    ));
                    self.finish();
                    return;
                }
                Ok(o) if o.status == 429 || o.status >= 500 => ("http_retryable", true),
                Ok(_) => ("http_refused", false),
                // Transient network trouble only: a refusal (URL rules, SSRF policy, https) is final.
                Err(e)
                    if [
                        "request failed",
                        "timed out",
                        "download failed",
                        "cannot resolve",
                    ]
                    .iter()
                    .any(|p| e.starts_with(p)) =>
                {
                    ("network", true)
                }
                Err(_) => ("blocked", false),
            };
            if !retry || attempt >= i.cfg.max_attempts {
                self.abandon(t, &job, &host, class);
                return;
            }
            i.stats.retried.fetch_add(1, Ordering::Relaxed);
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(MAX_BACKOFF);
        }
    }

    fn abandon(&self, t: &WebhookTarget, job: &Delivery, host: &str, class: &str) {
        self.0.stats.abandoned.fetch_add(1, Ordering::Relaxed);
        self.0.log.warn(&format!(
            "webhook abandoned target={} event={} host={host} reason={class}",
            t.id, job.event
        ));
        self.finish();
    }

    fn finish(&self) {
        self.0.inflight.fetch_sub(1, Ordering::SeqCst);
        self.0.idle.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::hmac_sha256_hex;

    #[test]
    fn hmac_matches_rfc_4231() {
        // Cas 1 et cas 6 (clé plus longue que le bloc).
        assert_eq!(
            hmac_sha256_hex(&[0x0b; 20], b"Hi There"),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
        assert_eq!(
            hmac_sha256_hex(
                &[0xaa; 131],
                b"Test Using Larger Than Block-Size Key - Hash Key First"
            ),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
        assert_eq!(
            hmac_sha256_hex(b"Jefe", b"what do ya want for nothing?"),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }
}
