//! API `/videos` asynchrone d'un provider OpenAI-compatible (style Sora) : soumission, interrogation
//! de l'état, téléchargement du contenu. Comme `image_api`, ce module ne connaît ni la
//! configuration ni le modèle de sécurité, seulement le protocole.
//!
//! - La clé part en `Authorization: Bearer`, jamais dans l'URL ni le corps, jamais dans une erreur.
//! - Pas de redirection suivie avec la clé : une redirection (ou une `url` rendue par le provider)
//!   est téléchargée SANS la clé, avec la politique SSRF de `web_fetch`.
//! - Le délai `timeout` borne l'ensemble ; l'appelant peut aussi annuler en lâchant le futur.

use crate::extra_headers;
use crate::image_api::Billed;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// Octets d'une réponse JSON du provider lus au plus.
const MAX_ANSWER_BYTES: usize = 1024 * 1024;

pub struct VideoRequest<'a> {
    /// `https://api.openai.com/v1` : `/videos` est ajouté.
    pub base_url: &'a str,
    pub key: &'a str,
    pub headers: &'a [(String, String)],
    pub query: &'a [(String, String)],
    pub model_id: &'a str,
    pub prompt: &'a str,
    /// `1280x720`.
    pub size: &'a str,
    pub seconds: u32,
    /// Octets au plus de la vidéo reçue.
    pub max_bytes: usize,
    /// Délai total.
    pub timeout: Duration,
    /// Pause entre deux interrogations.
    pub poll: Duration,
    pub site: Option<std::sync::Arc<neo_core::site_policy::SitePolicy>>,
}

fn clean_why(v: &Value, key: &str) -> Option<String> {
    v["error"]["message"]
        .as_str()
        .or_else(|| v["error"].as_str())
        .or_else(|| v["message"].as_str())
        .map(|m| {
            crate::web_search::clean_text(m)
                .chars()
                .take(200)
                .collect::<String>()
        })
        .filter(|m| !m.is_empty() && !m.contains(key))
}

fn http_error(code: u16, v: &Value, key: &str) -> String {
    match (code, clean_why(v, key)) {
        (401 | 403, _) => "the video provider rejected the API key".to_owned(),
        (429, _) => "the video provider is rate limiting requests".to_owned(),
        (c, Some(w)) => format!("the video provider returned HTTP {c} ({w})"),
        (c, None) => format!("the video provider returned HTTP {c}"),
    }
}

async fn read_json(mut resp: reqwest::Response, key: &str) -> Result<(u16, Value), String> {
    let code = resp.status().as_u16();
    let mut buf: Vec<u8> = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|_| "the video provider's answer was cut".to_owned())?
    {
        if buf.len() + chunk.len() > MAX_ANSWER_BYTES {
            return Err("the video provider's answer is too large".into());
        }
        buf.extend_from_slice(&chunk);
    }
    let v: Value = serde_json::from_slice(&buf).unwrap_or(Value::Null);
    if !(200..300).contains(&code) {
        return Err(http_error(code, &v, key));
    }
    Ok((code, v))
}

/// Génère une vidéo : ses octets (le type est jugé par l'appelant, sur les octets).
/// `billed` est rempli dès que le travail annonce son coût (`usage.cost`).
pub async fn generate(r: &VideoRequest<'_>, billed: &mut Billed) -> Result<Vec<u8>, String> {
    let deadline = Instant::now() + r.timeout;
    let http = neo_core::outbound::client_builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap_or_default();
    let base = r.base_url.trim_end_matches('/');
    let timed_out = || "the video was not ready before the time limit".to_owned();
    let remaining = |deadline: Instant| deadline.saturating_duration_since(Instant::now());

    let body = json!({
        "model": r.model_id,
        "prompt": r.prompt,
        "seconds": r.seconds.to_string(),
        "size": r.size,
    });
    let resp = http
        .post(format!("{base}/videos"))
        .bearer_auth(r.key)
        .query(r.query)
        .headers(extra_headers(r.headers))
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .timeout(remaining(deadline).max(Duration::from_secs(1)))
        .body(body.to_string())
        .send()
        .await
        .map_err(|_| "could not reach the video provider".to_owned())?;
    let (_, mut job) = read_json(resp, r.key).await?;
    let id = job["id"]
        .as_str()
        .filter(|i| !i.is_empty() && i.len() <= 200 && !i.contains(['/', '?', '#', '\\']))
        .ok_or_else(|| "the video provider's answer holds no job id".to_owned())?
        .to_owned();

    loop {
        let told = Billed::of(&job);
        if told != Billed::default() {
            *billed = told;
        }
        match job["status"].as_str().unwrap_or("") {
            "completed" | "succeeded" | "success" => break,
            "failed" | "cancelled" | "canceled" | "expired" | "error" => {
                let why = clean_why(&job, r.key);
                return Err(match why {
                    Some(w) => format!("the video provider could not make the video ({w})"),
                    None => "the video provider could not make the video".to_owned(),
                });
            }
            _ => {}
        }
        if remaining(deadline) <= r.poll {
            return Err(timed_out());
        }
        tokio::time::sleep(r.poll).await;
        let resp = http
            .get(format!("{base}/videos/{id}"))
            .bearer_auth(r.key)
            .query(r.query)
            .headers(extra_headers(r.headers))
            .timeout(remaining(deadline).max(Duration::from_secs(1)))
            .send()
            .await
            .map_err(|_| "could not reach the video provider".to_owned())?;
        job = read_json(resp, r.key).await?.1;
    }

    // A finished job may hand a direct URL: fetched without the key, under the strict policy.
    if let Some(url) = job["url"]
        .as_str()
        .or_else(|| job["data"][0]["url"].as_str())
    {
        return download(url, r, remaining(deadline)).await;
    }

    let mut resp = http
        .get(format!("{base}/videos/{id}/content"))
        .bearer_auth(r.key)
        .query(r.query)
        .headers(extra_headers(r.headers))
        .timeout(remaining(deadline).max(Duration::from_secs(1)))
        .send()
        .await
        .map_err(|_| "could not reach the video provider".to_owned())?;
    let code = resp.status().as_u16();
    if (300..400).contains(&code) {
        let loc = resp
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
            .ok_or_else(|| "the video provider's redirect holds no address".to_owned())?;
        return download(&loc, r, remaining(deadline)).await;
    }
    if !(200..300).contains(&code) {
        let (_, v) = match read_json(resp, r.key).await {
            Err(e) => return Err(e),
            Ok(x) => x,
        };
        return Err(http_error(code, &v, r.key));
    }
    if resp
        .content_length()
        .is_some_and(|n| n > r.max_bytes as u64)
    {
        return Err(format!("the video is larger than {} bytes", r.max_bytes));
    }
    let mut out: Vec<u8> = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|_| "the video download was cut".to_owned())?
    {
        if out.len() + chunk.len() > r.max_bytes {
            return Err(format!("the video is larger than {} bytes", r.max_bytes));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

#[cfg(unix)]
async fn download(url: &str, r: &VideoRequest<'_>, left: Duration) -> Result<Vec<u8>, String> {
    let policy = crate::daemon::web::fetch::Policy::strict().with_site(r.site.clone());
    crate::daemon::web::fetch::fetch_bytes_with(
        url,
        left.as_secs().clamp(1, 300),
        r.max_bytes,
        &policy,
        &crate::daemon::web::fetch::SystemResolver,
    )
    .await
    .map(|o| o.bytes)
    .map_err(|e| format!("the generated video could not be downloaded ({e})"))
}

#[cfg(not(unix))]
async fn download(_url: &str, _r: &VideoRequest<'_>, _left: Duration) -> Result<Vec<u8>, String> {
    Err("downloading a generated video is not supported on this platform".into())
}
