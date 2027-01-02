//! Configuration: `<home>/config.yaml` and secrets in `<home>/.env`.
//!
//! Secrets (API keys) never live in `config.yaml`: it only holds the *name*
//! of the environment variable (`llm.api_key_env`). The value is read from
//! `<home>/.env` first, then from the process environment.

use neo_core::model_meta::{price_lookup, Price};
use neo_core::{ApprovalMode, ApprovalPolicy, CronMode};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

pub const CONFIG_FILE: &str = "config.yaml";
const ENV_FILE: &str = ".env";
/// Environment variables for the home directory, in priority order.
const HOME_ENV_VARS: &[&str] = &["NEO_SHARED_HOME", "NEO_HOME"];

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("config io error: {0}")]
    Io(#[from] io::Error),
    #[error("cannot resolve home directory: {0}")]
    Home(String),
    #[error("invalid config yaml: {0}")]
    Parse(String),
    #[error("invalid config: {0}")]
    Invalid(String),
    #[error("server.listen {0} is not a loopback address (only 127.0.0.0/8 and ::1 are allowed)")]
    NonLoopbackListen(SocketAddr),
}

/// Resolve the home directory. Pure: the environment lookup is injected.
///
/// `NEO_SHARED_HOME` and `NEO_HOME` empty or whitespace-only count as unset.
/// A value starting with `~/` is expanded with `HOME`; any other value starting with
/// `~` is rejected. The default is `<HOME>/.neo`. The result must be
/// absolute, so secrets can never land in the working directory by accident.
pub fn resolve_home(get_env: impl Fn(&str) -> Option<String>) -> Result<PathBuf, ConfigError> {
    let home = get_env("HOME").filter(|v| !v.trim().is_empty());
    let need_home = || {
        home.as_deref().map(PathBuf::from).ok_or_else(|| {
            ConfigError::Home(
                "HOME is not set; set NEO_SHARED_HOME or NEO_HOME to an absolute path".into(),
            )
        })
    };
    // Check environment variables in priority order
    let override_path = HOME_ENV_VARS
        .iter()
        .find_map(|var| get_env(var).filter(|v| !v.trim().is_empty()));
    let path = match override_path {
        Some(o) => {
            let o = o.trim();
            if let Some(rest) = o.strip_prefix("~/") {
                need_home()?.join(rest)
            } else if o.starts_with('~') {
                return Err(ConfigError::Home(format!(
                    "home override {o:?}: only a leading `~/` is supported"
                )));
            } else {
                PathBuf::from(o)
            }
        }
        None => need_home()?.join(".neo"),
    };
    if !path.is_absolute() {
        return Err(ConfigError::Home(format!(
            "home directory {} is not an absolute path",
            path.display()
        )));
    }
    Ok(path)
}

/// Serializes config.yaml / .env writers within the process (including the
/// whole read-modify-write of `write_secret`). Cross-process writers are not
/// coordinated; the rename keeps each file whole either way.
static WRITE_LOCK: Mutex<()> = Mutex::new(());
static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

pub(crate) fn lock_writes() -> MutexGuard<'static, ()> {
    WRITE_LOCK.lock().unwrap_or_else(|p| p.into_inner())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LlmSettings {
    pub base_url: String,
    pub model: String,
    /// NAME of the environment variable holding the API key (never the key).
    pub api_key_env: String,
    /// Recalculé depuis `default_provider` et `default_model` (voir `Config::sync_llm`) : jamais écrit.
    #[serde(skip)]
    derived: bool,
}

impl LlmSettings {
    fn is_derived(&self) -> bool {
        self.derived
    }
}

impl Default for LlmSettings {
    fn default() -> Self {
        Self {
            base_url: "https://openrouter.ai/api/v1".into(),
            model: "openai/gpt-4o-mini".into(),
            api_key_env: "OPEN_ROUTER_KEY".into(),
            derived: false,
        }
    }
}

/// Nom du provider et du modèle implicites issus de la section `llm:` historique.
pub const LEGACY_NAME: &str = "default";
const MAX_PROVIDERS: usize = 16;
const MAX_MODELS: usize = 64;

/// Types de provider pris en charge : le format de fil de leur API.
/// Chat Completions d'OpenAI (OpenRouter, DeepSeek, Ollama, LM Studio...) : `POST <base_url>/chat/completions`.
pub const PROVIDER_KIND_OPENAI: &str = "openai-compatible";
/// API Messages d'Anthropic : `POST <base_url>/messages`.
pub const PROVIDER_KIND_ANTHROPIC: &str = "anthropic-messages";
/// API Responses d'OpenAI : `POST <base_url>/responses`.
pub const PROVIDER_KIND_RESPONSES: &str = "openai-responses";
/// Claude sur Google Vertex AI : format Messages, modèle dans l'URL
/// (`<base_url>/<modèle>:streamRawPredict`, `base_url` finit par `/publishers/anthropic/models`), jeton OAuth Google.
pub const PROVIDER_KIND_ANTHROPIC_VERTEX: &str = "anthropic-vertex";
/// Harnais externes : un agent de code en ligne de commande qui mène le tour à la place de l'agent de Neo
/// (`command` + `args`, sa propre boucle d'outils, ses propres permissions). Ni `base_url` ni clé ici.
pub const PROVIDER_KIND_ENGINE_CLAUDE: &str = "engine-claude-code";
pub const PROVIDER_KIND_ENGINE_CODEX: &str = "engine-codex";
pub const PROVIDER_KIND_ENGINE_KIMI: &str = "engine-kimi";
pub const PROVIDER_KIND_ENGINE_COPILOT: &str = "engine-copilot";
pub const PROVIDER_KIND_ENGINE_OPENCODE: &str = "engine-opencode";

/// Ce `kind` est-il un harnais externe ?
pub fn is_engine_kind(kind: &str) -> bool {
    matches!(
        kind,
        PROVIDER_KIND_ENGINE_CLAUDE
            | PROVIDER_KIND_ENGINE_CODEX
            | PROVIDER_KIND_ENGINE_KIMI
            | PROVIDER_KIND_ENGINE_COPILOT
            | PROVIDER_KIND_ENGINE_OPENCODE
    )
}

/// Tous les types pris en charge.
pub const PROVIDER_KINDS: [&str; 9] = [
    PROVIDER_KIND_OPENAI,
    PROVIDER_KIND_ANTHROPIC,
    PROVIDER_KIND_RESPONSES,
    PROVIDER_KIND_ANTHROPIC_VERTEX,
    PROVIDER_KIND_ENGINE_CLAUDE,
    PROVIDER_KIND_ENGINE_CODEX,
    PROVIDER_KIND_ENGINE_KIMI,
    PROVIDER_KIND_ENGINE_COPILOT,
    PROVIDER_KIND_ENGINE_OPENCODE,
];

/// Un provider de modèles : un point d'accès et le NOM de la variable de sa clé.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProviderEntry {
    pub kind: String,
    pub base_url: String,
    /// NOM de la variable d'environnement de la clé (jamais la clé).
    pub api_key_env: String,
    /// Clés (comptes) SUPPLÉMENTAIRES du même provider, par NOM de variable : quand la clé en cours atteint sa limite
    /// d'usage (`429`, `402`) ou est refusée (`401`, `403`), la requête repart avec la suivante ; la clé refusée se
    /// repose 15 min (usage) ou 60 min (identifiants). 7 au plus, avec `api_key_env`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub api_key_envs: Vec<String>,
    /// Who pays for the turns of a person (enterprise mode, #167). `shared` (or empty): the key above. `personal`:
    /// each person's own key, required, kept in the vault. `optional`: their own if they gave one, else the key
    /// above. Calls made beside a turn (titles, summaries) always use the key above.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub keys: String,
    /// Au lieu d'une clé : un jeton d'accès délivré par un fournisseur d'identité (OAuth 2.0, flux
    /// « client credentials ») : Okta, Entra ID, Keycloak, devant un proxy LiteLLM ou une passerelle.
    /// Exclusif avec `api_key_env`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oauth: Option<ProviderOAuth>,
    /// En-têtes envoyés avec chaque requête (gateways : `x-portkey-api-key`, `cf-aig-authorization`, `api-key` d'Azure…).
    /// Une valeur peut contenir `${NOM}` : la variable (`.env`, environnement, coffre) est lue à chaque requête.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    /// Paramètres d'URL envoyés avec chaque requête (Azure : `api-version`).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub query: BTreeMap<String, String>,
    /// Attente la plus longue, en secondes (5..=900) : la connexion et le début de la réponse, puis chaque
    /// silence entre deux morceaux. La durée totale d'une réponse n'est pas bornée. Absente : 60.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_s: Option<u32>,
    /// Harnais externes seulement : le programme (chemin ou nom dans `PATH`). Vide : celui du type
    /// (`claude`, `codex`, `kimi`).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub command: String,
    /// Harnais externes : arguments ajoutés à la ligne de commande (permissions, modes…).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// Harnais externes : variables d'environnement du processus (`${NOM}` : un secret). Il ne reçoit rien d'autre
    /// de l'environnement du serveur que `PATH`, `HOME` et la locale.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Harnais externes : ressources allouées au processus (voir [`EngineLimits`]).
    #[serde(skip_serializing_if = "EngineLimits::is_default")]
    pub limits: EngineLimits,
}

impl ProviderEntry {
    /// Whether people put their own key here (`keys`): `Some(true)` when it is required.
    pub fn personal_keys(&self) -> Option<bool> {
        match self.keys.as_str() {
            "personal" => Some(true),
            "optional" => Some(false),
            _ => None,
        }
    }
}

/// Ressources d'un harnais externe. Un champ à `0` ou absent prend la valeur par défaut.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EngineLimits {
    /// Plafond du tas Node (Mo) pour les harnais écrits en Node (`--max-old-space-size`). 0 : 256.
    pub memory_mb: u32,
    /// Priorité du processus (`nice`, 0 à 19). Absent : 10 ; 0 reste une valeur valide (priorité normale).
    pub nice: Option<u8>,
    /// Durée maximale d'un tour, en secondes. 0 : pas de limite.
    pub timeout_secs: u32,
}

impl EngineLimits {
    pub const DEFAULT_MEMORY_MB: u32 = 256;
    pub const DEFAULT_NICE: u8 = 10;
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
    pub fn memory(&self) -> u32 {
        if self.memory_mb == 0 {
            Self::DEFAULT_MEMORY_MB
        } else {
            self.memory_mb
        }
    }
    pub fn niceness(&self) -> u8 {
        self.nice.unwrap_or(Self::DEFAULT_NICE).min(19)
    }
    /// Valide les bornes (appelé avant l'écriture de la config).
    pub fn check(&self) -> Result<(), String> {
        if self.memory_mb != 0 && !(64..=8192).contains(&self.memory_mb) {
            return Err("limits.memory_mb must be 0 or between 64 and 8192".into());
        }
        if self.nice.is_some_and(|n| n > 19) {
            return Err("limits.nice must be between 0 and 19".into());
        }
        if self.timeout_secs != 0 && !(10..=86_400).contains(&self.timeout_secs) {
            return Err("limits.timeout_secs must be 0 or between 10 and 86400".into());
        }
        Ok(())
    }
}

impl Default for ProviderEntry {
    fn default() -> Self {
        Self {
            kind: PROVIDER_KIND_OPENAI.into(),
            base_url: String::new(),
            api_key_env: String::new(),
            api_key_envs: Vec::new(),
            keys: String::new(),
            oauth: None,
            headers: BTreeMap::new(),
            query: BTreeMap::new(),
            command: String::new(),
            args: Vec::new(),
            env: BTreeMap::new(),
            limits: EngineLimits::default(),
            timeout_s: None,
        }
    }
}

/// Méthodes d'authentification du client auprès du point d'accès de jetons.
pub const OAUTH_BASIC: &str = "client_secret_basic";
pub const OAUTH_POST: &str = "client_secret_post";

/// Flux OAuth 2.0 « client credentials » d'un provider (`providers.<nom>.oauth`). Le secret du client
/// n'est jamais ici : `client_secret_env` nomme la variable d'environnement (ou le secret du coffre).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProviderOAuth {
    /// Point d'accès de jetons de l'IdP (`https://…/oauth2/v1/token`, `…/protocol/openid-connect/token`).
    pub token_url: String,
    pub client_id: String,
    /// NOM de la variable d'environnement du secret du client (jamais le secret).
    pub client_secret_env: String,
    /// `scope` demandé (Entra ID : `api://<id>/.default`). Absent : aucun.
    pub scope: Option<String>,
    /// `audience` demandé (Auth0, certains Keycloak). Absent : aucun.
    pub audience: Option<String>,
    /// `client_secret_basic` (défaut, HTTP Basic) ou `client_secret_post` (dans le corps).
    pub auth_method: String,
    /// Le flux : `client_credentials` (défaut ; Okta, Entra ID, Keycloak, Auth0), `jwt_bearer` (compte de service
    /// Google : `client_secret_env` porte la clé JSON), `google_metadata` (serveur de métadonnées d'une VM ou de GKE :
    /// aucun secret), `client_assertion` (JWT lu dans `assertion_file` : jeton projeté de Kubernetes pour Entra ID ou
    /// Keycloak, aucun secret), `token_exchange` (RFC 8693 : `assertion_file` échangé contre un jeton d'accès).
    pub grant: String,
    /// Fichier du JWT (`client_assertion`, `token_exchange`), chemin absolu, relu à chaque obtention.
    pub assertion_file: Option<String>,
    /// `subject_token_type` d'un `token_exchange` (défaut : un JWT).
    pub subject_token_type: Option<String>,
}

/// Les flux OAuth pris en charge.
pub const OAUTH_GRANTS: [&str; 5] = [
    "client_credentials",
    "jwt_bearer",
    "google_metadata",
    "client_assertion",
    "token_exchange",
];

impl Default for ProviderOAuth {
    fn default() -> Self {
        Self {
            token_url: String::new(),
            client_id: String::new(),
            client_secret_env: String::new(),
            scope: None,
            audience: None,
            auth_method: OAUTH_BASIC.into(),
            grant: "client_credentials".into(),
            assertion_file: None,
            subject_token_type: None,
        }
    }
}

/// Un modèle nommé : le provider qui le sert et son identifiant chez lui.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelEntry {
    pub provider: String,
    /// Identifiant envoyé au provider (ex. `openai/gpt-4o-mini`).
    pub model: String,
    /// Nom affiché dans l'interface (80 caractères au plus). Absent : l'alias. L'alias reste la clé
    /// que les routages, profils et sessions nomment ; seul le nom affiché se change librement.
    pub label: Option<String>,
    /// Modèles de secours, dans l'ordre d'essai, utilisés quand ce modèle échoue pour une raison de
    /// `fallback.on` (ou de son `fallback_on`) ; avec `context_exceeded`, seul un secours à plus
    /// grande fenêtre convient. Au plus [`MAX_FALLBACKS`], sans doublon ni lui-même.
    pub fallbacks: Vec<String>,
    /// Déclencheurs de bascule vers `fallbacks` PROPRES à ce modèle (`rate_limit`, `server_error`,
    /// `timeout`, `network`, `auth`, `context_exceeded`). Absent : ceux de `fallback.on`.
    pub fallback_on: Option<Vec<String>>,
    /// Fenêtre de contexte en tokens (1024..=10 000 000). Absente : table intégrée des modèles
    /// courants, puis 128 000. Sert au seuil de compression et aux jauges de l'app.
    pub context_window: Option<u64>,
    /// Sortie maximale en tokens (256..=2 000 000, et sous `context_window`) : réservée dans la
    /// fenêtre pour le seuil de compression.
    pub max_output_tokens: Option<u64>,
    /// Le modèle lit les images (affichage seul ; absent : non).
    pub supports_vision: Option<bool>,
    /// Le modèle appelle des outils (affichage seul ; absent : oui).
    pub supports_tools: Option<bool>,
    /// Le modèle raisonne (affichage seul ; absent : non).
    pub supports_reasoning: Option<bool>,
    /// Niveaux de `reasoning_effort` que ce modèle accepte tels quels sur le fil (`minimal`, `low`,
    /// `medium`, `high`, `xhigh`, `max`). Absent : correspondance classique, rien au-dessus de `high`.
    /// Avec la liste, un niveau demandé que le modèle n'a pas devient le plus haut qu'il a en dessous
    /// (`xhigh` sur un modèle qui s'arrête à `high` : `high`).
    pub reasoning_levels: Option<Vec<String>>,
    /// Palier de service envoyé (`service_tier`) quand la session est en mode rapide (`priority`,
    /// `fast`, `flex`...). Absent : le mode rapide n'existe pas pour ce modèle et rien n'est envoyé.
    pub fast_tier: Option<String>,
    /// Prix d'entrée, en dollars par million de tokens (affichage et aide au choix ; absent :
    /// inconnu). Fini et positif ou nul.
    pub price_input: Option<f64>,
    /// Prix de sortie, en dollars par million de tokens (mêmes règles que `price_input`).
    pub price_output: Option<f64>,
    /// Prix d'un token d'entrée relu du cache du provider, en dollars par million (mêmes règles). Absent : le
    /// rabais publié pour ce modèle, appliqué à `price_input` ; inconnu : `price_input`.
    pub price_cache_read: Option<f64>,
    /// Ce que le modèle accepte en entrée (`text`, `image`, `audio`, `video`, `file`) : l'usage
    /// (chat, vision, multimodal) s'en déduit. Affichage seul ; absent : inconnu.
    pub input_modalities: Option<Vec<String>>,
}

// Les prix sont validés finis (`validate_models`) : l'égalité est donc réflexive.
impl Eq for ModelEntry {}

/// Modalités d'entrée connues d'un modèle.
pub const INPUT_MODALITIES: [&str; 5] = ["text", "image", "audio", "video", "file"];
/// Plafond d'un prix, en dollars par million de tokens (garde contre une faute de frappe).
pub const MAX_PRICE_PER_MILLION: f64 = 100_000.0;

impl ModelEntry {
    /// Ce que cette entrée déclare des métadonnées du modèle.
    pub fn explicit_meta(&self) -> neo_core::model_meta::ExplicitMeta {
        neo_core::model_meta::ExplicitMeta {
            context_window: self.context_window,
            max_output_tokens: self.max_output_tokens,
            supports_vision: self.supports_vision,
            supports_tools: self.supports_tools,
            supports_reasoning: self.supports_reasoning,
        }
    }
}

/// Usages que `routing` sait nommer. Câblés : `title`, `compression`, `delegation`, `cron`,
/// `kanban`, `orchestrator`, et `default` (tous les usages câblés sans route propre). `session_search`
/// est lu sans être dans `ROUTING_WIRED` (explicite seulement). Les autres sont acceptés et validés mais sans effet : aucune fonction du serveur ne les lit encore.
pub const ROUTING_USAGES: [&str; 18] = [
    "default",
    "title",
    "compression",
    "vision",
    "image",
    "video",
    "web_extract",
    "session_search",
    "skills",
    "mcp",
    "approval",
    "delegation",
    "cron",
    "kanban",
    "orchestrator",
    "voice",
    "speech",
    "plan",
];
/// Usages de `routing` qu'une fonction du serveur lit.
pub const ROUTING_WIRED: [&str; 7] = [
    "default",
    "title",
    "compression",
    "delegation",
    "cron",
    "kanban",
    "orchestrator",
];

/// `routing:` : à quel modèle DÉCLARÉ (alias de `models`) chaque usage s'adresse. Jamais une URL ni
/// un provider libre. Un usage absent suit l'ordre de résolution documenté
/// (`aux_model::resolve_model_for`). Changer cette section demande un redémarrage.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RoutingSettings {
    /// Tout usage câblé sans route propre (travail d'arrière-plan : titres, résumés, cron...).
    pub default: Option<String>,
    pub title: Option<String>,
    pub compression: Option<String>,
    /// Modèle de l'outil `vision_analyze` : un modèle déclaré avec `supports_vision: true`
    /// chez un provider `openai-compatible`. Sans ce routage (ni créneau `vision` du profil), l'outil
    /// n'est pas proposé ; jamais par `routing.default`.
    pub vision: Option<String>,
    /// Modèle de l'outil `image_generate` : un alias dont le provider sert
    /// `/images/generations`. Sans ce routage, l'outil n'est pas proposé ; jamais par `routing.default`.
    pub image: Option<String>,
    /// Modèle de l'outil `video_generate` : un alias dont le provider sert `/videos` (API asynchrone
    /// de type OpenAI). Sans ce routage, l'outil n'est pas proposé ; jamais par `routing.default`.
    pub video: Option<String>,
    /// Résumé par un modèle du texte de `web_extract` : seulement quand ce routage est
    /// réglé et que l'appel demande `summarize`, jamais par `routing.default`.
    pub web_extract: Option<String>,
    /// Résumé par un modèle des résultats de l'outil `session_search` : seulement quand
    /// ce routage (ou le créneau du profil) est réglé, jamais par `routing.default`.
    pub session_search: Option<String>,
    /// Sans effet pour l'instant.
    pub skills: Option<String>,
    /// Sans effet pour l'instant.
    pub mcp: Option<String>,
    /// Sans effet pour l'instant.
    pub approval: Option<String>,
    /// Sous-agents de `delegate_task`.
    pub delegation: Option<String>,
    /// Runs cron (sans `model` propre au job).
    pub cron: Option<String>,
    /// Workers Kanban (sans `model_override` de la tâche).
    pub kanban: Option<String>,
    /// Triage Kanban : specify, decompose, estimate, describe-auto.
    pub orchestrator: Option<String>,
    /// Modèle de transcription de `POST /api/audio/transcribe` (la dictée de hermex) : un alias dont le
    /// provider est `openai-compatible`, avec sa clé, sert `/audio/transcriptions`. Sans ce routage,
    /// la route répond 400 ; jamais par `routing.default`.
    pub voice: Option<String>,
    /// Modèle de synthèse vocale (`POST /api/audio/speak`, l'outil `text_to_speech`) : un alias dont le
    /// provider est `openai-compatible`, avec sa clé, sert `/audio/speech`. Sans ce routage, la route
    /// répond 400 et l'outil n'est pas proposé ; jamais par `routing.default`.
    pub speech: Option<String>,
    /// Modèle d'une conversation EN MODE PLAN : un modèle fort qui explore en lecture seule et rédige
    /// le plan, pendant que la conversation (et ses sous-agents, par `delegation`) tourne sur un modèle
    /// rapide. L'approbation du plan rend la main au modèle de la conversation. Seulement quand il est
    /// réglé, jamais par `routing.default`.
    pub plan: Option<String>,
    /// Routage automatique par palier de difficulté (voir [`AutoRouting`]). Absent : désactivé.
    pub auto: Option<AutoRouting>,
}

/// Paliers de difficulté du routage automatique, du plus simple au plus complexe.
pub const AUTO_TIERS: [&str; 3] = ["simple", "intermediate", "complex"];
/// Nom par défaut de l'alias virtuel du routage automatique.
pub const AUTO_ALIAS: &str = "auto";
/// Plafond du délai d'une classification, en secondes.
pub const AUTO_TIMEOUT_MAX_S: u64 = 60;
/// Modes de `routing.auto.effort` : `off` (l'effort de la conversation ne change pas), `tier` (un effort
/// par palier) ou `router` (le routeur le choisit lui aussi, l'effort du palier en secours).
pub const AUTO_EFFORT_MODES: [&str; 3] = ["off", "tier", "router"];
/// Niveaux d'effort, du plus bas au plus haut ; `none` : l'effort par défaut du fournisseur.
pub const AUTO_EFFORTS: [&str; 7] = ["none", "minimal", "low", "medium", "high", "xhigh", "max"];
/// Niveaux que le routeur choisit (`effort: router`).
pub const AUTO_ROUTER_EFFORTS: [&str; 3] = ["low", "medium", "high"];

/// `routing.auto:` : un modèle « routeur » (Jev, via OpenRouter) classe chaque tour en `simple`,
/// `intermediate` ou `complex`, et le tour tourne sur le modèle déclaré pour ce palier.
///
/// Ce n'est PAS un réglage systématique : l'alias virtuel `alias` (défaut `auto`) se choisit comme
/// n'importe quel modèle, par session, profil (`default_model`) ou agent personnalisé (`model: auto`).
/// Un agent qui nomme un autre modèle garde ce modèle, sans appel au routeur.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AutoRouting {
    /// Alias de `models` du routeur (ex. `typesafe/jev-1.14` chez un provider OpenRouter) : il
    /// fournit le point d'accès et la clé de l'API Decisions (`POST <base_url>/decisions`).
    pub router: String,
    /// Nom sous lequel le routage se choisit (alias virtuel, ne doit pas être déclaré dans `models`).
    pub alias: String,
    /// Modèle (alias de `models`) de chaque palier.
    pub simple: String,
    pub intermediate: String,
    pub complex: String,
    /// Palier utilisé quand le routeur échoue, tarde ou n'est pas sûr de lui.
    pub fallback_tier: String,
    /// Probabilité minimale du palier choisi (0..=1) ; en dessous, `fallback_tier`. 0 : toujours le gagnant.
    pub min_confidence: f64,
    /// Délai d'une classification (1..=60 s) ; au-delà, `fallback_tier`.
    pub timeout_s: u64,
    /// Qui règle l'effort de raisonnement du tour routé : `off` (défaut : celui de la conversation),
    /// `tier` (`simple_effort`, `intermediate_effort`, `complex_effort`) ou `router` (le routeur choisit
    /// `low`, `medium` ou `high` ; en cas d'échec ou de doute, l'effort du palier).
    pub effort: String,
    /// Effort de chaque palier (`none`, `minimal`, `low`, `medium`, `high`, `xhigh`, `max`).
    pub simple_effort: String,
    pub intermediate_effort: String,
    pub complex_effort: String,
    /// Plafond de l'effort routé (le raisonnement se facture comme de la sortie). `xhigh` et
    /// `max` demandent de le relever.
    pub max_effort: String,
    /// Consigne donnée au routeur (vide : la consigne intégrée).
    pub instructions: String,
    /// Description de chaque palier pour le routeur (vide : celle intégrée).
    pub simple_hint: String,
    pub intermediate_hint: String,
    pub complex_hint: String,
    /// Consigne et description des niveaux de la question « effort » (`effort: router`) ; vide : le texte intégré.
    pub effort_instructions: String,
    pub effort_low_hint: String,
    pub effort_medium_hint: String,
    pub effort_high_hint: String,
}

impl Default for AutoRouting {
    fn default() -> Self {
        Self {
            router: String::new(),
            alias: AUTO_ALIAS.into(),
            simple: String::new(),
            intermediate: String::new(),
            complex: String::new(),
            fallback_tier: "intermediate".into(),
            min_confidence: 0.0,
            timeout_s: 8,
            effort: "off".into(),
            simple_effort: "low".into(),
            intermediate_effort: "medium".into(),
            complex_effort: "high".into(),
            max_effort: "high".into(),
            instructions: String::new(),
            simple_hint: String::new(),
            intermediate_hint: String::new(),
            complex_hint: String::new(),
            effort_instructions: String::new(),
            effort_low_hint: String::new(),
            effort_medium_hint: String::new(),
            effort_high_hint: String::new(),
        }
    }
}

impl AutoRouting {
    /// Le modèle du palier `tier` (`simple`, `intermediate`, `complex`).
    pub fn model_of(&self, tier: &str) -> Option<&str> {
        match tier {
            "simple" => Some(&self.simple),
            "intermediate" => Some(&self.intermediate),
            "complex" => Some(&self.complex),
            _ => None,
        }
    }

    /// L'effort du palier `tier`, plafonné par `max_effort`.
    pub fn effort_of_tier(&self, tier: &str) -> Option<String> {
        let e = match tier {
            "simple" => &self.simple_effort,
            "intermediate" => &self.intermediate_effort,
            "complex" => &self.complex_effort,
            _ => return None,
        };
        Some(self.clamp_effort(e))
    }

    /// `effort` ramené au plafond `max_effort`.
    pub fn clamp_effort(&self, effort: &str) -> String {
        let rank = |e: &str| AUTO_EFFORTS.iter().position(|l| *l == e).unwrap_or(0);
        if rank(effort) > rank(&self.max_effort) {
            self.max_effort.clone()
        } else {
            effort.to_owned()
        }
    }

    fn validate(
        &self,
        declared: &BTreeMap<String, ModelEntry>,
        known: &BTreeMap<String, ModelEntry>,
    ) -> Result<(), ConfigError> {
        let bad = |m: String| Err(ConfigError::Invalid(format!("routing.auto: {m}")));
        if !valid_ref_name(&self.alias) {
            return bad(format!("alias {:?} is not a valid name", self.alias));
        }
        if declared.contains_key(&self.alias) || self.alias == LEGACY_NAME {
            return bad(format!(
                "alias {:?} is already a declared model (choose another name)",
                self.alias
            ));
        }
        for (key, alias) in [
            ("router", &self.router),
            ("simple", &self.simple),
            ("intermediate", &self.intermediate),
            ("complex", &self.complex),
        ] {
            if alias == &self.alias || !known.contains_key(alias) {
                return bad(format!("{key}: {alias:?} is not a declared model"));
            }
        }
        if !AUTO_TIERS.contains(&self.fallback_tier.as_str()) {
            return bad(format!("fallback_tier must be one of {AUTO_TIERS:?}"));
        }
        if !(0.0..=1.0).contains(&self.min_confidence) {
            return bad("min_confidence must be in 0..=1".into());
        }
        if !AUTO_EFFORT_MODES.contains(&self.effort.as_str()) {
            return bad(format!("effort must be one of {AUTO_EFFORT_MODES:?}"));
        }
        for (key, e) in [
            ("simple_effort", &self.simple_effort),
            ("intermediate_effort", &self.intermediate_effort),
            ("complex_effort", &self.complex_effort),
            ("max_effort", &self.max_effort),
        ] {
            if !AUTO_EFFORTS.contains(&e.as_str()) {
                return bad(format!("{key} must be one of {AUTO_EFFORTS:?}"));
            }
        }
        if !(1..=AUTO_TIMEOUT_MAX_S).contains(&self.timeout_s) {
            return bad(format!("timeout_s must be in 1..={AUTO_TIMEOUT_MAX_S}"));
        }
        for (key, t) in [
            ("instructions", &self.instructions),
            ("simple_hint", &self.simple_hint),
            ("intermediate_hint", &self.intermediate_hint),
            ("complex_hint", &self.complex_hint),
            ("effort_instructions", &self.effort_instructions),
            ("effort_low_hint", &self.effort_low_hint),
            ("effort_medium_hint", &self.effort_medium_hint),
            ("effort_high_hint", &self.effort_high_hint),
        ] {
            if t.len() > 2000 {
                return bad(format!("{key}: 2000 bytes at most"));
            }
        }
        Ok(())
    }
}

// `min_confidence` est validé fini (`AutoRouting::validate`) : l'égalité est réflexive.
impl Eq for AutoRouting {}

impl RoutingSettings {
    /// L'alias réglé pour `usage` (nom de `ROUTING_USAGES`).
    pub fn get(&self, usage: &str) -> Option<&str> {
        match usage {
            "default" => &self.default,
            "title" => &self.title,
            "compression" => &self.compression,
            "vision" => &self.vision,
            "image" => &self.image,
            "video" => &self.video,
            "web_extract" => &self.web_extract,
            "session_search" => &self.session_search,
            "skills" => &self.skills,
            "mcp" => &self.mcp,
            "approval" => &self.approval,
            "delegation" => &self.delegation,
            "cron" => &self.cron,
            "kanban" => &self.kanban,
            "orchestrator" => &self.orchestrator,
            "voice" => &self.voice,
            "speech" => &self.speech,
            "plan" => &self.plan,
            _ => return None,
        }
        .as_deref()
    }

    fn entries(&self) -> impl Iterator<Item = (&'static str, &str)> + '_ {
        ROUTING_USAGES
            .into_iter()
            .filter_map(|u| self.get(u).map(|m| (u, m)))
    }
}

/// `fallback:` : quand un modèle passe à ses `fallbacks`. Changer cette section demande un
/// redémarrage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FallbackConfig {
    /// Déclencheurs communs : `rate_limit` (HTTP 429), `server_error` (5xx), `timeout`, `network`,
    /// `auth` (401/403), `context_exceeded` (fenêtre dépassée : secours à plus grande fenêtre).
    /// Défaut prudent : `auth` et `context_exceeded` ne sont pas inclus. `[]` coupe tout secours.
    pub on: Vec<String>,
    /// Un modèle qui vient d'échouer est évité ce nombre de secondes (0..=600 ; 0 : pas d'évitement).
    pub cooldown_secs: u64,
    /// Bascules au plus par appel (0..=4 ; 0 : jamais de bascule).
    pub max_switches: usize,
    /// Nouveaux essais d'un tour quand le provider répond « trop de requêtes » (429), 0..=10 (défaut 2).
    pub rate_limit_retries: u32,
    /// Attente la plus longue acceptée avant un de ces essais, en secondes, 1..=600 (défaut 30) : un
    /// `Retry-After` plus long arrête le tour avec l'erreur.
    pub rate_limit_max_wait_secs: u32,
    /// Nouveaux essais après un échec passager survenu avant le premier mot de la réponse : erreur du
    /// provider (5xx), réseau, flux coupé, 0..=5 (défaut 2). Délai dépassé : un seul.
    pub transient_retries: u32,
    /// Ordre d'essai des secours : `listed` (celui de `fallbacks`) ou `cheapest` (`price_input` +
    /// `price_output`, les prix inconnus en dernier).
    pub order: String,
}

/// Valeurs de `fallback.order`.
pub const FALLBACK_ORDERS: [&str; 2] = ["listed", "cheapest"];

impl Default for FallbackConfig {
    fn default() -> Self {
        Self {
            on: neo_core::llm::FallbackReason::DEFAULT_ON
                .iter()
                .map(|r| r.as_str().to_owned())
                .collect(),
            cooldown_secs: neo_core::llm::DEFAULT_COOLDOWN.as_secs(),
            max_switches: MAX_FALLBACKS,
            rate_limit_retries: neo_core::RATE_LIMIT_RETRIES,
            rate_limit_max_wait_secs: neo_core::RATE_LIMIT_MAX_WAIT_S,
            transient_retries: neo_core::TRANSIENT_RETRIES,
            order: FALLBACK_ORDERS[0].into(),
        }
    }
}

/// Lit une liste de déclencheurs (`rate_limit`...), sans doublon ; `what` nomme la clé fautive.
pub fn parse_fallback_on(
    what: &str,
    list: &[String],
) -> Result<Vec<neo_core::llm::FallbackReason>, ConfigError> {
    let mut out: Vec<neo_core::llm::FallbackReason> = Vec::new();
    for item in list {
        let Some(r) = neo_core::llm::FallbackReason::parse(item.trim()) else {
            return Err(ConfigError::Invalid(format!(
                "{what}: unknown trigger {item:?} (use rate_limit, server_error, timeout, network, \
                 auth or context_exceeded)"
            )));
        };
        if out.contains(&r) {
            return Err(ConfigError::Invalid(format!(
                "{what}: {item:?} is repeated"
            )));
        }
        out.push(r);
    }
    Ok(out)
}

impl FallbackConfig {
    fn validate(&self) -> Result<(), ConfigError> {
        parse_fallback_on("fallback.on", &self.on)?;
        if self.cooldown_secs > neo_core::llm::MAX_COOLDOWN.as_secs() {
            return Err(ConfigError::Invalid(
                "fallback.cooldown_secs must be in 0..=600".into(),
            ));
        }
        if self.rate_limit_retries > 10 {
            return Err(ConfigError::Invalid(
                "fallback.rate_limit_retries must be in 0..=10".into(),
            ));
        }
        if self.transient_retries > 5 {
            return Err(ConfigError::Invalid(
                "fallback.transient_retries must be in 0..=5".into(),
            ));
        }
        if !FALLBACK_ORDERS.contains(&self.order.as_str()) {
            return Err(ConfigError::Invalid(
                "fallback.order must be listed or cheapest".into(),
            ));
        }
        if !(1..=600).contains(&self.rate_limit_max_wait_secs) {
            return Err(ConfigError::Invalid(
                "fallback.rate_limit_max_wait_secs must be in 1..=600".into(),
            ));
        }
        if self.max_switches > MAX_FALLBACKS {
            return Err(ConfigError::Invalid(format!(
                "fallback.max_switches must be in 0..={MAX_FALLBACKS}"
            )));
        }
        Ok(())
    }
}

/// Borne des modèles de secours par modèle.
pub const MAX_FALLBACKS: usize = 4;

/// Modèle choisi : son nom, son provider et l'identifiant chez celui-ci.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedModel {
    /// Nom à mémoriser dans la session (alias déclaré, ou identifiant brut hérité).
    pub name: String,
    pub provider: String,
    pub model_id: String,
}

fn valid_tool_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 128
        && n.bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}

pub(crate) fn valid_ref_name(n: &str) -> bool {
    let b = n.as_bytes();
    !b.is_empty()
        && b.len() <= 64
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_' || *c == b'-')
}

/// Un harnais externe : un programme et ses arguments, rien d'un point d'accès.
fn validate_engine(name: &str, p: &ProviderEntry) -> Result<(), ConfigError> {
    let bad = |m: &str| Err(ConfigError::Invalid(format!("providers.{name}: {m}")));
    if !p.base_url.is_empty()
        || !p.api_key_env.is_empty()
        || !p.api_key_envs.is_empty()
        || p.oauth.is_some()
        || !p.headers.is_empty()
        || !p.query.is_empty()
        || p.timeout_s.is_some()
    {
        return bad("an external harness takes command, args and env only (no base_url, key, oauth, headers, query or timeout_s: see limits)");
    }
    let plain = |t: &str| t.len() <= 512 && !t.chars().any(char::is_control);
    if !plain(&p.command) || p.command.contains(char::is_whitespace) {
        return bad("command must be a program name or path, without spaces");
    }
    if p.args.len() > 32 || p.args.iter().any(|a| !plain(a)) {
        return bad("args: at most 32 entries, 512 characters each, no control characters");
    }
    if let Err(m) = p.limits.check() {
        return bad(&m);
    }
    if p.env.len() > 16 {
        return bad("env: at most 16 variables");
    }
    for (k, v) in &p.env {
        let ok = !k.is_empty()
            && k.len() <= 64
            && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            && !k.as_bytes()[0].is_ascii_digit();
        if !ok || !plain(v) {
            return bad(&format!("env.{k}: invalid name or value"));
        }
    }
    Ok(())
}

fn validate_provider(name: &str, p: &ProviderEntry) -> Result<(), ConfigError> {
    let bad = |m: &str| Err(ConfigError::Invalid(format!("providers.{name}: {m}")));
    if !PROVIDER_KINDS.contains(&p.kind.as_str()) {
        return bad(&format!(
            "unsupported kind {:?} (one of {PROVIDER_KINDS:?})",
            p.kind
        ));
    }
    if is_engine_kind(&p.kind) {
        if !p.keys.is_empty() {
            return bad("keys is not for external harnesses");
        }
        return validate_engine(name, p);
    }
    if !["", "shared", "personal", "optional"].contains(&p.keys.as_str()) {
        return bad("keys must be shared, personal or optional");
    }
    // A person's key replaces the credential neo sends: one written in a header would still go out with theirs.
    if p.personal_keys().is_some()
        && (p.oauth.is_some()
            || p.kind == PROVIDER_KIND_ANTHROPIC_VERTEX
            || p.headers.values().any(|v| v.contains("${")))
    {
        return bad("keys: personal and optional need an API key provider (no oauth, no Vertex, no secret in headers)");
    }
    if !p.command.is_empty() || !p.args.is_empty() || !p.env.is_empty() {
        return bad("command, args and env are for external harnesses (kind engine-*) only");
    }
    if !(p.base_url.starts_with("https://") || p.base_url.starts_with("http://")) {
        return bad("base_url must start with http:// or https://");
    }
    if p.base_url.contains('@') {
        return bad("base_url must not embed credentials");
    }
    if p.timeout_s.is_some_and(|t| !(5..=900).contains(&t)) {
        return bad("timeout_s must be in 5..=900");
    }
    for (what, map) in [("headers", &p.headers), ("query", &p.query)] {
        if map.len() > 16 {
            return bad(&format!("{what}: at most 16 entries"));
        }
        for (k, v) in map {
            let name_ok = !k.is_empty()
                && k.len() <= 64
                && k.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.');
            if !name_ok || v.len() > 1024 || v.chars().any(char::is_control) {
                return bad(&format!("{what}.{k}: invalid name or value"));
            }
            if what == "headers" {
                let l = k.to_ascii_lowercase();
                if [
                    "host",
                    "content-length",
                    "content-type",
                    "transfer-encoding",
                    "connection",
                    "accept",
                ]
                .contains(&l.as_str())
                {
                    return bad(&format!("headers.{k}: this header is set by neo"));
                }
            }
        }
    }
    if !p.api_key_envs.is_empty() {
        if p.api_key_env.is_empty() || p.oauth.is_some() {
            return bad("api_key_envs needs api_key_env (the first key) and no oauth");
        }
        if p.api_key_envs.len() > 7 {
            return bad("api_key_envs: at most 7 extra keys");
        }
        let mut seen = std::collections::BTreeSet::from([p.api_key_env.as_str()]);
        for n in &p.api_key_envs {
            if !env_name_ok(n) {
                return bad("api_key_envs must be variable NAMES (A-Z, 0-9, _), never keys");
            }
            if !seen.insert(n.as_str()) {
                return bad("api_key_envs: a variable is listed twice");
            }
        }
    }
    if let Some(o) = &p.oauth {
        if !p.api_key_env.is_empty() {
            return bad(
                "oauth and api_key_env are exclusive (a bearer token or an API key, not both)",
            );
        }
        if !OAUTH_GRANTS.contains(&o.grant.as_str()) {
            return bad(&format!("oauth.grant must be one of {OAUTH_GRANTS:?}"));
        }
        let plain_local = |u: &str| {
            ["http://127.0.0.1", "http://localhost", "http://[::1]"]
                .iter()
                .any(|h| {
                    u.strip_prefix(h)
                        .is_some_and(|r| r.is_empty() || r.starts_with(['/', ':']))
                })
        };
        let needs_url = !matches!(o.grant.as_str(), "jwt_bearer" | "google_metadata")
            || !o.token_url.is_empty();
        if needs_url {
            // The Google metadata server only speaks plain http (a link-local name).
            let metadata = o.grant == "google_metadata"
                && o.token_url.starts_with("http://metadata.google.internal/");
            if !(o.token_url.starts_with("https://") || plain_local(&o.token_url) || metadata) {
                return bad("oauth.token_url must be an https:// URL");
            }
            if o.token_url.len() > 2048
                || o.token_url.contains('@')
                || o.token_url.bytes().any(|b| !b.is_ascii_graphic())
            {
                return bad("oauth.token_url is not a plain URL without credentials");
            }
        }
        let needs_client = matches!(o.grant.as_str(), "client_credentials" | "client_assertion");
        if (needs_client && o.client_id.is_empty())
            || o.client_id.len() > 256
            || o.client_id.bytes().any(|b| !b.is_ascii_graphic())
        {
            return bad("oauth.client_id must be 1..=256 printable characters");
        }
        let needs_secret = matches!(o.grant.as_str(), "client_credentials" | "jwt_bearer");
        if (needs_secret || !o.client_secret_env.is_empty())
            && !crate::secrets::valid_secret_name(&o.client_secret_env)
        {
            return bad(
                "oauth.client_secret_env must name an environment variable (letters, digits, _)",
            );
        }
        let needs_file = matches!(o.grant.as_str(), "client_assertion" | "token_exchange");
        match &o.assertion_file {
            Some(f) if needs_file => {
                if !f.starts_with('/')
                    || f.len() > 512
                    || f.chars().any(char::is_control)
                    || f.contains("..")
                {
                    return bad("oauth.assertion_file must be an absolute path");
                }
            }
            None if needs_file => return bad("oauth.assertion_file is required by this grant"),
            Some(_) => {
                return bad(
                    "oauth.assertion_file only applies to client_assertion and token_exchange",
                )
            }
            None => {}
        }
        for (what, v, max) in [
            ("scope", &o.scope, 512),
            ("audience", &o.audience, 256),
            ("subject_token_type", &o.subject_token_type, 256),
        ] {
            if v.as_deref()
                .is_some_and(|v| v.len() > max || v.chars().any(char::is_control))
            {
                return bad(&format!(
                    "oauth.{what} is too long or has control characters"
                ));
            }
        }
        if o.auth_method != OAUTH_BASIC && o.auth_method != OAUTH_POST {
            return bad("oauth.auth_method must be client_secret_basic or client_secret_post");
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AuthSettings {
    /// Logins allowed to connect. Empty is valid and denies everyone. An entry is a login (compared
    /// ASCII-case-insensitively) or `*@example.com`: every login of that domain (an e-mail address from
    /// an SSO, where listing everybody is not practical).
    pub allowed_logins: Vec<String>,
    /// Where the identity comes from. `None` (default): `Tailscale-User-Login`, set by `tailscale serve`.
    /// `Some("x-forwarded-email")`: the header an authenticating reverse proxy in front of the server sets
    /// after a single sign-on (oauth2-proxy with Okta, Entra ID, Keycloak, any OIDC provider: the
    /// Kubernetes `ingress` mode). Either way the header is trusted ONLY on a loopback connection, so the
    /// proxy must run next to the server (same host, same pod network namespace) and be the only way in;
    /// the server itself still listens on loopback only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identity_header: Option<String>,
    /// Logins (same syntax as `allowed_logins`) limited to reading: they see sessions, boards, memory,
    /// settings, but start no turn and change nothing. The strictest role wins.
    pub readers: Vec<String>,
    /// Logins that converse and run tasks but change no configuration, secret, provider, MCP server,
    /// plugin or profile, and cannot restart the server. Every other allowed login is an administrator.
    pub operators: Vec<String>,
    /// Who to ask for access (a person, an address, a link), in plain text: shown to someone who signs in but is
    /// not admitted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contact: Option<String>,
}

/// What a login may do. `Reader` < `Operator` < `Admin`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    Reader,
    Operator,
    Admin,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Reader => "reader",
            Role::Operator => "operator",
            Role::Admin => "admin",
        }
    }
}

/// One entry of a login list against a login: equal ASCII-case-insensitively, or `*@example.com`.
pub fn login_matches(entry: &str, login: &str) -> bool {
    if let Some(domain) = entry.strip_prefix("*@") {
        let Some((local, d)) = login.rsplit_once('@') else {
            return false;
        };
        return !domain.is_empty()
            && !local.is_empty()
            && !local.contains('@')
            && d.eq_ignore_ascii_case(domain);
    }
    !entry.is_empty() && entry.eq_ignore_ascii_case(login)
}

impl AuthSettings {
    /// The role of an allowed login: reader, then operator (the strictest listed), otherwise admin.
    pub fn role_of(&self, login: &str) -> Role {
        if self.readers.iter().any(|e| login_matches(e, login)) {
            Role::Reader
        } else if self.operators.iter().any(|e| login_matches(e, login)) {
            Role::Operator
        } else {
            Role::Admin
        }
    }
}

/// Headers that can never carry an identity (a browser or a client sends them itself).
const FORBIDDEN_IDENTITY_HEADERS: [&str; 8] = [
    "authorization",
    "cookie",
    "host",
    "origin",
    "referer",
    "user-agent",
    "content-type",
    "tailscale-funnel-request",
];

impl AuthSettings {
    fn validate(&self) -> Result<(), ConfigError> {
        for (key, list) in [
            ("allowed_logins", &self.allowed_logins),
            ("readers", &self.readers),
            ("operators", &self.operators),
        ] {
            for entry in list {
                if entry.starts_with('*') {
                    let domain = entry.strip_prefix("*@").unwrap_or("");
                    if domain.is_empty()
                        || domain.contains(['*', '@'])
                        || !domain.bytes().all(|b| b.is_ascii_graphic())
                    {
                        return Err(ConfigError::Invalid(format!(
                            "auth.{key}: {entry:?} is not valid; a wildcard is written *@example.com"
                        )));
                    }
                }
            }
        }
        if self.readers.len() > 256 || self.operators.len() > 256 {
            return Err(ConfigError::Invalid(
                "auth.readers / auth.operators: 256 entries at most".into(),
            ));
        }
        if let Some(h) = &self.identity_header {
            let ok = !h.is_empty()
                && h.len() <= 64
                && h.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
            if !ok {
                return Err(ConfigError::Invalid(
                    "auth.identity_header must be a lowercase header name (a-z, 0-9, -), at most 64 characters"
                        .into(),
                ));
            }
            if FORBIDDEN_IDENTITY_HEADERS.contains(&h.as_str()) {
                return Err(ConfigError::Invalid(format!(
                    "auth.identity_header cannot be {h:?}"
                )));
            }
        }
        Ok(())
    }
}

/// Événements du serveur sur lesquels une règle d'automatisation peut se brancher (ceux du journal).
pub const AUTOMATION_EVENTS: [&str; 8] = [
    "update.available",
    "update.failed",
    "cron.run_finished",
    "kanban.task_done",
    "kanban.task_blocked",
    "subagent.finished",
    "turn.failed",
    "skill.created",
];

/// Une règle « sur événement, faire » SANS modèle : quand l'événement `on` survient (et que `status` et `when`
/// correspondent), la tâche planifiée `run_job` est lancée. Au plancher de config : l'agent ne peut pas s'en donner.
/// Un appel d'URL signé passe par `webhooks.targets`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AutomationRule {
    /// Nom de la règle (a-z, 0-9, `-`, `_`, 64 au plus), unique.
    pub name: String,
    /// Un des [`AUTOMATION_EVENTS`].
    pub on: String,
    /// Statut exact de l'événement (`succeeded`, `failed`…) ; absent : tous.
    pub status: Option<String>,
    /// Champs de l'événement qui doivent valoir exactement ces textes (`job_id: …`) ; 4 au plus.
    pub when: BTreeMap<String, String>,
    /// Identifiant de la tâche planifiée à lancer.
    pub run_job: String,
    /// Délai minimal entre deux déclenchements de la règle, en secondes (10..=86400).
    pub cooldown_s: u64,
}

impl Default for AutomationRule {
    fn default() -> Self {
        AutomationRule {
            name: String::new(),
            on: String::new(),
            status: None,
            when: BTreeMap::new(),
            run_job: String::new(),
            cooldown_s: 60,
        }
    }
}

/// Plafond de règles.
pub const MAX_AUTOMATIONS: usize = 32;

fn validate_automations(rules: &[AutomationRule]) -> Result<(), ConfigError> {
    let bad = |m: String| Err(ConfigError::Invalid(format!("automations: {m}")));
    if rules.len() > MAX_AUTOMATIONS {
        return bad(format!("at most {MAX_AUTOMATIONS} rules"));
    }
    let mut seen = std::collections::BTreeSet::new();
    for r in rules {
        let n = &r.name;
        if n.is_empty()
            || n.len() > 64
            || !n
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-')
        {
            return bad(format!("rule name {n:?}: a-z, 0-9, - and _, 64 at most"));
        }
        if !seen.insert(n.clone()) {
            return bad(format!("rule {n:?} is declared twice"));
        }
        if !AUTOMATION_EVENTS.contains(&r.on.as_str()) {
            return bad(format!(
                "{n}: `on` must be one of {}",
                AUTOMATION_EVENTS.join(", ")
            ));
        }
        if r.status
            .as_deref()
            .is_some_and(|s| s.is_empty() || s.len() > 32)
        {
            return bad(format!("{n}: status must be 1..=32 characters"));
        }
        if r.when.len() > 4
            || r.when
                .iter()
                .any(|(k, v)| k.is_empty() || k.len() > 32 || v.len() > 128)
        {
            return bad(format!("{n}: `when` takes 4 short fields at most"));
        }
        if r.run_job.is_empty()
            || r.run_job.len() > 64
            || r.run_job
                .chars()
                .any(|c| c.is_control() || c.is_whitespace())
        {
            return bad(format!("{n}: run_job must name a scheduled job (its id)"));
        }
        if !(10..=86_400).contains(&r.cooldown_s) {
            return bad(format!("{n}: cooldown_s must be in 10..=86400"));
        }
    }
    Ok(())
}

/// Sauvegarde automatique vers un dépôt Git PRIVÉ (`backup`) : la configuration, les profils (âme, mémoire, réglages) et
/// les skills, jamais les secrets (`.env`, coffre, jetons) ni la base de conversations. Un fichier dont le texte
/// ressemble à un secret n'est pas envoyé. Au plancher de config.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BackupSettings {
    /// Active la sauvegarde périodique (la sauvegarde manuelle de l'app exige seulement `repo`).
    pub enabled: bool,
    /// Dépôt Git, `https://` sans identifiants (`https://github.com/moi/neo-sauvegarde.git`).
    pub repo: Option<String>,
    /// Branche (a-z, 0-9, `-`, `_`, `/`, `.`).
    pub branch: String,
    /// NOM de la variable (`.env`) du jeton d'accès au dépôt (droit d'écriture) ; jamais le jeton.
    pub token_env: Option<String>,
    /// Période entre deux sauvegardes, en heures (1..=720).
    pub interval_h: u32,
    /// The full copies (`neo backup`), scheduled and sent away from the server.
    pub full: FullBackupSettings,
}

/// `backup.full` : the archive of `neo backup`, every `interval_h`, encrypted, sent to `to`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FullBackupSettings {
    pub enabled: bool,
    /// `s3://bucket[/prefix]`, `azure://account/container[/prefix]`, `gs://bucket[/prefix]`, or
    /// the absolute path of a folder mounted from elsewhere.
    pub to: Option<String>,
    /// Address of an S3-compatible storage (or of an emulator) instead of the provider's.
    pub endpoint: Option<String>,
    /// Region of an S3 storage.
    pub region: String,
    /// NAME of the variable (environment or `.env`) that holds the encryption key, never the key.
    /// Without one, the copies are not encrypted and do not hold the secrets.
    pub key_env: Option<String>,
    /// The administrator keeps the encryption key and the key of the vault away from the copies.
    pub key_kept_apart: bool,
    /// Hours between two copies (1..=720).
    pub interval_h: u32,
    /// Copies kept: the last of each of these many days, weeks and months.
    pub keep_days: u32,
    pub keep_weeks: u32,
    pub keep_months: u32,
    /// `false`: neo never deletes, the storage applies its own retention.
    pub delete: bool,
    /// Every how many copies one is taken back and checked (0: never).
    pub verify_every: u32,
}

impl Default for FullBackupSettings {
    fn default() -> Self {
        FullBackupSettings {
            enabled: false,
            to: None,
            endpoint: None,
            region: "us-east-1".to_owned(),
            key_env: None,
            key_kept_apart: false,
            interval_h: 24,
            keep_days: 7,
            keep_weeks: 4,
            keep_months: 6,
            delete: true,
            verify_every: 7,
        }
    }
}

impl FullBackupSettings {
    fn validate(&self) -> Result<(), ConfigError> {
        let bad = |m: &str| Err(ConfigError::Invalid(format!("backup.full: {m}")));
        if let Some(to) = &self.to {
            let storage = ["s3://", "azure://", "gs://"]
                .iter()
                .any(|s| to.strip_prefix(s).is_some_and(|r| !r.is_empty()));
            if !(storage || std::path::Path::new(to).is_absolute()) || to.contains(['?', '@', ' '])
            {
                return bad("to is s3://, azure://, gs:// or the absolute path of a folder");
            }
        }
        if let Some(e) = &self.endpoint {
            let local = ["http://127.0.0.1", "http://localhost"]
                .iter()
                .any(|p| e.starts_with(p));
            if !(local || (e.starts_with("https://") && registry_url_ok(e))) {
                return bad("endpoint must be an https:// URL without credentials or query");
            }
        }
        if self.region.is_empty()
            || !self
                .region
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            return bad("region holds letters, digits and hyphens");
        }
        if !(1..=720).contains(&self.interval_h) {
            return bad("interval_h goes from 1 to 720");
        }
        if self.enabled && self.to.is_none() {
            return bad("enabled needs to");
        }
        if self.enabled && self.key_env.is_some() && !self.key_kept_apart {
            return bad(
                "keep the key of key_env and the key of the vault away from the copies (without them \
                 they cannot be restored), then set key_kept_apart: true",
            );
        }
        Ok(())
    }
}

impl Default for BackupSettings {
    fn default() -> Self {
        BackupSettings {
            enabled: false,
            repo: None,
            branch: "main".to_owned(),
            token_env: None,
            interval_h: 24,
            full: FullBackupSettings::default(),
        }
    }
}

impl BackupSettings {
    fn validate(&self) -> Result<(), ConfigError> {
        self.full.validate()?;
        let bad = |m: &str| Err(ConfigError::Invalid(format!("backup: {m}")));
        if let Some(r) = &self.repo {
            if !registry_url_ok(r) || !r.starts_with("https://") {
                return bad("repo must be an https:// URL without credentials, query or spaces");
            }
        }
        if self.enabled && self.repo.is_none() {
            return bad("enabled needs repo");
        }
        let b = &self.branch;
        if b.is_empty()
            || b.len() > 100
            || b.starts_with(['-', '/', '.'])
            || b.contains("..")
            || !b
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_/.".contains(&c))
        {
            return bad("branch: a-z, 0-9, - _ / . (no leading - / .)");
        }
        if self.token_env.as_deref().is_some_and(|n| !env_name_ok(n)) {
            return bad("token_env must be a variable NAME (A-Z, 0-9, _), never a token");
        }
        if !(1..=720).contains(&self.interval_h) {
            return bad("interval_h must be in 1..=720");
        }
        Ok(())
    }
}

/// Mises à jour du serveur (`update`) : une vérification périodique de la dernière release GitHub (notification dans le
/// journal), et, si on le demande, l'installation quand le serveur est inactif. Rien ne sort sans `check`. Au plancher
/// de config.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UpdateSettings {
    /// Interroge GitHub (`api.github.com`) pour la dernière release et note une nouvelle version dans le journal.
    pub check: bool,
    /// Installe la nouvelle version (le script de `neo update`) quand le serveur est inactif, puis redémarre.
    /// Il faut que l'utilisateur du service puisse installer (root ou `sudo` sans mot de passe) ; sinon l'échec est
    /// noté dans le journal et rien ne change.
    pub auto_install: bool,
    /// `proprietaire/depot` des releases.
    pub repo: String,
    /// Heures entre deux vérifications (1..=720 ; 168 : une fois par semaine).
    pub check_interval_h: u32,
    /// Minutes sans tour en cours ni connexion avant une installation automatique (5..=1440).
    pub idle_min: u32,
    /// Maintenance window of the automatic installation, UTC: `03:00` every day, or `sun 03:00`.
    /// Set, neo installs then, after a planned restart's wait, instead of waiting to be idle.
    pub window: Option<String>,
}

/// `(day of the week from Monday = 0, minutes since midnight)` of `update.window`.
pub fn parse_window(s: &str) -> Option<(Option<u8>, u16)> {
    const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
    let (day, time) = match s.split_once(' ') {
        Some((d, t)) => (Some(DAYS.iter().position(|x| *x == d)? as u8), t),
        None => (None, s),
    };
    let (h, m) = time.split_once(':')?;
    let (h, m): (u16, u16) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60 && time.len() == 5).then_some((day, h * 60 + m))
}

impl Default for UpdateSettings {
    fn default() -> Self {
        UpdateSettings {
            check: false,
            auto_install: false,
            repo: "NikkoAKstd/neo".to_owned(),
            check_interval_h: 168,
            idle_min: 10,
            window: None,
        }
    }
}

impl UpdateSettings {
    fn validate(&self) -> Result<(), ConfigError> {
        let bad = |m: &str| Err(ConfigError::Invalid(format!("update: {m}")));
        let ok = self.repo.split_once('/').is_some_and(|(o, r)| {
            let part = |t: &str| {
                !t.is_empty()
                    && t.len() <= 100
                    && t.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
            };
            part(o) && part(r)
        });
        if !ok {
            return bad("repo must be owner/name");
        }
        if self.auto_install && !self.check {
            return bad("auto_install needs check");
        }
        if !(1..=720).contains(&self.check_interval_h) {
            return bad("check_interval_h must be in 1..=720");
        }
        if !(5..=1440).contains(&self.idle_min) {
            return bad("idle_min must be in 5..=1440");
        }
        if self
            .window
            .as_deref()
            .is_some_and(|w| parse_window(w).is_none())
        {
            return bad("window is `03:00` or `sun 03:00` (UTC)");
        }
        Ok(())
    }
}

/// Registres de paquets d'entreprise (Artifactory, Nexus, Azure Artifacts, Gitea…) : où `npx`, `uvx`, `npm`, `pip`,
/// `uv` et `go` des serveurs MCP et des outils (`shell_exec`, `execute_code`) vont chercher leurs paquets, au lieu
/// d'Internet. Les identifiants viennent de `.env` (jamais du fichier), l'autorité de certification d'un fichier.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RegistrySettings {
    /// Registre npm (`https://artifactory.example.com/artifactory/api/npm/npm-virtual/`).
    pub npm: Option<String>,
    /// Index PyPI « simple » (`https://nexus.example.com/repository/pypi-group/simple`).
    pub pypi: Option<String>,
    /// Proxy de modules Go (`GOPROXY`).
    pub go: Option<String>,
    /// Nom de la variable (`.env`) d'un jeton d'accès ; exclusif avec `username_env`/`password_env`.
    pub token_env: Option<String>,
    /// Noms des variables de l'identifiant et du mot de passe (ou jeton d'API) pour l'authentification Basic.
    pub username_env: Option<String>,
    pub password_env: Option<String>,
    /// Autorité de certification de l'entreprise (fichier PEM, chemin absolu), pour Node, pip, uv et Python.
    pub ca_file: Option<String>,
}

fn registry_url_ok(u: &str) -> bool {
    let rest = u.strip_prefix("https://").or_else(|| {
        u.strip_prefix("http://").filter(|r| {
            matches!(
                r.split(['/', ':']).next().unwrap_or(""),
                "localhost" | "127.0.0.1" | "[::1]"
            )
        })
    });
    let Some(rest) = rest else { return false };
    let host = rest.split('/').next().unwrap_or("");
    !host.is_empty()
        && !host.contains('@')
        && u.len() <= 512
        && !u.chars().any(|c| c.is_control() || c.is_whitespace())
        && !u.contains(['?', '#'])
}

fn env_name_ok(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 64
        && n.bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
        && !n.as_bytes()[0].is_ascii_digit()
}

fn pct(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

impl RegistrySettings {
    /// Aucun registre déclaré : rien n'est changé.
    pub fn is_empty(&self) -> bool {
        self.npm.is_none() && self.pypi.is_none() && self.go.is_none() && self.ca_file.is_none()
    }

    fn validate(&self) -> Result<(), ConfigError> {
        let bad = |m: &str| Err(ConfigError::Invalid(format!("registries: {m}")));
        for (k, v) in [("npm", &self.npm), ("pypi", &self.pypi), ("go", &self.go)] {
            if let Some(u) = v {
                if !registry_url_ok(u) {
                    return bad(&format!(
                        "{k} must be an https:// URL without credentials, query or spaces (http:// only to the loopback)"
                    ));
                }
            }
        }
        for (k, v) in [
            ("token_env", &self.token_env),
            ("username_env", &self.username_env),
            ("password_env", &self.password_env),
        ] {
            if v.as_deref().is_some_and(|n| !env_name_ok(n)) {
                return bad(&format!(
                    "{k} must be a variable NAME (A-Z, 0-9, _), never a secret"
                ));
            }
        }
        if self.token_env.is_some() && (self.username_env.is_some() || self.password_env.is_some())
        {
            return bad("token_env excludes username_env and password_env");
        }
        if self.username_env.is_some() != self.password_env.is_some() {
            return bad("username_env and password_env go together");
        }
        let has_auth = self.token_env.is_some() || self.username_env.is_some();
        if has_auth && self.npm.is_none() && self.pypi.is_none() {
            return bad("credentials need npm or pypi");
        }
        if let Some(f) = &self.ca_file {
            if !f.starts_with('/') || f.len() > 512 || f.chars().any(|c| c.is_control()) {
                return bad("ca_file must be an absolute path");
            }
        }
        Ok(())
    }

    /// Les variables d'environnement à donner aux programmes qui installent des paquets, et les secrets qu'elles
    /// contiennent (à expurger). `read` lit une variable de `.env`. Une variable d'identifiants absente est une
    /// erreur (jamais un repli silencieux vers Internet).
    pub fn env(
        &self,
        read: impl Fn(&str) -> Option<String>,
    ) -> Result<(BTreeMap<String, String>, Vec<String>), String> {
        use base64::Engine as _;
        let mut env = BTreeMap::new();
        let mut secrets = Vec::new();
        let get = |n: &Option<String>| -> Result<Option<String>, String> {
            match n {
                None => Ok(None),
                Some(n) => read(n)
                    .filter(|v| !v.is_empty())
                    .map(Some)
                    .ok_or_else(|| format!("registries: the variable {n} is not set")),
            }
        };
        let token = get(&self.token_env)?;
        let basic = match (get(&self.username_env)?, get(&self.password_env)?) {
            (Some(u), Some(p)) => Some((u, p)),
            _ => None,
        };
        if let Some(t) = &token {
            secrets.push(t.clone());
        }
        if let Some((_, p)) = &basic {
            secrets.push(p.clone());
        }
        if let Some(u) = &self.npm {
            env.insert("NPM_CONFIG_REGISTRY".into(), u.clone());
            // `npm_config_//host/path/:_authToken` : le réglage par registre de npm, passé par l'environnement.
            let scope = format!("//{}", u.split_once("://").map_or(u.as_str(), |x| x.1));
            let scope = if scope.ends_with('/') {
                scope
            } else {
                format!("{scope}/")
            };
            if let Some(t) = &token {
                env.insert(format!("npm_config_{scope}:_authToken"), t.clone());
            } else if let Some((user, pass)) = &basic {
                let b = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pass}"));
                secrets.push(b.clone());
                env.insert(format!("npm_config_{scope}:_auth"), b);
            }
        }
        if let Some(u) = &self.pypi {
            let url = match (&token, &basic) {
                (Some(t), _) => with_userinfo(u, "__token__", t),
                (_, Some((user, pass))) => with_userinfo(u, user, pass),
                _ => u.clone(),
            };
            if url != *u {
                secrets.push(url.clone());
            }
            env.insert("PIP_INDEX_URL".into(), url.clone());
            env.insert("UV_INDEX_URL".into(), url.clone());
            env.insert("UV_DEFAULT_INDEX".into(), url);
        }
        if let Some(u) = &self.go {
            env.insert("GOPROXY".into(), u.clone());
        }
        if let Some(f) = &self.ca_file {
            for k in [
                "NODE_EXTRA_CA_CERTS",
                "PIP_CERT",
                "SSL_CERT_FILE",
                "REQUESTS_CA_BUNDLE",
            ] {
                env.insert(k.into(), f.clone());
            }
        }
        Ok((env, secrets))
    }
}

fn with_userinfo(url: &str, user: &str, pass: &str) -> String {
    match url.split_once("://") {
        Some((scheme, rest)) => format!("{scheme}://{}:{}@{rest}", pct(user), pct(pass)),
        None => url.to_owned(),
    }
}

/// Une capacité d'un modèle (matrice de capacités) : ce que Neo peut en faire, ou pourquoi pas.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Capability {
    /// `chat`, `neo_tools`, `approvals`, `subagents`, `fallbacks`, `routing`, `background`, `vision`, `reasoning`.
    pub id: &'static str,
    pub supported: bool,
    pub reason: Option<String>,
}

/// Export OpenTelemetry. Sans `otlp_endpoint`, rien ne sort. Aucun contenu (message, argument, résultat) n'est
/// exporté : des durées, des noms d'outils, des modèles, des nombres de jetons et des issues.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TelemetrySettings {
    /// Point d'accès OTLP/HTTP de base (`https://collector:4318`) : `/v1/traces` est ajouté. `https://`, ou
    /// `http://` vers le loopback.
    pub otlp_endpoint: Option<String>,
    /// En-têtes envoyés au collecteur (jeton, locataire) ; `${NAME}` est remplacé par un secret.
    pub headers: BTreeMap<String, String>,
    /// Attribut `service.name`.
    pub service_name: String,
    /// Délai d'un envoi, en secondes (1..=60).
    pub timeout_s: u32,
    /// Garder les traces des tours dans la base locale (`trace.list`, `neo sessions trace`).
    pub traces: bool,
    /// Part des tours tracés, en pour cent (0..=100).
    pub sample_percent: u32,
    /// Âge, en jours, au-delà duquel les traces locales sont supprimées (1..=365).
    pub retention_days: u32,
    /// Spans d'une trace au plus (10..=10000) ; au-delà ils ne sont pas enregistrés.
    pub max_spans_per_trace: u32,
}

impl Default for TelemetrySettings {
    fn default() -> Self {
        TelemetrySettings {
            otlp_endpoint: None,
            headers: BTreeMap::new(),
            service_name: "neo".to_owned(),
            timeout_s: 5,
            traces: true,
            sample_percent: 100,
            retention_days: 7,
            max_spans_per_trace: 1000,
        }
    }
}

impl TelemetrySettings {
    fn validate(&self) -> Result<(), ConfigError> {
        let bad = |m: &str| Err(ConfigError::Invalid(format!("telemetry: {m}")));
        if self.sample_percent > 100 {
            return bad("sample_percent must be between 0 and 100");
        }
        if !(1..=365).contains(&self.retention_days) {
            return bad("retention_days must be between 1 and 365");
        }
        if !(10..=10_000).contains(&self.max_spans_per_trace) {
            return bad("max_spans_per_trace must be between 10 and 10000");
        }
        if let Some(u) = &self.otlp_endpoint {
            let loopback = |rest: &str| {
                let host = rest.split(['/', ':']).next().unwrap_or("");
                matches!(host, "localhost" | "127.0.0.1" | "[::1]")
            };
            let ok = u.strip_prefix("https://").is_some_and(|r| !r.is_empty())
                || u.strip_prefix("http://").is_some_and(loopback);
            if !ok || u.chars().any(|c| c.is_control() || c.is_whitespace()) || u.len() > 512 {
                return bad("otlp_endpoint must be https:// (http:// only to the loopback)");
            }
        }
        if self.headers.len() > 16 {
            return bad("16 headers at most");
        }
        for (k, v) in &self.headers {
            let name_ok = !k.is_empty()
                && k.len() <= 64
                && k.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
            if !name_ok || v.len() > 1024 || v.chars().any(char::is_control) {
                return bad(&format!("invalid header {k:?}"));
            }
            if [
                "host",
                "content-length",
                "content-type",
                "transfer-encoding",
                "connection",
            ]
            .contains(&k.to_ascii_lowercase().as_str())
            {
                return bad(&format!("header {k:?} cannot be set"));
            }
        }
        if self.service_name.is_empty()
            || self.service_name.len() > 64
            || self.service_name.chars().any(char::is_control)
        {
            return bad("service_name must be 1..=64 characters");
        }
        if !(1..=60).contains(&self.timeout_s) {
            return bad("timeout_s must be 1..=60");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerSettings {
    /// Must be loopback: the server sits behind `tailscale serve`.
    pub listen: SocketAddr,
    /// A planned restart waits this long for the answers in progress (seconds, 0..=3600).
    pub restart_wait_s: u32,
    /// The same when the system stops neo (SIGTERM): keep it below the time the system gives.
    pub stop_wait_s: u32,
}

impl Default for ServerSettings {
    fn default() -> Self {
        Self {
            listen: SocketAddr::from(([127, 0, 0, 1], 9119)),
            restart_wait_s: 300,
            stop_wait_s: 20,
        }
    }
}

/// Bounds of the `tools.*` section (the spec's budgets).
pub const APPROVAL_TIMEOUT_RANGE: std::ops::RangeInclusive<u64> = 10..=600;
pub const SHELL_TIMEOUT_RANGE: std::ops::RangeInclusive<u64> = 1..=300;
/// Default of `tools.max_rounds` (a sub-agent follows `delegation.max_rounds`).
pub const DEFAULT_MAX_ROUNDS: usize = 50;
pub const MAX_ROUNDS_RANGE: std::ops::RangeInclusive<usize> = 1..=200;
/// Default and bounds of `tools.max_concurrent_turns`: turns running at once, process-wide.
pub const DEFAULT_MAX_CONCURRENT_TURNS: usize = 2;
pub const MAX_CONCURRENT_TURNS_RANGE: std::ops::RangeInclusive<usize> = 1..=64;
/// Default and bounds of `tools.max_waiting_turns`: turns accepted beyond those that run.
pub const DEFAULT_MAX_WAITING_TURNS: usize = 100;
pub const MAX_WAITING_TURNS_RANGE: std::ops::RangeInclusive<usize> = 1..=1000;
/// Default and bounds of `tools.max_turn_s`: the longest a turn may run, in seconds.
pub const DEFAULT_MAX_TURN_S: u64 = 1800;
pub const MAX_TURN_S_RANGE: std::ops::RangeInclusive<u64> = 60..=14_400;
pub const MAX_ALWAYS_ENTRIES: usize = 64;
/// Longest `tools.allow.always` entry, in bytes: the longest `pattern_key`
/// the approvals remember and match (`neo_core::MAX_PATTERN_KEY_BYTES`);
/// a longer entry could never match a call.
pub const MAX_ALWAYS_ENTRY_BYTES: usize = neo_core::MAX_PATTERN_KEY_BYTES;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ShellToolSettings {
    /// Default `shell_exec` timeout, seconds (1..=300).
    pub timeout_s: u64,
    /// The model gets a shorter output of its commands (failed tests rather than every test), made
    /// by the rtk shipped with neo; the full one stays at hand. Without effect where rtk is absent.
    pub compact_output: bool,
}

impl Default for ShellToolSettings {
    fn default() -> Self {
        Self {
            timeout_s: 60,
            compact_output: true,
        }
    }
}

/// Plages de `tools.process.*`.
pub const PROCESS_PER_SESSION_RANGE: std::ops::RangeInclusive<usize> = 1..=16;
pub const PROCESS_TOTAL_RANGE: std::ops::RangeInclusive<usize> = 1..=64;
pub const PROCESS_LIFETIME_RANGE: std::ops::RangeInclusive<u64> = 60..=86_400;

/// Processus d'arrière-plan (`shell_exec` avec `background`, outil `process`) et terminal
/// interactif (`pty`). DÉSACTIVÉS par défaut : un processus qui survit à l'appel est une surface
/// de plus (voir `docs/fr/contributing/security/threat-model-processes.md`). Règle de sécurité : la clé `tools`
/// est au plancher de l'outil `config`, l'agent ne peut pas l'activer lui-même.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProcessSettings {
    pub enabled: bool,
    /// Terminal interactif (`pty: true`). Sans effet si `enabled` est faux.
    pub pty: bool,
    /// Processus vivants par session (1..=16).
    pub max_per_session: usize,
    /// Processus vivants en tout (1..=64).
    pub max_total: usize,
    /// Durée de vie maximale d'un processus, secondes (60..=86400) : puis il est tué.
    pub max_lifetime_s: u64,
}

impl Default for ProcessSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            pty: false,
            max_per_session: 4,
            max_total: 16,
            max_lifetime_s: 3600,
        }
    }
}

/// Plages de `tools.checkpoints.*`.
pub const CHECKPOINT_COUNT_RANGE: std::ops::RangeInclusive<usize> = 1..=100;
pub const CHECKPOINT_BYTES_RANGE: std::ops::RangeInclusive<u64> = (1 << 20)..=(256 << 20);

/// Garde-fous des outils de fichiers texte. Depuis le lot « parité des outils », tous sont
/// ACTIFS par défaut, comme chez upstream : ce sont des garde-fous (lire avant d'écraser, refuser
/// le binaire) et des aides (correspondance floue unique et signalée, patch multi-fichiers tout ou
/// rien, contrôle de syntaxe json) ; aucun n'élargit un droit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FilesSettings {
    /// Refuse d'écraser ou de modifier un fichier existant qui n'a pas été lu dans la session, ou
    /// qui a changé depuis. Défaut `true`.
    pub read_before_write: bool,
    /// Refuse d'écrire du contenu binaire (octet NUL) par `write_file`/`patch_file`, et de
    /// patcher un fichier binaire. Défaut `true`.
    pub refuse_binary: bool,
    /// `patch_file` : tolère les écarts d'espaces et d'indentation quand le texte exact est absent
    /// (refus si plusieurs endroits conviennent). Défaut `true`.
    pub fuzzy_patch: bool,
    /// Vérifie la syntaxe d'un fichier json après écriture ou patch (le résultat l'indique ; le
    /// fichier est écrit quand même). Défaut `true`.
    pub syntax_check: bool,
    /// `patch_file` accepte `patch` : un patch multi-fichiers au format V4A, appliqué en entier
    /// ou pas du tout. Défaut `true`.
    pub multi_patch: bool,
}

impl Default for FilesSettings {
    fn default() -> Self {
        FilesSettings {
            read_before_write: true,
            refuse_binary: true,
            fuzzy_patch: true,
            syntax_check: true,
            multi_patch: true,
        }
    }
}

/// Outil `code_intel` (index syntaxique, et serveur de langage en local). La clé `tools` est au plancher de
/// l'outil `config` : l'agent ne peut pas l'activer lui-même.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CodeIntelSettings {
    pub enabled: bool,
    /// Dans l'éditeur (outils sur la machine), demander d'abord à rust-analyzer. Il peut exécuter du code du dépôt
    /// (toolchain, configuration de cargo) : à n'activer que sur des dépôts de confiance.
    pub language_server: bool,
    /// Lancer ce serveur avec vos droits. Par défaut il est confiné (Linux) : dossier en lecture seule, sans réseau.
    pub language_server_unsandboxed: bool,
}

/// Instantanés avant écriture et outil `checkpoint`. Désactivés par défaut.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CheckpointSettings {
    pub enabled: bool,
    /// Instantanés gardés par session (1..=100) ; les plus anciens sont supprimés.
    pub max_per_session: usize,
    /// Octets gardés par session (1 Mio..=256 Mio).
    pub max_bytes: u64,
}

impl Default for CheckpointSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            max_per_session: 20,
            max_bytes: 16 << 20,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ToolsAllow {
    /// Exact `pattern_key`s approved for good (at most 64).
    pub always: Vec<String>,
}

/// Host-side tool settings. Only the config file changes them: `config.set`
/// never does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ToolsSettings {
    pub enabled: bool,
    /// Unix socket of the tool daemon (absolute).
    pub socket: PathBuf,
    /// One tool daemon per profile, each under its own Linux user (`docs/fr/contributing/notes/workspaces.md`):
    /// the socket of a profile, an absolute path containing `{profile}`
    /// (`/run/neo-tools/{profile}.sock`). Unset (default): the single daemon of `socket`. The
    /// profile `default` keeps using `socket` itself. A profile without a socket is refused its tools
    /// (`neo-provision-profile <name>` creates it).
    pub profile_socket: Option<String>,
    /// The provisioning service (`neo-provisioner`, root; docs/fr/contributing/notes/workspaces.md): with
    /// `profile_socket`, a profile that has no tool daemon is provisioned on its first tool call, and its daemon
    /// is stopped when the profile is deleted. Absolute path (`/run/neo-provisioner/provision.sock`). Unset:
    /// profiles are provisioned by hand (`neo-provision-profile`).
    pub provisioner_socket: Option<PathBuf>,
    /// The share service (`neo-share`, under the person's own account): the web interface lends folders of
    /// their `~/neo-share` to the agents through it, and the root `share` is declared. Absolute path
    /// (`/run/neo-share/share.sock`). Unset: no share folder.
    pub share_socket: Option<PathBuf>,
    /// PHASE DE DÉVELOPPEMENT : socket du démon d'outils ROOT (`neo-tools-root.service`, docs/fr/contributing/security/root-tools.md),
    /// absolu. Inutile seul : les profils de `root_profiles` y sont envoyés, aucun autre.
    pub root_socket: Option<PathBuf>,
    /// Profils dont les outils (shell, fichiers) tournent sous root sur l'hôte, via `root_socket`. Vide (défaut) :
    /// aucun. Seul `config.yaml` l'écrit (`config.set` ne touche jamais à `tools.*`). Les approbations
    /// (`approvals`, autonomie) s'appliquent comme pour tout outil.
    pub root_profiles: Vec<String>,
    /// How long an approval card waits, seconds (10..=600).
    pub approval_timeout_s: u64,
    /// Tool rounds (model replies whose calls are executed) per turn, 1..=200. Default 50. A sub-agent
    /// follows `delegation.max_rounds`.
    pub max_rounds: usize,
    /// Turns running at once on the whole server, 1..=64 (default 2): the chat, the Kanban, the scheduled
    /// jobs and the rooms share these slots, a person's message first.
    pub max_concurrent_turns: usize,
    /// Messages that may wait for one of these slots, 1..=1000 (default 100). Beyond, a new message is refused at once,
    /// and kept by nobody. Scheduled jobs and the other background turns have as much room of their own.
    pub max_waiting_turns: usize,
    /// Turns one person may have running at once, 0..=64; 0 (default): as many as there are slots.
    pub max_turns_per_person: usize,
    /// The largest part of the slots one person may hold, in percent (0..=100); 0 (default): all of them. With
    /// `max_turns_per_person`, the lower of the two applies; one slot at least.
    pub max_turns_share: usize,
    /// Messages one person may have waiting for a slot, 0..=1000; 0 (default): only `max_waiting_turns` bounds
    /// them. Beyond, their new message is refused at once and they are told it is their own limit.
    pub max_waiting_per_person: usize,
    /// Longest a turn may run before it is cancelled with "turn exceeded the maximum duration",
    /// seconds (60..=14400). Default 1800 (30 min). Time waiting for an approval counts.
    pub max_turn_s: u64,
    pub shell: ShellToolSettings,
    /// What one command may use: memory, processes, processor (0: the tool daemon chooses from what
    /// it has). Never more than the daemon itself has.
    pub limits: neo_core::call_limits::CallLimits,
    // No workspace quota here: the daemon cannot read this file, its quota
    // is `--quota-bytes` in its unit.
    pub allow: ToolsAllow,
    /// Commands that run with credentials (`cli_run`), by name. Empty: the tool does not exist.
    pub credentials: BTreeMap<String, CliEntry>,
    /// Host folders the file and shell tools may address as `@name/...`. Empty by default:
    /// nothing of the host is exposed. The tool daemon reads ITS OWN list (its unit or
    /// `/etc/neo/tools-roots`) and decides; a root is only offered when both agree, with
    /// the more restrictive mode. Only a human edits this key (floor of the `config` tool).
    pub roots: Vec<neo_core::roots::RootSpec>,
    /// Réseau de `shell_exec` et `execute_code` : `open` (défaut, comportement
    /// historique), `allowlist` (hôtes déclarés, par le proxy filtrant du démon) ou `deny`. Le
    /// démon a son propre plafond (`/etc/neo/tools-network`) : l'effectif est le plus
    /// strict des deux. Recommandé : `allowlist` ou `deny` (docs/fr/contributing/security/threat-model-network-packages.md).
    pub network: neo_core::netpolicy::NetSettings,
    /// Installation de paquets dans l'espace de la session : `deny` (défaut) ou `approve` (une
    /// carte à chaque fois). L'installation hors de l'espace est toujours refusée.
    pub packages: neo_core::PackagesMode,
    /// Outils CACHÉS de la liste envoyée au modèle (chargement paresseux) : le modèle les
    /// découvre avec `tool_search` et les appelle par `tool_call`. Défaut : [`DEFAULT_LAZY_TOOLS`] ;
    /// liste vide : tous les outils sont envoyés. Noms d'outils enregistrés ; un nom inconnu est
    /// sans effet.
    pub lazy: Vec<String>,
    /// `execute_code` keeps state between the calls of a session (variables that can be saved,
    /// imports, top-level functions and classes; `reset` forgets them). A snapshot sealed with a
    /// key only the tool daemon holds, restored by the next call; never a resident process. Défaut
    /// `true`, comme upstream ; `false` : chaque appel repart de zéro.
    pub code_state: bool,
    /// Code Mode for MCP: a script of `execute_code` can call the MCP tools of its session with
    /// `neo_tools.mcp_call("mcp__server__tool", **args)`, chaining several calls and returning only
    /// what it prints (instead of one model round per call). Each call goes through the same policy
    /// as a model call (frozen tool set, approval card `via execute_code`, output cap). Défaut
    /// `false`.
    pub mcp_code_mode: bool,
    /// Commands and scripts run in a Python and Node environment per PROFILE and PROJECT (never per
    /// session): `venv`, npm prefix and caches in the profile's home, `PATH` and `VIRTUAL_ENV` set,
    /// `execute_code` running the venv's Python. Installing packages stays `tools.packages`. Défaut
    /// `true` ; `false` : l'environnement du système, comme avant.
    pub envs: bool,
    /// Secrets passed through to the tool daemon for injection into tool calls.
    /// Each entry is the NAME of an environment variable (e.g., "GH_TOKEN").
    /// The value is read from `<home>/.env` (then process env) at server startup.
    /// Only the server reads the secret; the daemon receives only the names listed here.
    /// Empty by default: no secrets are passed.
    pub secrets_passthrough: Vec<String>,
    /// Processus d'arrière-plan et terminal interactif. Désactivé par défaut.
    pub process: ProcessSettings,
    /// Garde-fous des outils de fichiers texte.
    pub files: FilesSettings,
    /// Instantanés avant écriture et outil `checkpoint`. Désactivé par défaut.
    pub checkpoints: CheckpointSettings,
    /// Définitions, usages et erreurs de syntaxe du code (outil `code_intel`). Désactivé par défaut.
    pub code_intel: CodeIntelSettings,
}

impl Default for ToolsSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            socket: PathBuf::from("/run/neo/tools.sock"),
            profile_socket: None,
            provisioner_socket: None,
            share_socket: None,
            root_socket: None,
            root_profiles: Vec::new(),
            approval_timeout_s: 300,
            max_rounds: DEFAULT_MAX_ROUNDS,
            max_concurrent_turns: DEFAULT_MAX_CONCURRENT_TURNS,
            max_waiting_turns: DEFAULT_MAX_WAITING_TURNS,
            max_turns_per_person: 0,
            max_turns_share: 0,
            max_waiting_per_person: 0,
            max_turn_s: DEFAULT_MAX_TURN_S,
            shell: ShellToolSettings::default(),
            allow: ToolsAllow::default(),
            credentials: BTreeMap::new(),
            roots: Vec::new(),
            network: neo_core::netpolicy::NetSettings::default(),
            limits: Default::default(),
            packages: neo_core::PackagesMode::default(),
            lazy: DEFAULT_LAZY_TOOLS.map(str::to_owned).to_vec(),
            code_state: true,
            mcp_code_mode: false,
            envs: true,
            secrets_passthrough: Vec::new(),
            process: ProcessSettings::default(),
            files: FilesSettings::default(),
            checkpoints: CheckpointSettings::default(),
            code_intel: CodeIntelSettings::default(),
        }
    }
}

/// Plus grand nombre de noms dans `tools.lazy`.
pub const MAX_LAZY_TOOLS: usize = 64;
/// Maximum number of secrets that can be passed through to the tool daemon.
pub const MAX_SECRETS_PASSTHROUGH: usize = 32;
/// Outils cachés par défaut : leur description pèse environ 3 000 tokens à chaque appel, pour des outils
/// dont la plupart des tours ne se servent pas. Pas `artifact` ni les outils de fichiers, trop courants.
pub const DEFAULT_LAZY_TOOLS: [&str; 7] = [
    "artifact_live",
    "cronjob_manage",
    "interview",
    "session_search",
    "send_message",
    "skill_create",
    "skill_manage",
];
/// Outils qui ne peuvent jamais être cachés : le pont lui-même et la question à l'utilisateur.
pub const NEVER_LAZY_TOOLS: [&str; 3] = ["tool_search", "tool_call", "clarify"];

/// Most credentialed commands, argument prefixes per command, and time limit range.
pub const MAX_CLI_ENTRIES: usize = 8;
pub const MAX_CLI_ALLOW: usize = 64;

/// A command that runs with credentials (`cli_run`). See `docs/administration/credential-commands.md`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CliEntry {
    /// Program name, looked up in the tool daemon's fixed `PATH` (never a path; no shell or interpreter).
    pub program: String,
    /// Variables the program sees, by name. A value may hold `${SECRET}` references, resolved from
    /// `.env` (then the process environment) at each call: `GH_TOKEN: ${GITHUB_TOKEN}`.
    pub env: BTreeMap<String, String>,
    /// Allowed argument prefixes, word by word: `[[pr], [issue, list]]` allows `pr …` and
    /// `issue list …`. Required: an empty list would allow nothing.
    pub allow: Vec<Vec<String>>,
    /// Words refused anywhere in the arguments, whatever `allow` says: an argument equal to one,
    /// or one of its segments split on `: / = +` (`main` refuses `HEAD:main`, `refs/heads/main`).
    pub deny: Vec<String>,
    /// Argument prefixes that only READ (`[[fetch], [pull, --ff-only]]`). A call starting with one
    /// is not subject to `deny_write`; it is still subject to `allow` and `deny`.
    pub read: Vec<Vec<String>>,
    /// Words refused anywhere in the arguments of every call that is NOT a `read` one: `[main]`
    /// refuses `push origin main` but lets `fetch origin main` through. Same matching as `deny`.
    pub deny_write: Vec<String>,
    /// Time limit of one call, seconds (1..=300).
    pub timeout_s: u64,
}

impl Default for CliEntry {
    fn default() -> Self {
        Self {
            program: String::new(),
            env: BTreeMap::new(),
            allow: Vec::new(),
            deny: Vec::new(),
            read: Vec::new(),
            deny_write: Vec::new(),
            timeout_s: 60,
        }
    }
}

pub(crate) fn validate_cli(name: &str, e: &CliEntry) -> Result<(), ConfigError> {
    let bad = |m: String| {
        Err(ConfigError::Invalid(format!(
            "tools.credentials.{name}: {m}"
        )))
    };
    neo_core::cli::check_program(&e.program).or_else(&bad)?;
    if e.env.len() > neo_core::cli::MAX_ENV_VARS {
        return bad(format!(
            "at most {} environment variables",
            neo_core::cli::MAX_ENV_VARS
        ));
    }
    for (k, v) in &e.env {
        neo_core::cli::check_env_name(k).or_else(&bad)?;
        if v.len() > neo_core::cli::MAX_ENV_VALUE_BYTES {
            return bad(format!("{k}: value too long"));
        }
        // Syntax of the references only: nothing is read here.
        if let Err(m) = resolve_refs(v, |_| Some("x".into())) {
            return bad(format!("{k}: {m}"));
        }
    }
    if e.allow.is_empty() {
        return bad("allow is empty: list the argument prefixes the model may use".into());
    }
    if e.allow.len() > MAX_CLI_ALLOW {
        return bad(format!("at most {MAX_CLI_ALLOW} allowed prefixes"));
    }
    for prefix in &e.allow {
        if prefix.is_empty() {
            return bad("an allowed prefix is empty (it would allow every call)".into());
        }
        neo_core::cli::check_args(prefix).or_else(&bad)?;
    }
    for prefix in &e.read {
        if prefix.is_empty() {
            return bad("a read prefix is empty (it would make every call a read)".into());
        }
        neo_core::cli::check_args(prefix).or_else(&bad)?;
        if !neo_core::cli::args_allowed(&e.allow, prefix) {
            return bad(format!(
                "read prefix {:?} is not allowed: add it to allow first",
                prefix.join(" ")
            ));
        }
    }
    if e.read.len() > MAX_CLI_ALLOW {
        return bad(format!("at most {MAX_CLI_ALLOW} read prefixes"));
    }
    if e.deny.len() > neo_core::cli::MAX_DENY || e.deny_write.len() > neo_core::cli::MAX_DENY {
        return bad(format!("at most {} denied words", neo_core::cli::MAX_DENY));
    }
    if let Some(w) = e
        .deny
        .iter()
        .chain(&e.deny_write)
        .find(|w| w.is_empty() || w.len() > neo_core::cli::MAX_DENY_BYTES || w.contains('\0'))
    {
        return bad(format!("denied word {w:?} is empty, too long or invalid"));
    }
    if !SHELL_TIMEOUT_RANGE.contains(&e.timeout_s) {
        return bad("timeout_s must be in 1..=300".into());
    }
    Ok(())
}

impl ToolsSettings {
    /// What one person may have running of `slots` slots when no group says otherwise; 0: no limit.
    pub fn turns_per_person(&self, slots: usize) -> usize {
        self.turns_within_share(self.max_turns_per_person, slots)
    }

    /// What `limit` (0: none) and `max_turns_share` leave one person of `slots` slots; 0: no limit.
    pub fn turns_within_share(&self, limit: usize, slots: usize) -> usize {
        let share = match self.max_turns_share {
            0 => 0,
            percent => (slots * percent / 100).max(1),
        };
        match (limit, share) {
            (0, n) | (n, 0) => n,
            (a, b) => a.min(b),
        }
    }

    fn validate(&self) -> Result<(), ConfigError> {
        let bad = |m: String| Err(ConfigError::Invalid(m));
        if self.secrets_passthrough.len() > MAX_SECRETS_PASSTHROUGH {
            return bad(format!(
                "at most {MAX_SECRETS_PASSTHROUGH} tools.secrets_passthrough entries"
            ));
        }
        for (i, name) in self.secrets_passthrough.iter().enumerate() {
            if name.is_empty() {
                return bad("tools.secrets_passthrough: entry is empty".into());
            }
            if name.len() > 64 {
                return bad("tools.secrets_passthrough: entry too long (max 64)".into());
            }
            if !name
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
            {
                return bad(
                    "tools.secrets_passthrough: must be UPPER_SNAKE_CASE (A-Z, 0-9, _)".into(),
                );
            }
            if self.secrets_passthrough[..i].contains(name) {
                return bad(format!(
                    "tools.secrets_passthrough: `{name}` is listed twice"
                ));
            }
        }
        if self.lazy.len() > MAX_LAZY_TOOLS {
            return bad(format!("tools.lazy: at most {MAX_LAZY_TOOLS} entries"));
        }
        for (i, name) in self.lazy.iter().enumerate() {
            let ok = !name.is_empty()
                && name.len() <= 64
                && name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
            if !ok {
                return bad(
                    "tools.lazy: a tool name is lowercase letters, digits and `_` (1..=64)".into(),
                );
            }
            if NEVER_LAZY_TOOLS.contains(&name.as_str()) {
                return bad(format!("tools.lazy: `{name}` can never be lazy"));
            }
            if self.lazy[..i].contains(name) {
                return bad(format!("tools.lazy: `{name}` is listed twice"));
            }
        }
        if !MAX_ROUNDS_RANGE.contains(&self.max_rounds) {
            return bad("tools.max_rounds must be in 1..=200".into());
        }
        if !MAX_CONCURRENT_TURNS_RANGE.contains(&self.max_concurrent_turns) {
            return bad("tools.max_concurrent_turns must be in 1..=64".into());
        }
        if self.max_turns_per_person > 64 {
            return bad("tools.max_turns_per_person must be in 0..=64".into());
        }
        if self.max_turns_share > 100 {
            return bad("tools.max_turns_share must be in 0..=100".into());
        }
        if self.max_waiting_per_person > 1000 {
            return bad("tools.max_waiting_per_person must be in 0..=1000".into());
        }
        if !MAX_WAITING_TURNS_RANGE.contains(&self.max_waiting_turns) {
            return bad("tools.max_waiting_turns must be in 1..=1000".into());
        }
        if !MAX_TURN_S_RANGE.contains(&self.max_turn_s) {
            return bad("tools.max_turn_s must be in 60..=14400".into());
        }
        if !self.socket.is_absolute() {
            return bad("tools.socket must be an absolute path".into());
        }
        if let Some(t) = &self.profile_socket {
            if !t.starts_with('/') || t.matches("{profile}").count() != 1 || t.contains('\0') {
                return bad(
                    "tools.profile_socket must be an absolute path containing {profile} once"
                        .into(),
                );
            }
        }
        if let Some(p) = &self.provisioner_socket {
            if !p.is_absolute() {
                return bad("tools.provisioner_socket must be an absolute path".into());
            }
            if self.profile_socket.is_none() {
                return bad("tools.provisioner_socket needs tools.profile_socket".into());
            }
        }
        if self.share_socket.as_ref().is_some_and(|p| !p.is_absolute()) {
            return bad("tools.share_socket must be an absolute path".into());
        }
        if let Some(p) = &self.root_socket {
            if !p.is_absolute() || p == &self.socket {
                return bad(
                    "tools.root_socket must be an absolute path, other than tools.socket".into(),
                );
            }
            if let Some(t) = &self.profile_socket {
                let dir = std::path::Path::new(t.as_str()).parent();
                if dir.is_some() && dir == p.parent() {
                    return bad("tools.root_socket must not live where tools.profile_socket puts the profile sockets".into());
                }
            }
        }
        if !self.root_profiles.is_empty() {
            if self.root_socket.is_none() {
                return bad("tools.root_profiles needs tools.root_socket".into());
            }
            if self.root_profiles.len() > 8 {
                return bad("tools.root_profiles: 8 profiles at most".into());
            }
            for (i, name) in self.root_profiles.iter().enumerate() {
                let ok = !name.is_empty()
                    && name.len() <= 64
                    && name.bytes().all(|b| {
                        b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-'
                    });
                if !ok {
                    return bad(format!("tools.root_profiles: `{name}` is not a profile id"));
                }
                if self.root_profiles[..i].contains(name) {
                    return bad(format!("tools.root_profiles: `{name}` is listed twice"));
                }
            }
        }
        if !APPROVAL_TIMEOUT_RANGE.contains(&self.approval_timeout_s) {
            return bad("tools.approval_timeout_s must be in 10..=600".into());
        }
        if !SHELL_TIMEOUT_RANGE.contains(&self.shell.timeout_s) {
            return bad("tools.shell.timeout_s must be in 1..=300".into());
        }
        self.limits
            .check()
            .map_err(|e| ConfigError::Invalid(format!("tools.limits.{e}")))?;
        let p = &self.process;
        if !PROCESS_PER_SESSION_RANGE.contains(&p.max_per_session) {
            return bad("tools.process.max_per_session must be in 1..=16".into());
        }
        if !PROCESS_TOTAL_RANGE.contains(&p.max_total) {
            return bad("tools.process.max_total must be in 1..=64".into());
        }
        if !PROCESS_LIFETIME_RANGE.contains(&p.max_lifetime_s) {
            return bad("tools.process.max_lifetime_s must be in 60..=86400".into());
        }
        let c = &self.checkpoints;
        if !CHECKPOINT_COUNT_RANGE.contains(&c.max_per_session) {
            return bad("tools.checkpoints.max_per_session must be in 1..=100".into());
        }
        if !CHECKPOINT_BYTES_RANGE.contains(&c.max_bytes) {
            return bad("tools.checkpoints.max_bytes must be in 1048576..=268435456".into());
        }
        neo_core::roots::check_roots(&self.roots)
            .map_err(|e| ConfigError::Invalid(format!("tools.roots: {e}")))?;
        self.network
            .validate()
            .map_err(|e| ConfigError::Invalid(format!("tools.network: {e}")))?;
        if self.packages == neo_core::PackagesMode::Approve {
            use neo_core::netpolicy::{NetMode, CRATES_HOSTS, NPM_HOSTS, PYPI_HOSTS};
            match self.network.mode {
                NetMode::Deny => {
                    return bad(
                        "tools.packages: approve needs network access to a package registry \
                         (tools.network is deny)"
                            .into(),
                    )
                }
                NetMode::Allowlist => {
                    let known: Vec<&str> = PYPI_HOSTS
                        .iter()
                        .chain(NPM_HOSTS.iter())
                        .chain(CRATES_HOSTS.iter())
                        .copied()
                        .collect();
                    // A declared internal service is a registry one may install from, too.
                    if self.network.internal.is_empty()
                        && !self
                            .network
                            .rules()
                            .iter()
                            .any(|r| known.contains(&r.host.as_str()))
                    {
                        return bad("tools.packages: approve needs a package registry in \
                             tools.network.allow (for instance `@registries`)"
                            .into());
                    }
                }
                NetMode::Open => {}
            }
        }
        if self.credentials.len() > MAX_CLI_ENTRIES {
            return bad(format!(
                "at most {MAX_CLI_ENTRIES} tools.credentials entries"
            ));
        }
        for (name, entry) in &self.credentials {
            if !valid_ref_name(name) {
                return bad(format!("tools.credentials.{name}: invalid name"));
            }
            validate_cli(name, entry)?;
        }
        // Creating a skill or a profile is persistent: its card is never skipped.
        if let Some(k) = self.allow.always.iter().find(|k| {
            k.starts_with("skill_create:")
                || k.starts_with("skill_manage:")
                || k.starts_with("profile_create:")
                || k.starts_with("profile_update:")
                || k.starts_with("project_share:")
        }) {
            return bad(format!(
                "tools.allow.always: {:?} would skip the card of a persistent creation",
                k.split(':').next().unwrap_or("")
            ));
        }
        if self.allow.always.len() > MAX_ALWAYS_ENTRIES {
            return bad(format!(
                "tools.allow.always holds at most {MAX_ALWAYS_ENTRIES} entries"
            ));
        }
        if self
            .allow
            .always
            .iter()
            .any(|k| k.is_empty() || k.len() > MAX_ALWAYS_ENTRY_BYTES)
        {
            return bad(format!(
                "tools.allow.always entries must be 1..={MAX_ALWAYS_ENTRY_BYTES} bytes \
                 (a longer key never matches a call)"
            ));
        }
        Ok(())
    }
}

/// Entrées de `approvals.deny` / `approvals.allow` : nombre et taille.
pub const MAX_APPROVAL_GLOBS: usize = 64;
pub const MAX_APPROVAL_GLOB_BYTES: usize = 256;

/// Politique d'approbation (`approvals:` de config.yaml). Protégée contre l'édition par l'agent
/// (plancher de l'outil `config`, voir `config_edit::FLOOR_DOC`) : ce sont les règles de sécurité.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ApprovalsSettings {
    /// `manual` (défaut : une carte pour chaque action à risque), `smart` (accepte seul ce qui n'a
    /// aucun motif dangereux), `off` (aucune carte, sauf le plancher).
    pub mode: ApprovalMode,
    /// Globs de commandes refusées sans carte, quoi qu'il arrive (insensibles à la casse).
    pub deny: Vec<String>,
    /// Commandes approuvées pour de bon : texte exact ou glob (`cargo *`), après le plancher.
    pub allow: Vec<String>,
    /// Runs sans humain (cron, workers Kanban) : `card` (défaut : une carte puis expiration),
    /// `deny` (refus immédiat), `approve` (accepté après le plancher).
    pub cron_mode: CronMode,
    /// Suggest a rule when a person keeps accepting the same command. `false`: the rules already accepted do not
    /// apply either.
    pub suggest_rules: bool,
}

impl Default for ApprovalsSettings {
    fn default() -> Self {
        ApprovalsSettings {
            mode: ApprovalMode::default(),
            deny: Vec::new(),
            allow: Vec::new(),
            cron_mode: CronMode::default(),
            suggest_rules: true,
        }
    }
}

impl ApprovalsSettings {
    fn validate(&self) -> Result<(), ConfigError> {
        for (name, list) in [("deny", &self.deny), ("allow", &self.allow)] {
            if list.len() > MAX_APPROVAL_GLOBS {
                return Err(ConfigError::Invalid(format!(
                    "approvals.{name} holds at most {MAX_APPROVAL_GLOBS} entries"
                )));
            }
            for g in list {
                if g.trim().is_empty()
                    || g.len() > MAX_APPROVAL_GLOB_BYTES
                    || g.chars().any(|c| c.is_control())
                {
                    return Err(ConfigError::Invalid(format!(
                        "approvals.{name}: each entry must be 1..={MAX_APPROVAL_GLOB_BYTES} bytes, \
                         not blank and without control characters"
                    )));
                }
            }
        }
        Ok(())
    }

    /// La politique que le serveur applique.
    pub fn policy(&self) -> ApprovalPolicy {
        ApprovalPolicy {
            mode: self.mode,
            deny: self.deny.clone(),
            allow: self.allow.clone(),
            cron_mode: self.cron_mode,
            no_rules: !self.suggest_rules,
            // Vient de `tools.packages` : voir [`Config::approval_policy`].
            ..ApprovalPolicy::default()
        }
    }
}

pub use crate::config_web::{
    parse_image_size, parse_video_size, ExtractSettings, MediaSettings, SearchBackend,
    SearchSettings, SearxngSettings, VideoSettings, WebSettings, XSearchSettings, SEARCH_PROVIDERS,
};

/// Coffre de secrets. Réglage humain : au plancher de l'outil `config`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VaultSettings {
    /// Chemin ABSOLU du fichier de clé du coffre (32 octets en base64, mode 0600 ou 0400, propriété
    /// de l'utilisateur du serveur, hors du dossier de données). Vide : la clé vient de
    /// `NEO_VAULT_KEY` ; sans l'une ni l'autre, le coffre est indisponible.
    pub key_file: String,
    /// ABSOLUTE path of a folder of secrets, one file per name, filled by Kubernetes, Docker or a vault tool. Its
    /// values win over `.env`, the environment and neo's vault, and are read again at each use. Empty: none.
    pub secrets_folder: String,
}

impl VaultSettings {
    fn validate(&self) -> Result<(), ConfigError> {
        let f = self.secrets_folder.trim();
        if !f.is_empty()
            && (f.len() > 4096 || f.contains(['\0', '\n', '\r']) || !Path::new(f).is_absolute())
        {
            return Err(ConfigError::Invalid(
                "vault.secrets_folder must be an absolute path (or empty)".into(),
            ));
        }
        let k = self.key_file.trim();
        if k.is_empty() {
            return Ok(());
        }
        if k.len() > 4096 || k.contains(['\0', '\n', '\r']) || !Path::new(k).is_absolute() {
            return Err(ConfigError::Invalid(
                "vault.key_file must be an absolute path (or empty)".into(),
            ));
        }
        Ok(())
    }
}

/// Réglages de sécurité transversaux. Réglage humain : au plancher de l'outil `config`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SecuritySettings {
    /// Masque les secrets (valeurs connues du serveur et formes connues de clés, jetons, mots de
    /// passe) dans la sortie d'un outil AVANT qu'elle atteigne le modèle, l'app et la base. Défaut :
    /// oui. `false` coupe ce masquage (faux positifs gênants) ; les journaux et les erreurs
    /// restent masqués.
    pub redact_tool_output: bool,
    /// Provenance du contexte : `off`, `warn` (défaut) ou `strict`. Dès qu'un outil non fiable
    /// (web, MCP, ou un nom de `taint_tools`) a répondu, la carte d'approbation de chaque appel
    /// suivant le dit ; en `strict`, aucune approbation mémorisée (`session`, `toujours`) ne couvre
    /// plus l'appel : chaque appel redemande tant que ce contenu est dans le contexte.
    pub taint: String,
    /// Noms d'outils à traiter comme sources non fiables, en plus du web et de MCP.
    pub taint_tools: Vec<String>,
}

impl Default for SecuritySettings {
    fn default() -> Self {
        Self {
            redact_tool_output: true,
            taint: "warn".into(),
            taint_tools: Vec::new(),
        }
    }
}

impl SecuritySettings {
    fn validate(&self) -> Result<(), ConfigError> {
        if neo_core::taint::TaintPolicy::parse(&self.taint).is_none() {
            return Err(ConfigError::Invalid(
                "security.taint must be off, warn or strict".into(),
            ));
        }
        if self.taint_tools.len() > 64 || !self.taint_tools.iter().all(|t| valid_tool_name(t)) {
            return Err(ConfigError::Invalid(
                "security.taint_tools: at most 64 tool names ([A-Za-z0-9_-], 1 to 128 characters)"
                    .into(),
            ));
        }
        Ok(())
    }

    /// Politique de provenance (`taint` est validé au chargement).
    pub fn taint_policy(&self) -> neo_core::taint::TaintPolicy {
        neo_core::taint::TaintPolicy::parse(&self.taint).unwrap_or_default()
    }
}

/// Allowed values of `delegation.max_children`.
pub const MAX_CHILDREN_RANGE: std::ops::RangeInclusive<usize> = 1..=5;
/// Allowed values of `delegation.max_rounds`, and its default.
pub const CHILD_ROUNDS_RANGE: std::ops::RangeInclusive<usize> = 1..=200;
pub const DEFAULT_CHILD_ROUNDS: usize = 50;
/// Allowed values of `delegation.child_timeout_s`, and its default: the longest one child may run, in seconds.
pub const CHILD_TIMEOUT_S_RANGE: std::ops::RangeInclusive<u64> = 60..=14_400;
pub const DEFAULT_CHILD_TIMEOUT_S: u64 = 600;
/// Default and bounds of `delegation.llm_concurrency`.
pub const DEFAULT_CHILD_LLM_CONCURRENCY: usize = 2;
pub const CHILD_LLM_CONCURRENCY_RANGE: std::ops::RangeInclusive<usize> = 1..=16;
/// Default of `delegation.explore_rounds`.
pub const DEFAULT_EXPLORE_ROUNDS: usize = 25;

/// Sub-agent settings. Only the config file changes them: `config.set`
/// never does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DelegationSettings {
    /// Children one session may run at once (`delegate_task` tasks per
    /// call, too), 1..=5.
    pub max_children: usize,
    /// Tool rounds one child may run in its turn, 1..=200 (default 50).
    pub max_rounds: usize,
    /// How long one child may run before it is stopped, in seconds, 60..=14400 (default 600): the
    /// children of `delegate_task`, `explore` and of a fan-out. At the floor of the `config` tool.
    pub child_timeout_s: u64,
    /// Model calls the sub-agents of the whole server make at once, 1..=16 (default 2). A fan-out has its
    /// own limit (`fan_out.concurrency`). At the floor of the `config` tool.
    pub llm_concurrency: usize,
    /// Tool rounds of one `explore`, 1..=200 (default 25), never above `max_rounds`. At the floor of the
    /// `config` tool.
    pub explore_rounds: usize,
    /// A `delegate_task` task may ask for its own git worktree (`worktree: true`): a branch
    /// `neo/<id>` and a folder `.neo-worktrees/<id>` in the repository the session works in,
    /// created by the tool daemon (no network, no push), with an approval card for the call. A clean
    /// worktree is removed when the child ends; one with changes is kept and named in its result.
    /// Off by default, at the floor of the `config` tool.
    pub worktrees: bool,
    /// A child that runs on a cheaper model than its parent's (`routing.delegation`, or its agent's
    /// `model:`) and fails, or loops until its round limit, is rerun ONCE on the parent's model, from the
    /// same task. Its tokens count at each model's price. Off by default (it can double a child's cost);
    /// not offered to a child that has a worktree. At the floor of the `config` tool.
    pub fallback: bool,
    /// The fan-out: many sub-agents at once, from the `fan_out` tool.
    pub fan_out: FanOutSettings,
    /// Graphs of dependent tasks, from the `workflow` tool.
    pub workflow: WorkflowSettings,
}

impl Default for DelegationSettings {
    fn default() -> Self {
        Self {
            max_children: 3,
            max_rounds: DEFAULT_CHILD_ROUNDS,
            child_timeout_s: DEFAULT_CHILD_TIMEOUT_S,
            llm_concurrency: DEFAULT_CHILD_LLM_CONCURRENCY,
            explore_rounds: DEFAULT_EXPLORE_ROUNDS,
            worktrees: false,
            fallback: false,
            fan_out: FanOutSettings::default(),
            workflow: WorkflowSettings::default(),
        }
    }
}

impl DelegationSettings {
    fn validate(&self) -> Result<(), ConfigError> {
        if !MAX_CHILDREN_RANGE.contains(&self.max_children) {
            return Err(ConfigError::Invalid(
                "delegation.max_children must be in 1..=5".into(),
            ));
        }
        if !CHILD_ROUNDS_RANGE.contains(&self.max_rounds) {
            return Err(ConfigError::Invalid(
                "delegation.max_rounds must be in 1..=200".into(),
            ));
        }
        if !CHILD_TIMEOUT_S_RANGE.contains(&self.child_timeout_s) {
            return Err(ConfigError::Invalid(
                "delegation.child_timeout_s must be in 60..=14400".into(),
            ));
        }
        if !CHILD_LLM_CONCURRENCY_RANGE.contains(&self.llm_concurrency) {
            return Err(ConfigError::Invalid(
                "delegation.llm_concurrency must be in 1..=16".into(),
            ));
        }
        if !CHILD_ROUNDS_RANGE.contains(&self.explore_rounds) {
            return Err(ConfigError::Invalid(
                "delegation.explore_rounds must be in 1..=200".into(),
            ));
        }
        self.fan_out.validate()?;
        self.workflow.validate()
    }
}

/// Allowed values of `delegation.fan_out.concurrency` and `.max_agents` (and `.confirm_above`, from 0).
pub const FAN_OUT_CONCURRENCY_RANGE: std::ops::RangeInclusive<usize> = 1..=16;
pub const FAN_OUT_AGENTS_RANGE: std::ops::RangeInclusive<usize> = 1..=200;

/// The limits of the `workflow` tool: a graph of tasks, each a sub-agent, checked before the ones
/// that wait for it start. A call may ask for narrower limits, never wider ones.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WorkflowSettings {
    /// `false` (the default): no tool.
    pub enabled: bool,
    /// Tasks of one graph, 1..=50.
    pub max_tasks: usize,
    /// Tasks of its longest chain, 1..=20.
    pub max_depth: usize,
    /// Tasks that may wait for the same one, 1..=20.
    pub max_fan_out: usize,
    /// Tasks at work at the same time, 1..=8.
    pub concurrency: usize,
    /// New attempts a task may ask for, 0..=5.
    pub max_retries: u32,
    /// Tokens of all the agents of one run, 1000..=100000000.
    pub max_tokens: u64,
    /// Whole dollars of one run; 0: no limit of its own (the budgets of the server still apply).
    pub max_cost_usd: u32,
    /// Seconds one run may work, 10..=86400.
    pub max_seconds: u64,
    /// At the start of the server, resume the runs the previous one was cut in, when no task that was
    /// at work had a call with an effect left without its result. `false`: someone asks.
    pub auto_resume: bool,
}

impl Default for WorkflowSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            max_tasks: 20,
            max_depth: 8,
            max_fan_out: 8,
            concurrency: 3,
            max_retries: 2,
            max_tokens: 2_000_000,
            max_cost_usd: 0,
            max_seconds: 3600,
            auto_resume: false,
        }
    }
}

impl WorkflowSettings {
    fn validate(&self) -> Result<(), ConfigError> {
        for (ok, why) in [
            (
                (1..=50).contains(&self.max_tasks),
                "delegation.workflow.max_tasks must be in 1..=50",
            ),
            (
                (1..=20).contains(&self.max_depth),
                "delegation.workflow.max_depth must be in 1..=20",
            ),
            (
                (1..=20).contains(&self.max_fan_out),
                "delegation.workflow.max_fan_out must be in 1..=20",
            ),
            (
                (1..=8).contains(&self.concurrency),
                "delegation.workflow.concurrency must be in 1..=8",
            ),
            (
                self.max_retries <= 5,
                "delegation.workflow.max_retries must be in 0..=5",
            ),
            (
                (1000..=100_000_000).contains(&self.max_tokens),
                "delegation.workflow.max_tokens must be in 1000..=100000000",
            ),
            (
                self.max_cost_usd <= 10_000,
                "delegation.workflow.max_cost_usd must be in 0..=10000",
            ),
            (
                (10..=86_400).contains(&self.max_seconds),
                "delegation.workflow.max_seconds must be in 10..=86400",
            ),
        ] {
            if !ok {
                return Err(ConfigError::Invalid(why.into()));
            }
        }
        Ok(())
    }
}

/// The fan-out: one `fan_out` call spreads work over many sub-agents, at most `concurrency` at once. It
/// only exists for a session whose user turned it on. All of it at the floor of the `config` tool (cost).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FanOutSettings {
    /// `false`: no switch and no tool, for anyone.
    pub enabled: bool,
    /// Agents working at the same time, 1..=16 (default 6).
    pub concurrency: usize,
    /// Agents one run may launch in all, 1..=200 (default 60).
    pub max_agents: usize,
    /// A run that announces more agents than this asks first, 0..=200 (default 25).
    pub confirm_above: usize,
}

impl Default for FanOutSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            concurrency: 6,
            max_agents: 60,
            confirm_above: 25,
        }
    }
}

impl FanOutSettings {
    fn validate(&self) -> Result<(), ConfigError> {
        for (ok, why) in [
            (
                FAN_OUT_CONCURRENCY_RANGE.contains(&self.concurrency),
                "delegation.fan_out.concurrency must be in 1..=16",
            ),
            (
                FAN_OUT_AGENTS_RANGE.contains(&self.max_agents),
                "delegation.fan_out.max_agents must be in 1..=200",
            ),
            (
                self.confirm_above <= *FAN_OUT_AGENTS_RANGE.end(),
                "delegation.fan_out.confirm_above must be in 0..=200",
            ),
        ] {
            if !ok {
                return Err(ConfigError::Invalid(why.into()));
            }
        }
        Ok(())
    }
}

/// Allowed values of `cron.approval_timeout_s`.
pub const CRON_APPROVAL_TIMEOUT_RANGE: std::ops::RangeInclusive<u64> = 60..=21600;
/// Allowed values of `cron.retention_days`.
pub const CRON_RETENTION_RANGE: std::ops::RangeInclusive<u32> = 1..=3650;
/// Plages de `cron.agent` (outil `cronjob_manage`).
pub const CRON_AGENT_MAX_JOBS_RANGE: std::ops::RangeInclusive<u32> = 1..=200;
pub const CRON_AGENT_PROMPT_RANGE: std::ops::RangeInclusive<usize> = 200..=20_000;
pub const CRON_AGENT_MIN_INTERVAL_RANGE: std::ops::RangeInclusive<u32> = 1..=1440;

/// Ce que l'outil `cronjob_manage` de l'agent peut faire. Règles de SÉCURITÉ : au
/// plancher de l'outil `config` (l'agent ne se donne pas plus de jobs, de prompts plus longs ni
/// une fréquence plus haute). Redémarrage nécessaire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CronAgentSettings {
    /// L'outil existe pour les sessions. Faux : il n'est pas offert.
    pub enabled: bool,
    /// Jobs que l'agent a créés et qui existent encore, au plus (1..=200).
    pub max_jobs: u32,
    /// Longueur maximale du prompt d'un job créé ou modifié par l'agent, en caractères (200..=20000).
    pub max_prompt_chars: usize,
    /// Intervalle minimal entre deux exécutions d'un job récurrent créé ou modifié par l'agent, en
    /// minutes (1..=1440). Un job ponctuel n'est pas concerné.
    pub min_interval_minutes: u32,
    /// Un job peut nommer un SCRIPT déposé par un humain dans `<données>/cron-scripts/` (`script`,
    /// `no_agent`, `monitor` de `cronjob_manage`). L'agent ne peut jamais écrire ce dossier : il ne
    /// fait que désigner un fichier que l'humain y a mis. Faux : ces options sont refusées.
    pub scripts: bool,
    /// Durée maximale d'un script, en secondes (5..=300).
    pub script_timeout_s: u64,
    /// Sortie gardée d'un script, en octets (1024..=65536).
    pub script_max_output: usize,
}

impl Default for CronAgentSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            max_jobs: 20,
            max_prompt_chars: 4000,
            min_interval_minutes: 15,
            scripts: true,
            script_timeout_s: 60,
            script_max_output: 16 * 1024,
        }
    }
}

impl CronAgentSettings {
    fn validate(&self) -> Result<(), ConfigError> {
        if !CRON_AGENT_MAX_JOBS_RANGE.contains(&self.max_jobs) {
            return Err(ConfigError::Invalid(
                "cron.agent.max_jobs must be in 1..=200".into(),
            ));
        }
        if !CRON_AGENT_PROMPT_RANGE.contains(&self.max_prompt_chars) {
            return Err(ConfigError::Invalid(
                "cron.agent.max_prompt_chars must be in 200..=20000".into(),
            ));
        }
        if !CRON_AGENT_MIN_INTERVAL_RANGE.contains(&self.min_interval_minutes) {
            return Err(ConfigError::Invalid(
                "cron.agent.min_interval_minutes must be in 1..=1440".into(),
            ));
        }
        if !(5..=300).contains(&self.script_timeout_s) {
            return Err(ConfigError::Invalid(
                "cron.agent.script_timeout_s must be in 5..=300".into(),
            ));
        }
        if !(1024..=65_536).contains(&self.script_max_output) {
            return Err(ConfigError::Invalid(
                "cron.agent.script_max_output must be in 1024..=65536".into(),
            ));
        }
        Ok(())
    }
}

/// Scheduled-job settings. Only the config file changes them: `config.set`
/// never does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CronSettings {
    /// Whether the scheduler runs (jobs can be edited either way).
    pub enabled: bool,
    /// How long a cron run waits for an approval card, seconds (60..=21600).
    pub approval_timeout_s: u64,
    /// Finished runs older than this many days are purged (1..=3650).
    pub retention_days: u32,
    /// Limits of the agent's `cronjob_manage` tool (security floor of the `config` tool).
    pub agent: CronAgentSettings,
    /// Inbound webhooks: the signed address a job may have (security floor of the `config` tool).
    pub hooks: CronHookSettings,
}

/// Inbound webhooks (`cron.hooks`): a job a person gave an address to runs when that address is called
/// with its secret. A server without such a job answers 404 on every address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CronHookSettings {
    /// False: every address answers 404, whatever the jobs say.
    pub enabled: bool,
    /// Calls accepted per address and per minute (1..=600).
    pub max_per_minute: u32,
    /// Address senders reach the server at (`https://hooks.example.com`), only used to show the full
    /// address; empty: the one the page was opened with.
    pub public_url: String,
}

impl Default for CronHookSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            max_per_minute: 30,
            public_url: String::new(),
        }
    }
}

impl CronHookSettings {
    fn validate(&self) -> Result<(), ConfigError> {
        if !(1..=600).contains(&self.max_per_minute) {
            return Err(ConfigError::Invalid(
                "cron.hooks.max_per_minute must be in 1..=600".into(),
            ));
        }
        let url = self.public_url.as_str();
        if !url.is_empty()
            && (!(url.starts_with("https://") || url.starts_with("http://"))
                || url.len() > 300
                || url.contains(|c: char| c.is_whitespace() || c.is_control() || "?#".contains(c)))
        {
            return Err(ConfigError::Invalid(
                "cron.hooks.public_url must be an http(s) address without query".into(),
            ));
        }
        Ok(())
    }
}

impl Default for CronSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            approval_timeout_s: 1800,
            retention_days: 30,
            agent: CronAgentSettings::default(),
            hooks: CronHookSettings::default(),
        }
    }
}

impl CronSettings {
    fn validate(&self) -> Result<(), ConfigError> {
        if !CRON_APPROVAL_TIMEOUT_RANGE.contains(&self.approval_timeout_s) {
            return Err(ConfigError::Invalid(
                "cron.approval_timeout_s must be in 60..=21600".into(),
            ));
        }
        if !CRON_RETENTION_RANGE.contains(&self.retention_days) {
            return Err(ConfigError::Invalid(
                "cron.retention_days must be in 1..=3650".into(),
            ));
        }
        self.agent.validate()?;
        self.hooks.validate()?;
        Ok(())
    }
}

/// Plages de la section `kanban`.
pub const KANBAN_MAX_CONCURRENT_RANGE: std::ops::RangeInclusive<usize> = 1..=16;
pub const KANBAN_MAX_FAILURES_RANGE: std::ops::RangeInclusive<u32> = 1..=20;
pub const KANBAN_TICK_RANGE: std::ops::RangeInclusive<u64> = 1..=3600;
pub const KANBAN_HEARTBEAT_RANGE: std::ops::RangeInclusive<u64> = 5..=600;
pub const KANBAN_STALE_RANGE: std::ops::RangeInclusive<u64> = 30..=86_400;
pub const KANBAN_RUNTIME_RANGE: std::ops::RangeInclusive<u64> = 30..=86_400;
pub const KANBAN_RETRY_DELAY_RANGE: std::ops::RangeInclusive<u64> = 0..=3600;
pub const KANBAN_APPROVAL_TIMEOUT_RANGE: std::ops::RangeInclusive<u64> = 60..=21_600;
pub const KANBAN_AUTO_DECOMPOSE_RANGE: std::ops::RangeInclusive<u32> = 1..=50;
pub const KANBAN_ATTACHMENT_RANGE: std::ops::RangeInclusive<u64> = 1024..=268_435_456;

/// Tableau Kanban : boucle qui lance les workers. Seul le fichier de config les
/// change : `config.set` ne les touche jamais. Actif par défaut (comme upstream),
/// mais borné : peu de workers à la fois, arrêt après quelques échecs, durée max.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct KanbanDispatchSettings {
    /// La boucle prend les tâches `ready` assignées et lance un worker (tour d'agent en arrière-plan).
    pub dispatch: bool,
    /// Workers simultanés, tous tableaux confondus (1..=16).
    pub max_concurrent: usize,
    /// Échecs consécutifs d'une tâche avant qu'elle soit mise `blocked` (1..=20).
    pub max_failures: u32,
    /// Période de la boucle quand rien ne la réveille, secondes (1..=3600).
    pub tick_s: u64,
    /// Période du battement de cœur d'un worker vivant, secondes (5..=600).
    pub heartbeat_s: u64,
    /// Un worker sans battement depuis ce délai est signalé par les diagnostics, secondes (30..=86400).
    pub stale_heartbeat_s: u64,
    /// Durée maximale d'un worker sans `max_runtime_seconds` propre, secondes (30..=86400).
    pub max_runtime_s: u64,
    /// Délai avant de relancer une tâche qui vient d'échouer, secondes (0..=3600).
    pub retry_delay_s: u64,
    /// Attente d'une carte d'approbation d'un worker, secondes (60..=21600).
    pub approval_timeout_s: u64,
    /// Tâches `triage` décomposées par tour de boucle quand `auto_decompose` est actif (1..=50).
    pub auto_decompose_per_tick: u32,
    /// Taille maximale d'une pièce jointe, octets (1 Kio..=256 Mio).
    pub attachment_max_bytes: u64,
}

impl Default for KanbanDispatchSettings {
    fn default() -> Self {
        Self {
            dispatch: true,
            max_concurrent: 2,
            max_failures: 2,
            tick_s: 30,
            heartbeat_s: 30,
            stale_heartbeat_s: 300,
            max_runtime_s: 3600,
            retry_delay_s: 10,
            approval_timeout_s: 1800,
            auto_decompose_per_tick: 3,
            attachment_max_bytes: 25 * 1024 * 1024,
        }
    }
}

impl KanbanDispatchSettings {
    fn validate(&self) -> Result<(), ConfigError> {
        fn check<T: PartialOrd + Copy>(
            name: &str,
            v: T,
            r: &std::ops::RangeInclusive<T>,
            text: &str,
        ) -> Result<(), ConfigError> {
            if r.contains(&v) {
                Ok(())
            } else {
                Err(ConfigError::Invalid(format!(
                    "kanban.{name} must be in {text}"
                )))
            }
        }
        check(
            "max_concurrent",
            self.max_concurrent,
            &KANBAN_MAX_CONCURRENT_RANGE,
            "1..=16",
        )?;
        check(
            "max_failures",
            self.max_failures,
            &KANBAN_MAX_FAILURES_RANGE,
            "1..=20",
        )?;
        check("tick_s", self.tick_s, &KANBAN_TICK_RANGE, "1..=3600")?;
        check(
            "heartbeat_s",
            self.heartbeat_s,
            &KANBAN_HEARTBEAT_RANGE,
            "5..=600",
        )?;
        check(
            "stale_heartbeat_s",
            self.stale_heartbeat_s,
            &KANBAN_STALE_RANGE,
            "30..=86400",
        )?;
        check(
            "max_runtime_s",
            self.max_runtime_s,
            &KANBAN_RUNTIME_RANGE,
            "30..=86400",
        )?;
        check(
            "retry_delay_s",
            self.retry_delay_s,
            &KANBAN_RETRY_DELAY_RANGE,
            "0..=3600",
        )?;
        check(
            "approval_timeout_s",
            self.approval_timeout_s,
            &KANBAN_APPROVAL_TIMEOUT_RANGE,
            "60..=21600",
        )?;
        check(
            "auto_decompose_per_tick",
            self.auto_decompose_per_tick,
            &KANBAN_AUTO_DECOMPOSE_RANGE,
            "1..=50",
        )?;
        check(
            "attachment_max_bytes",
            self.attachment_max_bytes,
            &KANBAN_ATTACHMENT_RANGE,
            "1024..=268435456",
        )
    }
}

/// Plages de la section `skills`.
pub const SKILLS_INDEX_RANGE: std::ops::RangeInclusive<usize> = 1024..=32768;

/// Réglages des skills. Seul le fichier de config les change : `config.set`
/// ne les touche jamais.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SkillsSettings {
    pub enabled: bool,
    /// Skills désactivés, par nom.
    pub disabled: Vec<String>,
    /// Taille maximale de l'index dans le prompt, octets (1024..=32768).
    pub index_max_bytes: usize,
    /// L'agent peut créer un skill (`skill_create`). Actif par défaut (autonomie des skills).
    pub agent_create: bool,
    /// L'agent peut modifier un skill existant (`skill_manage` : edit, patch, delete, write_file,
    /// remove_file). Actif par défaut, au plancher de l'outil `config`.
    pub agent_manage: bool,
    /// Skills dont le contenu est VERROUILLÉ contre l'agent : `skill_manage` refuse toute
    /// écriture (edit, patch, write_file, remove_file, delete), le skill reste lisible et chargé.
    /// Posé par une personne, au plancher de l'outil `config`.
    pub locked: Vec<String>,
    /// Longueur maximale (en caractères) de la description d'un skill dans l'index du prompt
    /// (0..=400, défaut 200).
    pub index_desc_limit: usize,
    /// Une carte d'approbation avec le contenu complet à chaque création ou modification par
    /// l'agent. Défaut `false` : l'agent crée et affine SES skills (catégorie `agent/`) sans carte ;
    /// modifier un skill écrit par une personne demande toujours une carte. `true` : une carte à
    /// chaque écriture (ancien comportement).
    pub agent_create_approval: bool,
    /// Un skill créé par l'agent est ACTIF tout de suite, pour tous les profils (défaut `true`).
    /// `false` : créé désactivé, une personne l'active par profil.
    pub agent_created_enabled: bool,
    /// Où un skill créé par l'agent est actif quand `agent_created_enabled` : `all` (tous les profils,
    /// comme avant) ou `profile` (seulement le profil de la session qui l'a créé ; les autres l'ont
    /// éteint jusqu'à ce qu'une personne l'active). Au plancher de l'outil `config`.
    pub agent_created_scope: String,
    /// A version of an agent skill becomes active only once its fixtures
    /// (`<data>/skill-evals/<name>.yaml`) have passed. Default `false`.
    pub require_evaluation: bool,
    /// A model (the `skills` slot, no tool) reads each version the patterns find nothing in, and
    /// can hold it for a person. One call per version. Default `false`.
    pub model_review: bool,
    /// Relecture en arrière-plan : tous les N tours d'outils d'une conversation, un second appel
    /// du modèle relit la conversation et décide s'il faut créer ou affiner un skill (0..=200,
    /// défaut 10 ; 0 = jamais). Sans effet si `agent_create` est faux.
    pub creation_nudge_interval: u32,
    /// Substitue `${NEO_SKILL_DIR}` et `${NEO_SESSION_ID}` quand un skill est chargé par
    /// une commande slash (comme upstream).
    pub template_vars: bool,
    /// Skills livrés avec le serveur.
    pub bundled: crate::skills_config::SkillsBundled,
    /// Hub de skills : fermé par défaut.
    pub hub: crate::skills_config::SkillsHub,
    /// Curateur de skills : éteint par défaut.
    pub curator: crate::skills_config::SkillsCurator,
}

impl Default for SkillsSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            disabled: Vec::new(),
            index_max_bytes: 8192,
            agent_create: true,
            agent_manage: true,
            locked: Vec::new(),
            index_desc_limit: 200,
            agent_create_approval: false,
            agent_created_enabled: true,
            agent_created_scope: "all".into(),
            require_evaluation: false,
            model_review: false,
            creation_nudge_interval: 6,
            template_vars: true,
            bundled: Default::default(),
            hub: Default::default(),
            curator: Default::default(),
        }
    }
}

/// Réglages des profils.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProfilesSettings {
    /// L'agent peut proposer un profil (`profile_create`, `profile_update`) et partager un de ses
    /// projets avec d'autres profils (`project_share`), chaque fois avec une carte qui montre tout.
    /// Désactivé par défaut.
    pub agent_create: bool,
}

impl SkillsSettings {
    fn validate(&self) -> Result<(), ConfigError> {
        in_range(
            "skills.index_max_bytes",
            &SKILLS_INDEX_RANGE,
            self.index_max_bytes,
        )?;
        if !matches!(self.agent_created_scope.as_str(), "all" | "profile") {
            return Err(ConfigError::Invalid(
                "skills.agent_created_scope must be `all` or `profile`".into(),
            ));
        }
        if self.index_desc_limit > 400 {
            return Err(ConfigError::Invalid(
                "skills.index_desc_limit must be in 0..=400".into(),
            ));
        }
        for n in &self.locked {
            if n.is_empty() || n.len() > 64 || n.contains(['/', '\\']) {
                return Err(ConfigError::Invalid(
                    "skills.locked holds skill names".into(),
                ));
            }
        }
        if self.creation_nudge_interval > 200 {
            return Err(ConfigError::Invalid(
                "skills.creation_nudge_interval must be in 0..=200".into(),
            ));
        }
        self.bundled.validate()?;
        self.hub.validate()?;
        self.curator.validate()
    }
}

fn in_range<T: PartialOrd + std::fmt::Display + Copy>(
    key: &str,
    range: &std::ops::RangeInclusive<T>,
    v: T,
) -> Result<(), ConfigError> {
    if range.contains(&v) {
        Ok(())
    } else {
        Err(ConfigError::Invalid(format!(
            "{key} must be in {}..={}",
            range.start(),
            range.end()
        )))
    }
}

pub const MEMORY_CHAR_LIMIT_RANGE: std::ops::RangeInclusive<usize> = 200..=32000;
pub const USER_CHAR_LIMIT_RANGE: std::ops::RangeInclusive<usize> = 100..=16000;

/// Plages de `memory.consolidation.*`.
pub const CONSOLIDATION_DAYS_RANGE: std::ops::RangeInclusive<u32> = 1..=90;
pub const CONSOLIDATION_MIN_ENTRIES_RANGE: std::ops::RangeInclusive<usize> = 3..=200;

/// Consolidation périodique de la mémoire : un modèle relit `MEMORY.md` / `USER.md` et PROPOSE une
/// version dédoublonnée, fusionnée, sans entrée périmée ; rien n'est écrit sans l'accord d'un humain
/// (page Mémoire ou REST). Désactivée par défaut ; au plancher de l'outil `config` (c'est un envoi du
/// contenu de la mémoire au modèle).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ConsolidationSettings {
    pub enabled: bool,
    /// Jours entre deux revues (1..=90).
    pub interval_days: u32,
    /// Un fichier n'est revu qu'à partir de ce nombre d'entrées (3..=200).
    pub min_entries: usize,
}

impl Default for ConsolidationSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            interval_days: 7,
            min_entries: 8,
        }
    }
}

/// Réglages de la mémoire. Seul le fichier de config les change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MemorySettings {
    pub memory_enabled: bool,
    pub user_profile_enabled: bool,
    /// Limite du fichier mémoire, caractères (200..=32000).
    pub memory_char_limit: usize,
    /// Limite du profil utilisateur, caractères (100..=16000).
    pub user_char_limit: usize,
    /// Les écritures de l'outil `memory` demandent une approbation.
    pub write_approval: bool,
    /// Une mémoire (`MEMORY.md`, `USER.md`) PAR PROFIL : le profil racine garde `<données>/memories`,
    /// chaque autre profil a la sienne dans `<données>/profiles/<id>/memories`, vide au départ (rien
    /// n'est copié de celle du serveur). Faux par défaut : une seule mémoire, comme avant. Au
    /// plancher de l'outil `config` ; un redémarrage la prend en compte.
    pub per_profile: bool,
    /// Fournisseur externe : `""`/`local` (magasin intégré seul) ou `http`. Au plancher.
    pub provider: String,
    /// Réglages du fournisseur `http`. Au plancher.
    pub http: crate::service_config::MemoryHttp,
    /// Revue périodique par un modèle, qui propose (jamais n'applique). Au plancher.
    pub consolidation: ConsolidationSettings,
    /// Relecture en arrière-plan : tous les N tours d'une conversation, un second appel du modèle
    /// cherche ce qui vaut d'être retenu (préférences, faits stables, corrections) et l'écrit avec
    /// l'outil `memory`, sans que la personne ait à le demander (0..=200, défaut 6 ; 0 = jamais).
    /// Au plancher de l'outil `config`.
    pub review_interval: u32,
}

impl Default for MemorySettings {
    fn default() -> Self {
        Self {
            memory_enabled: true,
            user_profile_enabled: true,
            memory_char_limit: 8000,
            user_char_limit: 4000,
            write_approval: false,
            per_profile: false,
            provider: String::new(),
            http: Default::default(),
            consolidation: Default::default(),
            review_interval: 6,
        }
    }
}

impl MemorySettings {
    fn validate(&self) -> Result<(), ConfigError> {
        self.http.validate(&self.provider)?;
        in_range(
            "memory.consolidation.interval_days",
            &CONSOLIDATION_DAYS_RANGE,
            self.consolidation.interval_days,
        )?;
        in_range(
            "memory.consolidation.min_entries",
            &CONSOLIDATION_MIN_ENTRIES_RANGE,
            self.consolidation.min_entries,
        )?;
        if self.review_interval > 200 {
            return Err(ConfigError::Invalid(
                "memory.review_interval must be in 0..=200".into(),
            ));
        }
        in_range(
            "memory.memory_char_limit",
            &MEMORY_CHAR_LIMIT_RANGE,
            self.memory_char_limit,
        )?;
        in_range(
            "memory.user_char_limit",
            &USER_CHAR_LIMIT_RANGE,
            self.user_char_limit,
        )
    }
}

/// Harnais externes (providers `engine-*`: Claude Code, Codex, Kimi, Copilot, OpenCode). Seul le fichier
/// de config les change (plancher de l'outil `config`).
///
/// Par défaut un harnais tourne sous l'uid du serveur et seul un administrateur peut s'en servir. Avec
/// `sandbox: true` il tourne dans le démon `neo-toolrunner --engine`, sous l'uid dédié
/// `neo-engine` : il ne voit ni le coffre, ni la base, ni les sessions des autres. Seulement alors
/// `allow_operators` peut l'ouvrir aux opérateurs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EnginesSettings {
    /// Lance les harnais dans le démon `--engine` (uid `neo-engine`) au lieu du serveur.
    pub sandbox: bool,
    /// Socket Unix du démon `--engine` (absolue).
    pub socket: PathBuf,
    /// Les opérateurs peuvent utiliser un harnais. Sans effet (refusé au chargement) sans `sandbox`.
    pub allow_operators: bool,
}

impl Default for EnginesSettings {
    fn default() -> Self {
        Self {
            sandbox: false,
            socket: PathBuf::from("/run/neo/engine.sock"),
            allow_operators: false,
        }
    }
}

impl EnginesSettings {
    fn validate(&self) -> Result<(), ConfigError> {
        if !self.socket.is_absolute() {
            return Err(ConfigError::Invalid(
                "engines.socket must be an absolute path".into(),
            ));
        }
        if self.allow_operators && !self.sandbox {
            return Err(ConfigError::Invalid(
                "engines.allow_operators needs engines.sandbox: an operator may only use a harness \
                 that runs under its own uid"
                    .into(),
            ));
        }
        Ok(())
    }
}

/// Réglages du démon MCP. Seul le fichier de config les change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct McpSettings {
    pub enabled: bool,
    /// Serveurs vivants en même temps (1..=2).
    pub max_live: usize,
    /// 60..=3600.
    pub idle_timeout_s: u64,
    /// 5..=60.
    pub acquire_timeout_s: u64,
    /// 5..=120.
    pub init_timeout_s: u64,
    /// 5..=600.
    pub call_timeout_s: u64,
    /// 64..=256.
    pub memory_max_mb: u64,
    /// Autorise npx, uvx, etc. comme `command`.
    pub allow_launchers: bool,
    /// Refuse de lancer un serveur stdio que le noyau ne sépare pas entièrement des autres (Linux 6.12 ou plus).
    /// Faux : il est lancé avec ce que le noyau permet, et l'interface dit quoi.
    pub require_isolation: bool,
    /// Paquets npm que l'administrateur autorise à lancer par `npx -y <paquet>@x.y.z` sans `allow_launchers` (en plus de
    /// ceux que Neo connaît). Ajoutés depuis la WebUI (« Ajouter un serveur npm »), un par un.
    pub npm_packages: Vec<String>,
    /// 4096..=65536.
    pub max_schema_bytes_per_session: usize,
    /// Socket Unix du démon MCP (absolue).
    pub socket: PathBuf,
    /// Période du `ping` des serveurs vivants : 0 (aucun ping actif) ou 10..=600.
    pub ping_interval_s: u64,
    /// Délai d'un ping, 2..=60.
    pub ping_timeout_s: u64,
    /// Échecs de suite qui désactivent un serveur jusqu'à intervention, 2..=20.
    pub max_consecutive_failures: u32,
    /// Premier délai de relance après deux échecs de suite (il double), 0..=60 (0 : aucun).
    pub restart_backoff_s: u64,
    /// Borne du délai de relance, 1..=600.
    pub restart_backoff_max_s: u64,
    /// Garde des schémas : un outil dont la description ou le schéma change après son
    /// approbation n'est plus proposé aux nouvelles sessions tant qu'il n'est pas ré-approuvé.
    pub pin_tools: bool,
    /// Plafond de `maxTokens` d'une demande de sampling, 16..=8192.
    pub sampling_max_tokens: u32,
    /// Demandes de sampling acceptées par appel d'outil, 1..=10.
    pub sampling_max_per_call: u32,
    /// Demandes de sampling acceptées par serveur et par heure, 1..=100.
    pub sampling_max_per_hour: u32,
    /// Contrôle des paquets lancés par `npx`/`uvx`… contre l'API OSV.
    pub osv_check: bool,
    /// Que faire si l'API OSV ne répond pas : `deny` (défaut) ou `allow`.
    pub osv_on_error: OsvOnError,
    /// OAuth des serveurs MCP.
    pub oauth: McpOAuthSettings,
    /// Outils MCP que chaque agent peut utiliser (clé : nom de l'agent ; valeurs : `serveur/outil`
    /// ou `serveur/*`). Un agent absent de la table : tous les outils des serveurs activés. Le
    /// profil lui-même ne peut que restreindre encore (`tools.mcp_tools`).
    pub agent_tools: BTreeMap<String, Vec<String>>,
}

/// Plus de motifs que cela dans une liste d'outils MCP.
pub const MAX_MCP_TOOL_PATTERNS: usize = 512;

/// `serveur/outil` ou `serveur/*` : le serveur est un nom valide, l'outil un nom d'outil MCP
/// (lettres, chiffres, `_`, `-`, `.`, au plus 64 caractères) ou `*`.
pub fn valid_mcp_tool_pattern(p: &str) -> bool {
    let Some((server, tool)) = p.split_once('/') else {
        return false;
    };
    valid_mcp_name(server)
        && (tool == "*"
            || ((1..=64).contains(&tool.len())
                && tool
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))))
}

/// Valide une liste de motifs (`what` nomme la clé dans le message).
pub fn validate_mcp_tool_patterns(what: &str, list: &[String]) -> Result<(), String> {
    if list.len() > MAX_MCP_TOOL_PATTERNS {
        return Err(format!("{what}: at most {MAX_MCP_TOOL_PATTERNS} entries"));
    }
    if let Some(bad) = list.iter().find(|p| !valid_mcp_tool_pattern(p)) {
        let shown: String = bad.chars().filter(|c| !c.is_control()).take(40).collect();
        return Err(format!(
            "{what}: `{shown}` is not `server/tool` or `server/*`"
        ));
    }
    Ok(())
}

/// Vrai si `patterns` (`serveur/outil`, `serveur/*`) laisse passer cet outil.
pub fn mcp_pattern_allows(patterns: &[String], server: &str, tool: &str) -> bool {
    patterns.iter().any(|p| match p.split_once('/') {
        Some((s, t)) => s == server && (t == "*" || t == tool),
        None => false,
    })
}

/// Comportement quand le contrôle OSV échoue (réseau, réponse illisible).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum OsvOnError {
    Allow,
    #[default]
    Deny,
}

/// Réglages OAuth des serveurs MCP : seul un humain les change.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct McpOAuthSettings {
    /// Adresse publique du serveur hôte (https, sans chemin, requête ni identifiants) : le
    /// retour de l'autorisation est `<redirect_base>/api/mcp/oauth/callback`. Jamais dérivée
    /// d'un en-tête de la requête. Vide : l'autorisation OAuth est refusée.
    pub redirect_base: Option<String>,
    /// Noms d'hôtes que les flux OAuth peuvent joindre (serveur MCP, serveur d'autorisation,
    /// enregistrement, jeton), en plus de l'hôte du serveur MCP lui-même. Noms exacts en
    /// minuscules, 16 au plus.
    pub allowed_hosts: Vec<String>,
}

impl McpOAuthSettings {
    fn validate(&self) -> Result<(), ConfigError> {
        let bad = |m: &str| Err(ConfigError::Invalid(m.into()));
        if let Some(b) = &self.redirect_base {
            let rest = b.strip_prefix("https://");
            let ok = b.len() <= 200
                && rest.is_some_and(|r| {
                    !r.is_empty()
                        && !r.contains(['@', '?', '#', ' '])
                        && r.trim_end_matches('/').find('/').is_none()
                });
            if !ok {
                return bad(
                    "mcp.oauth.redirect_base must be an https origin without path, query or credentials",
                );
            }
        }
        if self.allowed_hosts.len() > 16 {
            return bad("mcp.oauth.allowed_hosts: at most 16");
        }
        for h in &self.allowed_hosts {
            let ok = !h.is_empty()
                && h.len() <= 253
                && h.bytes().all(|c| {
                    c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'.'
                })
                && !h.starts_with('.')
                && h.contains('.');
            if !ok {
                return bad(
                    "mcp.oauth.allowed_hosts: lowercase DNS names only (no scheme, port or wildcard)",
                );
            }
        }
        Ok(())
    }
}

impl Default for McpSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            max_live: 2,
            idle_timeout_s: 300,
            acquire_timeout_s: 30,
            init_timeout_s: 30,
            call_timeout_s: 120,
            memory_max_mb: 128,
            allow_launchers: false,
            require_isolation: false,
            npm_packages: Vec::new(),
            max_schema_bytes_per_session: 24576,
            socket: PathBuf::from("/run/neo/mcp.sock"),
            ping_interval_s: 0,
            ping_timeout_s: 10,
            max_consecutive_failures: 5,
            restart_backoff_s: 1,
            restart_backoff_max_s: 30,
            pin_tools: true,
            sampling_max_tokens: 1024,
            sampling_max_per_call: 3,
            sampling_max_per_hour: 20,
            osv_check: false,
            osv_on_error: OsvOnError::Deny,
            oauth: McpOAuthSettings::default(),
            agent_tools: BTreeMap::new(),
        }
    }
}

impl McpSettings {
    fn validate(&self) -> Result<(), ConfigError> {
        in_range("mcp.max_live", &(1..=2), self.max_live)?;
        in_range("mcp.idle_timeout_s", &(60..=3600), self.idle_timeout_s)?;
        in_range("mcp.acquire_timeout_s", &(5..=60), self.acquire_timeout_s)?;
        in_range("mcp.init_timeout_s", &(5..=120), self.init_timeout_s)?;
        in_range("mcp.call_timeout_s", &(5..=600), self.call_timeout_s)?;
        in_range("mcp.memory_max_mb", &(64..=256), self.memory_max_mb)?;
        if self.npm_packages.len() > 32
            || self
                .npm_packages
                .iter()
                .any(|p| !neo_core::mcp_builtin::is_npm_package_name(p))
        {
            return Err(ConfigError::Invalid(
                "mcp.npm_packages: at most 32 valid npm package names (@scope/name)".into(),
            ));
        }
        in_range(
            "mcp.max_schema_bytes_per_session",
            &(4096..=65536),
            self.max_schema_bytes_per_session,
        )?;
        if !self.socket.is_absolute() {
            return Err(ConfigError::Invalid(
                "mcp.socket must be an absolute path".into(),
            ));
        }
        if self.ping_interval_s != 0 {
            in_range("mcp.ping_interval_s", &(10..=600), self.ping_interval_s)?;
        }
        in_range("mcp.ping_timeout_s", &(2..=60), self.ping_timeout_s)?;
        in_range(
            "mcp.max_consecutive_failures",
            &(2..=20),
            self.max_consecutive_failures,
        )?;
        in_range("mcp.restart_backoff_s", &(0..=60), self.restart_backoff_s)?;
        in_range(
            "mcp.restart_backoff_max_s",
            &(1..=600),
            self.restart_backoff_max_s,
        )?;
        in_range(
            "mcp.sampling_max_tokens",
            &(16..=8192),
            self.sampling_max_tokens,
        )?;
        in_range(
            "mcp.sampling_max_per_call",
            &(1..=10),
            self.sampling_max_per_call,
        )?;
        in_range(
            "mcp.sampling_max_per_hour",
            &(1..=100),
            self.sampling_max_per_hour,
        )?;
        self.oauth.validate()?;
        if self.agent_tools.len() > 64 {
            return Err(ConfigError::Invalid(
                "mcp.agent_tools: at most 64 agents".into(),
            ));
        }
        for (agent, list) in &self.agent_tools {
            validate_mcp_tool_patterns(&format!("mcp.agent_tools.{agent}"), list)
                .map_err(ConfigError::Invalid)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct McpToolFilter {
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    /// Outils dont CHAQUE appel demande un accord, même avec `require_approval: false` et sans « toujours » possible.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ask: Vec<String>,
    /// Outils appelés sans carte. `exclude`, puis `ask` l'emportent.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<String>,
}

fn yes(b: &bool) -> bool {
    *b
}

/// Les fichiers d'un serveur stdio en plus de son propre dossier, où il écrit toujours. Le dossier d'un autre
/// serveur n'est jamais accordé (le démon MCP le refuse).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct McpServerFiles {
    /// Absent : ce que le compte du service peut lire. Une liste : les dossiers du système et ceux-là seulement.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read: Option<Vec<String>>,
    /// Aussi en écriture, là où le service lui-même peut écrire.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub write: Vec<String>,
}

impl McpServerFiles {
    pub fn is_default(&self) -> bool {
        self.read.is_none() && self.write.is_empty()
    }

    fn validate(&self) -> Result<(), String> {
        for (key, list) in [("read", self.read.as_ref()), ("write", Some(&self.write))] {
            let Some(list) = list else { continue };
            if list.len() > 16 {
                return Err(format!("MCP files.{key}: at most 16 folders"));
            }
            let ok = |p: &String| {
                Path::new(p).is_absolute()
                    && p.len() <= 1024
                    && !p.chars().any(char::is_control)
                    && !p.split('/').any(|part| part == "..")
            };
            if let Some(p) = list.iter().find(|p| !ok(p)) {
                return Err(format!(
                    "MCP files.{key}: {p:?} must be an absolute path without .."
                ));
            }
        }
        Ok(())
    }
}

/// Une entrée de `mcp_servers`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct McpServerEntry {
    pub url: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub enabled: bool,
    pub require_approval: bool,
    /// 5..=600.
    pub timeout_s: Option<u64>,
    pub tools: McpToolFilter,
    pub auth: Option<String>,
    /// Client OAuth propre à ce serveur (`auth: oauth`) : client pré-enregistré (Gmail, Google
    /// Workspace…) ou flux `client_credentials`. Absent : enregistrement dynamique du client.
    pub oauth: Option<McpClientOAuth>,
    /// `personal`: each person signs in with their own account (`auth: oauth`). Absent or `shared`: one account,
    /// authorized by an administrator, for everyone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accounts: Option<String>,
    /// Le serveur peut demander des informations à l'utilisateur pendant un appel :
    /// une carte « question » s'ouvre dans la session. Désactivé par défaut.
    pub elicitation: bool,
    /// Le serveur peut demander une complétion au modèle : une carte d'approbation à
    /// chaque demande. Désactivé par défaut.
    pub sampling: bool,
    /// Faux : le programme (stdio) est lancé sans aucun réseau.
    #[serde(skip_serializing_if = "yes")]
    pub network: bool,
    /// Les fichiers du programme (stdio).
    #[serde(skip_serializing_if = "McpServerFiles::is_default")]
    pub files: McpServerFiles,
}

impl Default for McpServerEntry {
    fn default() -> Self {
        Self {
            url: None,
            headers: BTreeMap::new(),
            command: None,
            args: Vec::new(),
            env: BTreeMap::new(),
            enabled: true,
            require_approval: true,
            timeout_s: None,
            tools: McpToolFilter::default(),
            auth: None,
            oauth: None,
            accounts: None,
            elicitation: false,
            sampling: false,
            network: true,
            files: McpServerFiles::default(),
        }
    }
}

/// Les flux d'un client OAuth de serveur MCP.
pub const MCP_OAUTH_GRANTS: [&str; 2] = ["authorization_code", "client_credentials"];

/// Client OAuth d'un serveur MCP. Le secret n'est jamais ici : `client_secret_env` nomme la variable
/// d'environnement (ou le secret du coffre) qui le porte.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct McpClientOAuth {
    /// `authorization_code` (défaut : navigateur, PKCE, client pré-enregistré) ou `client_credentials`
    /// (aucun navigateur : le serveur s'authentifie lui-même avec son client).
    pub grant: String,
    pub client_id: String,
    /// NOM de la variable d'environnement du secret du client (jamais le secret).
    pub client_secret_env: Option<String>,
    /// `scope` demandé, séparé par des espaces (Gmail : `https://www.googleapis.com/auth/gmail.readonly …`).
    pub scope: Option<String>,
    /// Demande un jeton de rafraîchissement durable (`access_type=offline` + `prompt=consent`, Google).
    pub offline: bool,
    /// Point d'accès de jetons, sinon découvert chez le serveur d'autorisation.
    pub token_url: Option<String>,
    /// Envoie le paramètre `resource` (RFC 8707). À couper si le serveur d'autorisation le refuse.
    pub send_resource: bool,
}

impl Default for McpClientOAuth {
    fn default() -> Self {
        Self {
            grant: "authorization_code".into(),
            client_id: String::new(),
            client_secret_env: None,
            scope: None,
            offline: false,
            token_url: None,
            send_resource: true,
        }
    }
}

impl McpClientOAuth {
    pub fn validate(&self) -> Result<(), String> {
        if !MCP_OAUTH_GRANTS.contains(&self.grant.as_str()) {
            return Err(
                "mcp_servers.<name>.oauth.grant must be authorization_code or client_credentials"
                    .into(),
            );
        }
        let bad = |s: &str| s.chars().any(|c| c.is_control());
        if self.client_id.is_empty() || self.client_id.len() > 256 || bad(&self.client_id) {
            return Err(
                "mcp_servers.<name>.oauth.client_id is required (1..=256 characters)".into(),
            );
        }
        match self.client_secret_env.as_deref() {
            Some(n) if !crate::secrets::valid_secret_name(n) => return Err(
                "oauth.client_secret_env must name an environment variable (not the secret itself)"
                    .into(),
            ),
            None if self.grant == "client_credentials" => {
                return Err("oauth.client_secret_env is required for client_credentials".into())
            }
            _ => {}
        }
        if let Some(s) = &self.scope {
            if s.len() > 1024 || bad(s) {
                return Err("oauth.scope: at most 1024 characters, no control characters".into());
            }
        }
        if let Some(t) = &self.token_url {
            if !t.starts_with("https://") || t.len() > 512 || bad(t) || t.contains('#') {
                return Err("oauth.token_url must be an https URL".into());
            }
        }
        if self.grant == "client_credentials" && self.offline {
            return Err("oauth.offline only applies to authorization_code".into());
        }
        Ok(())
    }
}

pub const MAX_MCP_SERVERS: usize = 16;
const MCP_LAUNCHERS: [&str; 6] = ["npx", "uvx", "pipx", "bunx", "pnpm", "pnpx"];

pub fn valid_mcp_name(n: &str) -> bool {
    let b = n.as_bytes();
    (1..=32).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_' || *c == b'-')
}

/// Vrai si la valeur n'est que des références `${NOM}` bien formées, avec
/// au plus le préfixe `Bearer ` : aucun secret littéral ni `$${`.
pub fn only_secret_refs(v: &str) -> bool {
    let mut rest = v.strip_prefix("Bearer ").unwrap_or(v);
    if rest.is_empty() {
        return false;
    }
    while !rest.is_empty() {
        let Some(after) = rest.strip_prefix("${") else {
            return false;
        };
        let Some(end) = after.find('}') else {
            return false;
        };
        let b = &after.as_bytes()[..end];
        let ok = (1..=64).contains(&b.len())
            && (b[0].is_ascii_uppercase() || b[0] == b'_')
            && b.iter()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == b'_');
        if !ok {
            return false;
        }
        rest = &after[end + 1..];
    }
    true
}

/// Valide une entrée de `mcp_servers` ; l'erreur est le message affichable.
pub fn validate_mcp_server(
    name: &str,
    e: &McpServerEntry,
    allow_launchers: bool,
) -> Result<(), String> {
    if !valid_mcp_name(name) {
        return Err("MCP server name must match ^[a-z0-9][a-z0-9_-]{0,31}$".into());
    }
    match (&e.url, &e.command) {
        (Some(_), None) | (None, Some(_)) => {}
        _ => return Err("provide exactly one of url or command".into()),
    }
    if let Some(t) = e.timeout_s {
        if !(5..=600).contains(&t) {
            return Err("MCP timeout_s must be in 5..=600".into());
        }
    }
    for (key, l) in [("ask", &e.tools.ask), ("allow", &e.tools.allow)] {
        if l.len() > 256
            || !l
                .iter()
                .all(|t| valid_mcp_tool_pattern(&format!("s/{t}")) && t != "*")
        {
            return Err(format!("MCP tools.{key}: at most 256 names of tools"));
        }
    }
    if let Some(t) = e.tools.allow.iter().find(|t| e.tools.ask.contains(t)) {
        return Err(format!(
            "MCP tool {t} is both in tools.ask and in tools.allow"
        ));
    }
    if !e.network && e.url.is_some() {
        return Err("network: false is only for stdio servers (command)".into());
    }
    if !e.files.is_default() && e.url.is_some() {
        return Err("files is only for stdio servers (command)".into());
    }
    e.files.validate()?;
    // `${PERSONAL_TOKEN}` in a header: the token each person saves in *My connections*.
    let own_token = e.headers.values().any(|v| v.contains(PERSONAL_TOKEN_REF));
    let elsewhere = e
        .env
        .values()
        .chain(&e.args)
        .any(|v| v.contains(PERSONAL_TOKEN_REF));
    if elsewhere || (own_token && e.accounts.as_deref() != Some("personal")) {
        return Err(
            "${PERSONAL_TOKEN} is only for the headers of a server with accounts: personal".into(),
        );
    }
    match e.accounts.as_deref() {
        None | Some("shared") => {}
        Some("personal") => {
            let oauth = e.auth.as_deref() == Some("oauth");
            if e.url.is_none() || oauth == own_token {
                return Err(
                    "accounts: personal needs a url, and either auth: oauth or ${PERSONAL_TOKEN} in a header".into(),
                );
            }
            if e.oauth
                .as_ref()
                .is_some_and(|o| o.grant == "client_credentials")
            {
                return Err("accounts: personal needs a sign-in, not client_credentials".into());
            }
        }
        Some(_) => return Err("accounts is shared or personal".into()),
    }
    if let Some(url) = &e.url {
        if !url.starts_with("https://") {
            return Err("MCP url must use https".into());
        }
        if let Some(o) = &e.oauth {
            if e.auth.as_deref() != Some("oauth") {
                return Err("oauth settings need auth: oauth".into());
            }
            o.validate()?;
        }
        if e.auth.as_deref() == Some("oauth")
            && e.headers
                .keys()
                .any(|k| k.eq_ignore_ascii_case("authorization"))
        {
            return Err("auth: oauth cannot be combined with an Authorization header".into());
        }
        if !e.env.is_empty() || !e.args.is_empty() {
            return Err("env and args are only for stdio servers".into());
        }
        if e.headers.len() > 16 {
            return Err("MCP headers: at most 16".into());
        }
        if let Some(h) = e.headers.iter().find(|(_, v)| !only_secret_refs(v)) {
            return Err(format!(
                "MCP header {} must reference a secret as ${{NAME}}",
                h.0
            ));
        }
    }
    if e.command.is_some() && e.oauth.is_some() {
        return Err("MCP OAuth is only for HTTP servers (url)".into());
    }
    if let Some(cmd) = &e.command {
        if e.auth.as_deref() == Some("oauth") {
            return Err("MCP OAuth is only for HTTP servers (url)".into());
        }
        let path = Path::new(cmd);
        if !path.is_absolute() {
            return Err("MCP command must be an absolute path".into());
        }
        let base = path
            .file_name()
            .map(|b| b.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !allow_launchers
            && MCP_LAUNCHERS.contains(&base.as_str())
            && !neo_core::mcp_builtin::is_builtin_launch(cmd, &e.args)
        {
            return Err(format!(
                "MCP launcher {base} is refused (set mcp.allow_launchers)"
            ));
        }
        if !e.headers.is_empty() {
            return Err("headers are only for HTTP servers".into());
        }
        if !e.network && MCP_LAUNCHERS.contains(&base.as_str()) {
            return Err(format!(
                "network: false needs a program already installed: {base} downloads it at each start"
            ));
        }
        if e.args.len() > 32 || e.args.iter().any(|a| a.len() > 1024) {
            return Err("MCP args: at most 32 entries of 1024 bytes".into());
        }
        if e.env.len() > 32 {
            return Err("MCP env: at most 32 entries".into());
        }
    }
    Ok(())
}

/// What stands in a header for the token of the person the server is called for.
pub const PERSONAL_TOKEN_REF: &str = "${PERSONAL_TOKEN}";

/// Remplace chaque `${NOM}` par `lookup(NOM)` ; `$${` donne un `${` littéral.
pub fn resolve_refs(
    value: &str,
    lookup: impl Fn(&str) -> Option<String>,
) -> Result<String, String> {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(i) = rest.find("${") {
        if rest[..i].ends_with('$') {
            // `$${` : échappement, on garde `${` sans le `$` de tête.
            out.push_str(&rest[..i - 1]);
            out.push_str("${");
            rest = &rest[i + 2..];
            continue;
        }
        out.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        let end = after
            .find('}')
            .ok_or_else(|| "unterminated ${ reference".to_string())?;
        let name = &after[..end];
        let b = name.as_bytes();
        let ok = (1..=64).contains(&b.len())
            && (b[0].is_ascii_uppercase() || b[0] == b'_')
            && b.iter()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == b'_');
        if !ok {
            return Err("invalid secret name in a ${...} reference".into());
        }
        let v = lookup(name).ok_or_else(|| format!("environment variable {name} is not set"))?;
        out.push_str(&v);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub tools: ToolsSettings,
    pub approvals: ApprovalsSettings,
    pub web: WebSettings,
    /// Bureau isolé et ordinateur prêté (outil `computer`). Au plancher de l'outil `config`.
    pub computer: crate::config_web::ComputerSettings,
    /// Images : vision et génération. Au plancher de l'outil `config`.
    pub media: MediaSettings,
    /// Classement des modèles par capacité (Artificial Analysis). Au plancher de l'outil `config`.
    pub model_ranking: crate::config_web::ModelRankingSettings,
    pub delegation: DelegationSettings,
    /// Budgets par tour et par jour, globaux ou par profil. Au plancher de l'outil `config`.
    pub budget: crate::budget_config::BudgetSettings,
    /// Limites du Group Chat de hermex . Au plancher de l'outil `config`.
    pub rooms: crate::rooms_config::RoomsSettings,
    /// Mode Code : sessions liées à un dépôt GitHub. Au plancher de l'outil `config`.
    pub code: crate::code_config::CodeSettings,
    pub cron: CronSettings,
    /// API compatible OpenAI (`/v1`), fermée par défaut. Au plancher de l'outil `config`.
    pub api: crate::api_config::ApiSettings,
    /// Slack et Microsoft Teams, fermés par défaut. Au plancher de l'outil `config`.
    pub chat: crate::chat_config::ChatSettings,
    /// Recherche par le sens dans les documents, éteinte par défaut. Au plancher de l'outil `config`.
    pub semantic: crate::semantic_config::SemanticSettings,
    pub kanban: KanbanDispatchSettings,
    pub skills: SkillsSettings,
    /// Plugins : activation et installation, au plancher de l'outil `config`.
    pub plugins: crate::plugins_config::PluginsSettings,
    /// Webhooks sortants : déclarés par un humain, au plancher de l'outil `config`.
    pub webhooks: crate::service_config::WebhookSettings,
    pub profiles: ProfilesSettings,
    pub memory: MemorySettings,
    /// Compression du contexte (automatique avant chaque appel au modèle, et seuil).
    pub compression: neo_core::context::CompressionSettings,
    pub mcp: McpSettings,
    /// Harnais externes : sous l'uid du serveur (défaut) ou dans le démon `--engine`.
    pub engines: EnginesSettings,
    /// Serveurs MCP par nom ; une entrée invalide n'invalide pas le fichier
    /// (voir `mcp_server_errors`).
    pub mcp_servers: BTreeMap<String, McpServerEntry>,
    #[serde(skip_serializing_if = "LlmSettings::is_derived")]
    pub llm: LlmSettings,
    /// Providers supplémentaires par nom. `default` (issu de `llm:`) existe toujours.
    pub providers: BTreeMap<String, ProviderEntry>,
    /// Modèles nommés. `default` (issu de `llm:`) existe toujours.
    pub models: BTreeMap<String, ModelEntry>,
    /// Le provider par défaut, parmi `providers` : celui des modèles qui n'en nomment pas. Absent : le
    /// provider implicite tiré de `llm:` (ancienne forme, convertie au démarrage par
    /// [`crate::default_provider::migrate`]). Avec lui, `llm.base_url`, `llm.api_key_env` et `llm.model` sont
    /// recalculés (provider par défaut, modèle `default_model`) : le reste du code les lit sans le savoir.
    pub default_provider: Option<String>,
    /// Nom du modèle des nouvelles sessions. Absent : `llm.model` brut (comportement historique).
    pub default_model: Option<String>,
    /// Modèle de chaque usage (titres, résumés, sous-agents, cron, Kanban...), par alias déclaré.
    pub routing: RoutingSettings,
    /// Quand un modèle passe à ses `fallbacks`.
    pub fallback: FallbackConfig,
    pub auth: AuthSettings,
    /// Export OpenTelemetry (OTLP/HTTP, JSON) : un span par tour et par appel d'outil.
    pub telemetry: TelemetrySettings,
    /// Registres de paquets d'entreprise (Artifactory, Nexus…) pour les serveurs MCP et les outils.
    pub registries: RegistrySettings,
    /// Règles « sur événement, lancer une tâche planifiée » sans modèle (voir [`AutomationRule`]).
    pub automations: Vec<AutomationRule>,
    /// Déclenchements d'automatisations au plus par heure, toutes règles confondues (absent : 30).
    pub automations_per_hour: Option<u32>,
    /// Sauvegarde automatique vers un dépôt Git privé.
    pub backup: BackupSettings,
    /// Vérification des mises à jour et installation quand le serveur est inactif.
    pub update: UpdateSettings,
    pub server: ServerSettings,
    /// Coffre de secrets chiffré.
    pub vault: VaultSettings,
    /// Réglages de sécurité transversaux (masquage des secrets).
    pub security: SecuritySettings,
    /// Hooks d'événements déclarés par l'humain.
    pub hooks: crate::hooks_config::HooksSettings,
    /// Mode de déploiement : `personal` (défaut) ou `enterprise`.
    pub deployment: crate::deployment_config::DeploymentSettings,
    /// Ce que l'interface web montre par défaut.
    pub interface: crate::interface_config::InterfaceSettings,
    /// Point `/metrics` (Prometheus).
    pub metrics: crate::deployment_config::MetricsSettings,
    /// Journal d'audit.
    pub audit: crate::deployment_config::AuditSettings,
    /// Copies périodiques de la base SQLite.
    pub db_backup: crate::deployment_config::DbBackupSettings,
    /// Durée de conservation des conversations.
    pub retention: crate::deployment_config::RetentionSettings,
    /// Réglages propres au mode `enterprise`.
    pub enterprise: crate::deployment_config::EnterpriseSettings,
    /// Which data may go to which model.
    pub data_levels: crate::data_levels::DataLevels,
    /// La base : SQLite (défaut) ou PostgreSQL (`url_env`).
    pub database: crate::deployment_config::DatabaseSettings,
    /// Data directory; an empty/absent value means the home directory.
    pub data_dir: PathBuf,
}

impl Config {
    /// La politique d'approbation du serveur : `approvals.*` plus `tools.packages`.
    pub fn approval_policy(&self) -> neo_core::ApprovalPolicy {
        let mut p = self.approvals.policy();
        p.packages = self.tools.packages;
        p
    }

    /// Defaults for a given home (`data_dir` = home).
    pub fn default_for(home: &Path) -> Config {
        Config {
            data_dir: home.to_path_buf(),
            ..Config::default()
        }
    }

    /// Load `<home>/config.yaml`. Missing file gives defaults; missing fields
    /// get defaults. Non-loopback `server.listen` is rejected.
    pub fn load(home: &Path) -> Result<Config, ConfigError> {
        match fs::read_to_string(home.join(CONFIG_FILE)) {
            Ok(text) => Config::parse_text(&text, home),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Config::parse_text("", home),
            Err(e) => Err(e.into()),
        }
    }

    /// The config a `config.yaml` text gives (what [`Config::load`] reads): empty text gives the
    /// defaults, an empty `data_dir` becomes `home`, and the result is validated.
    pub(crate) fn parse_text(text: &str, home: &Path) -> Result<Config, ConfigError> {
        let mut cfg = if text.trim().is_empty() {
            Config::default()
        } else {
            serde_saphyr::from_str(text).map_err(|e| ConfigError::Parse(e.to_string()))?
        };
        if cfg.data_dir.as_os_str().is_empty() {
            cfg.data_dir = home.to_path_buf();
        }
        cfg.validate()?;
        cfg.sync_llm();
        Ok(cfg)
    }

    /// Avec `default_provider`, `llm` (provider et modèle historiques) reflète le provider par défaut et le
    /// modèle `default_model` : adresse, variable de clé et identifiant de modèle.
    fn sync_llm(&mut self) {
        self.llm.derived = self.default_provider_name().is_some();
        if let Some(p) = self
            .default_provider_name()
            .and_then(|n| self.providers.get(n))
        {
            if !p.base_url.is_empty() {
                self.llm.base_url = p.base_url.clone();
            }
            self.llm.api_key_env = p.api_key_env.clone();
        }
        if self.default_provider_name().is_some() {
            if let Some(m) = self
                .default_model
                .as_deref()
                .and_then(|d| self.models.get(d))
            {
                self.llm.model = m.model.clone();
            }
        }
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        if !self.server.listen.ip().is_loopback() {
            return Err(ConfigError::NonLoopbackListen(self.server.listen));
        }
        if self.server.restart_wait_s > 3600 || self.server.stop_wait_s > 3600 {
            return Err(ConfigError::Invalid(
                "server: restart_wait_s and stop_wait_s go from 0 to 3600".into(),
            ));
        }
        self.auth.validate()?;
        self.interface.validate()?;
        crate::deployment_config::validate_all(
            &self.deployment,
            &self.metrics,
            &self.audit,
            &self.db_backup,
            &self.retention,
            &self.enterprise,
            &self.database,
        )?;
        self.telemetry.validate()?;
        self.registries.validate()?;
        validate_automations(&self.automations)?;
        if self
            .automations_per_hour
            .is_some_and(|n| !(1..=10_000).contains(&n))
        {
            return Err(ConfigError::Invalid(
                "automations_per_hour: between 1 and 10000".into(),
            ));
        }
        self.backup.validate()?;
        self.update.validate()?;
        self.tools.validate()?;
        self.approvals.validate()?;
        self.web.validate()?;
        self.computer.validate()?;
        self.vault.validate()?;
        self.security.validate()?;
        self.hooks.validate()?;
        self.media.validate()?;
        self.model_ranking.validate()?;
        self.delegation.validate()?;
        self.code.validate()?;
        self.budget.validate()?;
        self.rooms.validate()?;
        self.cron.validate()?;
        self.api.validate()?;
        self.chat.validate()?;
        self.semantic.validate()?;
        self.kanban.validate()?;
        self.skills.validate()?;
        self.plugins.validate()?;
        self.webhooks.validate()?;
        self.memory.validate()?;
        self.compression.validate().map_err(ConfigError::Invalid)?;
        self.mcp.validate()?;
        self.engines.validate()?;
        if self.mcp_servers.len() > MAX_MCP_SERVERS {
            return Err(ConfigError::Invalid(format!(
                "at most {MAX_MCP_SERVERS} mcp_servers"
            )));
        }
        self.validate_models()
    }

    fn validate_models(&self) -> Result<(), ConfigError> {
        let bad = |m: String| Err(ConfigError::Invalid(m));
        if self.providers.len() > MAX_PROVIDERS {
            return bad(format!("at most {MAX_PROVIDERS} providers"));
        }
        if self.models.len() > MAX_MODELS {
            return bad(format!("at most {MAX_MODELS} models"));
        }
        for (name, p) in &self.providers {
            if !valid_ref_name(name) {
                return bad(format!("providers.{name}: invalid name"));
            }
            validate_provider(name, p)?;
        }
        let providers = self.effective_providers();
        for (name, m) in &self.models {
            if !valid_ref_name(name) {
                return bad(format!("models.{name}: invalid name"));
            }
            if m.model.trim().is_empty() {
                return bad(format!("models.{name}: model is empty"));
            }
            if !providers.contains_key(&m.provider) {
                return bad(format!("models.{name}: unknown provider {:?}", m.provider));
            }
            use neo_core::model_meta::{CONTEXT_WINDOW_RANGE, MAX_OUTPUT_RANGE};
            if m.context_window
                .is_some_and(|v| !CONTEXT_WINDOW_RANGE.contains(&v))
            {
                return bad(format!(
                    "models.{name}: context_window must be in {}..={}",
                    CONTEXT_WINDOW_RANGE.start(),
                    CONTEXT_WINDOW_RANGE.end()
                ));
            }
            if m.max_output_tokens
                .is_some_and(|v| !MAX_OUTPUT_RANGE.contains(&v))
            {
                return bad(format!(
                    "models.{name}: max_output_tokens must be in {}..={}",
                    MAX_OUTPUT_RANGE.start(),
                    MAX_OUTPUT_RANGE.end()
                ));
            }
            if let Some(levels) = &m.reasoning_levels {
                const WIRE: [&str; 6] = ["minimal", "low", "medium", "high", "xhigh", "max"];
                if levels.is_empty()
                    || levels.len() > WIRE.len()
                    || levels
                        .iter()
                        .any(|l| !WIRE.contains(&l.to_ascii_lowercase().as_str()))
                {
                    return bad(format!(
                        "models.{name}: reasoning_levels must list levels among minimal, low, medium, high, xhigh, max"
                    ));
                }
            }
            if let Some(t) = &m.fast_tier {
                if t.is_empty()
                    || t.len() > 32
                    || !t
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                {
                    return bad(format!(
                        "models.{name}: fast_tier must be a plain word (letters, digits, - and _)"
                    ));
                }
            }
            for (label, price) in [
                ("price_input", m.price_input),
                ("price_cache_read", m.price_cache_read),
                ("price_output", m.price_output),
            ] {
                if price
                    .is_some_and(|p| !p.is_finite() || !(0.0..=MAX_PRICE_PER_MILLION).contains(&p))
                {
                    return bad(format!(
                        "models.{name}: {label} must be between 0 and {MAX_PRICE_PER_MILLION} (USD per million tokens)"
                    ));
                }
            }
            if let Some(mods) = &m.input_modalities {
                if mods.is_empty()
                    || mods.len() > INPUT_MODALITIES.len()
                    || mods
                        .iter()
                        .any(|x| !INPUT_MODALITIES.contains(&x.to_ascii_lowercase().as_str()))
                {
                    return bad(format!(
                        "models.{name}: input_modalities must list modalities among text, image, audio, video, file"
                    ));
                }
            }
            if let (Some(c), Some(o)) = (m.context_window, m.max_output_tokens) {
                if o >= c {
                    return bad(format!(
                        "models.{name}: max_output_tokens must be below context_window"
                    ));
                }
            }
        }
        let known = self.effective_models();
        for (name, m) in &self.models {
            if let Some(l) = &m.label {
                if l.trim().is_empty() || l.chars().count() > 80 || l.chars().any(char::is_control)
                {
                    return bad(format!(
                        "models.{name}: label must be 1 to 80 characters, without control characters"
                    ));
                }
            }
            if m.fallbacks.len() > MAX_FALLBACKS {
                return bad(format!("models.{name}: at most {MAX_FALLBACKS} fallbacks"));
            }
            for (i, f) in m.fallbacks.iter().enumerate() {
                if !known.contains_key(f) {
                    return bad(format!("models.{name}: unknown fallback {f:?}"));
                }
                if f == name || m.fallbacks[..i].contains(f) {
                    return bad(format!("models.{name}: fallback {f:?} repeats a model"));
                }
            }
        }
        if let Some(n) = &self.default_provider {
            if n == LEGACY_NAME || !self.providers.contains_key(n) {
                return bad(format!(
                    "default_provider {n:?} is not a declared provider (name an entry of `providers`)"
                ));
            }
        }
        if let Some(d) = &self.default_model {
            if !self.effective_models().contains_key(d) {
                return bad(format!("default_model {d:?} is not a declared model"));
            }
        }
        if let Some(a) = &self.routing.auto {
            a.validate(&self.models, &known)?;
        }
        for (usage, alias) in self.routing.entries() {
            if !known.contains_key(alias) {
                return bad(format!(
                    "routing.{usage}: {alias:?} is not a declared model (name an alias of `models`)"
                ));
            }
        }
        // A model run by an external harness has its own loop: no fallback chain, no usage routed to it.
        for (usage, alias) in self.routing.entries() {
            if self.is_engine_model(alias) {
                return bad(format!(
                    "routing.{usage}: {alias:?} is run by an external harness (it serves conversations only)"
                ));
            }
        }
        for (name, m) in &self.models {
            let engine = self.is_engine_model(name);
            if engine && !m.fallbacks.is_empty() {
                return bad(format!(
                    "models.{name}: an external harness has no fallbacks"
                ));
            }
            if let Some(f) = m.fallbacks.iter().find(|f| self.is_engine_model(f)) {
                return bad(format!(
                    "models.{name}: fallback {f:?} is run by an external harness"
                ));
            }
        }
        for (name, m) in &self.models {
            if let Some(on) = &m.fallback_on {
                parse_fallback_on(&format!("models.{name}.fallback_on"), on)?;
            }
        }
        self.fallback.validate()
    }

    /// La matrice de capacités d'un modèle déclaré : ce que Neo peut en faire, avec la raison de chaque refus.
    /// `None` : alias inconnu.
    pub fn model_capabilities(&self, alias: &str) -> Option<Vec<Capability>> {
        let m = self.effective_models().get(alias)?.clone();
        let kind = self
            .effective_providers()
            .get(&m.provider)
            .map(|p| p.kind.clone())
            .unwrap_or_default();
        let engine = is_engine_kind(&kind);
        let harness = "run by an external harness, which keeps its own loop";
        let cap = |id: &'static str, ok: bool, why: &str| Capability {
            id,
            supported: ok,
            reason: (!ok).then(|| why.to_owned()),
        };
        let native = |id: &'static str, ok: bool, why: &str| {
            cap(id, !engine && ok, if engine { harness } else { why })
        };
        Some(vec![
            cap("chat", true, ""),
            native(
                "neo_tools",
                m.supports_tools != Some(false),
                "the model is declared without tool support",
            ),
            native("approvals", true, ""),
            native(
                "subagents",
                m.supports_tools != Some(false),
                "the model is declared without tool support",
            ),
            native("fallbacks", true, ""),
            native("routing", true, ""),
            native("background", true, ""),
            cap(
                "vision",
                !engine && m.supports_vision == Some(true),
                if engine {
                    harness
                } else {
                    "the model is not declared with supports_vision: true"
                },
            ),
            cap(
                "reasoning",
                if engine {
                    kind == PROVIDER_KIND_ENGINE_CLAUDE
                } else {
                    m.supports_reasoning == Some(true)
                },
                if engine {
                    "this harness does not report its reasoning"
                } else {
                    "the model is not declared with supports_reasoning: true"
                },
            ),
        ])
    }

    /// Refuse un usage sans conversation (tâche planifiée, Kanban, rôle auxiliaire) d'un modèle de harnais externe.
    pub fn require_background(&self, alias: &str) -> Result<(), String> {
        match self.model_capabilities(alias) {
            Some(c) if c.iter().any(|x| x.id == "background" && !x.supported) => Err(format!(
                "model {alias:?} is {} (it serves conversations only)",
                "run by an external harness"
            )),
            _ => Ok(()),
        }
    }

    /// Ce modèle est-il mené par un harnais externe (provider `engine-*`) ?
    pub fn is_engine_model(&self, alias: &str) -> bool {
        self.effective_models()
            .get(alias)
            .and_then(|m| {
                self.effective_providers()
                    .get(&m.provider)
                    .map(|p| is_engine_kind(&p.kind))
            })
            .unwrap_or(false)
    }

    /// Réglages de la chaîne de secours pour le routeur de modèles.
    pub fn fallback_settings(&self) -> neo_core::llm::FallbackSettings {
        let on = parse_fallback_on("fallback.on", &self.fallback.on).unwrap_or_default();
        let per_model = self
            .models
            .iter()
            .filter_map(|(n, m)| {
                let list = m.fallback_on.as_ref()?;
                Some((n.clone(), parse_fallback_on("fallback_on", list).ok()?))
            })
            .collect();
        neo_core::llm::FallbackSettings {
            on,
            per_model,
            cooldown: std::time::Duration::from_secs(self.fallback.cooldown_secs),
            max_switches: self.fallback.max_switches,
            cheapest_first: self.fallback.order == "cheapest",
        }
    }

    /// Ce que chaque modèle déclaré sait faire et coûte, pour choisir un secours : ce que la
    /// configuration dit, et les modèles que la table intégrée sait aveugles.
    pub fn model_caps(&self) -> BTreeMap<String, neo_core::llm::ModelCaps> {
        self.effective_models()
            .into_iter()
            .map(|(n, m)| {
                let vision = m
                    .supports_vision
                    .or_else(|| {
                        let l = m.input_modalities.as_ref()?;
                        Some(l.iter().any(|x| x == "image"))
                    })
                    .or_else(|| neo_core::model_meta::known_blind(&m.model).then_some(false));
                let price = m
                    .price_input
                    .zip(m.price_output)
                    .map(|(input, output)| input + output);
                let meta = neo_core::model_meta::resolve_meta(&m.model, &m.explicit_meta());
                (
                    n,
                    neo_core::llm::ModelCaps {
                        // Une fenêtre supposée n'est pas une raison d'écarter un modèle.
                        window: (meta.context_source != neo_core::model_meta::MetaSource::Default)
                            .then_some(meta.context_window),
                        vision,
                        tools: m.supports_tools,
                        price,
                    },
                )
            })
            .collect()
    }

    /// Fenêtre de contexte de chaque modèle déclaré (pour choisir un secours à plus grande fenêtre).
    pub fn model_windows(&self) -> BTreeMap<String, u64> {
        self.effective_models()
            .into_iter()
            .map(|(n, m)| {
                let w = neo_core::model_meta::resolve_meta(&m.model, &m.explicit_meta());
                (n, w.context_window)
            })
            .collect()
    }

    /// Providers effectifs : ceux déclarés, plus `default` : une copie du provider par défaut quand
    /// `default_provider` en nomme un, sinon celui tiré de `llm:` (sauf si l'utilisateur déclare lui-même
    /// `default`). `default` reste un nom valide pour les anciennes références ; l'interface le masque.
    pub fn effective_providers(&self) -> BTreeMap<String, ProviderEntry> {
        let mut out = self.providers.clone();
        if let Some(p) = self
            .default_provider
            .as_ref()
            .and_then(|n| self.providers.get(n))
        {
            out.entry(LEGACY_NAME.into()).or_insert_with(|| p.clone());
            return out;
        }
        out.entry(LEGACY_NAME.into())
            .or_insert_with(|| ProviderEntry {
                kind: PROVIDER_KIND_OPENAI.into(),
                base_url: self.llm.base_url.clone(),
                api_key_env: self.llm.api_key_env.clone(),
                ..ProviderEntry::default()
            });
        out
    }

    /// Le nom du provider par défaut quand il est déclaré (`default_provider`), `None` pour l'ancienne forme.
    pub fn default_provider_name(&self) -> Option<&str> {
        self.default_provider
            .as_deref()
            .filter(|n| self.providers.contains_key(*n))
    }

    /// Modèles effectifs : ceux déclarés, plus `default` tiré de `llm:`.
    pub fn effective_models(&self) -> BTreeMap<String, ModelEntry> {
        let mut out = self.models.clone();
        // `default` : l'ancien nom du modèle principal. Avec `default_provider`, c'est une copie de
        // `default_model` (les références anciennes continuent de marcher) ; sinon le modèle de `llm:`.
        let chosen = self
            .default_provider_name()
            .and(self.default_model.as_deref())
            .and_then(|d| self.models.get(d))
            .cloned();
        out.entry(LEGACY_NAME.into()).or_insert_with(|| {
            chosen.unwrap_or_else(|| ModelEntry {
                provider: LEGACY_NAME.into(),
                model: self.llm.model.clone(),
                ..ModelEntry::default()
            })
        });
        // `routing.auto` : l'alias virtuel que profils, sessions et agents peuvent nommer. Il ne sert
        // jamais d'appel de chat : le tour le remplace par le modèle du palier (voir `auto_model`).
        if let Some(a) = &self.routing.auto {
            if let Some(router) = out.get(&a.router).cloned() {
                out.entry(a.alias.clone()).or_insert(router);
            }
        }
        out
    }

    /// Le routage automatique, quand `name` en est l'alias virtuel.
    pub fn auto_routing_for(&self, name: &str) -> Option<&AutoRouting> {
        self.routing.auto.as_ref().filter(|a| a.alias == name)
    }

    /// Le modèle d'un usage hors tour (titre, résumé...) pour `name` : si c'est l'alias du routage
    /// automatique, le modèle de son palier de repli, sinon `name`.
    pub fn concrete_model<'a>(&'a self, name: &'a str) -> &'a str {
        match self.auto_routing_for(name) {
            Some(a) => a.model_of(&a.fallback_tier).unwrap_or(name),
            None => name,
        }
    }

    /// Prix en dollars par million de tokens du modèle désigné (nom déclaré ou
    /// identifiant brut) : ceux de `config.yaml` quand les deux sont posés, sinon le prix indicatif de la
    /// table intégrée, sinon `None`.
    pub fn model_price(&self, name: &str) -> Option<Price> {
        let models = self.effective_models();
        let entry = models
            .get(name)
            .or_else(|| models.values().find(|m| m.model == name));
        if let Some(e) = entry {
            let known = price_lookup(&e.model);
            let Some((input, output)) = e.price_input.zip(e.price_output) else {
                return known.map(|p| Price {
                    cache_read: e.price_cache_read.or(p.cache_read),
                    ..p
                });
            };
            // The published discount, on the price this account pays.
            let discount = known
                .filter(|p| p.input > 0.0)
                .and_then(|p| Some(p.cache_read? / p.input));
            return Some(Price {
                input,
                output,
                cache_read: e.price_cache_read.or(discount.map(|d| d * input)),
            });
        }
        price_lookup(name)
    }

    /// Métadonnées d'un modèle désigné comme une session le mémorise : un nom déclaré, ou
    /// l'identifiant brut d'une session ancienne. Config explicite > table intégrée > 128 000.
    pub fn model_meta(&self, name: &str) -> neo_core::model_meta::ModelMeta {
        let models = self.effective_models();
        let entry = models
            .get(name)
            .or_else(|| models.values().find(|m| m.model == name));
        match entry {
            Some(e) => neo_core::model_meta::resolve_meta(&e.model, &e.explicit_meta()),
            None => neo_core::model_meta::resolve_meta(name, &Default::default()),
        }
    }

    /// Choisit le modèle : `requested`, sinon `default_model`, sinon le modèle
    /// historique `llm.model` (nom brut, comme avant les modèles multiples).
    pub fn resolve_model(&self, requested: Option<&str>) -> Result<ResolvedModel, ConfigError> {
        let models = self.effective_models();
        let name = requested.or(self.default_model.as_deref());
        match name {
            Some(n) => match models.get(n) {
                Some(m) => Ok(ResolvedModel {
                    name: n.to_string(),
                    provider: m.provider.clone(),
                    model_id: m.model.clone(),
                }),
                None => Err(ConfigError::Invalid(format!("unknown model {n:?}"))),
            },
            None => Ok(ResolvedModel {
                name: self.llm.model.clone(),
                provider: LEGACY_NAME.into(),
                model_id: self.llm.model.clone(),
            }),
        }
    }

    /// Toutes les clés d'un provider, dans l'ordre : `api_key_env` puis `api_key_envs` (celles qui sont posées).
    pub fn provider_api_keys(&self, home: &Path, provider: &str) -> Vec<String> {
        let Some(p) = self.effective_providers().remove(provider) else {
            return Vec::new();
        };
        std::iter::once(&p.api_key_env)
            .chain(p.api_key_envs.iter())
            .filter(|n| !n.is_empty())
            .filter_map(|n| read_secret(home, n))
            .filter(|k| !k.trim().is_empty())
            .collect()
    }

    /// Clé d'API d'un provider effectif, lue via son `api_key_env`.
    pub fn provider_api_key(&self, home: &Path, provider: &str) -> Option<String> {
        let p = self.effective_providers().remove(provider)?;
        if p.api_key_env.is_empty() {
            return None;
        }
        read_secret(home, &p.api_key_env)
    }

    /// Le fournisseur de jetons d'un provider qui s'authentifie par OAuth (`oauth:`), `None` sinon.
    /// Les clients qui partagent point d'accès, client et portée partagent aussi le jeton en cache ; le
    /// secret du client est relu à chaque obtention (un secret enregistré s'applique sans redémarrage).
    pub fn provider_token_source(
        &self,
        home: &Path,
        provider: &str,
    ) -> Option<std::sync::Arc<dyn neo_core::llm::TokenSource>> {
        let o = self.effective_providers().remove(provider)?.oauth?;
        let (home, env) = (home.to_path_buf(), o.client_secret_env.clone());
        let grant = match o.grant.as_str() {
            "jwt_bearer" => neo_core::llm::Grant::JwtBearer,
            "google_metadata" => neo_core::llm::Grant::GoogleMetadata,
            "client_assertion" => neo_core::llm::Grant::ClientAssertion,
            "token_exchange" => neo_core::llm::Grant::TokenExchange,
            _ => neo_core::llm::Grant::ClientCredentials,
        };
        Some(std::sync::Arc::new(neo_core::llm::ClientCredentials::new(
            neo_core::llm::OAuthParams {
                grant,
                token_url: o.token_url,
                client_id: o.client_id,
                scope: o.scope.filter(|s| !s.is_empty()),
                audience: o.audience.filter(|s| !s.is_empty()),
                basic: o.auth_method != OAUTH_POST,
                assertion_file: o.assertion_file,
                subject_token_type: o.subject_token_type,
            },
            std::sync::Arc::new(move || {
                if env.is_empty() {
                    None
                } else {
                    read_secret(&home, &env)
                }
            }),
        )))
    }

    /// Le jeton « bearer » d'un provider : un jeton d'accès (OAuth) ou sa clé d'API ; `Ok(None)` s'il
    /// n'a ni l'un ni l'autre. Erreur : le jeton n'a pas pu être obtenu.
    pub async fn provider_bearer(
        &self,
        home: &Path,
        provider: &str,
    ) -> Result<Option<String>, neo_core::llm::TokenError> {
        match self.provider_token_source(home, provider) {
            Some(ts) => ts.token().await.map(Some),
            None => Ok(self.provider_api_key(home, provider)),
        }
    }

    /// En-têtes et paramètres de requête fixes d'un provider (`headers`, `query`), `${NAME}` développé
    /// depuis les secrets. `None` quand une variable manque : rien ne doit partir.
    pub fn provider_extras(&self, home: &Path, provider: &str) -> Option<ProviderExtras> {
        let p = self.effective_providers().remove(provider)?;
        let vars: neo_core::llm::VarSource = {
            let home = home.to_path_buf();
            std::sync::Arc::new(move |n: &str| read_secret(&home, n))
        };
        let expand = |m: &BTreeMap<String, String>| -> Option<Vec<(String, String)>> {
            m.iter()
                .map(|(k, v)| neo_core::llm::expand_vars(v, &*vars).map(|v| (k.clone(), v)))
                .collect()
        };
        Some(ProviderExtras {
            headers: expand(&p.headers)?,
            query: expand(&p.query)?,
        })
    }

    /// Ce provider a-t-il de quoi s'authentifier : aucune authentification déclarée, ou une clé / un
    /// secret de client présent ?
    pub fn provider_credentials_set(&self, home: &Path, provider: &str) -> bool {
        let Some(p) = self.effective_providers().remove(provider) else {
            return false;
        };
        match &p.oauth {
            // Flows without a stored secret (metadata server, projected token file) have nothing to check here.
            Some(o) if !matches!(o.grant.as_str(), "client_credentials" | "jwt_bearer") => true,
            Some(o) => {
                read_secret(home, &o.client_secret_env).is_some_and(|s| !s.trim().is_empty())
            }
            None => p.api_key_env.is_empty() || self.provider_api_key(home, provider).is_some(),
        }
    }

    /// Le lanceur de cette entrée est-il permis : `mcp.allow_launchers`, ou un `npx -y <paquet>@x.y.z` dont le paquet
    /// est dans `mcp.npm_packages`. (Les paquets que Neo connaît passent déjà dans [`validate_mcp_server`].)
    pub fn launcher_ok(&self, e: &McpServerEntry) -> bool {
        self.mcp.allow_launchers
            || e.command.as_deref().is_some_and(|c| {
                neo_core::mcp_builtin::npx_launch(c, &e.args)
                    .is_some_and(|(p, _)| self.mcp.npm_packages.iter().any(|x| x == p))
            })
    }

    /// Erreurs des entrées `mcp_servers` invalides, par nom, pour l'affichage.
    pub fn mcp_server_errors(&self) -> BTreeMap<String, String> {
        self.mcp_servers
            .iter()
            .filter_map(|(n, e)| {
                validate_mcp_server(n, e, self.launcher_ok(e))
                    .err()
                    .map(|m| (n.clone(), m))
            })
            .collect()
    }

    /// Atomically write `<home>/config.yaml` (temp file + rename). A missing home
    /// directory is created with mode 0700 on unix; an existing one is not
    /// modified.
    pub fn save_atomic(&self, home: &Path) -> Result<(), ConfigError> {
        self.validate()?;
        // Plain scalars only: long paths must not turn into `>-` folded blocks.
        let mut opts = serde_saphyr::SerializerOptions::default();
        opts.prefer_block_scalars = false;
        let yaml = serde_saphyr::to_string_with_options(self, opts)
            .map_err(|e| ConfigError::Parse(e.to_string()))?;
        crate::create_private_dir_all(home)?;
        // Holds the allowlist: private like `.env`, whatever the umask.
        let _guard = lock_writes();
        write_atomic_unlocked(
            &home.join(CONFIG_FILE),
            yaml.as_bytes(),
            Some(0o600),
            || Ok(()),
        )?;
        Ok(())
    }

    /// The environment of a credentialed command, secrets resolved now (`.env`, then the process
    /// environment). The error names the missing variable, never a value.
    pub fn cli_env(&self, home: &Path, name: &str) -> Result<BTreeMap<String, String>, String> {
        let entry = self
            .tools
            .credentials
            .get(name)
            .ok_or_else(|| format!("unknown command {name:?}"))?;
        Config::resolve_cli_env(home, &entry.env)
    }

    /// Resolves the `${NAME}` references of a command's `env` now (`.env` shared by every profile,
    /// then the process environment, then the vault). The error names the missing variable only.
    pub fn resolve_cli_env(
        home: &Path,
        env: &BTreeMap<String, String>,
    ) -> Result<BTreeMap<String, String>, String> {
        env.iter()
            .map(|(k, template)| {
                resolve_refs(template, |n| read_secret(home, n)).map(|v| (k.clone(), v))
            })
            .collect()
    }

    /// The LLM API key, read via `llm.api_key_env` (`.env` then process env).
    pub fn llm_api_key(&self, home: &Path) -> Option<String> {
        read_secret(home, &self.llm.api_key_env)
    }

    /// The search provider's API key, read via `web.search.api_key_env`
    /// (`.env` then process env); an empty value counts as none.
    pub fn web_search_key(&self, home: &Path) -> Option<String> {
        read_secret(home, &self.web.search.api_key_env).filter(|k| !k.trim().is_empty())
    }

    /// The providers of `web.search` that can serve now, in the order they are tried: the key of a
    /// keyed provider is there (variable named by `web.search.key_env` or the default one), the URL
    /// of `searxng` is set; `duckduckgo` needs nothing. A listed provider that cannot serve is
    /// skipped. Empty: `web_search` is not offered.
    pub fn web_search_backends(&self, home: &Path) -> Vec<SearchBackend> {
        let s = &self.web.search;
        s.chain()
            .into_iter()
            .filter_map(|p| {
                let (key, url) = match p {
                    "searxng" => {
                        let u = s.searxng.url.trim();
                        if u.is_empty() {
                            return None;
                        }
                        (None, Some(u.to_owned()))
                    }
                    "duckduckgo" => (None, None),
                    _ => {
                        let env = s.key_env_for(p);
                        let k = read_secret(home, env).filter(|k| !k.trim().is_empty())?;
                        (Some(k), None)
                    }
                };
                Some(SearchBackend {
                    provider: p.to_owned(),
                    key,
                    url,
                    allow_private: p == "searxng" && s.searxng.allow_private,
                })
            })
            .collect()
    }

    /// The xAI key of `x_search`, read via `web.x_search.api_key_env`; none: the tool is not offered.
    pub fn x_search_key(&self, home: &Path) -> Option<String> {
        read_secret(home, &self.web.x_search.api_key_env).filter(|k| !k.trim().is_empty())
    }
}

/// Write `bytes` to `path` via a temp file in the same directory, then rename.
/// `before_rename` is a test seam run after the temp file is written; if it
/// (or any step) fails, the target is untouched and the temp file is removed.
pub fn write_atomic_with(
    path: &Path,
    bytes: &[u8],
    before_rename: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let _guard = lock_writes();
    write_atomic_unlocked(path, bytes, None, before_rename)
}

/// The same, for a file that only its owner may read.
pub fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let _guard = lock_writes();
    write_atomic_unlocked(path, bytes, Some(0o600), || Ok(()))
}

/// Makes a rename in `dir` durable: without it, a machine that stops can bring the previous file back after the write
/// was acknowledged. A file system that cannot sync a directory is not an error.
pub(crate) fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        let dir = if dir.as_os_str().is_empty() {
            Path::new(".")
        } else {
            dir
        };
        match fs::File::open(dir)?.sync_all() {
            Err(e)
                if !matches!(
                    e.kind(),
                    io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
                ) =>
            {
                return Err(e)
            }
            _ => {}
        }
    }
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

/// Caller must hold the write lock.
pub(crate) fn write_atomic_unlocked(
    path: &Path,
    bytes: &[u8],
    mode: Option<u32>,
    before_rename: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?
        .to_string_lossy();
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".{name}.tmp.{}.{seq}", std::process::id()));
    let result = (|| {
        // create_new: O_EXCL, never reuses or follows a pre-existing file.
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        if let Some(m) = mode {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(m);
        }
        #[cfg(not(unix))]
        let _ = mode;
        let mut f = opts.open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        before_rename()?;
        fs::rename(&tmp, path)?;
        sync_dir(dir)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn parse_env_line(line: &str) -> Option<(&str, String)> {
    let t = line.trim();
    if t.is_empty() || t.starts_with('#') {
        return None;
    }
    let t = t.strip_prefix("export ").map(str::trim_start).unwrap_or(t);
    let (k, v) = t.split_once('=')?;
    let v = v.trim();
    let quoted = v.len() >= 2
        && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\'')));
    let unquoted = if quoted { &v[1..v.len() - 1] } else { v };
    Some((k.trim(), unquoted.to_string()))
}

/// Valeurs développées des `headers` / `query` d'un provider.
#[derive(Debug, Clone, Default)]
pub struct ProviderExtras {
    pub headers: Vec<(String, String)>,
    pub query: Vec<(String, String)>,
}

/// Read a secret by name: `<home>/.env` first, then the process environment, then
/// the encrypted vault registered for this home (see [`crate::secrets`]).
pub fn read_secret(home: &Path, key: &str) -> Option<String> {
    crate::secrets::resolve_secret(home, key)
}

/// `<home>/.env` first, then the process environment: the historical lookup, without the vault.
/// A `NEO_X` that is nowhere is looked for under its former name (`.env` files written before the
/// renaming, see [`crate::legacy`]).
pub fn read_env_secret(home: &Path, key: &str) -> Option<String> {
    lookup_env_secret(home, key).or_else(|| {
        crate::legacy::old_env_names(key)
            .iter()
            .find_map(|old| lookup_env_secret(home, old))
    })
}

fn lookup_env_secret(home: &Path, key: &str) -> Option<String> {
    if let Ok(text) = fs::read_to_string(home.join(ENV_FILE)) {
        // Last assignment wins, as in a shell.
        if let Some(v) = text
            .lines()
            .filter_map(parse_env_line)
            .filter(|(k, _)| *k == key)
            .map(|(_, v)| v)
            .next_back()
        {
            return Some(v);
        }
    }
    std::env::var(key).ok()
}

/// Set `key=value` in `<home>/.env`, preserving other keys and comments.
/// The file is created (and always rewritten) with mode 0600 on unix; a
/// missing home directory is created with mode 0700 (an existing one is not
/// modified).
pub fn write_secret(home: &Path, key: &str, value: &str) -> io::Result<()> {
    let bad = |m: &str| io::Error::new(io::ErrorKind::InvalidInput, m.to_string());
    if key.is_empty() || key.contains(['=', '\n', '\r', ' ', '#']) {
        return Err(bad("invalid secret key name"));
    }
    if value.contains(['\n', '\r']) {
        return Err(bad("secret value must be a single line"));
    }
    let rendered = if value.contains(|c: char| c.is_whitespace() || c == '#') {
        if value.contains('"') {
            return Err(bad("secret value with spaces cannot contain double quotes"));
        }
        format!("\"{value}\"")
    } else {
        value.to_string()
    };
    crate::create_private_dir_all(home)?;
    let _guard = lock_writes();
    let path = home.join(ENV_FILE);
    let existing = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    let new_line = format!("{key}={rendered}");
    let mut replaced = false;
    let mut out = String::new();
    for line in existing.lines() {
        if parse_env_line(line).is_some_and(|(k, _)| k == key) {
            if !replaced {
                out.push_str(&new_line);
                out.push('\n');
                replaced = true;
            }
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    if !replaced {
        out.push_str(&new_line);
        out.push('\n');
    }
    write_atomic_unlocked(&path, out.as_bytes(), Some(0o600), || Ok(()))
}

/// Mask a secret for display: `****` followed by its last four characters.
/// Secrets of four characters or fewer are fully masked (one `*` per char).
/// Counts `char`s, so multi-byte input never panics.
pub fn mask_secret(v: &str) -> String {
    let n = v.chars().count();
    if n <= 4 {
        "*".repeat(n)
    } else {
        let tail: String = v.chars().skip(n - 4).collect();
        format!("****{tail}")
    }
}

#[cfg(test)]
mod engine_limits_tests {
    #[test]
    fn a_share_of_the_slots_bounds_one_person() {
        let mut t = super::ToolsSettings::default();
        assert_eq!(t.turns_per_person(8), 0);
        t.max_turns_share = 50;
        assert_eq!((t.turns_per_person(8), t.turns_per_person(1)), (4, 1));
        assert_eq!(t.turns_within_share(2, 8), 2);
        t.max_turns_per_person = 6;
        assert_eq!(t.turns_per_person(8), 4);
    }

    use super::EngineLimits;

    #[test]
    fn defaults_and_bounds() {
        let d = EngineLimits::default();
        assert!(d.is_default());
        assert_eq!((d.memory(), d.niceness()), (256, 10));
        assert!(d.check().is_ok());
        let zero_nice = EngineLimits { nice: Some(0), ..d };
        assert_eq!(zero_nice.niceness(), 0);
        assert!(EngineLimits { memory_mb: 10, ..d }.check().is_err());
        assert!(EngineLimits {
            nice: Some(20),
            ..d
        }
        .check()
        .is_err());
        assert!(EngineLimits {
            timeout_secs: 5,
            ..d
        }
        .check()
        .is_err());
    }
}
