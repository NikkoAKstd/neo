//! Appel à `/audio/transcriptions` d'un provider OpenAI-compatible : un enregistrement, un texte.
//! Le serveur choisit le provider (déclaré dans `config.yaml`, usage `voice`) ; ce module ne connaît
//! ni la configuration ni le modèle de sécurité, seulement le protocole.
//!
//! - La clé part en `Authorization: Bearer`, jamais dans l'URL ni le corps, jamais dans une erreur.
//! - Pas de redirection suivie (la clé ne suit pas une redirection).
//! - Le corps `multipart/form-data` est construit ici (pas de dépendance de plus) ; la réponse est
//!   lue bornée.
//! - L'erreur du provider est rendue nettoyée et bornée, sans clé.

use crate::extra_headers;
use std::time::Duration;

use serde_json::Value;

/// Octets de la réponse du provider lus au plus (un texte).
const MAX_ANSWER_BYTES: usize = 1024 * 1024;

/// Ce que le serveur demande.
pub struct TranscribeRequest<'a> {
    /// `https://api.openai.com/v1` : `/audio/transcriptions` est ajouté.
    pub base_url: &'a str,
    pub key: &'a str,
    /// En-têtes et paramètres de requête fixes du provider (passerelle, `api-version`…).
    pub headers: &'a [(String, String)],
    pub query: &'a [(String, String)],
    pub model_id: &'a str,
    pub audio: &'a [u8],
    /// Nom de fichier envoyé (`audio.webm`) : le provider juge le format sur l'extension.
    pub filename: &'a str,
    pub mime_type: &'a str,
    /// Frontière du corps multipart (aléatoire, fournie par l'appelant).
    pub boundary: &'a str,
    pub timeout: Duration,
}

fn part_head(boundary: &str, name: &str, file: Option<(&str, &str)>) -> Vec<u8> {
    let mut s = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"");
    if let Some((filename, mime)) = file {
        s.push_str(&format!(
            "; filename=\"{filename}\"\r\nContent-Type: {mime}"
        ));
    }
    s.push_str("\r\n\r\n");
    s.into_bytes()
}

/// Le corps multipart : `model`, `response_format=json` et `file`.
pub fn multipart_body(r: &TranscribeRequest<'_>) -> Vec<u8> {
    let mut body = Vec::with_capacity(r.audio.len() + 512);
    for (name, value) in [("model", r.model_id), ("response_format", "json")] {
        body.extend(part_head(r.boundary, name, None));
        body.extend(value.as_bytes());
        body.extend(b"\r\n");
    }
    body.extend(part_head(
        r.boundary,
        "file",
        Some((r.filename, r.mime_type)),
    ));
    body.extend(r.audio);
    body.extend(format!("\r\n--{}--\r\n", r.boundary).into_bytes());
    body
}

/// Le provider rend le texte de l'enregistrement (vide : rien n'a été dit).
pub async fn transcribe(r: &TranscribeRequest<'_>) -> Result<String, String> {
    let http = neo_core::outbound::client_builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(r.timeout)
        .build()
        .unwrap_or_default();
    let resp = http
        .post(format!(
            "{}/audio/transcriptions",
            r.base_url.trim_end_matches('/')
        ))
        .bearer_auth(r.key)
        .query(r.query)
        .headers(extra_headers(r.headers))
        .header(
            reqwest::header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={}", r.boundary),
        )
        .body(multipart_body(r))
        .send()
        .await
        // The error text could carry request details: never shown.
        .map_err(|_| "could not reach the speech-to-text provider".to_owned())?;
    let code = resp.status().as_u16();
    let mut resp = resp;
    let mut buf: Vec<u8> = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|_| "the speech-to-text provider's answer was cut".to_owned())?
    {
        if buf.len() + chunk.len() > MAX_ANSWER_BYTES {
            return Err("the speech-to-text provider's answer is too large".into());
        }
        buf.extend_from_slice(&chunk);
    }
    let v: Value = serde_json::from_slice(&buf).unwrap_or(Value::Null);
    if !(200..300).contains(&code) {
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
            (401 | 403, _) => "the speech-to-text provider rejected the API key".to_owned(),
            (429, _) => "the speech-to-text provider is rate limiting requests".to_owned(),
            (c, Some(w)) => format!("the speech-to-text provider returned HTTP {c} ({w})"),
            (c, None) => format!("the speech-to-text provider returned HTTP {c}"),
        });
    }
    v["text"]
        .as_str()
        .map(|t| t.trim().to_owned())
        .ok_or_else(|| "the speech-to-text provider's answer holds no text".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_body_holds_the_model_the_format_and_the_file_between_boundaries() {
        let r = TranscribeRequest {
            base_url: "https://x",
            key: "k",
            headers: &[],
            query: &[],
            model_id: "whisper-1",
            audio: b"\x00\x01audio",
            filename: "audio.webm",
            mime_type: "audio/webm",
            boundary: "BND",
            timeout: Duration::from_secs(1),
        };
        let body = multipart_body(&r);
        let text = String::from_utf8_lossy(&body);
        assert!(text.starts_with(
            "--BND\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\nwhisper-1\r\n"
        ));
        assert!(text.contains("name=\"response_format\"\r\n\r\njson\r\n"));
        assert!(text.contains(
            "name=\"file\"; filename=\"audio.webm\"\r\nContent-Type: audio/webm\r\n\r\n"
        ));
        assert!(body.windows(7).any(|w| w == b"\x00\x01audio"));
        assert!(text.ends_with("\r\n--BND--\r\n"));
    }
}
