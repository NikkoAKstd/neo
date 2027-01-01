//! Appel à `/audio/speech` d'un provider OpenAI-compatible : un texte, un enregistrement. Le serveur
//! choisit le provider (déclaré dans `config.yaml`, usage `speech`) ; ce module ne connaît que le
//! protocole. La clé part en `Authorization: Bearer`, jamais dans l'URL, le corps ni une erreur ; pas
//! de redirection suivie ; réponse lue bornée ; l'erreur du provider est rendue nettoyée.

use crate::extra_headers;
use std::time::Duration;

use serde_json::{json, Value};

/// Octets d'audio lus au plus.
pub const MAX_AUDIO_BYTES: usize = 25 * 1024 * 1024;

pub struct SpeechRequest<'a> {
    /// `https://api.openai.com/v1` : `/audio/speech` est ajouté.
    pub base_url: &'a str,
    pub key: &'a str,
    /// En-têtes et paramètres de requête fixes du provider (passerelle, `api-version`…).
    pub headers: &'a [(String, String)],
    pub query: &'a [(String, String)],
    pub model_id: &'a str,
    pub voice: &'a str,
    /// Un extrait WAV de la voix à imiter : il remplace `voice` (`input_references`, OpenRouter).
    pub reference: Option<&'a [u8]>,
    pub text: &'a str,
    /// `mp3`, `opus`, `aac`, `flac` ou `wav`.
    pub format: &'a str,
    pub timeout: Duration,
}

fn body_of(r: &SpeechRequest<'_>) -> Value {
    let mut body = json!({"model": r.model_id, "input": r.text, "response_format": r.format});
    match r.reference {
        Some(wav) => {
            use base64::Engine as _;
            let data = base64::engine::general_purpose::STANDARD.encode(wav);
            body["input_references"] = json!([{"type": "input_audio",
                "input_audio": {"data": format!("data:audio/wav;base64,{data}")}}]);
        }
        None => body["voice"] = json!(r.voice),
    }
    body
}

/// MIME d'un format demandé.
pub fn mime_of(format: &str) -> &'static str {
    match format {
        "opus" => "audio/ogg",
        "aac" => "audio/aac",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        _ => "audio/mpeg",
    }
}

/// Le provider rend l'enregistrement du texte.
pub async fn synthesize(r: &SpeechRequest<'_>) -> Result<Vec<u8>, String> {
    let http = neo_core::outbound::client_builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(r.timeout)
        .build()
        .unwrap_or_default();
    let resp = http
        .post(format!("{}/audio/speech", r.base_url.trim_end_matches('/')))
        .bearer_auth(r.key)
        .query(r.query)
        .headers(extra_headers(r.headers))
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(body_of(r).to_string())
        .send()
        .await
        .map_err(|_| "could not reach the text-to-speech provider".to_owned())?;
    let code = resp.status().as_u16();
    let mut resp = resp;
    let mut buf: Vec<u8> = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|_| "the text-to-speech provider's answer was cut".to_owned())?
    {
        if buf.len() + chunk.len() > MAX_AUDIO_BYTES {
            return Err("the text-to-speech provider's answer is too large".into());
        }
        buf.extend_from_slice(&chunk);
    }
    if !(200..300).contains(&code) {
        let v: Value = serde_json::from_slice(&buf).unwrap_or(Value::Null);
        let why = v["error"]["message"]
            .as_str()
            .or_else(|| v["error"].as_str())
            .map(|m| {
                crate::web_search::clean_text(m)
                    .chars()
                    .take(200)
                    .collect::<String>()
            })
            .filter(|m| !m.is_empty() && !m.contains(r.key));
        return Err(match (code, why) {
            (401 | 403, _) => "the text-to-speech provider rejected the API key".to_owned(),
            (429, _) => "the text-to-speech provider is rate limiting requests".to_owned(),
            (c, Some(w)) => format!("the text-to-speech provider returned HTTP {c} ({w})"),
            (c, None) => format!("the text-to-speech provider returned HTTP {c}"),
        });
    }
    if buf.is_empty() {
        return Err("the text-to-speech provider returned no audio".into());
    }
    Ok(buf)
}
