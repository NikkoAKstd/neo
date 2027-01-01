//! Web Push (RFC 8030) : les notifications de la WebUI installée sur l'écran d'accueil d'un téléphone,
//! livrées même page fermée. Rien à voir avec le relais APNs de l'app hermex (`relay.rs`) : ici le
//! navigateur s'abonne auprès de SON service de push (Apple, Google, Mozilla), et ce serveur lui poste
//! des messages chiffrés de bout en bout (RFC 8291, `aes128gcm`) et signés VAPID (RFC 8292).
//!
//! - La clé VAPID (ECDSA P-256, PKCS#8) vit dans `<home>/plugin-data/web-push/vapid.pk8`, en 0600 ;
//!   la clé publique est donnée au navigateur pour s'abonner.
//! - Les abonnements sont dans `subscriptions.json` (même dossier, 0600) : `endpoint`, `p256dh`, `auth`
//!   sont des secrets de capacité, jamais journalisés. Un 404/410 du service de push retire l'abonnement.
//! - Un abonnement retient la personne qui l'a fait (`login`). Là où chacun ne voit que ses conversations
//!   (mode `enterprise`), un message ne part que chez le propriétaire de la conversation ([`Audience`]) ; un
//!   login désactivé ne reçoit plus rien, dans tous les modes.
//! - L'adresse d'un abonnement n'est acceptée que chez un service de push connu (https) : sans cela,
//!   `POST /api/push/web/subscribe` ferait poster le serveur vers n'importe quel hôte.

use crate::limits::{Full, Limit};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use ring::rand::SystemRandom;
use ring::signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_FIXED_SIGNING};
use ring::{aead, agreement, hkdf};
use serde::{Deserialize, Serialize};
use serde_json::json;
use url::Url;

use super::keys::write_private;
use crate::governance::Governance;

pub const SUBJECT_ENV: &str = "NEO_WEBPUSH_SUBJECT";
const DEFAULT_SUBJECT: &str = "https://github.com/NikkoAKstd/neo";
pub const DEVICES: Limit = Limit {
    what: "devices that receive notifications",
    per_person: 32,
    server: 2000,
};
/// Un message qui n'est pas livré en quatre heures ne vaut plus d'être montré.
const TTL_SECS: u64 = 4 * 3600;
const RECORD_SIZE: u32 = 4096;
/// Le clair tient dans un enregistrement : 4096 - en-tête (86) - étiquette (16) - délimiteur (1).
const MAX_PLAINTEXT: usize = 3900;
const TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subscription {
    pub endpoint: String,
    /// Clé publique ECDH P-256 du navigateur (65 octets, base64url).
    pub p256dh: String,
    /// Secret d'authentification (16 octets, base64url).
    pub auth: String,
    pub created: u64,
    /// La langue de l'interface (`fr` ou `en`) : les libellés fixes de la notification la suivent.
    #[serde(default)]
    pub lang: String,
    /// Qui s'est abonné. Vide : un abonnement d'avant ce champ, dont on ne sait pas à qui il est.
    #[serde(default)]
    pub login: String,
}

/// À qui un message est destiné.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Audience {
    /// Tous les appareils : chacun voit toutes les conversations.
    Everyone,
    /// Les appareils d'une personne : la conversation est la sienne.
    Person(String),
    /// Les appareils dont on connaît la personne : une conversation sans propriétaire (tâche planifiée,
    /// Kanban), que tout le monde peut ouvrir.
    Known,
    /// Personne : on ne sait pas à qui est la conversation.
    #[default]
    Nobody,
}

impl Audience {
    fn includes(&self, s: &Subscription) -> bool {
        match self {
            Audience::Everyone => true,
            Audience::Person(login) => !login.is_empty() && s.login.eq_ignore_ascii_case(login),
            Audience::Known => !s.login.is_empty(),
            Audience::Nobody => false,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum WebPushError {
    /// Adresse hors des services de push connus, ou clés mal formées.
    Invalid,
    /// Trop d'abonnements : ceux de la personne, ou du serveur.
    Full(Full),
    Io,
}

/// Les services de push des navigateurs : Apple (Safari, WebUI installée), Google (Chrome), Mozilla,
/// Microsoft. https seulement, sans identifiants.
pub fn allowed_endpoint(endpoint: &str) -> bool {
    let Ok(u) = Url::parse(endpoint.trim()) else {
        return false;
    };
    if u.username() != "" || u.password().is_some() || u.fragment().is_some() {
        return false;
    }
    let Some(host) = u.host_str() else {
        return false;
    };
    #[cfg(test)]
    if u.scheme() == "http" && host == "127.0.0.1" {
        return true;
    }
    if u.scheme() != "https" || u.port().is_some_and(|p| p != 443) {
        return false;
    }
    const SUFFIXES: [&str; 5] = [
        ".push.apple.com",
        ".push.services.mozilla.com",
        ".notify.windows.com",
        ".googleapis.com",
        ".push.services.mozilla.org",
    ];
    SUFFIXES.iter().any(|s| host.ends_with(s)) || host == "fcm.googleapis.com"
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn b64(s: &str) -> Option<Vec<u8>> {
    // Les navigateurs donnent du base64url sans bourrage ; on tolère le bourrage et l'alphabet standard.
    let t = s
        .trim()
        .trim_end_matches('=')
        .replace('+', "-")
        .replace('/', "_");
    URL_SAFE_NO_PAD.decode(t).ok()
}

// ------------------------------------------------------------------ chiffrement (RFC 8291)

struct Len(usize);
impl hkdf::KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

fn expand(prk: &hkdf::Prk, info: &[&[u8]], out: &mut [u8]) -> Option<()> {
    prk.expand(info, Len(out.len())).ok()?.fill(out).ok()
}

/// Chiffre `plain` pour un abonnement (corps `aes128gcm` complet : en-tête RFC 8188 + enregistrement).
/// `as_private` est la clé éphémère de l'application : neuve à chaque message.
fn encrypt_with(
    p256dh: &[u8],
    auth: &[u8],
    plain: &[u8],
    as_private: agreement::EphemeralPrivateKey,
    salt: [u8; 16],
) -> Option<Vec<u8>> {
    if p256dh.len() != 65 || plain.len() > MAX_PLAINTEXT {
        return None;
    }
    let as_public = as_private.compute_public_key().ok()?;
    let as_public = as_public.as_ref().to_vec();
    let ua = agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, p256dh);
    let (cek, nonce) = agreement::agree_ephemeral(as_private, &ua, |secret| {
        let prk_key = hkdf::Salt::new(hkdf::HKDF_SHA256, auth).extract(secret);
        let mut key_info = b"WebPush: info\0".to_vec();
        key_info.extend_from_slice(p256dh);
        key_info.extend_from_slice(&as_public);
        let mut ikm = [0u8; 32];
        expand(&prk_key, &[&key_info], &mut ikm)?;
        let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, &salt).extract(&ikm);
        let mut cek = [0u8; 16];
        let mut nonce = [0u8; 12];
        expand(&prk, &[b"Content-Encoding: aes128gcm\0"], &mut cek)?;
        expand(&prk, &[b"Content-Encoding: nonce\0"], &mut nonce)?;
        Some((cek, nonce))
    })
    .ok()??;
    let key = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_128_GCM, &cek).ok()?);
    let mut record = plain.to_vec();
    record.push(0x02); // dernier (et seul) enregistrement
    key.seal_in_place_append_tag(
        aead::Nonce::assume_unique_for_key(nonce),
        aead::Aad::empty(),
        &mut record,
    )
    .ok()?;
    let mut body = Vec::with_capacity(21 + as_public.len() + record.len());
    body.extend_from_slice(&salt);
    body.extend_from_slice(&RECORD_SIZE.to_be_bytes());
    body.push(as_public.len() as u8);
    body.extend_from_slice(&as_public);
    body.extend_from_slice(&record);
    Some(body)
}

pub fn encrypt(p256dh: &[u8], auth: &[u8], plain: &[u8]) -> Option<Vec<u8>> {
    let rng = SystemRandom::new();
    let eph = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng).ok()?;
    let mut salt = [0u8; 16];
    ring::rand::SecureRandom::fill(&rng, &mut salt).ok()?;
    encrypt_with(p256dh, auth, plain, eph, salt)
}

// ------------------------------------------------------------------ VAPID (RFC 8292)

struct Vapid {
    pair: EcdsaKeyPair,
    public: String,
}

fn load_vapid(dir: &Path) -> Result<Vapid, WebPushError> {
    let path = dir.join("vapid.pk8");
    let rng = SystemRandom::new();
    let pkcs8 = match fs::read(&path) {
        Ok(b) => b,
        Err(_) => {
            let doc = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng)
                .map_err(|_| WebPushError::Io)?;
            fs::create_dir_all(dir).map_err(|_| WebPushError::Io)?;
            write_private(&path, doc.as_ref()).map_err(|_| WebPushError::Io)?;
            doc.as_ref().to_vec()
        }
    };
    // Un fichier illisible n'est jamais écrasé : ce serait désabonner tous les téléphones.
    let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &pkcs8, &rng)
        .map_err(|_| WebPushError::Invalid)?;
    let public = URL_SAFE_NO_PAD.encode(pair.public_key().as_ref());
    Ok(Vapid { pair, public })
}

/// L'en-tête `Authorization: vapid t=<jwt>,k=<clé publique>` pour un service de push.
fn vapid_header(v: &Vapid, endpoint: &str, subject: &str, exp: u64) -> Option<String> {
    let u = Url::parse(endpoint).ok()?;
    let aud = match u.port() {
        Some(p) => format!("{}://{}:{p}", u.scheme(), u.host_str()?),
        None => format!("{}://{}", u.scheme(), u.host_str()?),
    };
    let head = URL_SAFE_NO_PAD.encode(br#"{"typ":"JWT","alg":"ES256"}"#);
    let claims =
        URL_SAFE_NO_PAD.encode(json!({"aud": aud, "exp": exp, "sub": subject}).to_string());
    let input = format!("{head}.{claims}");
    let sig = v.pair.sign(&SystemRandom::new(), input.as_bytes()).ok()?;
    Some(format!(
        "vapid t={input}.{},k={}",
        URL_SAFE_NO_PAD.encode(sig.as_ref()),
        v.public
    ))
}

// ------------------------------------------------------------------ le service

/// Ce que la notification dit. Chiffré de bout en bout : seul le téléphone le lit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Message {
    /// Le nom du bot ; le libellé du `kind` (« Approbation requise »…) s'y ajoute, dans la langue du téléphone.
    pub title: String,
    pub body: String,
    /// Regroupe (et remplace) les notifications d'une même conversation.
    pub tag: String,
    /// Conversation à rouvrir au toucher (identifiant stocké), vide sinon.
    pub session: String,
    /// `approval`, `clarify`, `reply`, `turn_error`, `test`.
    pub kind: String,
    /// La carte à laquelle les boutons répondent (`approval`), vide sinon.
    pub request: String,
    /// Les boutons : `once`, `deny` ; vide : la notification ne fait qu'ouvrir la conversation.
    pub answers: Vec<&'static str>,
}

fn answer_label(answer: &str, lang: &str) -> &'static str {
    match (answer, lang == "en") {
        ("once", false) => "Autoriser une fois",
        ("once", true) => "Allow once",
        (_, false) => "Refuser",
        (_, true) => "Deny",
    }
}

impl Message {
    fn title_for(&self, lang: &str) -> String {
        let en = lang == "en";
        let label = match (self.kind.as_str(), en) {
            ("approval", false) => "Approbation requise",
            ("approval", true) => "Approval needed",
            ("clarify", false) => "Question",
            ("clarify", true) => "Question",
            ("turn_error", false) => "Le tour a échoué",
            ("turn_error", true) => "Turn failed",
            _ => return self.title.clone(),
        };
        format!("{} \u{b7} {label}", self.title)
    }

    fn json(&self, lang: &str) -> Vec<u8> {
        json!({
            "title": self.title_for(lang),
            "body": self.body,
            "tag": self.tag,
            "session": self.session,
            "kind": self.kind,
            "request": self.request,
            "lang": if lang == "en" { "en" } else { "fr" },
            "actions": self.answers.iter().map(|a| json!({"action": a, "title": answer_label(a, lang)})).collect::<Vec<_>>(),
        })
        .to_string()
        .into_bytes()
    }

    /// Les demandes d'action passent devant : Apple les livre sans attendre.
    fn urgency(&self) -> &'static str {
        match self.kind.as_str() {
            "approval" | "clarify" | "turn_error" | "test" => "high",
            _ => "normal",
        }
    }
}

#[derive(Default)]
struct Inner {
    vapid: Option<std::sync::Arc<Vapid>>,
    subs: Option<Vec<Subscription>>,
}

pub struct WebPush {
    dir: PathBuf,
    home: PathBuf,
    inner: Mutex<Inner>,
    client: OnceLock<Option<reqwest::Client>>,
    governance: OnceLock<Arc<Governance>>,
}

impl WebPush {
    pub fn new(home: &Path) -> WebPush {
        WebPush {
            dir: home.join("plugin-data").join("web-push"),
            home: home.to_path_buf(),
            inner: Mutex::new(Inner::default()),
            client: OnceLock::new(),
            governance: OnceLock::new(),
        }
    }

    /// Branche les droits : sans eux, rien ne dit qu'un login a été désactivé.
    pub fn set_governance(&self, g: Arc<Governance>) {
        let _ = self.governance.set(g);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn vapid(&self) -> Result<std::sync::Arc<Vapid>, WebPushError> {
        let mut g = self.lock();
        if g.vapid.is_none() {
            g.vapid = Some(std::sync::Arc::new(load_vapid(&self.dir)?));
        }
        g.vapid.clone().ok_or(WebPushError::Io)
    }

    /// La clé publique que le navigateur passe à `pushManager.subscribe`.
    pub fn public_key(&self) -> Result<String, WebPushError> {
        Ok(self.vapid()?.public.clone())
    }

    fn subs_path(&self) -> PathBuf {
        self.dir.join("subscriptions.json")
    }

    fn subs_loaded<'a>(&self, g: &'a mut Inner) -> &'a mut Vec<Subscription> {
        g.subs.get_or_insert_with(|| {
            fs::read(self.subs_path())
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default()
        })
    }

    fn save(&self, subs: &[Subscription]) -> Result<(), WebPushError> {
        fs::create_dir_all(&self.dir).map_err(|_| WebPushError::Io)?;
        let data = serde_json::to_vec(subs).map_err(|_| WebPushError::Io)?;
        write_private(&self.subs_path(), &data).map_err(|_| WebPushError::Io)
    }

    /// Y a-t-il un téléphone abonné ? Lu au démarrage puis tenu en mémoire : le chemin d'un tour ne
    /// touche jamais le disque.
    pub fn active(&self) -> bool {
        let mut g = self.lock();
        !self.subs_loaded(&mut g).is_empty()
    }

    pub fn count(&self) -> usize {
        let mut g = self.lock();
        self.subs_loaded(&mut g).len()
    }

    pub fn subscribe(
        &self,
        endpoint: &str,
        p256dh: &str,
        auth: &str,
        lang: &str,
        login: &str,
    ) -> Result<(usize, usize), WebPushError> {
        let endpoint = endpoint.trim();
        let ok_keys = b64(p256dh).is_some_and(|k| k.len() == 65 && k[0] == 4)
            && b64(auth).is_some_and(|a| a.len() == 16);
        if !allowed_endpoint(endpoint) || !ok_keys || endpoint.len() > 2048 {
            return Err(WebPushError::Invalid);
        }
        // Le même appareil se réabonne avec la même adresse : on remplace, on n'accumule pas. Il passe alors
        // à la personne qui vient de le demander.
        let mut g = self.lock();
        let subs = self.subs_loaded(&mut g);
        subs.retain(|s| s.endpoint != endpoint);
        let mine = subs
            .iter()
            .filter(|s| s.login.eq_ignore_ascii_case(login))
            .count();
        DEVICES
            .check(mine, subs.len())
            .map_err(WebPushError::Full)?;
        subs.push(Subscription {
            endpoint: endpoint.to_owned(),
            p256dh: p256dh.trim().to_owned(),
            auth: auth.trim().to_owned(),
            created: now(),
            lang: if lang.trim().starts_with("en") {
                "en"
            } else {
                "fr"
            }
            .to_owned(),
            login: login.to_owned(),
        });
        let snapshot = subs.clone();
        drop(g);
        self.save(&snapshot)?;
        Ok((mine + 1, snapshot.len()))
    }

    /// The logins that have a device subscribed.
    pub fn logins(&self) -> std::collections::BTreeSet<String> {
        let mut g = self.lock();
        let subs = self.subs_loaded(&mut g);
        subs.iter().map(|s| s.login.clone()).collect()
    }

    /// Retire un abonnement ; `true` s'il existait.
    pub fn unsubscribe(&self, endpoint: &str) -> bool {
        let mut g = self.lock();
        let subs = self.subs_loaded(&mut g);
        let before = subs.len();
        subs.retain(|s| s.endpoint != endpoint.trim());
        let changed = subs.len() != before;
        let snapshot = subs.clone();
        drop(g);
        if changed {
            let _ = self.save(&snapshot);
        }
        changed
    }

    /// Retire les appareils d'une personne (ses données sont effacées).
    pub fn forget_person(&self, login: &str) -> Result<(), WebPushError> {
        let mut g = self.lock();
        let subs = self.subs_loaded(&mut g);
        let before = subs.len();
        subs.retain(|s| !s.login.eq_ignore_ascii_case(login));
        let changed = subs.len() != before;
        let snapshot = subs.clone();
        drop(g);
        if changed {
            self.save(&snapshot)?;
        }
        Ok(())
    }

    pub fn is_subscribed(&self, endpoint: &str) -> bool {
        let mut g = self.lock();
        self.subs_loaded(&mut g)
            .iter()
            .any(|s| s.endpoint == endpoint.trim())
    }

    fn subject(&self) -> String {
        neo_store::secrets::resolve_secret(&self.home, SUBJECT_ENV)
            .map(|v| v.trim().to_owned())
            .filter(|v| v.starts_with("https://") || v.starts_with("mailto:"))
            .unwrap_or_else(|| DEFAULT_SUBJECT.to_owned())
    }

    fn client(&self) -> Option<&reqwest::Client> {
        self.client
            .get_or_init(|| {
                neo_core::outbound::client_builder()
                    .redirect(reqwest::redirect::Policy::none())
                    .timeout(TIMEOUT)
                    .user_agent(concat!("neo-webpush/", env!("CARGO_PKG_VERSION")))
                    .build()
                    .ok()
            })
            .as_ref()
    }

    /// Envoie aux téléphones de `to`, en tâche de fond. `false` s'il n'y a personne ou pas
    /// d'exécuteur tokio. Aucun contenu, aucune adresse ne va au journal.
    pub fn send(self: &std::sync::Arc<Self>, msg: Message, to: &Audience) -> bool {
        let subs: Vec<Subscription> = {
            let mut g = self.lock();
            self.subs_loaded(&mut g)
                .iter()
                .filter(|s| to.includes(s))
                .cloned()
                .collect()
        };
        if subs.is_empty() {
            return false;
        }
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return false;
        };
        let this = self.clone();
        handle.spawn(async move {
            for s in subs {
                if let Some(g) = this.governance.get().filter(|_| !s.login.is_empty()) {
                    if !g.may_enter(&s.login).await {
                        continue;
                    }
                }
                if this.deliver(&s, &msg).await == Delivery::Gone {
                    this.unsubscribe(&s.endpoint);
                }
            }
        });
        true
    }

    /// Le résultat pour un seul abonnement (le test de l'interface en a besoin).
    pub async fn deliver(&self, s: &Subscription, msg: &Message) -> Delivery {
        let (Some(client), Ok(vapid)) = (self.client(), self.vapid()) else {
            return Delivery::Failed;
        };
        let (Some(p256dh), Some(auth)) = (b64(&s.p256dh), b64(&s.auth)) else {
            return Delivery::Gone;
        };
        let Some(body) = encrypt(&p256dh, &auth, &msg.json(&s.lang)) else {
            return Delivery::Failed;
        };
        let Some(authz) = vapid_header(&vapid, &s.endpoint, &self.subject(), now() + 12 * 3600)
        else {
            return Delivery::Failed;
        };
        let resp = client
            .post(&s.endpoint)
            .header("Authorization", authz)
            .header("Content-Encoding", "aes128gcm")
            .header("Content-Type", "application/octet-stream")
            .header("TTL", TTL_SECS.to_string())
            .header("Urgency", msg.urgency())
            .header("Topic", topic(&msg.tag))
            .body(body)
            .send()
            .await;
        match resp.map(|r| r.status().as_u16()) {
            Ok(200..=299) => Delivery::Sent,
            // L'abonnement n'existe plus (appli désinstallée, permission retirée) : on l'oublie.
            Ok(404 | 410) => Delivery::Gone,
            _ => Delivery::Failed,
        }
    }

    /// Le test de Réglages : seulement l'appareil qui le demande.
    pub async fn test(&self, endpoint: &str) -> Option<Delivery> {
        let s = {
            let mut g = self.lock();
            self.subs_loaded(&mut g)
                .iter()
                .find(|s| s.endpoint == endpoint.trim())
                .cloned()
        }?;
        let msg = Message {
            title: "Neo".into(),
            body: if s.lang == "en" {
                "Notifications are working."
            } else {
                "Les notifications fonctionnent."
            }
            .into(),
            tag: "neo-test".into(),
            session: String::new(),
            kind: "test".into(),
            ..Default::default()
        };
        let r = self.deliver(&s, &msg).await;
        if r == Delivery::Gone {
            self.unsubscribe(&s.endpoint);
        }
        Some(r)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    Sent,
    Gone,
    Failed,
}

/// `Topic` : 32 caractères base64url au plus ; un message de même sujet remplace celui qui attend.
fn topic(tag: &str) -> String {
    let t: String = tag
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(32)
        .collect();
    if t.is_empty() {
        "neo".into()
    } else {
        t
    }
}

/// Du texte de bannière : une ligne propre, bornée en caractères.
pub fn clip(text: &str, max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        return flat;
    }
    let cut: String = flat.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{UnparsedPublicKey, ECDSA_P256_SHA256_FIXED};
    use serde_json::Value;

    /// Un « navigateur » de test : sa clé ECDH et son secret d'authentification.
    struct Ua {
        private: agreement::EphemeralPrivateKey,
        public: Vec<u8>,
        auth: [u8; 16],
    }

    fn ua() -> Ua {
        let rng = SystemRandom::new();
        let private =
            agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng).unwrap();
        let public = private.compute_public_key().unwrap().as_ref().to_vec();
        let mut auth = [0u8; 16];
        ring::rand::SecureRandom::fill(&rng, &mut auth).unwrap();
        Ua {
            private,
            public,
            auth,
        }
    }

    /// Le déchiffrement côté navigateur (RFC 8291 §3.4), écrit à part du chiffrement.
    fn decrypt(ua: Ua, body: &[u8]) -> Option<Vec<u8>> {
        let salt = &body[..16];
        assert_eq!(
            u32::from_be_bytes(body[16..20].try_into().unwrap()),
            RECORD_SIZE
        );
        let idlen = body[20] as usize;
        let as_public = &body[21..21 + idlen];
        let cipher = &body[21 + idlen..];
        let asp = agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, as_public);
        let (cek, nonce) = agreement::agree_ephemeral(ua.private, &asp, |secret| {
            let prk_key = hkdf::Salt::new(hkdf::HKDF_SHA256, &ua.auth).extract(secret);
            let mut info = b"WebPush: info\0".to_vec();
            info.extend_from_slice(&ua.public);
            info.extend_from_slice(as_public);
            let mut ikm = [0u8; 32];
            expand(&prk_key, &[&info], &mut ikm)?;
            let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, salt).extract(&ikm);
            let (mut c, mut n) = ([0u8; 16], [0u8; 12]);
            expand(&prk, &[b"Content-Encoding: aes128gcm\0"], &mut c)?;
            expand(&prk, &[b"Content-Encoding: nonce\0"], &mut n)?;
            Some((c, n))
        })
        .ok()??;
        let key = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_128_GCM, &cek).ok()?);
        let mut buf = cipher.to_vec();
        let plain = key
            .open_in_place(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::empty(),
                &mut buf,
            )
            .ok()?;
        let end = plain.iter().rposition(|b| *b != 0)?;
        assert_eq!(plain[end], 0x02, "délimiteur du dernier enregistrement");
        Some(plain[..end].to_vec())
    }

    #[test]
    fn a_message_encrypted_for_a_browser_decrypts_with_its_keys() {
        let u = ua();
        let body = encrypt(&u.public, &u.auth, "Tour terminé · é".as_bytes()).unwrap();
        assert_eq!(body[20], 65);
        assert_eq!(decrypt(u, &body).unwrap(), "Tour terminé · é".as_bytes());
    }

    #[test]
    fn the_wrong_auth_secret_does_not_decrypt() {
        let mut u = ua();
        let body = encrypt(&u.public, &u.auth, b"secret").unwrap();
        u.auth[0] ^= 1;
        assert!(decrypt(u, &body).is_none());
    }

    #[test]
    fn a_malformed_key_or_an_oversized_message_is_refused() {
        let u = ua();
        assert!(encrypt(&u.public[..64], &u.auth, b"x").is_none());
        assert!(encrypt(&u.public, &u.auth, &vec![b'x'; MAX_PLAINTEXT + 1]).is_none());
        assert!(encrypt(&u.public, &u.auth, &vec![b'x'; MAX_PLAINTEXT]).is_some());
    }

    #[test]
    fn the_vapid_token_is_a_valid_es256_jwt_for_the_push_service() {
        let home = tempfile::tempdir().unwrap();
        let wp = WebPush::new(home.path());
        let v = wp.vapid().unwrap();
        let h = vapid_header(
            &v,
            "https://web.push.apple.com/abc?x=1",
            "https://example.org",
            1_900_000_000,
        )
        .unwrap();
        let rest = h.strip_prefix("vapid t=").unwrap();
        let (jwt, k) = rest.split_once(",k=").unwrap();
        assert_eq!(k, wp.public_key().unwrap());
        let (signed, sig) = jwt.rsplit_once('.').unwrap();
        let sig = URL_SAFE_NO_PAD.decode(sig).unwrap();
        assert_eq!(sig.len(), 64);
        let public = URL_SAFE_NO_PAD.decode(k).unwrap();
        assert_eq!(public.len(), 65);
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, &public)
            .verify(signed.as_bytes(), &sig)
            .unwrap();
        let claims: Value = serde_json::from_slice(
            &URL_SAFE_NO_PAD
                .decode(signed.split('.').nth(1).unwrap())
                .unwrap(),
        )
        .unwrap();
        assert_eq!(claims["aud"], "https://web.push.apple.com");
        assert_eq!(claims["sub"], "https://example.org");
        assert_eq!(claims["exp"], 1_900_000_000u64);
    }

    #[test]
    fn the_vapid_key_is_created_once_and_kept_private() {
        let home = tempfile::tempdir().unwrap();
        let a = WebPush::new(home.path()).public_key().unwrap();
        assert_eq!(WebPush::new(home.path()).public_key().unwrap(), a);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let p = home.path().join("plugin-data/web-push/vapid.pk8");
            assert_eq!(fs::metadata(p).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn only_known_push_services_are_accepted() {
        for ok in [
            "https://web.push.apple.com/QWxs",
            "https://fcm.googleapis.com/fcm/send/abc",
            "https://updates.push.services.mozilla.com/wpush/v2/x",
            "https://wns2-par02p.notify.windows.com/w/?token=x",
        ] {
            assert!(allowed_endpoint(ok), "{ok}");
        }
        for bad in [
            "http://web.push.apple.com/x",
            "https://evil.example.com/x",
            "https://web.push.apple.com.evil.com/x",
            "https://user:pw@web.push.apple.com/x",
            "https://web.push.apple.com:8443/x",
            "https://169.254.169.254/latest",
            "https://localhost/x",
            "not a url",
        ] {
            assert!(!allowed_endpoint(bad), "{bad}");
        }
    }

    fn sub_keys() -> (String, String) {
        let u = ua();
        (
            URL_SAFE_NO_PAD.encode(&u.public),
            URL_SAFE_NO_PAD.encode(u.auth),
        )
    }

    #[test]
    fn subscriptions_are_validated_replaced_persisted_and_removed() {
        let home = tempfile::tempdir().unwrap();
        let wp = WebPush::new(home.path());
        let (k, a) = sub_keys();
        let ep = "https://web.push.apple.com/one";
        assert!(!wp.active());
        assert_eq!(
            wp.subscribe("https://evil.example.com/x", &k, &a, "fr", "ann"),
            Err(WebPushError::Invalid)
        );
        assert_eq!(
            wp.subscribe(ep, "AAAA", &a, "fr", "ann"),
            Err(WebPushError::Invalid)
        );
        assert_eq!(
            wp.subscribe(ep, &k, "AAAA", "fr", "ann"),
            Err(WebPushError::Invalid)
        );
        wp.subscribe(ep, &k, &a, "fr", "ann").unwrap();
        wp.subscribe(ep, &k, &a, "fr", "ann").unwrap(); // même appareil : remplacé
        assert_eq!(wp.count(), 1);
        assert!(
            WebPush::new(home.path()).is_subscribed(ep),
            "survit au redémarrage"
        );
        assert!(wp.unsubscribe(ep));
        assert!(!wp.unsubscribe(ep));
        assert!(!WebPush::new(home.path()).active());
    }

    #[test]
    fn fifty_people_each_have_their_devices_and_the_server_stays_bounded() {
        let home = tempfile::tempdir().unwrap();
        let wp = WebPush::new(home.path());
        let (k, a) = sub_keys();
        let add = |who: &str, i: usize| {
            let ep = format!("https://web.push.apple.com/{who}/{i}");
            wp.subscribe(&ep, &k, &a, "fr", who)
        };
        for i in 0..DEVICES.per_person {
            add("ann", i).unwrap();
        }
        assert!(matches!(add("ann", 99), Err(WebPushError::Full(f)) if !f.server));
        for n in 0..49 {
            add(&format!("p{n}"), 0).unwrap();
        }
        assert_eq!(wp.logins().len(), 50);
    }

    #[test]
    fn the_fixed_labels_follow_the_phone_language() {
        let m = |kind: &str| Message {
            title: "Neo".into(),
            body: String::new(),
            tag: String::new(),
            session: String::new(),
            kind: kind.into(),
            ..Default::default()
        };
        assert_eq!(m("approval").title_for("fr"), "Neo · Approbation requise");
        assert_eq!(m("approval").title_for("en"), "Neo · Approval needed");
        assert_eq!(m("turn_error").title_for(""), "Neo · Le tour a échoué");
        assert_eq!(m("reply").title_for("en"), "Neo");
    }

    #[test]
    fn banner_text_is_one_bounded_line() {
        assert_eq!(clip("a\n\n b   c", 20), "a b c");
        assert_eq!(clip("abcdefghij", 5), "abcd…");
        assert_eq!(topic("neo/approval:1 é"), "neoapproval1");
    }

    /// Un service de push de pacotille : il garde la requête et répond `status`.
    async fn fake_service(
        status: u16,
    ) -> (String, tokio::sync::oneshot::Receiver<(String, Vec<u8>)>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/push/x", l.local_addr().unwrap());
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut tmp = [0u8; 8192];
            loop {
                let n = s.read(&mut tmp).await.unwrap();
                buf.extend_from_slice(&tmp[..n]);
                let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
                    continue;
                };
                let head = String::from_utf8_lossy(&buf[..end]).to_string();
                let len = head
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length: ")
                            .map(|v| v.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                if buf.len() >= end + 4 + len {
                    let body = buf[end + 4..end + 4 + len].to_vec();
                    let _ = tx.send((head, body));
                    break;
                }
            }
            let _ = s
                .write_all(
                    format!(
                        "HTTP/1.1 {status} X\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                    )
                    .as_bytes(),
                )
                .await;
        });
        (url, rx)
    }

    #[tokio::test]
    async fn a_delivery_carries_the_vapid_headers_and_an_encrypted_body() {
        let home = tempfile::tempdir().unwrap();
        let wp = WebPush::new(home.path());
        let u = ua();
        let (url, rx) = fake_service(201).await;
        let sub = Subscription {
            endpoint: url,
            p256dh: URL_SAFE_NO_PAD.encode(&u.public),
            auth: URL_SAFE_NO_PAD.encode(u.auth),
            created: 0,
            lang: "en".to_owned(),
            login: "ann".into(),
        };
        let msg = Message {
            title: "Neo".into(),
            body: "rm -rf build".into(),
            tag: "neo-approval".into(),
            session: "s1".into(),
            kind: "approval".into(),
            ..Default::default()
        };
        assert_eq!(wp.deliver(&sub, &msg).await, Delivery::Sent);
        let (head, body) = rx.await.unwrap();
        let head = head.to_ascii_lowercase();
        assert!(head.contains("content-encoding: aes128gcm"));
        assert!(head.contains("urgency: high"));
        assert!(head.contains("ttl: 14400"));
        assert!(head.contains("topic: neo-approval"));
        assert!(head.contains("authorization: vapid t="));
        let plain: Value = serde_json::from_slice(&decrypt(u, &body).unwrap()).unwrap();
        assert_eq!(plain["title"], "Neo · Approval needed");
        assert_eq!(plain["session"], "s1");
        assert_eq!(plain["kind"], "approval");
    }

    #[tokio::test]
    async fn a_gone_subscription_is_reported_so_it_can_be_forgotten() {
        let home = tempfile::tempdir().unwrap();
        let wp = WebPush::new(home.path());
        let u = ua();
        let (url, _rx) = fake_service(410).await;
        let sub = Subscription {
            endpoint: url,
            p256dh: URL_SAFE_NO_PAD.encode(&u.public),
            auth: URL_SAFE_NO_PAD.encode(u.auth),
            created: 0,
            lang: "fr".to_owned(),
            login: "ann".into(),
        };
        let msg = Message {
            title: "t".into(),
            body: "b".into(),
            tag: "x".into(),
            session: String::new(),
            kind: "reply".into(),
            ..Default::default()
        };
        assert_eq!(wp.deliver(&sub, &msg).await, Delivery::Gone);
    }
}
