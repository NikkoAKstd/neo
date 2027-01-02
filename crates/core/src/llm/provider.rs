//! Abstraction commune des providers de modèles, et routage par nom de modèle.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use futures::stream::BoxStream;
use futures::StreamExt;

use super::reasoning::Levels;
use super::{ChatRequest, EffortScale, ErrorClass, LlmChunk, LlmClient, LlmError};

/// Un fournisseur de complétions de chat en flux.
///
/// Le modèle demandé est dans `req.model` ; un provider l'envoie tel quel.
#[async_trait]
pub trait LlmProvider: Send + Sync {
    async fn stream(
        &self,
        req: ChatRequest,
    ) -> Result<BoxStream<'static, Result<LlmChunk, LlmError>>, LlmError>;

    /// A completion for messages already in the OpenAI JSON shape, with multi-part `content` (an
    /// image as a data URL). Only a provider that speaks the OpenAI chat format can
    /// send it; the default refuses, so no other kind of provider ever gets a shape it would
    /// misread. No fallback: the caller chose a model for what it can do (here: see images).
    async fn stream_values(
        &self,
        _model: &str,
        _messages: Vec<serde_json::Value>,
        _ctx: &RouteCtx<'_>,
    ) -> Result<BoxStream<'static, Result<LlmChunk, LlmError>>, LlmError> {
        Err(LlmError::Decode(
            "this provider cannot send multi-part messages".into(),
        ))
    }

    /// Like [`LlmProvider::stream`] with what only the caller knows: the models the session may
    /// use and where to report a switch of model. A provider that does not route ignores it.
    async fn stream_routed(
        &self,
        req: ChatRequest,
        _ctx: &RouteCtx<'_>,
    ) -> Result<BoxStream<'static, Result<LlmChunk, LlmError>>, LlmError> {
        self.stream(req).await
    }

    /// The effort levels of `model` and the one sent when nobody chose, for a screen to offer.
    async fn effort_scale(&self, _model: &str) -> EffortScale {
        EffortScale::of(&Levels::Unknown)
    }
}

/// Reports a switch of model to the caller of one request (see [`RouteCtx`]).
pub type RouteObserver<'a> = &'a (dyn Fn(&FallbackEvent) + Send + Sync);

/// What the caller of one request tells the router.
#[derive(Default, Clone, Copy)]
pub struct RouteCtx<'a> {
    /// The models (declared names) this request may use, the first one and every fallback: `None`
    /// is "all of them". Set from the `models.allowed` of the profile of the session.
    pub allowed: Option<&'a [String]>,
    /// Called for every switch of model of THIS request, in addition to the router's own observer.
    pub observer: Option<RouteObserver<'a>>,
    /// The providers where this request is paid with the key of one person, by provider name; a provider
    /// that is not there uses its shared key.
    pub keys: Option<&'a BTreeMap<String, KeyChoice>>,
}

/// Which key a request to a provider is sent with, when it is not the shared one.
#[derive(Clone, PartialEq, Eq)]
pub enum KeyChoice {
    /// The person's own key.
    Own(String),
    /// Their own key is required and they have none: nothing is sent, and no other key is used.
    Missing,
}

impl std::fmt::Debug for KeyChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            KeyChoice::Own(_) => "Own(…)",
            KeyChoice::Missing => "Missing",
        })
    }
}

/// Who may use which model: the allowed list of a session, read by the turn loop before each call.
#[async_trait]
pub trait RoutePolicy: Send + Sync {
    /// The declared model names the session may use; `None`: all of them.
    fn allowed_models(&self, session: &str) -> Option<Vec<String>>;

    /// Whether the person's own key pays for a turn of `session` answered by `model`: it does not count in their
    /// budget of the shared key.
    async fn paid_by_own_key(&self, _session: &str, _model: &str) -> bool {
        false
    }

    /// [`RouteCtx::keys`] for a turn of `session`: the calls a person asked for. The calls made beside a
    /// turn (titles, summaries) always use the shared keys.
    async fn own_keys(&self, _session: &str) -> BTreeMap<String, KeyChoice> {
        BTreeMap::new()
    }
}

#[async_trait]
impl LlmProvider for LlmClient {
    async fn stream(
        &self,
        req: ChatRequest,
    ) -> Result<BoxStream<'static, Result<LlmChunk, LlmError>>, LlmError> {
        LlmClient::stream(self, req).await
    }

    async fn stream_values(
        &self,
        model: &str,
        messages: Vec<serde_json::Value>,
        _ctx: &RouteCtx<'_>,
    ) -> Result<BoxStream<'static, Result<LlmChunk, LlmError>>, LlmError> {
        LlmClient::stream_values(self, model, messages).await
    }

    async fn effort_scale(&self, model: &str) -> EffortScale {
        self.scale_of(model).await
    }
}

#[async_trait]
impl<T: LlmProvider + ?Sized> LlmProvider for Arc<T> {
    async fn stream(
        &self,
        req: ChatRequest,
    ) -> Result<BoxStream<'static, Result<LlmChunk, LlmError>>, LlmError> {
        (**self).stream(req).await
    }

    async fn stream_routed(
        &self,
        req: ChatRequest,
        ctx: &RouteCtx<'_>,
    ) -> Result<BoxStream<'static, Result<LlmChunk, LlmError>>, LlmError> {
        (**self).stream_routed(req, ctx).await
    }

    async fn stream_values(
        &self,
        model: &str,
        messages: Vec<serde_json::Value>,
        ctx: &RouteCtx<'_>,
    ) -> Result<BoxStream<'static, Result<LlmChunk, LlmError>>, LlmError> {
        (**self).stream_values(model, messages, ctx).await
    }

    async fn effort_scale(&self, model: &str) -> EffortScale {
        (**self).effort_scale(model).await
    }
}

/// Où envoyer un modèle nommé : un provider et l'identifiant chez ce provider.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModelRoute {
    pub provider: String,
    pub model_id: String,
    /// Niveaux de raisonnement que le modèle accepte tels quels (`reasoning_levels`) ; absent : la
    /// correspondance classique (rien au-dessus de `high`).
    pub levels: Option<Vec<String>>,
    /// `service_tier` envoyé quand la session est en mode rapide (`fast_tier`) ; absent : le mode
    /// rapide n'existe pas pour ce modèle et rien n'est envoyé.
    pub fast_tier: Option<String>,
    /// Longest answer declared for the model (`max_output_tokens`); absent: the default of the request.
    pub max_output_tokens: Option<u64>,
}

/// Pourquoi un modèle n'a pas pu répondre : ce qui peut déclencher le passage au modèle de secours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FallbackReason {
    /// HTTP 429.
    RateLimit,
    /// HTTP 5xx.
    ServerError,
    /// Pas de réponse dans le délai (connexion, en-têtes, HTTP 408).
    Timeout,
    /// Connexion refusée, coupée, DNS...
    Network,
    /// HTTP 401/403 (jamais par défaut : un secours ne doit pas masquer une clé périmée).
    Auth,
    /// La conversation dépasse la fenêtre du modèle : le secours doit avoir une PLUS GRANDE fenêtre.
    ContextExceeded,
}

impl FallbackReason {
    pub const ALL: [FallbackReason; 6] = [
        FallbackReason::RateLimit,
        FallbackReason::ServerError,
        FallbackReason::Timeout,
        FallbackReason::Network,
        FallbackReason::Auth,
        FallbackReason::ContextExceeded,
    ];

    /// Déclencheurs actifs quand rien n'est configuré : `auth` et `context_exceeded` demandent un
    /// choix explicite.
    pub const DEFAULT_ON: [FallbackReason; 4] = [
        FallbackReason::RateLimit,
        FallbackReason::ServerError,
        FallbackReason::Timeout,
        FallbackReason::Network,
    ];

    /// Le nom écrit dans `config.yaml` (`fallback.on`) et dans les journaux.
    pub fn as_str(self) -> &'static str {
        match self {
            FallbackReason::RateLimit => "rate_limit",
            FallbackReason::ServerError => "server_error",
            FallbackReason::Timeout => "timeout",
            FallbackReason::Network => "network",
            FallbackReason::Auth => "auth",
            FallbackReason::ContextExceeded => "context_exceeded",
        }
    }

    pub fn parse(s: &str) -> Option<FallbackReason> {
        FallbackReason::ALL.into_iter().find(|r| r.as_str() == s)
    }
}

impl fmt::Display for FallbackReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl LlmError {
    /// La raison de bascule de cette erreur, `None` quand aucun secours n'y répond (réponse
    /// illisible, flux tronqué, 4xx ordinaire, modèle refusé...).
    pub fn fallback_reason(&self) -> Option<FallbackReason> {
        match self {
            LlmError::Status {
                code: 429,
                class: ErrorClass::RateLimited,
                ..
            } => Some(FallbackReason::RateLimit),
            LlmError::Throttled { .. } => Some(FallbackReason::RateLimit),
            LlmError::Status {
                code: 500..=599,
                class: ErrorClass::Server,
                ..
            } => Some(FallbackReason::ServerError),
            LlmError::Status { code: 408, .. } | LlmError::Timeout(_) => {
                Some(FallbackReason::Timeout)
            }
            LlmError::Network(_) => Some(FallbackReason::Network),
            LlmError::Status {
                class: ErrorClass::Auth,
                ..
            } => Some(FallbackReason::Auth),
            LlmError::Status {
                class: ErrorClass::ContextExceeded,
                ..
            } => Some(FallbackReason::ContextExceeded),
            _ => None,
        }
    }
}

impl LlmError {
    /// Cause d'un échec, pour le journal : un vocabulaire FIXE (classe de l'échec, nombre de modèles
    /// essayés), jamais le texte de l'erreur, qui peut porter un corps du provider, une URL ou une clé,
    /// ni un code HTTP exact (le journal ne porte que des textes fixes, voir `crate::log`).
    pub fn log_cause(&self) -> String {
        match self {
            LlmError::Network(_) => "network".into(),
            LlmError::Throttled { .. } => "rate_limit".into(),
            LlmError::Timeout(_) => "timeout".into(),
            LlmError::NotAllowed(_) => "model_not_allowed".into(),
            LlmError::OwnKeyMissing(_) => "own_key_missing".into(),
            LlmError::Status { code, class, .. } => match class {
                ErrorClass::RateLimited => "rate_limit".into(),
                ErrorClass::Server => "server_error".into(),
                ErrorClass::ContextExceeded => "context_exceeded".into(),
                ErrorClass::Auth => "auth".into(),
                ErrorClass::Other if (400..500).contains(code) => "http_4xx".into(),
                ErrorClass::Other => "http_other".into(),
            },
            LlmError::Decode(_) => "decode".into(),
            LlmError::Truncated => "stream_truncated".into(),
            LlmError::OutputLimit => "output_limit".into(),
            LlmError::FallbackExhausted { models, last } => {
                format!("fallback_exhausted tried={} last={last}", models.len())
            }
        }
    }
}

/// Réglages de la chaîne de secours.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FallbackSettings {
    /// Déclencheurs communs à tous les modèles.
    pub on: Vec<FallbackReason>,
    /// Déclencheurs propres à un modèle (remplacent `on` pour ce modèle).
    pub per_model: BTreeMap<String, Vec<FallbackReason>>,
    /// Durée pendant laquelle un modèle défaillant est évité (0 : pas de refroidissement).
    pub cooldown: Duration,
    /// Nombre maximal de bascules par appel (0 : jamais de bascule).
    pub max_switches: usize,
    /// Les secours sont essayés du moins cher au plus cher ([`ModelCaps::price`]), au lieu de l'ordre de
    /// leur liste. Un prix inconnu passe en dernier.
    pub cheapest_first: bool,
}

/// Ce qu'on sait d'un modèle pour le choisir comme secours. `None` : inconnu, il est alors essayé.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ModelCaps {
    /// Fenêtre de contexte, en tokens.
    pub window: Option<u64>,
    pub vision: Option<bool>,
    pub tools: Option<bool>,
    /// Entrée + sortie, en dollars par million de tokens.
    pub price: Option<f64>,
}

/// Pourquoi un modèle de secours n'a pas été essayé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// Il vient d'échouer pour cette raison : il se repose.
    Cooling(FallbackReason),
    /// La requête est plus longue que sa fenêtre.
    Window,
    /// La requête porte des images, qu'il ne lit pas.
    Images,
    /// La requête porte des outils, qu'il ne sait pas appeler.
    Tools,
}

impl fmt::Display for SkipReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SkipReason::Cooling(r) => write!(f, "cooling after {r}"),
            SkipReason::Window => f.write_str("window too small"),
            SkipReason::Images => f.write_str("does not read images"),
            SkipReason::Tools => f.write_str("does not call tools"),
        }
    }
}

impl Default for FallbackSettings {
    fn default() -> Self {
        FallbackSettings {
            on: FallbackReason::DEFAULT_ON.to_vec(),
            per_model: BTreeMap::new(),
            cooldown: DEFAULT_COOLDOWN,
            max_switches: MAX_FALLBACKS,
            cheapest_first: false,
        }
    }
}

/// Refroidissement par défaut d'un modèle défaillant.
pub const DEFAULT_COOLDOWN: Duration = Duration::from_secs(30);
/// Plus long refroidissement accepté.
pub const MAX_COOLDOWN: Duration = Duration::from_secs(600);

/// Choisit le provider d'après `req.model`.
///
/// - un nom déclaré (`models`) est réécrit en identifiant du provider et envoyé à ce provider ;
/// - tout autre nom part inchangé vers le provider par défaut (les sessions
///   existantes mémorisent l'identifiant brut du modèle).
///
/// # Secours
/// Quand le modèle demandé a des `fallbacks` et qu'il échoue AVANT le début de la réponse (la
/// requête ou ses en-têtes), pour une raison que [`FallbackSettings`] déclare (`rate_limit`,
/// `server_error`, `timeout`, `network`, `auth`, `context_exceeded`), le suivant de la liste est
/// essayé. Garanties :
/// - un modèle (ou un même identifiant fournisseur sous un autre nom) n'est essayé qu'une fois par
///   appel, et au plus [`FallbackSettings::max_switches`] bascules ont lieu ;
/// - seule la liste du modèle DEMANDÉ est suivie (pas de boucle) ;
/// - `context_exceeded` ne passe qu'à un modèle de PLUS GRANDE fenêtre (`with_windows`) ;
/// - un flux ouvert n'est jamais rejoué : ce qui arrive ensuite est l'erreur normale du flux ;
/// - un modèle qui vient d'échouer, à l'ouverture ou au milieu de sa réponse, est évité pendant
///   `cooldown`, ou plus longtemps si le provider dit quand revenir (en mémoire, borné par
///   [`MAX_COOLDOWN`]), sauf si tous les modèles de la chaîne le sont ; un provider injoignable
///   (`network`) fait éviter tous ses modèles ; `context_exceeded` n'en arme pas (c'est la requête, pas
///   la santé du modèle) ;
/// - un secours dont on SAIT qu'il ne peut pas répondre est sauté : fenêtre plus petite que la requête,
///   images ou outils qu'il ne prend pas ([`ModelCaps`]) ;
/// - les modèles hors de la liste `allowed` de l'appelant ne sont ni demandés ni utilisés en secours.
pub struct ModelRouter {
    providers: BTreeMap<String, Arc<dyn LlmProvider>>,
    models: BTreeMap<String, ModelRoute>,
    default_provider: String,
    fallbacks: BTreeMap<String, Vec<String>>,
    observer: Option<FallbackObserver>,
    settings: FallbackSettings,
    /// Fenêtre de contexte (tokens) par nom de modèle déclaré.
    windows: BTreeMap<String, u64>,
    caps: BTreeMap<String, ModelCaps>,
    cooling: Arc<Cooling>,
}

/// Les modèles et les providers qui viennent d'échouer. Partagé avec les flux ouverts : une réponse coupée
/// au milieu compte aussi.
struct Cooling {
    /// (provider ou modèle) -> (fin du refroidissement, raison), en durée depuis `started`.
    until: Mutex<HashMap<Cooled, (Duration, FallbackReason)>>,
    started: Instant,
    clock: Option<Arc<dyn Fn() -> Duration + Send + Sync>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Cooled {
    Model(String),
    Provider(String),
}

impl Cooling {
    fn now(&self) -> Duration {
        match &self.clock {
            Some(c) => c(),
            None => self.started.elapsed(),
        }
    }

    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<Cooled, (Duration, FallbackReason)>> {
        self.until.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn reason(&self, model: &str, provider: &str) -> Option<FallbackReason> {
        let now = self.now();
        let map = self.map();
        [
            Cooled::Model(model.to_owned()),
            Cooled::Provider(provider.to_owned()),
        ]
        .iter()
        .find_map(|k| map.get(k).filter(|(until, _)| *until > now))
        .map(|(_, r)| *r)
    }

    fn arm(&self, model: &str, provider: &str, reason: FallbackReason, wait: Duration) {
        let now = self.now();
        let mut map = self.map();
        // Borné : une entrée par nom déclaré ; les expirées partent à l'occasion.
        map.retain(|_, (until, _)| *until > now);
        let until = (now + wait, reason);
        if reason == FallbackReason::Network {
            map.insert(Cooled::Provider(provider.to_owned()), until);
        }
        map.insert(Cooled::Model(model.to_owned()), until);
    }

    fn clear(&self, model: &str, provider: &str) {
        let mut map = self.map();
        map.remove(&Cooled::Model(model.to_owned()));
        map.remove(&Cooled::Provider(provider.to_owned()));
    }
}

/// Nombre maximal de modèles de secours par modèle (borne des tentatives : 1 + 4 requêtes au plus).
pub const MAX_FALLBACKS: usize = 4;

/// Transition de la chaîne de secours. Ne porte que des noms de modèles
/// déclarés : jamais de clé, d'URL, de corps de réponse ni de texte de prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FallbackEvent {
    /// `from` a échoué pour `reason` (ou est en refroidissement après cette raison) ; on essaie `to`.
    Switched {
        from: String,
        to: String,
        reason: FallbackReason,
    },
    /// `model` est dans la liste de secours, et n'est pas essayé.
    Skipped { model: String, why: SkipReason },
    /// Tous les modèles de la chaîne ont échoué ; `reason` est celle du dernier.
    Exhausted {
        tried: Vec<String>,
        reason: FallbackReason,
    },
}

pub type FallbackObserver = Arc<dyn Fn(&FallbackEvent) + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RouterError {
    #[error("default provider {0:?} is not declared")]
    UnknownDefaultProvider(String),
    #[error("model {model:?} uses undeclared provider {provider:?}")]
    UnknownProvider { model: String, provider: String },
    #[error("fallback of {model:?}: {reason}")]
    BadFallback { model: String, reason: String },
}

impl ModelRouter {
    pub fn new(
        providers: BTreeMap<String, Arc<dyn LlmProvider>>,
        models: BTreeMap<String, ModelRoute>,
        default_provider: impl Into<String>,
    ) -> Result<ModelRouter, RouterError> {
        let default_provider = default_provider.into();
        if !providers.contains_key(&default_provider) {
            return Err(RouterError::UnknownDefaultProvider(default_provider));
        }
        if let Some((name, r)) = models
            .iter()
            .find(|(_, r)| !providers.contains_key(&r.provider))
        {
            return Err(RouterError::UnknownProvider {
                model: name.clone(),
                provider: r.provider.clone(),
            });
        }
        Ok(ModelRouter {
            providers,
            models,
            default_provider,
            fallbacks: BTreeMap::new(),
            observer: None,
            settings: FallbackSettings::default(),
            windows: BTreeMap::new(),
            caps: BTreeMap::new(),
            cooling: Arc::new(Cooling {
                until: Mutex::new(HashMap::new()),
                started: Instant::now(),
                clock: None,
            }),
        })
    }

    /// Modèles de secours par modèle, dans l'ordre d'essai. Seule la liste du
    /// modèle demandé est suivie (jamais celle d'un modèle de secours) : pas
    /// de boucle possible, au plus `1 + MAX_FALLBACKS` requêtes.
    pub fn with_fallbacks(
        mut self,
        fallbacks: BTreeMap<String, Vec<String>>,
    ) -> Result<ModelRouter, RouterError> {
        let bad = |model: &str, reason: String| RouterError::BadFallback {
            model: model.to_string(),
            reason,
        };
        for (model, list) in &fallbacks {
            if !self.models.contains_key(model) {
                return Err(bad(model, "model is not declared".into()));
            }
            if list.len() > MAX_FALLBACKS {
                return Err(bad(model, format!("at most {MAX_FALLBACKS} fallbacks")));
            }
            for (i, f) in list.iter().enumerate() {
                if !self.models.contains_key(f) {
                    return Err(bad(model, format!("fallback {f:?} is not declared")));
                }
                if f == model || list[..i].contains(f) {
                    return Err(bad(model, format!("fallback {f:?} repeats a model")));
                }
            }
        }
        self.fallbacks = fallbacks;
        Ok(self)
    }

    /// Reçoit chaque transition de la chaîne de secours (journalisation).
    pub fn with_observer(mut self, observer: FallbackObserver) -> ModelRouter {
        self.observer = Some(observer);
        self
    }

    /// Déclencheurs, refroidissement et borne des bascules (voir [`FallbackSettings`]). Un modèle
    /// nommé dans `per_model` doit être déclaré.
    pub fn with_settings(mut self, settings: FallbackSettings) -> Result<ModelRouter, RouterError> {
        if let Some(m) = settings
            .per_model
            .keys()
            .find(|m| !self.models.contains_key(*m))
        {
            return Err(RouterError::BadFallback {
                model: m.clone(),
                reason: "model is not declared".into(),
            });
        }
        if settings.max_switches > MAX_FALLBACKS || settings.cooldown > MAX_COOLDOWN {
            return Err(RouterError::BadFallback {
                model: String::new(),
                reason: "max_switches or cooldown out of range".into(),
            });
        }
        self.settings = settings;
        Ok(self)
    }

    /// Fenêtre de contexte (tokens) de chaque modèle déclaré : un secours pour `context_exceeded`
    /// doit avoir une fenêtre STRICTEMENT plus grande que celle du modèle qui vient d'échouer.
    pub fn with_windows(mut self, windows: BTreeMap<String, u64>) -> ModelRouter {
        self.windows = windows;
        self
    }

    /// Ce que chaque modèle déclaré sait faire, et son prix (voir [`ModelCaps`]).
    pub fn with_caps(mut self, caps: BTreeMap<String, ModelCaps>) -> ModelRouter {
        self.caps = caps;
        self
    }

    /// Horloge du refroidissement (durée écoulée), pour les tests.
    pub fn with_clock(mut self, clock: Arc<dyn Fn() -> Duration + Send + Sync>) -> ModelRouter {
        self.cooling = Arc::new(Cooling {
            until: Mutex::new(HashMap::new()),
            started: Instant::now(),
            clock: Some(clock),
        });
        self
    }

    /// Pourquoi `model` ne pourrait pas répondre à `req`, `size` étant la longueur estimée de celle-ci.
    fn unfit(&self, model: &str, req: &ChatRequest, size: u64) -> Option<SkipReason> {
        let caps = self.caps.get(model).copied().unwrap_or_default();
        if caps.window.is_some_and(|w| size > w) {
            Some(SkipReason::Window)
        } else if caps.vision == Some(false) && !req.images.is_empty() {
            Some(SkipReason::Images)
        } else if caps.tools == Some(false) && req.tools.as_ref().is_some_and(|t| !t.is_empty()) {
            Some(SkipReason::Tools)
        } else {
            None
        }
    }

    fn observe(&self, ctx: &RouteCtx<'_>, event: FallbackEvent) {
        if let Some(o) = &self.observer {
            o(&event);
        }
        if let Some(o) = ctx.observer {
            o(&event);
        }
    }

    fn observe_skips(&self, ctx: &RouteCtx<'_>, skipped: &mut Vec<(String, SkipReason)>) {
        for (model, why) in skipped.drain(..) {
            self.observe(ctx, FallbackEvent::Skipped { model, why });
        }
    }

    /// Le nom déclaré que désigne `name` (lui-même, ou le modèle déclaré dont c'est l'identifiant
    /// fournisseur), pour la liste `allowed`.
    fn is_allowed(&self, name: &str, allowed: &[String]) -> bool {
        allowed.iter().any(|a| {
            a == name
                || self
                    .models
                    .get(a)
                    .is_some_and(|r| !self.models.contains_key(name) && r.model_id == name)
        })
    }

    fn triggers(&self, model: &str) -> &[FallbackReason] {
        self.settings
            .per_model
            .get(model)
            .map_or(self.settings.on.as_slice(), Vec::as_slice)
    }

    fn window(&self, model: &str) -> Option<u64> {
        self.windows.get(model).copied()
    }

    fn cooled(&self, model: &str) -> Option<FallbackReason> {
        self.cooling.reason(model, self.route(model).0)
    }

    /// Combien de temps éviter un modèle après cet échec ; `None` : pas du tout.
    fn rest_after(&self, err: &LlmError, reason: FallbackReason) -> Option<Duration> {
        if self.settings.cooldown.is_zero() || reason == FallbackReason::ContextExceeded {
            return None;
        }
        let asked = Duration::from_secs(u64::from(err.retry_after().unwrap_or(0)));
        Some(self.settings.cooldown.max(asked).min(MAX_COOLDOWN))
    }

    /// Modèles en refroidissement et raison (pour les tests et le diagnostic).
    pub fn cooling_models(&self) -> Vec<(String, FallbackReason)> {
        let now = self.cooling.now();
        let map = self.cooling.map();
        let mut v: Vec<_> = map
            .iter()
            .filter(|(_, (u, _))| *u > now)
            .filter_map(|(k, (_, r))| match k {
                Cooled::Model(m) => Some((m.clone(), *r)),
                Cooled::Provider(_) => None,
            })
            .collect();
        v.sort();
        v
    }

    /// `stream`, dont un échec au milieu de la réponse fait éviter le modèle aux appels suivants.
    fn watched(
        &self,
        stream: BoxStream<'static, Result<LlmChunk, LlmError>>,
        model: &str,
    ) -> BoxStream<'static, Result<LlmChunk, LlmError>> {
        let cooling = self.cooling.clone();
        let (model, provider) = (model.to_owned(), self.route(model).0.to_owned());
        let (triggers, cooldown) = (self.triggers(&model).to_vec(), self.settings.cooldown);
        stream
            .inspect(move |item| {
                let Err(e) = item else { return };
                // Une réponse coupée : le modèle, pas le provider, qui vient de répondre.
                let reason = match e {
                    LlmError::Truncated | LlmError::Network(_) => FallbackReason::ServerError,
                    e => match e.fallback_reason() {
                        Some(r) if r != FallbackReason::ContextExceeded => r,
                        _ => return,
                    },
                };
                if triggers.contains(&reason) && !cooldown.is_zero() {
                    let asked = Duration::from_secs(u64::from(e.retry_after().unwrap_or(0)));
                    cooling.arm(
                        &model,
                        &provider,
                        reason,
                        cooldown.max(asked).min(MAX_COOLDOWN),
                    );
                }
            })
            .boxed()
    }

    /// Niveaux de raisonnement et palier de service déclarés pour un nom de modèle.
    fn wire_caps(&self, model: &str) -> (Option<Vec<String>>, Option<String>) {
        self.models
            .get(model)
            .map_or((None, None), |r| (r.levels.clone(), r.fast_tier.clone()))
    }

    /// Provider et identifiant effectifs pour un nom de modèle.
    pub fn route(&self, model: &str) -> (&str, String) {
        match self.models.get(model) {
            Some(r) => (r.provider.as_str(), r.model_id.clone()),
            None => (self.default_provider.as_str(), model.to_string()),
        }
    }
}

#[async_trait]
impl LlmProvider for ModelRouter {
    async fn effort_scale(&self, model: &str) -> EffortScale {
        if let (Some(levels), _) = self.wire_caps(model) {
            return EffortScale::declared(levels);
        }
        let (provider, id) = self.route(model);
        match self.providers.get(provider) {
            Some(p) => p.effort_scale(&id).await,
            None => EffortScale::of(&Levels::Unknown),
        }
    }

    async fn stream(
        &self,
        req: ChatRequest,
    ) -> Result<BoxStream<'static, Result<LlmChunk, LlmError>>, LlmError> {
        self.stream_routed(req, &RouteCtx::default()).await
    }

    /// Messages structurés (image en URL de données) : le modèle demandé SEUL, jamais de secours
    /// (un secours choisi pour sa disponibilité ne voit pas forcément les images), et seulement
    /// s'il est permis à l'appelant.
    async fn stream_values(
        &self,
        model: &str,
        messages: Vec<serde_json::Value>,
        ctx: &RouteCtx<'_>,
    ) -> Result<BoxStream<'static, Result<LlmChunk, LlmError>>, LlmError> {
        if let Some(allowed) = ctx.allowed {
            if !self.is_allowed(model, allowed) {
                return Err(LlmError::NotAllowed(model.to_owned()));
            }
        }
        let (name, model_id) = self.route(model);
        let provider = self
            .providers
            .get(name)
            .expect("providers checked in ModelRouter::new")
            .clone();
        match ctx.keys.and_then(|k| k.get(name)) {
            Some(KeyChoice::Missing) => Err(LlmError::OwnKeyMissing(name.to_owned())),
            Some(KeyChoice::Own(key)) => {
                let sent = provider.stream_values(&model_id, messages, ctx);
                super::client::with_own_key(key.clone(), sent).await
            }
            None => provider.stream_values(&model_id, messages, ctx).await,
        }
    }

    /// Essaie le modèle demandé puis ses modèles de secours (voir [`ModelRouter`]). Une erreur qui
    /// n'est pas un déclencheur, ou un modèle sans secours, renvoie l'erreur telle quelle ; une
    /// chaîne épuisée donne `LlmError::FallbackExhausted`.
    async fn stream_routed(
        &self,
        req: ChatRequest,
        ctx: &RouteCtx<'_>,
    ) -> Result<BoxStream<'static, Result<LlmChunk, LlmError>>, LlmError> {
        let first = req.model.clone();
        if let Some(allowed) = ctx.allowed {
            if !self.is_allowed(&first, allowed) {
                return Err(LlmError::NotAllowed(first));
            }
        }
        // Whose key pays, by the provider of a model. A person's key that is required and missing ends here:
        // no other key is used in its place.
        let choice = |m: &str| ctx.keys.and_then(|k| k.get(self.route(m).0));
        if choice(&first) == Some(&KeyChoice::Missing) {
            return Err(LlmError::OwnKeyMissing(self.route(&first).0.to_owned()));
        }
        // What failed with the shared key says nothing of a person's own, and the other way round.
        let cooled = |m: &str| match choice(m) {
            None => self.cooled(m),
            Some(_) => None,
        };
        // La chaîne : le modèle demandé puis ses secours permis, sans doublon (même nom ou même
        // identifiant fournisseur sous un autre nom).
        let mut chain: Vec<String> = vec![first.clone()];
        let mut routes = vec![self.route(&first)];
        let mut spares: Vec<&String> = self.fallbacks.get(&first).into_iter().flatten().collect();
        if self.settings.cheapest_first {
            let price = |m: &String| self.caps.get(m).and_then(|c| c.price);
            // Tri stable : à prix égal ou inconnu, l'ordre de la liste.
            spares.sort_by(|a, b| {
                let (a, b) = (price(a).unwrap_or(f64::MAX), price(b).unwrap_or(f64::MAX));
                a.total_cmp(&b)
            });
        }
        // Dits seulement si un modèle échoue : tant que le premier répond, personne n'est « sauté ».
        let mut skipped: Vec<(String, SkipReason)> = Vec::new();
        if self.settings.max_switches > 0 && !spares.is_empty() {
            let size = crate::tokens::estimate_request(
                req.notes.as_deref().unwrap_or_default(),
                &req.messages,
                req.tools.as_deref().unwrap_or_default(),
            );
            for f in spares {
                if ctx.allowed.is_some_and(|a| !self.is_allowed(f, a))
                    || choice(f) == Some(&KeyChoice::Missing)
                {
                    continue;
                }
                let (p, id) = self.route(f);
                if routes.iter().any(|(rp, rid)| *rp == p && *rid == id) {
                    continue;
                }
                if let Some(why) = self.unfit(f, &req, size) {
                    skipped.push((f.clone(), why));
                    continue;
                }
                routes.push((p, id));
                chain.push(f.clone());
            }
        }
        // Les modèles en refroidissement sont évités, sauf si toute la chaîne l'est.
        let mut candidates = chain.clone();
        if chain.len() > 1 {
            let healthy: Vec<String> = chain
                .iter()
                .filter(|m| cooled(m).is_none())
                .cloned()
                .collect();
            if !healthy.is_empty() && healthy.len() < chain.len() {
                for m in &chain[1..] {
                    if let Some(r) = cooled(m) {
                        skipped.push((m.clone(), SkipReason::Cooling(r)));
                    }
                }
                if let (Some(reason), Some(to)) = (cooled(&first), healthy.first()) {
                    if *to != first {
                        self.observe_skips(ctx, &mut skipped);
                        self.observe(
                            ctx,
                            FallbackEvent::Switched {
                                from: first.clone(),
                                to: to.clone(),
                                reason,
                            },
                        );
                    }
                }
                candidates = healthy;
            }
        }
        let mut tried: Vec<String> = Vec::new();
        let mut switches = 0usize;
        let mut idx = 0usize;
        loop {
            let name = candidates[idx].clone();
            let (provider, model_id) = self.route(&name);
            let provider = self
                .providers
                .get(provider)
                .expect("providers checked in ModelRouter::new")
                .clone();
            let mut attempt = req.clone();
            let (levels, fast_tier) = self.wire_caps(&name);
            attempt.wire_levels = levels;
            attempt.asked_model = Some(req.model.clone());
            attempt.max_output_tokens = self.models.get(&name).and_then(|r| r.max_output_tokens);
            attempt.service_tier = if req.fast { fast_tier } else { None };
            attempt.model = model_id;
            tried.push(name.clone());
            let own = match choice(&name) {
                Some(KeyChoice::Own(key)) => Some(key.clone()),
                _ => None,
            };
            let sent = match &own {
                Some(key) => {
                    super::client::with_own_key(key.clone(), provider.stream(attempt)).await
                }
                None => provider.stream(attempt).await,
            };
            let err = match sent {
                Ok(stream) => {
                    // A person's key is theirs alone: its failures cool nothing down for the others.
                    if chain.len() == 1 || own.is_some() {
                        return Ok(stream);
                    }
                    self.cooling.clear(&name, self.route(&name).0);
                    return Ok(self.watched(stream, &name));
                }
                Err(e) => e,
            };
            let Some(reason) = err.fallback_reason() else {
                return Err(err);
            };
            if self.settings.max_switches == 0 || !self.triggers(&name).contains(&reason) {
                return Err(err);
            }
            self.observe_skips(ctx, &mut skipped);
            if candidates.len() == 1 {
                return Err(err);
            }
            if let Some(wait) = self.rest_after(&err, reason).filter(|_| own.is_none()) {
                let provider = self.route(&name).0;
                self.cooling.arm(&name, provider, reason, wait);
            }
            // Le suivant : le prochain de la liste ; pour `context_exceeded`, le premier dont la
            // fenêtre est plus grande que celle du modèle qui vient d'échouer.
            let next = (idx + 1..candidates.len()).find(|&i| {
                if reason != FallbackReason::ContextExceeded {
                    return true;
                }
                match (self.window(&candidates[i]), self.window(&name)) {
                    (Some(w), Some(cur)) => w > cur,
                    _ => false,
                }
            });
            match next {
                Some(i) if switches < self.settings.max_switches => {
                    switches += 1;
                    self.observe(
                        ctx,
                        FallbackEvent::Switched {
                            from: name,
                            to: candidates[i].clone(),
                            reason,
                        },
                    );
                    idx = i;
                }
                // Rien à essayer ensuite : rien n'a été rejoué, l'erreur d'origine est la réponse.
                _ if switches == 0 => return Err(err),
                _ => {
                    self.observe(
                        ctx,
                        FallbackEvent::Exhausted {
                            tried: tried.clone(),
                            reason,
                        },
                    );
                    return Err(LlmError::FallbackExhausted {
                        models: tried,
                        last: reason,
                    });
                }
            }
        }
    }
}

/// A provider whose target can be replaced while the server runs (hot reload of providers and models):
/// every clone shares the same slot. A request in flight keeps the router it started with.
#[derive(Clone)]
pub struct ReloadableProvider(std::sync::Arc<std::sync::RwLock<std::sync::Arc<dyn LlmProvider>>>);

impl ReloadableProvider {
    pub fn new(inner: impl LlmProvider + 'static) -> Self {
        ReloadableProvider(std::sync::Arc::new(std::sync::RwLock::new(
            std::sync::Arc::new(inner),
        )))
    }

    /// From now on, new requests go to `inner`.
    pub fn swap(&self, inner: impl LlmProvider + 'static) {
        *self.0.write().unwrap_or_else(|p| p.into_inner()) = std::sync::Arc::new(inner);
    }

    fn current(&self) -> std::sync::Arc<dyn LlmProvider> {
        self.0.read().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

#[async_trait]
impl LlmProvider for ReloadableProvider {
    async fn stream(
        &self,
        req: ChatRequest,
    ) -> Result<BoxStream<'static, Result<LlmChunk, LlmError>>, LlmError> {
        self.current().stream(req).await
    }

    async fn stream_values(
        &self,
        model: &str,
        messages: Vec<serde_json::Value>,
        ctx: &RouteCtx<'_>,
    ) -> Result<BoxStream<'static, Result<LlmChunk, LlmError>>, LlmError> {
        self.current().stream_values(model, messages, ctx).await
    }

    async fn stream_routed(
        &self,
        req: ChatRequest,
        ctx: &RouteCtx<'_>,
    ) -> Result<BoxStream<'static, Result<LlmChunk, LlmError>>, LlmError> {
        self.current().stream_routed(req, ctx).await
    }

    async fn effort_scale(&self, model: &str) -> EffortScale {
        self.current().effort_scale(model).await
    }
}
