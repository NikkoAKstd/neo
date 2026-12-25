//! `GET /api/model/catalog?provider=` et `POST /api/model/declare` : choisir un modèle dans la liste
//! que le provider publie, puis le déclarer dans `config.yaml`.
//!
//! Le catalogue est lu CHEZ UN PROVIDER DÉCLARÉ (jamais une URL fournie par l'appelant) avec la clé
//! que le serveur détient pour lui : la clé ne part que vers l'adresse déjà configurée, sans
//! redirection, avec un délai et une taille bornés. Les formes de réponse varient : OpenRouter donne
//! contexte, prix et modalités ; NVIDIA NIM, Groq, vLLM… donnent l'identifiant et parfois la fenêtre ;
//! tout champ absent reste absent (jamais deviné), sauf la fenêtre que la table intégrée connaît.
//!
//! `declare` ne crée que des entrées de `models` rattachées à un provider déjà déclaré : aucun
//! provider, aucune URL, aucune clé ne se crée ici. La config étant lue au démarrage, la réponse dit
//! `restart_required`. L'ancien fichier est conservé en `config.yaml.bak` (la réécriture perd les
//! commentaires).

use std::path::Path;
use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, Request, StatusCode, Uri};
use axum::response::Response;
use neo_store::config::{Config, ModelEntry, INPUT_MODALITIES};
use serde_json::{json, Map, Value};

use super::settings::{authed, body_object, done};
use super::{Params, RestError};
use crate::app::AppState;

const TIMEOUT: Duration = Duration::from_secs(15);
/// Taille maximale d'un catalogue lu (les plus gros, OpenRouter, font ~1 Mio).
const MAX_CATALOG_BYTES: usize = 8 * 1024 * 1024;
/// Nombre maximal d'entrées renvoyées à l'app.
const MAX_ENTRIES: usize = 3000;

fn home(app: &AppState) -> &Path {
    app.db_path.parent().unwrap_or_else(|| Path::new("."))
}

/// Un modèle du catalogue d'un provider, tel que l'app l'affiche.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct CatalogModel {
    pub id: String,
    pub name: Option<String>,
    pub context_window: Option<u64>,
    pub max_output_tokens: Option<u64>,
    /// Dollars par million de tokens.
    pub price_input: Option<f64>,
    pub price_cache_read: Option<f64>,
    pub price_output: Option<f64>,
    pub input_modalities: Vec<String>,
    pub output_modalities: Vec<String>,
    pub supports_tools: Option<bool>,
    pub supports_reasoning: Option<bool>,
}

fn num(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn whole(v: Option<&Value>) -> Option<u64> {
    num(v)
        .filter(|n| n.is_finite() && *n >= 1.0 && *n <= 1e9)
        .map(|n| n as u64)
}

fn words(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(|s| s.to_ascii_lowercase())
                .collect()
        })
        .unwrap_or_default()
}

/// « text+image->text » (champ `modality` d'OpenRouter) : entrées, sorties.
fn parse_modality(s: &str) -> (Vec<String>, Vec<String>) {
    let (i, o) = s.split_once("->").unwrap_or((s, "text"));
    let split = |x: &str| {
        x.split(['+', ',', ' '])
            .filter(|w| !w.is_empty())
            .map(|w| w.to_ascii_lowercase())
            .collect()
    };
    (split(i), split(o))
}

/// Normalise la réponse d'un `GET {base_url}/models` (forme OpenAI, enrichie ou non).
pub(crate) fn normalize_catalog(doc: &Value) -> Vec<CatalogModel> {
    let list = doc
        .get("data")
        .or_else(|| doc.get("models"))
        .and_then(Value::as_array)
        .or_else(|| doc.as_array());
    let Some(list) = list else { return Vec::new() };
    let mut out: Vec<CatalogModel> = list
        .iter()
        .filter_map(|m| {
            let id = m.get("id").or_else(|| m.get("name"))?.as_str()?.trim();
            if id.is_empty() || id.len() > 200 {
                return None;
            }
            let top = m.get("top_provider");
            let pricing = m.get("pricing");
            let arch = m.get("architecture");
            // OpenRouter : prix par token (chaînes) ; Together et d'autres : `input` / `output` déjà
            // par million.
            let price_cache_read = pricing
                .and_then(|p| num(p.get("input_cache_read")))
                .map(|x| x * 1e6);
            let (price_input, price_output) = match pricing {
                Some(p) if p.get("prompt").is_some() || p.get("completion").is_some() => (
                    num(p.get("prompt")).map(|x| x * 1e6),
                    num(p.get("completion")).map(|x| x * 1e6),
                ),
                Some(p) => (num(p.get("input")), num(p.get("output"))),
                None => (None, None),
            };
            let clean = |p: Option<f64>| {
                p.filter(|x| x.is_finite() && *x >= 0.0)
                    // 6 décimales : « 0.15 », pas « 0.15000000000000002 ».
                    .map(|x| (x * 1e6).round() / 1e6)
            };
            let (mut inputs, mut outputs) = arch
                .map(|a| {
                    (
                        words(a.get("input_modalities")),
                        words(a.get("output_modalities")),
                    )
                })
                .unwrap_or_default();
            if inputs.is_empty() {
                if let Some(s) = arch.and_then(|a| a.get("modality")).and_then(Value::as_str) {
                    (inputs, outputs) = parse_modality(s);
                }
            }
            let params = words(m.get("supported_parameters"));
            let has_params = m.get("supported_parameters").is_some();
            Some(CatalogModel {
                id: id.to_owned(),
                name: m
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|n| *n != id && !n.is_empty())
                    .map(str::to_owned),
                context_window: whole(m.get("context_length"))
                    .or_else(|| whole(top.and_then(|t| t.get("context_length"))))
                    .or_else(|| whole(m.get("context_window")))
                    .or_else(|| whole(m.get("max_model_len"))),
                max_output_tokens: whole(top.and_then(|t| t.get("max_completion_tokens")))
                    .or_else(|| whole(m.get("max_completion_tokens")))
                    .or_else(|| whole(m.get("max_output_tokens"))),
                price_input: clean(price_input),
                price_cache_read: clean(price_cache_read),
                price_output: clean(price_output),
                input_modalities: inputs,
                output_modalities: outputs,
                supports_tools: has_params.then(|| params.iter().any(|p| p == "tools")),
                supports_reasoning: has_params.then(|| {
                    params.iter().any(|p| {
                        p == "reasoning" || p == "include_reasoning" || p == "reasoning_effort"
                    })
                }),
            })
        })
        .collect();
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out.dedup_by(|a, b| a.id == b.id);
    out
}

/// L'usage que l'app affiche : de quoi le modèle est capable, d'après ses modalités et son nom.
fn usage_of(m: &CatalogModel) -> &'static str {
    let id = m.id.to_ascii_lowercase();
    if id.contains("embed") || m.output_modalities.iter().any(|o| o == "embeddings") {
        "embedding"
    } else if m.output_modalities.iter().any(|o| o == "image") {
        "image"
    } else if m
        .output_modalities
        .iter()
        .any(|o| o == "audio" || o == "speech" || o == "transcription")
        || id.contains("whisper")
        || id.contains("tts")
    {
        "audio"
    } else if m.output_modalities.iter().any(|o| o == "decisions") {
        "decisions"
    } else if m.output_modalities.iter().any(|o| o == "video") {
        "video"
    } else if m.output_modalities.iter().any(|o| o == "rerank") {
        "rerank"
    } else if m.input_modalities.iter().any(|i| i != "text") {
        "multimodal"
    } else if id.contains("rerank") || id.contains("guard") || id.contains("moderation") {
        "other"
    } else {
        "chat"
    }
}

fn row(m: &CatalogModel, declared: bool) -> Value {
    // La table intégrée complète la fenêtre quand le provider ne la donne pas.
    let table = neo_core::model_meta::resolve_meta(&m.id, &Default::default());
    let (context, source) = match m.context_window {
        Some(c) => (Some(c), "catalog"),
        None if table.context_source == neo_core::model_meta::MetaSource::Table => {
            (Some(table.context_window), "table")
        }
        None => (None, "unknown"),
    };
    let vision =
        (!m.input_modalities.is_empty()).then(|| m.input_modalities.iter().any(|i| i == "image"));
    json!({
        "id": m.id,
        "name": m.name,
        "usage": usage_of(m),
        "context_window": context,
        "context_source": source,
        "max_output_tokens": m.max_output_tokens,
        "price_input": m.price_input,
        "price_cache_read": m.price_cache_read,
        "price_output": m.price_output,
        "input_modalities": m.input_modalities,
        "output_modalities": m.output_modalities,
        "supports_vision": vision,
        "supports_tools": m.supports_tools,
        "supports_reasoning": m.supports_reasoning,
        "declared": declared,
    })
}

/// Lit le corps d'une réponse en s'arrêtant au plafond.
async fn read_limited(mut resp: reqwest::Response) -> Result<Vec<u8>, RestError> {
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|_| unreachable_provider())? {
        if body.len() + chunk.len() > MAX_CATALOG_BYTES {
            return Err(RestError::Detail(
                StatusCode::BAD_GATEWAY,
                "the provider's catalog is too large".into(),
            ));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn unreachable_provider() -> RestError {
    RestError::Detail(
        StatusCode::BAD_GATEWAY,
        "the provider's model list could not be read".into(),
    )
}

/// Lit `<base_url>/models` chez un provider déclaré de `config` (jeton OAuth ou clé, en-têtes fixes).
/// Rend son `kind` et le document JSON.
///
/// `all_modalities` : demande aussi les modèles qui ne produisent pas de texte (chez OpenRouter, la liste
/// par défaut ne contient que les modèles de chat : les routeurs de décision comme Jev n'y sont pas).
pub(crate) async fn fetch_models_doc(
    config: &Config,
    home: &Path,
    slug: &str,
    all_modalities: bool,
) -> Result<(String, Value), RestError> {
    let providers = config.effective_providers();
    let Some(provider) = providers.get(slug) else {
        return Err(RestError::bad_request("unknown provider"));
    };
    let needs_credentials = !provider.api_key_env.is_empty() || provider.oauth.is_some();
    // An API key, or an access token from the identity provider (client credentials). A token that cannot
    // be had is told as such, never with the identity provider's answer.
    let key = if needs_credentials {
        config
            .provider_bearer(home, slug)
            .await
            .map_err(|_| {
                RestError::bad_request(
                    "the access token of this provider cannot be obtained (check its oauth settings and client secret)",
                )
            })?
    } else {
        None
    };
    if needs_credentials && key.is_none() {
        return Err(RestError::bad_request(
            "no API key is set for this provider (see the keys in the settings)",
        ));
    }
    if provider.kind == neo_store::config::PROVIDER_KIND_ANTHROPIC_VERTEX
        || neo_store::config::is_engine_kind(&provider.kind)
    {
        return Err(RestError::bad_request(
            "this provider has no model list: declare the model ids by hand",
        ));
    }
    let extras = config.provider_extras(home, slug).ok_or_else(|| {
        RestError::bad_request("a variable used by this provider's headers or query is not set")
    })?;
    let url = format!("{}/models", provider.base_url.trim_end_matches('/'));
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(TIMEOUT)
        .user_agent(concat!("neo/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| RestError::internal())?;
    let mut req = client
        .get(url)
        .query(&extras.query)
        .header("accept", "application/json");
    // Seul OpenRouter connaît ce paramètre (et cache sans lui les modèles qui ne sortent pas de texte) :
    // un autre provider ne le reçoit jamais.
    if all_modalities && provider.base_url.contains("openrouter.ai") {
        req = req.query(&[("output_modalities", "all")]);
    }
    for (k, v) in &extras.headers {
        req = req.header(k, v);
    }
    if let Some(k) = key {
        req = req.bearer_auth(k);
    }
    let resp = req.send().await.map_err(|_| unreachable_provider())?;
    if !resp.status().is_success() {
        // Jamais le corps : il peut citer la clé ou une URL interne.
        return Err(RestError::Detail(
            StatusCode::BAD_GATEWAY,
            format!("the provider answered {}", resp.status().as_u16()),
        ));
    }
    let body = read_limited(resp).await?;
    let doc: Value = serde_json::from_slice(&body).map_err(|_| unreachable_provider())?;
    Ok((provider.kind.clone(), doc))
}

/// `GET /api/model/catalog?provider=<slug>` : la liste publiée par le provider, normalisée.
pub(super) async fn catalog(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(catalog_inner(&app, uri.query()).await)
}

/// Les identifiants proposés pour un provider sans liste publiée (harnais, Vertex) : de quoi remplir la
/// saisie manuelle d'un clic. Identifiant, nom affiché.
pub(crate) fn manual_suggestions(kind: &str) -> &'static [(&'static str, &'static str)] {
    match kind {
        // Les alias de `claude --model` : toujours la dernière version de chaque famille.
        neo_store::config::PROVIDER_KIND_ENGINE_CLAUDE => &[
            ("sonnet", "Claude Sonnet (dernière version)"),
            ("opus", "Claude Opus (dernière version)"),
            ("haiku", "Claude Haiku (dernière version)"),
        ],
        _ => &[],
    }
}

/// Un provider qui ne publie pas de liste de modèles : l'identifiant se saisit à la main.
fn is_manual_kind(kind: &str) -> bool {
    kind == neo_store::config::PROVIDER_KIND_ANTHROPIC_VERTEX
        || neo_store::config::is_engine_kind(kind)
}

/// Le catalogue d'un provider sans liste : quelques suggestions, et `manual` pour que l'app propose la saisie.
fn manual_catalog(slug: &str, kind: &str, declared: &std::collections::BTreeSet<String>) -> Value {
    let engine = neo_store::config::is_engine_kind(kind);
    let models: Vec<Value> = manual_suggestions(kind)
        .iter()
        .map(|(id, name)| {
            let m = CatalogModel {
                id: (*id).to_owned(),
                name: Some((*name).to_owned()),
                // Un modèle de harnais ne prend pas les outils de Neo (sa propre boucle d'outils).
                supports_tools: engine.then_some(false),
                supports_reasoning: (kind == neo_store::config::PROVIDER_KIND_ENGINE_CLAUDE)
                    .then_some(true),
                ..CatalogModel::default()
            };
            row(&m, declared.contains(*id))
        })
        .collect();
    json!({
        "provider": slug,
        "kind": kind,
        "format": if engine { "harness" } else { "messages" },
        "manual": true,
        "total": models.len(),
        "truncated": false,
        "models": models,
    })
}

async fn catalog_inner(app: &AppState, query: Option<&str>) -> Result<Value, RestError> {
    let qp = Params::parse(query)?;
    let slug = qp.get("provider").unwrap_or_default().to_owned();
    let config = app.models.config();
    let declared: std::collections::BTreeSet<String> = config
        .effective_models()
        .values()
        .filter(|m| m.provider == slug)
        .map(|m| m.model.clone())
        .collect();
    if let Some(p) = config.effective_providers().get(&slug) {
        if is_manual_kind(&p.kind) {
            return Ok(manual_catalog(&slug, &p.kind, &declared));
        }
    }
    let output = qp.get("output").unwrap_or_default();
    if !output.is_empty() && !SPECIAL_OUTPUTS.contains(&output) {
        return Err(RestError::bad_request("unknown output kind"));
    }
    let all = qp.get("all") == Some("1");
    let (kind, doc) =
        fetch_models_doc(&config, home(app), &slug, all || !output.is_empty()).await?;
    if !output.is_empty() {
        return Ok(output_catalog(&slug, &kind, output, &doc, &config));
    }
    let listed = normalize_catalog(&doc);
    let total = listed.len();
    let models: Vec<Value> = listed
        .iter()
        .take(MAX_ENTRIES)
        .map(|m| row(m, declared.contains(&m.id)))
        .collect();
    Ok(json!({
        "provider": slug,
        "kind": kind,
        "format": "chat/completions",
        "manual": false,
        "total": total,
        "truncated": total > MAX_ENTRIES,
        "models": models,
    }))
}

/// Les sorties que le catalogue par défaut d'OpenRouter cache (il ne liste que les modèles de texte) et
/// qu'un réglage de Neo attend : `decisions` (`routing.auto.router`), `image` (`routing.image`),
/// `transcription` (`routing.voice`), `speech` (`routing.speech`) et `video` (`routing.video`).
pub(crate) const SPECIAL_OUTPUTS: [&str; 5] =
    ["decisions", "image", "transcription", "speech", "video"];

/// Ce que le NOM d'un modèle dit de sa sortie (`whisper` : transcription, `tts` : voix, `dall-e` : image…), faute
/// de modalités publiées. Une indication pour trier une liste, jamais une garantie ; `None` : rien de reconnu
/// (un modèle de chat, le plus souvent).
pub(crate) fn kind_by_name(id: &str) -> Option<&'static str> {
    let id = id.to_ascii_lowercase();
    let any = |names: &[&str]| names.iter().any(|n| id.contains(n));
    if any(&["embed"]) {
        Some("embedding")
    } else if any(&["rerank"]) {
        Some("rerank")
    } else if any(&["whisper", "transcribe", "-asr"]) {
        Some("transcription")
    } else if any(&["tts", "-speech"]) {
        Some("speech")
    } else if any(&[
        "dall-e",
        "gpt-image",
        "imagen",
        "flux",
        "stable-diffusion",
        "sdxl",
        "-image",
        "image-preview",
        "nano-banana",
        "nanobanana",
        "banana",
    ]) {
        Some("image")
    } else if any(&["video", "sora", "veo-", "kling", "hailuo", "runway"]) {
        Some("video")
    } else if any(&["jev-", "-decision"]) {
        Some("decisions")
    } else {
        None
    }
}

/// Le modèle produit-il `output` ? D'après la modalité de sortie annoncée ; un provider qui n'en publie
/// aucune (OpenAI, Groq…) est jugé sur le nom, et seulement pour les images, la transcription et la voix :
/// un modèle de décision n'a pas de nom qui le dise.
fn has_output(m: &CatalogModel, output: &str) -> bool {
    if !m.output_modalities.is_empty() {
        return m.output_modalities.iter().any(|o| o == output);
    }
    output != "decisions" && kind_by_name(&m.id) == Some(output)
}

/// `GET /api/model/catalog?provider=&output=<sortie>` : les modèles du provider dont la sortie est
/// `output`, au format du catalogue, avec l'alias qui les déclare déjà (le formulaire s'en sert pour ne
/// rien déclarer deux fois). Le filtre suit la modalité de sortie annoncée, jamais le nom.
fn output_catalog(slug: &str, kind: &str, output: &str, doc: &Value, config: &Config) -> Value {
    let models = config.effective_models();
    let found: Vec<CatalogModel> = normalize_catalog(doc)
        .into_iter()
        .filter(|m| has_output(m, output))
        .collect();
    let rows: Vec<Value> = found
        .iter()
        .take(MAX_ENTRIES)
        .map(|m| {
            let alias = models
                .iter()
                .find(|(_, e)| e.provider == slug && e.model == m.id)
                .map(|(a, _)| a.clone());
            let mut r = row(m, alias.is_some());
            r["alias"] = json!(alias);
            r
        })
        .collect();
    json!({
        "provider": slug,
        "kind": kind,
        "format": output,
        "manual": false,
        "total": found.len(),
        "truncated": found.len() > MAX_ENTRIES,
        "models": rows,
    })
}

/// Un alias lisible à partir d'un identifiant de provider (`meta-llama/llama-3.3-70b` → `llama-3-3-70b`).
pub(crate) fn alias_of(id: &str) -> String {
    let tail = id.rsplit('/').next().unwrap_or(id);
    let mut out = String::new();
    for c in tail.chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_alphanumeric() || c == '_' {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_matches('-');
    let out: String = out.chars().take(48).collect();
    if out.is_empty() {
        "model".into()
    } else {
        out
    }
}

fn str_field(b: &Map<String, Value>, k: &str) -> String {
    b.get(k)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned()
}

fn opt_u64(b: &Map<String, Value>, k: &str) -> Result<Option<u64>, RestError> {
    match b.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n
            .as_u64()
            .map(Some)
            .ok_or_else(|| RestError::bad_request(&format!("{k} must be a whole number"))),
        _ => Err(RestError::bad_request(&format!(
            "{k} must be a whole number"
        ))),
    }
}

fn opt_f64(b: &Map<String, Value>, k: &str) -> Result<Option<f64>, RestError> {
    match b.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => Ok(n.as_f64()),
        _ => Err(RestError::bad_request(&format!("{k} must be a number"))),
    }
}

fn opt_bool(b: &Map<String, Value>, k: &str) -> Result<Option<bool>, RestError> {
    match b.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(v)) => Ok(Some(*v)),
        _ => Err(RestError::bad_request(&format!(
            "{k} must be true or false"
        ))),
    }
}

fn opt_words(
    b: &Map<String, Value>,
    k: &str,
    allowed: &[&str],
) -> Result<Option<Vec<String>>, RestError> {
    match b.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(a)) => {
            let mut out = Vec::new();
            for v in a {
                let w = v.as_str().unwrap_or("").to_ascii_lowercase();
                if !allowed.contains(&w.as_str()) {
                    return Err(RestError::bad_request(&format!("{k}: unknown value")));
                }
                if !out.contains(&w) {
                    out.push(w);
                }
            }
            Ok((!out.is_empty()).then_some(out))
        }
        _ => Err(RestError::bad_request(&format!("{k} must be a list"))),
    }
}

/// Construit l'entrée à déclarer à partir du corps de la requête.
fn entry_from(
    body: &Map<String, Value>,
    provider: String,
    model: String,
) -> Result<ModelEntry, RestError> {
    const LEVELS: [&str; 6] = ["minimal", "low", "medium", "high", "xhigh", "max"];
    let label = str_field(body, "label");
    Ok(ModelEntry {
        provider,
        model,
        label: (!label.is_empty()).then_some(label),
        context_window: opt_u64(body, "context_window")?,
        max_output_tokens: opt_u64(body, "max_output_tokens")?,
        supports_vision: opt_bool(body, "supports_vision")?,
        supports_tools: opt_bool(body, "supports_tools")?,
        supports_reasoning: opt_bool(body, "supports_reasoning")?,
        reasoning_levels: opt_words(body, "reasoning_levels", &LEVELS)?,
        price_input: opt_f64(body, "price_input")?,
        price_cache_read: opt_f64(body, "price_cache_read")?,
        price_output: opt_f64(body, "price_output")?,
        input_modalities: opt_words(body, "input_modalities", &INPUT_MODALITIES)?,
        ..ModelEntry::default()
    })
}

/// Ajoute `entry` à la config du dossier `home` : relue, validée, sauvegardée en `.bak`, réécrite
/// atomiquement. Rend l'alias retenu.
pub(crate) fn declare_in(
    home: &Path,
    alias: Option<&str>,
    entry: ModelEntry,
) -> Result<String, RestError> {
    let mut cfg = Config::load(home).map_err(|_| RestError::internal())?;
    if !cfg.effective_providers().contains_key(&entry.provider) {
        return Err(RestError::bad_request("unknown provider"));
    }
    if cfg
        .effective_models()
        .values()
        .any(|m| m.provider == entry.provider && m.model == entry.model)
    {
        return Err(RestError::bad_request("this model is already declared"));
    }
    let alias = match alias {
        Some(a) => {
            if cfg.effective_models().contains_key(a) {
                return Err(RestError::bad_request("this alias is already used"));
            }
            a.to_owned()
        }
        None => {
            let base = alias_of(&entry.model);
            let taken = cfg.effective_models();
            let mut alias = base.clone();
            let mut n = 2;
            while taken.contains_key(&alias) {
                alias = format!("{base}-{n}");
                n += 1;
            }
            alias
        }
    };
    cfg.models.insert(alias.clone(), entry);
    // Valide AVANT de toucher au fichier : un refus laisse l'ancien intact.
    let path = home.join(neo_store::config::CONFIG_FILE);
    let backup = home.join(format!("{}.bak", neo_store::config::CONFIG_FILE));
    let existed = path.exists();
    if existed {
        std::fs::copy(&path, &backup).map_err(|_| RestError::internal())?;
    }
    cfg.save_atomic(home).map_err(|e| match e {
        neo_store::config::ConfigError::Invalid(m) => RestError::bad_request(&m),
        _ => RestError::internal(),
    })?;
    Ok(alias)
}

/// `POST /api/model/declare {provider, model, alias?, context_window?, max_output_tokens?,
/// supports_vision?, supports_tools?, supports_reasoning?, reasoning_levels?, price_input?,
/// price_output?, input_modalities?}`.
pub(super) async fn declare(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(declare_inner(&app, req).await)
}

async fn declare_inner(app: &AppState, req: Request<Body>) -> Result<Value, RestError> {
    let body = body_object(req).await?;
    let provider = str_field(&body, "provider");
    let model = str_field(&body, "model");
    if model.is_empty() || model.len() > 200 || model.chars().any(char::is_control) {
        return Err(RestError::bad_request("invalid model id"));
    }
    let alias = str_field(&body, "alias");
    if !alias.is_empty()
        && (alias.len() > 64
            || !alias.as_bytes()[0].is_ascii_alphanumeric()
            || !alias
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-'))
    {
        return Err(RestError::bad_request("invalid alias (a-z, 0-9, - and _)"));
    }
    let entry = entry_from(&body, provider, model.clone())?;
    let home = home(app).to_path_buf();
    let alias = (!alias.is_empty()).then_some(alias);
    let provider = entry.provider.clone();
    let name = tokio::task::spawn_blocking(move || declare_in(&home, alias.as_deref(), entry))
        .await
        .map_err(|_| RestError::internal())??;
    let reloaded = app.models.reload().is_ok();
    Ok(json!({
        "ok": true,
        "alias": name,
        "provider": provider,
        "model": model,
        // Relue à chaud : le modèle est utilisable tout de suite.
        "restart_required": !reloaded,
        "reloaded": reloaded,
    }))
}

/// Remplace les réglages modifiables du modèle `alias` (nom affiché, fenêtre, prix, capacités) ;
/// son provider, son identifiant, ses secours et son palier rapide ne bougent pas. Relue, validée,
/// sauvegardée en `.bak`, réécrite atomiquement.
pub(crate) fn update_in(home: &Path, alias: &str, edited: ModelEntry) -> Result<(), RestError> {
    let mut cfg = Config::load(home).map_err(|_| RestError::internal())?;
    let Some(entry) = cfg.models.get_mut(alias) else {
        return Err(RestError::bad_request(
            "unknown model (the implicit `default` model is set by `llm:`)",
        ));
    };
    entry.label = edited.label;
    entry.context_window = edited.context_window;
    entry.max_output_tokens = edited.max_output_tokens;
    entry.supports_vision = edited.supports_vision;
    entry.supports_tools = edited.supports_tools;
    entry.supports_reasoning = edited.supports_reasoning;
    entry.reasoning_levels = edited.reasoning_levels;
    entry.price_input = edited.price_input;
    entry.price_output = edited.price_output;
    // No field for it in the form: what config.yaml says stays.
    entry.price_cache_read = edited.price_cache_read.or(entry.price_cache_read);
    entry.input_modalities = edited.input_modalities;
    let path = home.join(neo_store::config::CONFIG_FILE);
    if path.exists() {
        std::fs::copy(
            &path,
            home.join(format!("{}.bak", neo_store::config::CONFIG_FILE)),
        )
        .map_err(|_| RestError::internal())?;
    }
    cfg.save_atomic(home).map_err(|e| match e {
        neo_store::config::ConfigError::Invalid(m) => RestError::bad_request(&m),
        _ => RestError::internal(),
    })
}

/// `POST /api/model/update {alias, label?, context_window?, max_output_tokens?, supports_vision?,
/// supports_tools?, supports_reasoning?, reasoning_levels?, price_input?, price_output?,
/// input_modalities?}` : un champ absent ou nul est effacé.
pub(super) async fn update(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let body = body_object(req).await?;
            let alias = str_field(&body, "alias");
            let edited = entry_from(&body, String::new(), String::new())?;
            let home = home(&app).to_path_buf();
            let a = alias.clone();
            tokio::task::spawn_blocking(move || update_in(&home, &a, edited))
                .await
                .map_err(|_| RestError::internal())??;
            let reloaded = app.models.reload().is_ok();
            Ok(json!({"ok": true, "alias": alias, "restart_required": !reloaded, "reloaded": reloaded}))
        }
        .await,
    )
}

/// Retire l'alias `alias` de `models` : relu, validé (un routage, un modèle par défaut ou un secours qui le
/// nomme encore refuse), sauvegardé en `.bak`, réécrit atomiquement.
pub(crate) fn remove_in(home: &Path, alias: &str) -> Result<(), RestError> {
    let mut cfg = Config::load(home).map_err(|_| RestError::internal())?;
    if cfg.models.remove(alias).is_none() {
        return Err(RestError::bad_request(
            "unknown model (the implicit `default` model is set by `llm:`)",
        ));
    }
    let path = home.join(neo_store::config::CONFIG_FILE);
    if path.exists() {
        std::fs::copy(
            &path,
            home.join(format!("{}.bak", neo_store::config::CONFIG_FILE)),
        )
        .map_err(|_| RestError::internal())?;
    }
    cfg.save_atomic(home).map_err(|e| match e {
        neo_store::config::ConfigError::Invalid(m) => RestError::bad_request(&m),
        _ => RestError::internal(),
    })
}

/// `POST /api/model/delete {alias}`.
pub(super) async fn delete(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let body = body_object(req).await?;
            let alias = str_field(&body, "alias");
            let home = home(&app).to_path_buf();
            let a = alias.clone();
            tokio::task::spawn_blocking(move || remove_in(&home, &a))
                .await
                .map_err(|_| RestError::internal())??;
            let reloaded = app.models.reload().is_ok();
        Ok(json!({"ok": true, "alias": alias, "restart_required": !reloaded, "reloaded": reloaded}))
        }
        .await,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_output_filter_follows_the_announced_modality() {
        let m = |id: &str, out: &[&str]| json!({"id": id, "architecture": {"input_modalities": ["text"], "output_modalities": out}});
        let doc = json!({"data": [
            m("typesafe/jev-1.14", &["decisions"]),
            m("google/gemini-decision-2", &["decisions"]),
            m("typesafe/jev-router", &["text"]),
            m("cohere/transcribe-2", &["transcription"]),
        ]});
        let cfg = Config::default();
        let v = output_catalog("openrouter", "openai", "decisions", &doc, &cfg);
        let ids: Vec<&str> = v["models"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["google/gemini-decision-2", "typesafe/jev-1.14"]);
        assert_eq!(v["format"], "decisions");
        assert_eq!(v["models"][0]["alias"], Value::Null);
        let t = output_catalog("openrouter", "openai", "transcription", &doc, &cfg);
        assert_eq!(t["total"], 1);
        assert_eq!(t["models"][0]["usage"], "audio");
        let fam = |out: &str| {
            let d = json!({"data": [m("x/y", &[out])]});
            usage_of(&normalize_catalog(&d)[0])
        };
        assert_eq!(fam("decisions"), "decisions");
        assert_eq!(fam("video"), "video");
        assert_eq!(fam("rerank"), "rerank");
        assert_eq!(fam("embeddings"), "embedding");
        assert_eq!(fam("speech"), "audio");
    }

    #[test]
    fn the_name_says_what_a_declared_model_outputs() {
        for (id, kind) in [
            ("openai/whisper-large-v3-turbo", Some("transcription")),
            ("gpt-4o-mini-tts", Some("speech")),
            ("black-forest-labs/flux-3-1-image", Some("image")),
            ("cohere/embed-multilingual-v3.0", Some("embedding")),
            ("x-ai/grok-imagine-video", Some("video")),
            ("typesafe/jev-1.16", Some("decisions")),
            ("anthropic/claude-sonnet-5.5", None),
            ("deepseek/deepseek-v4-pro", None),
        ] {
            assert_eq!(kind_by_name(id), kind, "{id}");
        }
    }

    #[test]
    fn a_provider_without_modalities_is_judged_on_the_name_except_for_decisions() {
        let doc = json!({"data": [
            {"id": "whisper-1"}, {"id": "gpt-4o-mini-tts"}, {"id": "dall-e-3"},
            {"id": "gpt-4o"}, {"id": "my-decisions-model"},
        ]});
        let cfg = Config::default();
        let ids = |out: &str| -> Vec<String> {
            output_catalog("openai", "openai", out, &doc, &cfg)["models"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["id"].as_str().unwrap().to_owned())
                .collect()
        };
        assert_eq!(ids("transcription"), ["whisper-1"]);
        assert_eq!(ids("speech"), ["gpt-4o-mini-tts"]);
        assert_eq!(ids("image"), ["dall-e-3"]);
        assert!(ids("decisions").is_empty());
    }

    #[test]
    fn openrouter_entry_gives_price_per_million() {
        let doc = json!({"data": [{
            "id": "openai/gpt-4o-mini", "name": "OpenAI: GPT-4o mini",
            "context_length": 128000,
            "pricing": {"prompt": "0.00000015", "completion": "0.0000006"},
            "architecture": {"input_modalities": ["text", "image"], "output_modalities": ["text"]},
            "top_provider": {"max_completion_tokens": 16384},
            "supported_parameters": ["tools", "temperature", "reasoning"],
        }]});
        let m = &normalize_catalog(&doc)[0];
        assert_eq!(m.price_input, Some(0.15));
        assert_eq!(m.price_output, Some(0.6));
        assert_eq!(m.context_window, Some(128000));
        assert_eq!(m.max_output_tokens, Some(16384));
        assert_eq!(m.supports_tools, Some(true));
        assert_eq!(m.supports_reasoning, Some(true));
        assert_eq!(usage_of(m), "multimodal");
    }

    #[test]
    fn bare_openai_list_keeps_unknowns_unknown() {
        let doc = json!({"object": "list", "data": [
            {"id": "meta/llama-3.1-8b-instruct", "object": "model"},
            {"id": "meta/llama-3.1-8b-instruct"},
            {"id": "nvidia/nv-embedqa-e5-v5"},
        ]});
        let l = normalize_catalog(&doc);
        assert_eq!(l.len(), 2, "doublons fusionnés");
        let chat = l.iter().find(|m| m.id.contains("llama")).unwrap();
        assert_eq!(chat.supports_tools, None);
        assert_eq!(chat.price_input, None);
        assert_eq!(usage_of(chat), "chat");
        assert_eq!(
            usage_of(l.iter().find(|m| m.id.contains("embed")).unwrap()),
            "embedding"
        );
    }

    #[test]
    fn modality_string_and_per_million_prices() {
        let doc = json!({"data": [{
            "id": "x", "context_window": 8192,
            "pricing": {"input": 0.88, "output": 1.2},
            "architecture": {"modality": "text+image->text"},
        }]});
        let m = &normalize_catalog(&doc)[0];
        assert_eq!(m.input_modalities, ["text", "image"]);
        assert_eq!(m.price_input, Some(0.88));
        assert_eq!(m.context_window, Some(8192));
    }

    #[test]
    fn hostile_documents_give_nothing() {
        assert!(normalize_catalog(&json!("x")).is_empty());
        assert!(normalize_catalog(&json!({"data": [1, null, {"id": ""}, {"id": 4}]})).is_empty());
        let m = &normalize_catalog(
            &json!({"data": [{"id": "a", "pricing": {"prompt": "-1"}, "context_length": -5}]}),
        )[0];
        assert_eq!((m.price_input, m.context_window), (None, None));
    }

    #[test]
    fn aliases_are_valid_names() {
        assert_eq!(
            alias_of("meta-llama/Llama-3.3-70B-Instruct"),
            "llama-3-3-70b-instruct"
        );
        assert_eq!(alias_of("///"), "model");
        assert_eq!(alias_of("deepseek-ai/deepseek-r1:free"), "deepseek-r1-free");
    }

    #[test]
    fn a_declared_model_is_removed_but_not_one_still_routed() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let mut cfg = Config {
            data_dir: home.to_path_buf(),
            ..Config::default()
        };
        cfg.models.insert(
            "x".into(),
            ModelEntry {
                provider: "default".into(),
                model: "m".into(),
                ..ModelEntry::default()
            },
        );
        cfg.save_atomic(home).unwrap();
        assert!(remove_in(home, "nope").is_err());
        assert!(remove_in(home, "x").is_ok());
        assert!(!Config::load(home).unwrap().models.contains_key("x"));
        let mut cfg = Config::load(home).unwrap();
        cfg.models.insert(
            "y".into(),
            ModelEntry {
                provider: "default".into(),
                model: "m2".into(),
                ..ModelEntry::default()
            },
        );
        cfg.routing.image = Some("y".into());
        cfg.save_atomic(home).unwrap();
        assert!(remove_in(home, "y").is_err(), "still routed");
    }

    #[test]
    fn a_harness_has_a_manual_catalog_with_suggestions() {
        let declared: std::collections::BTreeSet<String> = ["opus".to_owned()].into();
        let c = manual_catalog("claude-code", "engine-claude-code", &declared);
        assert_eq!(c["manual"], true);
        assert_eq!(c["format"], "harness");
        let ids: Vec<&str> = c["models"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["sonnet", "opus", "haiku"]);
        assert_eq!(c["models"][1]["declared"], true);
        assert_eq!(c["models"][0]["supports_tools"], false);
        // Codex, Vertex : pas de suggestion, la saisie reste possible.
        let codex = manual_catalog("codex", "engine-codex", &Default::default());
        assert_eq!(codex["manual"], true);
        assert!(codex["models"].as_array().unwrap().is_empty());
        assert!(is_manual_kind("anthropic-vertex"));
        assert!(is_manual_kind("engine-kimi"));
        assert!(!is_manual_kind("openai-compatible"));
    }

    #[test]
    fn update_changes_the_editable_fields_and_keeps_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        Config {
            data_dir: home.to_path_buf(),
            ..Config::default()
        }
        .save_atomic(home)
        .unwrap();
        let alias = declare_in(
            home,
            Some("gpt"),
            ModelEntry {
                provider: "default".into(),
                model: "openai/gpt-4.1".into(),
                price_input: Some(2.0),
                ..ModelEntry::default()
            },
        )
        .ok()
        .unwrap();
        let edited = ModelEntry {
            label: Some("Mon GPT".into()),
            context_window: Some(500_000),
            ..ModelEntry::default()
        };
        assert!(update_in(home, &alias, edited.clone()).is_ok());
        let m = &Config::load(home).unwrap().models[&alias];
        assert_eq!(m.label.as_deref(), Some("Mon GPT"));
        assert_eq!(m.context_window, Some(500_000));
        assert_eq!(m.price_input, None, "an absent field is cleared");
        assert_eq!(
            (m.model.as_str(), m.provider.as_str()),
            ("openai/gpt-4.1", "default")
        );
        // Unknown alias, the implicit model, an absurd label: refused.
        assert!(update_in(home, "nope", edited.clone()).is_err());
        assert!(update_in(home, "default", edited.clone()).is_err());
        let long = ModelEntry {
            label: Some("x".repeat(81)),
            ..ModelEntry::default()
        };
        assert!(update_in(home, &alias, long).is_err());
        assert_eq!(
            Config::load(home).unwrap().models[&alias].label.as_deref(),
            Some("Mon GPT")
        );
    }

    #[test]
    fn declare_writes_validates_and_backs_up() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let cfg = Config {
            data_dir: home.to_path_buf(),
            ..Config::default()
        };
        cfg.save_atomic(home).unwrap();
        let entry = ModelEntry {
            provider: "default".into(),
            model: "openai/gpt-4.1".into(),
            context_window: Some(1_000_000),
            price_input: Some(2.0),
            ..ModelEntry::default()
        };
        let alias = declare_in(home, None, entry.clone())
            .ok()
            .expect("declared");
        assert_eq!(alias, "gpt-4-1");
        let reloaded = Config::load(home).unwrap();
        assert_eq!(reloaded.models[&alias].price_input, Some(2.0));
        assert!(home.join("config.yaml.bak").exists());
        // Déjà déclaré, alias pris, provider inconnu, prix absurde : refusés, fichier intact.
        let before = std::fs::read(home.join("config.yaml")).unwrap();
        assert!(declare_in(home, None, entry.clone()).is_err());
        let other = ModelEntry {
            model: "other".into(),
            ..entry.clone()
        };
        assert!(declare_in(home, Some(&alias), other.clone()).is_err());
        assert!(declare_in(
            home,
            None,
            ModelEntry {
                provider: "nope".into(),
                ..other.clone()
            }
        )
        .is_err());
        assert!(declare_in(
            home,
            None,
            ModelEntry {
                price_input: Some(-1.0),
                ..other
            }
        )
        .is_err());
        assert_eq!(std::fs::read(home.join("config.yaml")).unwrap(), before);
    }
}
