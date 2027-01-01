//! Appel à `/images/generations` d'un provider OpenAI-compatible : une requête, une
//! image. Le serveur choisit le provider (déclaré dans `config.yaml`) ; ce module ne connaît ni
//! la configuration ni le modèle de sécurité, seulement le protocole.
//!
//! - La clé part en `Authorization: Bearer`, jamais dans l'URL ni le corps, jamais dans une erreur.
//! - Pas de redirection suivie (la clé ne suit pas une redirection).
//! - Réponse en `b64_json` décodée (taille vérifiée AVANT de décoder), ou en `url` téléchargée avec
//!   la politique SSRF de `web_fetch` (adresses publiques, redirections rejugées, taille bornée).
//! - L'erreur du provider (refus de contenu, facturation) est rendue nettoyée et bornée, sans clé.

use crate::extra_headers;
use std::time::Duration;

use base64::Engine;
use serde_json::{json, Value};

/// Octets de la réponse JSON du provider lus au plus (l'image est dedans, en base64).
const MAX_ANSWER_BYTES: usize = 16 * 1024 * 1024 + 1024;

/// Ce que le serveur demande.
pub struct ImageRequest<'a> {
    /// `https://api.openai.com/v1` : `/images/generations` est ajouté.
    pub base_url: &'a str,
    pub key: &'a str,
    /// En-têtes et paramètres de requête fixes du provider (passerelle, `api-version`…).
    pub headers: &'a [(String, String)],
    pub query: &'a [(String, String)],
    pub model_id: &'a str,
    pub prompt: &'a str,
    /// `1024x1024`.
    pub size: &'a str,
    /// Demander `response_format: b64_json` (sinon aucun `response_format` n'est envoyé).
    pub b64_json: bool,
    /// Octets au plus de l'image reçue.
    pub max_bytes: usize,
    /// Délai de la requête (et du téléchargement d'une `url`).
    pub timeout: Duration,
    /// `web.policy` : jugée sur l'hôte de l'`url` rendue par le provider, à chaque redirection.
    pub site: Option<std::sync::Arc<neo_core::site_policy::SitePolicy>>,
}

/// Ce que le provider dit avoir facturé (`usage` de sa réponse, forme d'OpenRouter) ; des zéros
/// quand il ne le dit pas.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Billed {
    pub input: u64,
    pub output: u64,
    /// Nano-dollars.
    pub cost_nusd: u64,
}

impl Billed {
    pub(crate) fn of(answer: &Value) -> Self {
        let u = &answer["usage"];
        let tokens = |k: &str| u[k].as_u64().unwrap_or(0);
        let cost = u["cost"].as_f64().filter(|c| c.is_finite() && *c > 0.0);
        Self {
            input: tokens("prompt_tokens"),
            output: tokens("completion_tokens"),
            cost_nusd: cost.map_or(0, |c| (c * 1e9).round() as u64),
        }
    }
}

/// Le client HTTP des fournisseurs d'images : aucune redirection suivie (la clé ne suit pas).
fn client() -> reqwest::Client {
    neo_core::outbound::client_builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap_or_default()
}

/// Envoie la requête et rend le JSON de la réponse ; l'erreur du fournisseur (refus de contenu, facturation) est
/// rendue nettoyée et bornée, sans la clé.
async fn send(rb: reqwest::RequestBuilder, key: &str) -> Result<Value, String> {
    let resp = rb
        .send()
        .await
        // The error text could carry request details: never shown.
        .map_err(|_| "could not reach the image provider".to_owned())?;
    let code = resp.status().as_u16();
    let mut resp = resp;
    let mut buf: Vec<u8> = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|_| "the image provider's answer was cut".to_owned())?
    {
        if buf.len() + chunk.len() > MAX_ANSWER_BYTES {
            return Err("the image provider's answer is too large".into());
        }
        buf.extend_from_slice(&chunk);
    }
    let v: Value = serde_json::from_slice(&buf).unwrap_or(Value::Null);
    if !(200..300).contains(&code) {
        // The provider says why (content policy, billing...): its own message, cleaned, never the key.
        let why = v["error"]["message"]
            .as_str()
            .or_else(|| v["error"].as_str())
            .map(|m| {
                crate::web_search::clean_text(m)
                    .chars()
                    .take(200)
                    .collect::<String>()
            })
            .filter(|m| !m.is_empty() && !m.contains(key));
        return Err(match (code, why) {
            (401 | 403, _) => "the image provider rejected the API key".to_owned(),
            (429, _) => "the image provider is rate limiting requests".to_owned(),
            (c, Some(w)) => format!("the image provider returned HTTP {c} ({w})"),
            (c, None) => format!("the image provider returned HTTP {c}"),
        });
    }
    Ok(v)
}

/// Décode une image en base64 (taille vérifiée AVANT de décoder).
fn decode_b64(b64: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    // 4 base64 characters carry 3 bytes: refuse before decoding what could not fit.
    if b64.len() / 4 * 3 > max_bytes + 3 {
        return Err(format!("the image is larger than {max_bytes} bytes"));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64.as_bytes())
        .map_err(|_| "the image provider sent unreadable image data".to_owned())?;
    if bytes.len() > max_bytes {
        return Err(format!("the image is larger than {max_bytes} bytes"));
    }
    Ok(bytes)
}

/// Le provider rend l'image : ses octets (le type est jugé par l'appelant, sur les octets).
/// `billed` est rempli dès la réponse : il reste valable si la suite échoue ou est abandonnée.
pub async fn generate(r: &ImageRequest<'_>, billed: &mut Billed) -> Result<Vec<u8>, String> {
    let mut body = json!({"model": r.model_id, "prompt": r.prompt, "n": 1, "size": r.size});
    if r.b64_json {
        body["response_format"] = json!("b64_json");
    }
    let rb = client()
        .post(format!(
            "{}/images/generations",
            r.base_url.trim_end_matches('/')
        ))
        .bearer_auth(r.key)
        .query(r.query)
        .headers(extra_headers(r.headers))
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(body.to_string());
    let v = send(rb, r.key).await?;
    *billed = Billed::of(&v);
    let item = &v["data"][0];
    if let Some(b64) = item["b64_json"].as_str() {
        return decode_b64(b64, r.max_bytes);
    }
    if let Some(url) = item["url"].as_str() {
        return download(url, r.timeout, r.max_bytes, &r.site).await;
    }
    Err("the image provider's answer holds no image".to_owned())
}

#[cfg(unix)]
async fn download(
    url: &str,
    timeout: Duration,
    max_bytes: usize,
    site: &Option<std::sync::Arc<neo_core::site_policy::SitePolicy>>,
) -> Result<Vec<u8>, String> {
    // Same checks as web_fetch: public addresses only, redirects judged again.
    let policy = crate::daemon::web::fetch::Policy::strict().with_site(site.clone());
    crate::daemon::web::fetch::fetch_bytes_with(
        url,
        timeout.as_secs().clamp(1, 60),
        max_bytes,
        &policy,
        &crate::daemon::web::fetch::SystemResolver,
    )
    .await
    .map(|o| o.bytes)
    .map_err(|e| format!("the generated image could not be downloaded ({e})"))
}

#[cfg(not(unix))]
async fn download(
    _url: &str,
    _timeout: Duration,
    _max_bytes: usize,
    _site: &Option<std::sync::Arc<neo_core::site_policy::SitePolicy>>,
) -> Result<Vec<u8>, String> {
    Err("downloading a generated image is not supported on this platform".into())
}

// ---- Retouche : une image existante modifiée d'après un texte (Studio) ---------------------------------------

/// Le protocole de la retouche : `Images` (`POST /images/edits`, multipart, masque PNG transparent là où l'on
/// retouche : OpenAI `gpt-image-*`, `dall-e-2`) ou `Chat` (`POST /chat/completions` avec `modalities: [image, text]`
/// et l'image en entrée : OpenRouter, Gemini « Nano Banana »).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EditApi {
    Images,
    Chat,
}

impl EditApi {
    /// `images` ou `chat` selon le réglage ; `auto` : `images` pour les modèles d'image d'OpenAI, `chat` sinon.
    pub fn choose(setting: &str, model_id: &str) -> EditApi {
        match setting {
            "images" => EditApi::Images,
            "chat" => EditApi::Chat,
            _ => {
                let m = model_id.to_ascii_lowercase();
                let m = m.rsplit('/').next().unwrap_or(&m);
                if m.starts_with("gpt-image") || m.starts_with("dall-e") {
                    EditApi::Images
                } else {
                    EditApi::Chat
                }
            }
        }
    }
}

pub struct EditRequest<'a> {
    pub base_url: &'a str,
    pub key: &'a str,
    pub headers: &'a [(String, String)],
    pub query: &'a [(String, String)],
    pub model_id: &'a str,
    pub prompt: &'a str,
    pub api: EditApi,
    /// L'image à retoucher (PNG).
    pub image: &'a [u8],
    /// Pour `Images` : le masque PNG (transparent là où l'on retouche).
    pub mask: Option<&'a [u8]>,
    /// Pour `Chat` : la même image où la zone à retoucher est teintée en rouge.
    pub marked: Option<&'a [u8]>,
    pub max_bytes: usize,
    pub timeout: Duration,
    pub site: Option<std::sync::Arc<neo_core::site_policy::SitePolicy>>,
}

fn data_url(png: &[u8]) -> String {
    format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(png)
    )
}

/// Un corps `multipart/form-data` écrit à la main : des champs texte puis des fichiers.
fn multipart(boundary: &str, fields: &[(&str, &str)], files: &[(&str, &str, &[u8])]) -> Vec<u8> {
    let mut b: Vec<u8> = Vec::new();
    for (k, v) in fields {
        b.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n")
                .as_bytes(),
        );
    }
    for (k, name, bytes) in files {
        b.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"; filename=\"{name}\"\r\nContent-Type: image/png\r\n\r\n"
            )
            .as_bytes(),
        );
        b.extend_from_slice(bytes);
        b.extend_from_slice(b"\r\n");
    }
    b.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    b
}

/// Les octets d'une image dans une réponse de chat : `message.images[].image_url.url` (OpenRouter) ou une partie
/// `image_url` du contenu ; une URL de données est décodée, une URL http téléchargée avec la politique de `web_fetch`.
async fn chat_image(v: &Value, r: &EditRequest<'_>) -> Result<Vec<u8>, String> {
    let msg = &v["choices"][0]["message"];
    let mut urls: Vec<&str> = Vec::new();
    if let Some(a) = msg["images"].as_array() {
        urls.extend(a.iter().filter_map(|i| i["image_url"]["url"].as_str()));
    }
    if let Some(a) = msg["content"].as_array() {
        urls.extend(a.iter().filter_map(|i| i["image_url"]["url"].as_str()));
    }
    let Some(url) = urls.first() else {
        return Err("the image provider's answer holds no image".to_owned());
    };
    if let Some(rest) = url.strip_prefix("data:") {
        let b64 = rest
            .split_once(";base64,")
            .map(|(_, d)| d)
            .ok_or_else(|| "the image provider sent unreadable image data".to_owned())?;
        return decode_b64(b64, r.max_bytes);
    }
    download(url, r.timeout, r.max_bytes, &r.site).await
}

/// Retouche l'image d'après le texte ; rend les octets de l'image obtenue (le type est jugé par l'appelant).
pub async fn edit(r: &EditRequest<'_>, billed: &mut Billed) -> Result<Vec<u8>, String> {
    let base = r.base_url.trim_end_matches('/');
    match r.api {
        EditApi::Images => {
            let boundary = format!("neo{:x}", rand_tag());
            let mut files: Vec<(&str, &str, &[u8])> = vec![("image", "image.png", r.image)];
            if let Some(m) = r.mask {
                files.push(("mask", "mask.png", m));
            }
            let body = multipart(
                &boundary,
                &[("model", r.model_id), ("prompt", r.prompt), ("n", "1")],
                &files,
            );
            let rb = client()
                .post(format!("{base}/images/edits"))
                .bearer_auth(r.key)
                .query(r.query)
                .headers(extra_headers(r.headers))
                .header(
                    reqwest::header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(body);
            let v = send(rb, r.key).await?;
            *billed = Billed::of(&v);
            let item = &v["data"][0];
            if let Some(b64) = item["b64_json"].as_str() {
                return decode_b64(b64, r.max_bytes);
            }
            if let Some(url) = item["url"].as_str() {
                return download(url, r.timeout, r.max_bytes, &r.site).await;
            }
            Err("the image provider's answer holds no image".to_owned())
        }
        EditApi::Chat => {
            let (text, img) = match r.marked {
                Some(m) => (
                    format!(
                        "{}\n\nThe image marks in red the area to change: edit only that area and remove the red marking. Answer with the edited image.",
                        r.prompt
                    ),
                    m,
                ),
                None => (
                    format!("{}\n\nAnswer with the edited image.", r.prompt),
                    r.image,
                ),
            };
            let body = json!({
                "model": r.model_id,
                "modalities": ["image", "text"],
                "messages": [{"role": "user", "content": [
                    {"type": "text", "text": text},
                    {"type": "image_url", "image_url": {"url": data_url(img)}},
                ]}],
            });
            let rb = client()
                .post(format!("{base}/chat/completions"))
                .bearer_auth(r.key)
                .query(r.query)
                .headers(extra_headers(r.headers))
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body.to_string());
            let v = send(rb, r.key).await?;
            *billed = Billed::of(&v);
            chat_image(&v, r).await
        }
    }
}

fn rand_tag() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
}

// ---- Services d'image auto-hébergés (détourage, agrandissement…) --------------------------------------------

/// Appelle un service d'image que l'administrateur a déclaré : `multipart` (le fichier dans le champ `field`, comme
/// `rembg s`) ou `raw` (l'image en corps de requête). La réponse doit être l'image obtenue (octets). Aucune
/// redirection suivie, aucune clé envoyée ; l'erreur du service n'est jamais recopiée.
pub async fn service_call(
    url: &str,
    protocol: &str,
    field: &str,
    image: &[u8],
    timeout: Duration,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let rb = client().post(url).timeout(timeout);
    let rb = if protocol == "raw" {
        rb.header(reqwest::header::CONTENT_TYPE, "image/png")
            .body(image.to_vec())
    } else {
        let boundary = format!("neo{:x}", rand_tag());
        rb.header(
            reqwest::header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(multipart(&boundary, &[], &[(field, "image.png", image)]))
    };
    let mut resp = rb
        .send()
        .await
        .map_err(|_| "could not reach the image service".to_owned())?;
    let code = resp.status().as_u16();
    if !(200..300).contains(&code) {
        return Err(format!("the image service returned HTTP {code}"));
    }
    let mut buf: Vec<u8> = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|_| "the image service's answer was cut".to_owned())?
    {
        if buf.len() + chunk.len() > max_bytes {
            return Err(format!(
                "the image service's answer is larger than {max_bytes} bytes"
            ));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}
