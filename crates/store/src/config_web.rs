//! Réglages web et médias : recherche web multi-fournisseurs, `web_extract`, `x_search`,
//! `vision_analyze` et `image_generate`.
//!
//! Tout ce module est AU PLANCHER de l'outil `config` (`web.*`, `media.*` : voir
//! `config_edit::floor_reason`) : où part une requête, quelle clé la signe et combien l'agent peut
//! dépenser ne se changent qu'à la main dans `config.yaml`. Aucune clé ici : seulement le NOM des
//! variables d'environnement. L'hôte de chaque fournisseur est FIXE dans le code ; la seule URL
//! libre est celle d'une instance SearXNG, réglage humain soumis à la politique SSRF de `web_fetch`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::config::ConfigError;

/// Fournisseurs que `web.search.provider` et `web.search.fallbacks` peuvent nommer.
pub const SEARCH_PROVIDERS: [&str; 5] = ["tavily", "brave", "exa", "searxng", "duckduckgo"];
/// Fournisseurs au plus dans la chaîne (le premier et ses replis).
pub const MAX_SEARCH_CHAIN: usize = 5;
/// Plus longue URL d'instance SearXNG.
pub const MAX_SEARXNG_URL_BYTES: usize = 256;

/// Variable de clé d'un fournisseur quand rien d'autre n'est réglé ; vide : pas de clé.
pub fn default_key_env(provider: &str) -> &'static str {
    match provider {
        "tavily" => "TAVILY_API_KEY",
        "brave" => "BRAVE_SEARCH_API_KEY",
        "exa" => "EXA_API_KEY",
        _ => "",
    }
}

fn env_name_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && !s.contains(['=', '\n', '\r', ' ', '#', '\0'])
}

/// Instance SearXNG : la seule URL libre de la recherche web, un réglage humain.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SearxngSettings {
    /// `https://searx.example.org` (http ou https, sans identifiants, ni requête, ni fragment).
    /// Vide : `searxng` n'est pas disponible. L'adresse est jugée par la politique SSRF de
    /// `web_fetch` à chaque requête (adresses publiques, ports 80 et 443, redirections rejugées).
    pub url: String,
    /// Autorise une instance sur un réseau PRIVÉ (bouclage, RFC 1918, CGNAT, ULA) et sur un port
    /// quelconque. Décision humaine : l'adresse des métadonnées (169.254.0.0/16, fe80::/10) reste
    /// refusée dans tous les cas. Défaut : non.
    pub allow_private: bool,
}

/// Recherche web : la chaîne ordonnée de fournisseurs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SearchSettings {
    /// Premier fournisseur essayé (voir [`SEARCH_PROVIDERS`]).
    pub provider: String,
    /// NOM de la variable d'environnement de la clé du fournisseur `tavily` (lue comme la clé du
    /// modèle : `.env`, puis l'environnement du processus).
    pub api_key_env: String,
    /// Fournisseurs essayés dans l'ordre quand le précédent échoue (clé refusée, limite de débit,
    /// panne, réponse illisible). Un fournisseur sans clé (ou `searxng` sans URL) est ignoré.
    pub fallbacks: Vec<String>,
    /// NOM de variable de clé par fournisseur, à la place de celui par défaut
    /// (`BRAVE_SEARCH_API_KEY`, `EXA_API_KEY`). Jamais une clé.
    pub key_env: BTreeMap<String, String>,
    pub searxng: SearxngSettings,
}

impl Default for SearchSettings {
    fn default() -> Self {
        Self {
            provider: "tavily".into(),
            api_key_env: "TAVILY_API_KEY".into(),
            fallbacks: Vec::new(),
            key_env: BTreeMap::new(),
            searxng: SearxngSettings::default(),
        }
    }
}

impl SearchSettings {
    /// La chaîne d'essai : le premier fournisseur puis ses replis.
    pub fn chain(&self) -> Vec<&str> {
        std::iter::once(self.provider.as_str())
            .chain(self.fallbacks.iter().map(String::as_str))
            .collect()
    }

    /// NOM de la variable de clé d'un fournisseur (vide : sans clé).
    pub fn key_env_for(&self, provider: &str) -> &str {
        if provider == "tavily" && !self.key_env.contains_key("tavily") {
            return &self.api_key_env;
        }
        self.key_env
            .get(provider)
            .map(String::as_str)
            .unwrap_or_else(|| default_key_env(provider))
    }
}

/// `web_extract` : texte lisible d'une ou plusieurs pages, par la politique de `web_fetch`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ExtractSettings {
    /// Offre l'outil `web_extract`. Désactivé par défaut (la liste d'outils ne change pas sans
    /// réglage).
    pub enabled: bool,
    /// Durée de vie, en secondes, du cache en mémoire d'une page déjà extraite (0 : pas de cache),
    /// 0..=3600.
    pub cache_ttl_s: u64,
    /// URL par appel, 1..=10.
    pub max_urls: usize,
    /// Caractères du texte gardés par page, 2000..=100000.
    pub max_chars: usize,
}

impl Default for ExtractSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            cache_ttl_s: 300,
            max_urls: 5,
            max_chars: 20_000,
        }
    }
}

/// `computer.desktop` : un bureau à part (Xvfb), dans l'isolement du démon d'outils.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DesktopSettings {
    /// Offre à l'outil `computer` un bureau isolé. Il faut Xvfb et des programmes sur la machine du démon.
    pub enabled: bool,
    /// Taille de l'écran, une de [`DESKTOP_SIZES`].
    pub size: String,
    /// Secondes sans action après lesquelles le bureau d'une conversation est fermé, 60..=7200.
    pub idle_s: u64,
}

/// Tailles d'écran du bureau isolé (les mêmes que `neo_tools::desktop::SIZES`).
pub const DESKTOP_SIZES: [&str; 4] = ["1280x800", "1024x768", "1280x1024", "1440x900"];

impl Default for DesktopSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            size: DESKTOP_SIZES[0].to_owned(),
            idle_s: 900,
        }
    }
}

/// `computer.share` : l'ordinateur qu'une personne prête elle-même, avec `neo computer share`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ShareSettings {
    /// Accepte les ordinateurs prêtés. Un ordinateur ne sert qu'aux conversations de la personne qui le prête.
    pub enabled: bool,
}

/// Outil `computer` : ce que l'agent peut voir et manipuler. Au plancher de l'outil `config`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ComputerSettings {
    pub desktop: DesktopSettings,
    pub share: ShareSettings,
}

impl ComputerSettings {
    pub fn validate(&self) -> Result<(), ConfigError> {
        let bad = |m: &str| Err(ConfigError::Invalid(m.to_owned()));
        if !DESKTOP_SIZES.contains(&self.desktop.size.as_str()) {
            return bad("computer.desktop.size must be 1280x800, 1024x768, 1280x1024 or 1440x900");
        }
        if !(60..=7200).contains(&self.desktop.idle_s) {
            return bad("computer.desktop.idle_s must be in 60..=7200");
        }
        Ok(())
    }
}

/// `browser` : un vrai navigateur (Chromium), dans l'isolement du démon d'outils.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BrowserSettings {
    /// Offre l'outil `browser`. Désactivé par défaut : il faut Chromium sur la machine du démon, et
    /// une unité qui lui laisse assez de mémoire (`deploy/neo-tools.service.d/browser.conf.example`).
    pub enabled: bool,
    /// Caractères du texte d'une page rendus par action, 2000..=40000.
    pub max_chars: usize,
    /// Secondes sans action après lesquelles le navigateur d'une conversation est fermé, 60..=3600.
    pub idle_s: u64,
}

impl Default for BrowserSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            max_chars: 20_000,
            idle_s: 600,
        }
    }
}

/// `x_search` : recherche X (Twitter) par l'API xAI. Offert seulement avec une clé.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct XSearchSettings {
    /// NOM de la variable d'environnement de la clé xAI.
    pub api_key_env: String,
    /// Modèle xAI qui répond (envoyé tel quel à `api.x.ai`).
    pub model: String,
    /// Délai de la requête, en secondes, 10..=300.
    pub timeout_s: u64,
}

impl Default for XSearchSettings {
    fn default() -> Self {
        Self {
            api_key_env: "XAI_API_KEY".into(),
            model: "grok-4.5".into(),
            timeout_s: 120,
        }
    }
}

/// Réglages web (le fichier seul les change : `config.set` jamais).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WebSettings {
    pub search: SearchSettings,
    pub extract: ExtractSettings,
    pub browser: BrowserSettings,
    pub x_search: XSearchSettings,
    /// Politique de sites, appliquée à web_fetch, web_extract, browser, web_search,
    /// vision_analyze et image_generate.
    pub policy: SitePolicySettings,
}

/// Domaines refusés / seuls permis. Listes vides : aucun effet. Réglage humain (plancher de `config`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SitePolicySettings {
    /// Domaines refusés, sous-domaines compris (`example.com`, `*.example.com` : même sens).
    /// Noms de domaine seulement (pas d'IP, de schéma, de port ni de chemin) ; 256 au plus.
    pub deny: Vec<String>,
    /// Si la liste n'est pas vide : SEULS ces domaines (sous-domaines compris) sont permis ; une IP
    /// littérale est alors refusée. `deny` l'emporte sur `allow`. 256 au plus.
    pub allow: Vec<String>,
}

impl SitePolicySettings {
    /// La politique normalisée (casse, point final, punycode) ; `Err` nomme la liste et le rang.
    pub fn build(&self) -> Result<neo_core::site_policy::SitePolicy, String> {
        neo_core::site_policy::SitePolicy::new(&self.deny, &self.allow)
    }
}

fn bad<T>(m: impl Into<String>) -> Result<T, ConfigError> {
    Err(ConfigError::Invalid(m.into()))
}

/// Une URL d'instance SearXNG : syntaxe seulement (le réseau est jugé à l'usage).
pub fn check_searxng_url(raw: &str) -> Result<(), String> {
    if raw.len() > MAX_SEARXNG_URL_BYTES {
        return Err(format!("at most {MAX_SEARXNG_URL_BYTES} bytes"));
    }
    if raw.chars().any(char::is_control) {
        return Err("control characters are not allowed".into());
    }
    let u = url::Url::parse(raw).map_err(|_| "not a valid URL".to_string())?;
    if !matches!(u.scheme(), "http" | "https") {
        return Err("only http and https are allowed".into());
    }
    if !u.username().is_empty() || u.password().is_some() {
        return Err("credentials in the URL are not allowed".into());
    }
    if u.host().is_none() {
        return Err("the URL has no host".into());
    }
    if u.query().is_some() || u.fragment().is_some() {
        return Err("no query string or fragment".into());
    }
    Ok(())
}

impl WebSettings {
    pub(crate) fn validate(&self) -> Result<(), ConfigError> {
        self.policy.build().map_err(ConfigError::Invalid)?;
        let s = &self.search;
        let chain = s.chain();
        if chain.len() > MAX_SEARCH_CHAIN {
            return bad(format!(
                "web.search: at most {MAX_SEARCH_CHAIN} providers (provider and fallbacks)"
            ));
        }
        for (i, p) in chain.iter().enumerate() {
            let field = if i == 0 {
                "web.search.provider"
            } else {
                "web.search.fallbacks"
            };
            if !SEARCH_PROVIDERS.contains(p) {
                return bad(format!(
                    "{field} must name providers among: {}",
                    SEARCH_PROVIDERS.join(", ")
                ));
            }
            if chain[..i].contains(p) {
                return bad(format!("{field}: {p:?} appears twice"));
            }
        }
        if !env_name_ok(&s.api_key_env) {
            return bad("web.search.api_key_env must be an environment variable name");
        }
        for (p, env) in &s.key_env {
            if !SEARCH_PROVIDERS.contains(&p.as_str()) {
                return bad(format!(
                    "web.search.key_env: unknown provider {p:?} (one of: {})",
                    SEARCH_PROVIDERS.join(", ")
                ));
            }
            if matches!(p.as_str(), "searxng" | "duckduckgo") {
                return bad(format!("web.search.key_env: {p} takes no key"));
            }
            if !env_name_ok(env) {
                return bad(format!(
                    "web.search.key_env.{p} must be an environment variable name"
                ));
            }
        }
        if !s.searxng.url.is_empty() {
            if let Err(m) = check_searxng_url(&s.searxng.url) {
                return bad(format!("web.search.searxng.url: {m}"));
            }
        }
        if chain.contains(&"searxng") && s.searxng.url.is_empty() {
            return bad("web.search: searxng is listed but web.search.searxng.url is empty");
        }
        if s.searxng.allow_private && s.searxng.url.is_empty() {
            return bad("web.search.searxng.allow_private needs web.search.searxng.url");
        }
        let e = &self.extract;
        if !(0..=3600).contains(&e.cache_ttl_s) {
            return bad("web.extract.cache_ttl_s must be in 0..=3600");
        }
        if !(1..=10).contains(&e.max_urls) {
            return bad("web.extract.max_urls must be in 1..=10");
        }
        if !(2_000..=100_000).contains(&e.max_chars) {
            return bad("web.extract.max_chars must be in 2000..=100000");
        }
        let b = &self.browser;
        if !(2_000..=40_000).contains(&b.max_chars) {
            return bad("web.browser.max_chars must be in 2000..=40000");
        }
        if !(60..=3600).contains(&b.idle_s) {
            return bad("web.browser.idle_s must be in 60..=3600");
        }
        let x = &self.x_search;
        if !env_name_ok(&x.api_key_env) {
            return bad("web.x_search.api_key_env must be an environment variable name");
        }
        if x.model.is_empty()
            || x.model.len() > 64
            || !x
                .model
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':' | b'/'))
        {
            return bad("web.x_search.model must be a model name (letters, digits and - _ . : /)");
        }
        if !(10..=300).contains(&x.timeout_s) {
            return bad("web.x_search.timeout_s must be in 10..=300");
        }
        Ok(())
    }
}

// ------------------------------------------------------------------ médias

/// `vision_analyze` : bornes de l'image et du délai. Le modèle vient de `routing.vision`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VisionSettings {
    /// Taille maximale d'une image, en octets, 65536..=20971520 (20 Mio).
    pub max_image_bytes: u64,
    /// Délai de l'appel au modèle, en secondes, 10..=300.
    pub timeout_s: u64,
}

impl Default for VisionSettings {
    fn default() -> Self {
        Self {
            max_image_bytes: 8 * 1024 * 1024,
            timeout_s: 90,
        }
    }
}

/// Façons de demander l'image à `/images/generations`.
pub const IMAGE_RESPONSE_FORMATS: [&str; 2] = ["b64_json", "default"];
/// Le protocole de la retouche d'image du Studio : `auto`, `images` (`/images/edits`), `chat` (`/chat/completions`).
pub const IMAGE_EDIT_APIS: [&str; 3] = ["auto", "images", "chat"];

/// `image_generate` : génération par un provider OpenAI-compatible déclaré. Le modèle vient de
/// `routing.image` (alias déclaré avec son provider) : jamais d'URL libre ici.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ImageSettings {
    /// Taille demandée (`LARGEURxHAUTEUR`, chacune 256..=2048).
    pub size: String,
    /// `b64_json` : l'image revient dans la réponse (convient à `dall-e-*` et à la plupart des
    /// serveurs compatibles). `default` : aucun `response_format` n'est envoyé (`gpt-image-*`).
    pub response_format: String,
    /// Retouche d'image du Studio (même modèle `routing.image`) : `images` (`POST /images/edits`, OpenAI
    /// `gpt-image-*`), `chat` (`POST /chat/completions` avec sortie image : OpenRouter, Gemini « Nano Banana »),
    /// `auto` : `images` pour les modèles d'OpenAI, `chat` pour les autres.
    pub edit_api: String,
    /// Images au plus par session, 1..=50.
    pub max_per_session: u32,
    /// Images au plus par heure pour tout le serveur, 1..=500.
    pub max_per_hour: u32,
    /// Octets au plus d'une image reçue, 65536..=10485760 (10 Mio).
    pub max_bytes: u64,
    /// Délai de la requête, en secondes, 30..=300.
    pub timeout_s: u64,
}

impl Default for ImageSettings {
    fn default() -> Self {
        Self {
            size: "1024x1024".into(),
            response_format: "b64_json".into(),
            edit_api: "auto".into(),
            max_per_session: 5,
            max_per_hour: 20,
            max_bytes: 10 * 1024 * 1024,
            timeout_s: 120,
        }
    }
}

/// `video_generate` : génération par un provider dont l'API `/videos` est asynchrone (soumission,
/// interrogation, téléchargement ; style OpenAI Sora). Le modèle vient de `routing.video`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VideoSettings {
    /// Taille demandée (`LARGEURxHAUTEUR`, chacune 256..=4096).
    pub size: String,
    /// Durée demandée en secondes, 1..=60.
    pub seconds: u32,
    /// Vidéos au plus par session, 1..=20.
    pub max_per_session: u32,
    /// Vidéos au plus par heure pour tout le serveur, 1..=100.
    pub max_per_hour: u32,
    /// Octets au plus d'une vidéo reçue, 65536..=10485760 (10 Mio : limite d'écriture du démon).
    pub max_bytes: u64,
    /// Délai total (soumission, attente, téléchargement), en secondes, 30..=1800.
    pub timeout_s: u64,
    /// Pause entre deux interrogations de l'état, en secondes, 1..=30.
    pub poll_s: u64,
}

impl Default for VideoSettings {
    fn default() -> Self {
        Self {
            size: "1280x720".into(),
            seconds: 4,
            max_per_session: 2,
            max_per_hour: 5,
            max_bytes: 10 * 1024 * 1024,
            timeout_s: 600,
            poll_s: 5,
        }
    }
}

/// `LARGEURxHAUTEUR`, chacune dans 256..=4096.
pub fn parse_video_size(s: &str) -> Option<(u32, u32)> {
    let (w, h) = s.split_once('x')?;
    let (w, h): (u32, u32) = (w.parse().ok()?, h.parse().ok()?);
    ((256..=4096).contains(&w) && (256..=4096).contains(&h)).then_some((w, h))
}

/// `media:` : images (vision et génération) et vidéos (génération).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MediaSettings {
    pub vision: VisionSettings,
    pub image: ImageSettings,
    pub video: VideoSettings,
    /// Fichiers que le Studio envoie et lit (images retouchées, extraits vidéo).
    pub studio: StudioMediaSettings,
}

/// `media.studio:` : la taille d'un fichier média que le Studio de la WebUI peut écrire dans l'espace de travail
/// (retouche d'image, extrait vidéo) et lire pour l'afficher. Envoi et lecture se font en flux : le serveur ne
/// garde pas le fichier en mémoire, le démon en tient un à la fois.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StudioMediaSettings {
    /// Mégaoctets au plus, 1..=1024 (200 par défaut).
    pub max_mb: u32,
    /// Services d'image auto-hébergés que le Studio peut appeler (détourage, agrandissement…), 6 au plus.
    pub services: Vec<StudioService>,
}

impl Default for StudioMediaSettings {
    fn default() -> Self {
        Self {
            max_mb: 200,
            services: Vec::new(),
        }
    }
}

/// Un service d'image HTTP, déclaré par l'administrateur (par exemple `rembg s` pour détourer, ou un serveur
/// Real-ESRGAN) : le Studio lui envoie l'image courante et pose l'image rendue. Aucune authentification : on le
/// place sur `localhost` ou un réseau de confiance. L'adresse n'est jamais celle d'un utilisateur ni de l'agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StudioService {
    /// Identifiant court (`a-z`, `0-9`, `-`, 24 caractères au plus), unique.
    pub id: String,
    /// Libellé du bouton (40 caractères au plus).
    pub label: String,
    /// Adresse `http://` ou `https://` (sans identifiants), ex. `http://127.0.0.1:7000/api/remove`.
    pub url: String,
    /// `multipart` (le fichier dans un champ de formulaire, comme `rembg`) ou `raw` (l'image en corps de requête).
    pub protocol: String,
    /// Nom du champ de formulaire du protocole `multipart`.
    pub field: String,
    /// Délai de l'appel en secondes, 10..=600.
    pub timeout_s: u64,
}

impl Default for StudioService {
    fn default() -> Self {
        Self {
            id: String::new(),
            label: String::new(),
            url: String::new(),
            protocol: "multipart".into(),
            field: "file".into(),
            timeout_s: 120,
        }
    }
}

pub const STUDIO_SERVICE_PROTOCOLS: [&str; 2] = ["multipart", "raw"];

impl StudioMediaSettings {
    /// La limite en octets.
    pub fn max_bytes(&self) -> u64 {
        u64::from(self.max_mb) * 1024 * 1024
    }
}

/// `LARGEURxHAUTEUR`, chacune dans 256..=2048.
pub fn parse_image_size(s: &str) -> Option<(u32, u32)> {
    let (w, h) = s.split_once('x')?;
    let (w, h): (u32, u32) = (w.parse().ok()?, h.parse().ok()?);
    ((256..=2048).contains(&w) && (256..=2048).contains(&h)).then_some((w, h))
}

impl MediaSettings {
    pub(crate) fn validate(&self) -> Result<(), ConfigError> {
        let v = &self.vision;
        if !(65_536..=20 * 1024 * 1024).contains(&v.max_image_bytes) {
            return bad("media.vision.max_image_bytes must be in 65536..=20971520");
        }
        if !(10..=300).contains(&v.timeout_s) {
            return bad("media.vision.timeout_s must be in 10..=300");
        }
        let i = &self.image;
        if parse_image_size(&i.size).is_none() {
            return bad("media.image.size must be WIDTHxHEIGHT, each in 256..=2048");
        }
        if !IMAGE_RESPONSE_FORMATS.contains(&i.response_format.as_str()) {
            return bad(format!(
                "media.image.response_format must be one of: {}",
                IMAGE_RESPONSE_FORMATS.join(", ")
            ));
        }
        if !IMAGE_EDIT_APIS.contains(&i.edit_api.as_str()) {
            return bad(format!(
                "media.image.edit_api must be one of: {}",
                IMAGE_EDIT_APIS.join(", ")
            ));
        }
        if !(1..=50).contains(&i.max_per_session) {
            return bad("media.image.max_per_session must be in 1..=50");
        }
        if !(1..=500).contains(&i.max_per_hour) {
            return bad("media.image.max_per_hour must be in 1..=500");
        }
        if !(65_536..=10 * 1024 * 1024).contains(&i.max_bytes) {
            return bad("media.image.max_bytes must be in 65536..=10485760");
        }
        if !(30..=300).contains(&i.timeout_s) {
            return bad("media.image.timeout_s must be in 30..=300");
        }
        let v = &self.video;
        if parse_video_size(&v.size).is_none() {
            return bad("media.video.size must be WIDTHxHEIGHT, each in 256..=4096");
        }
        if !(1..=60).contains(&v.seconds) {
            return bad("media.video.seconds must be in 1..=60");
        }
        if !(1..=20).contains(&v.max_per_session) {
            return bad("media.video.max_per_session must be in 1..=20");
        }
        if !(1..=100).contains(&v.max_per_hour) {
            return bad("media.video.max_per_hour must be in 1..=100");
        }
        if !(65_536..=10 * 1024 * 1024).contains(&v.max_bytes) {
            return bad("media.video.max_bytes must be in 65536..=10485760");
        }
        if !(30..=1800).contains(&v.timeout_s) {
            return bad("media.video.timeout_s must be in 30..=1800");
        }
        if !(1..=30).contains(&v.poll_s) {
            return bad("media.video.poll_s must be in 1..=30");
        }
        if !(1..=1024).contains(&self.studio.max_mb) {
            return bad("media.studio.max_mb must be in 1..=1024");
        }
        if self.studio.services.len() > 6 {
            return bad("media.studio.services holds at most 6 services");
        }
        let mut seen = std::collections::BTreeSet::new();
        for (i, sv) in self.studio.services.iter().enumerate() {
            let at = format!("media.studio.services[{i}]");
            if sv.id.is_empty()
                || sv.id.len() > 24
                || !sv
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            {
                return bad(format!(
                    "{at}.id must be 1..=24 characters of a-z, 0-9 and -"
                ));
            }
            if !seen.insert(sv.id.clone()) {
                return bad(format!("{at}.id `{}` is used twice", sv.id));
            }
            if sv.label.trim().is_empty() || sv.label.chars().count() > 40 {
                return bad(format!("{at}.label must be 1..=40 characters"));
            }
            let rest = sv
                .url
                .strip_prefix("http://")
                .or_else(|| sv.url.strip_prefix("https://"));
            let host = rest.map(|r| r.split(['/', '?', '#']).next().unwrap_or(""));
            if host.is_none_or(|h| h.is_empty() || h.contains('@'))
                || sv.url.len() > 500
                || sv.url.chars().any(|c| c.is_control() || c.is_whitespace())
            {
                return bad(format!(
                    "{at}.url must be an http:// or https:// address without credentials"
                ));
            }
            if !STUDIO_SERVICE_PROTOCOLS.contains(&sv.protocol.as_str()) {
                return bad(format!(
                    "{at}.protocol must be one of: {}",
                    STUDIO_SERVICE_PROTOCOLS.join(", ")
                ));
            }
            if sv.field.is_empty()
                || sv.field.len() > 40
                || !sv
                    .field
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                return bad(format!("{at}.field must be 1..=40 letters, digits, _ or -"));
            }
            if !(10..=600).contains(&sv.timeout_s) {
                return bad(format!("{at}.timeout_s must be in 10..=600"));
            }
        }
        Ok(())
    }
}

/// Un fournisseur de recherche prêt à servir : sa clé (ou son URL) est là. Le `Debug` n'imprime
/// jamais la clé.
#[derive(Clone, PartialEq, Eq)]
pub struct SearchBackend {
    pub provider: String,
    pub key: Option<String>,
    pub url: Option<String>,
    pub allow_private: bool,
}

impl std::fmt::Debug for SearchBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SearchBackend")
            .field("provider", &self.provider)
            .field("key", &self.key.as_ref().map(|_| "<redacted>"))
            .field("url", &self.url)
            .field("allow_private", &self.allow_private)
            .finish()
    }
}

/// `model_ranking:` : le classement des modèles par capacité (tri des listes), d'après l'indice d'intelligence
/// d'Artificial Analysis. Sans clé, le serveur n'appelle personne et se rabat sur la table intégrée.
/// Au plancher de l'outil `config` : la variable désigne un secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModelRankingSettings {
    /// Nom du secret (coffre ou `.env`) qui contient la clé d'API d'Artificial Analysis (vide : jamais d'appel).
    pub api_key_env: String,
    /// Heures entre deux relectures du classement, 1..=168 (le palier gratuit : 100 requêtes par jour).
    pub refresh_hours: u32,
}

impl Default for ModelRankingSettings {
    fn default() -> Self {
        Self {
            api_key_env: "ARTIFICIAL_ANALYSIS_API_KEY".into(),
            refresh_hours: 24,
        }
    }
}

impl ModelRankingSettings {
    pub(crate) fn validate(&self) -> Result<(), ConfigError> {
        if !self.api_key_env.is_empty()
            && !crate::service_config::valid_env_var_name(&self.api_key_env)
        {
            return bad("model_ranking.api_key_env must be an environment variable name");
        }
        if !(1..=168).contains(&self.refresh_hours) {
            return bad("model_ranking.refresh_hours must be in 1..=168");
        }
        Ok(())
    }
}
