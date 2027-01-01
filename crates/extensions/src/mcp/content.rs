//! Résultat d'un `tools/call` et son rendu en texte d'outil.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{McpError, MCP_OUTPUT_MAX_BYTES};

/// The `type` of an item neo adds to a result (see [`super::McpGate::keep`]). A server that sends one only gets its
/// text shown, as a `text` item does.
pub const NOTE: &str = "neo_note";

/// Le résultat d'un `tools/call` tel que reçu (champs lus avec tolérance).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct McpCallResult {
    #[serde(default)]
    pub content: Vec<Value>,
    #[serde(
        default,
        rename = "structuredContent",
        skip_serializing_if = "Option::is_none"
    )]
    pub structured_content: Option<Value>,
    #[serde(default, rename = "isError")]
    pub is_error: bool,
}

impl McpCallResult {
    /// Lit un `result` de `tools/call` ; `content` absent vaut vide, `isError` non booléen
    /// vaut faux.
    pub(crate) fn from_result(v: &Value) -> Result<Self, McpError> {
        let content = match v.get("content") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(a)) => a.clone(),
            Some(_) => return Err(McpError::Protocol("invalid tools/call result".into())),
        };
        let structured_content = v.get("structuredContent").filter(|s| !s.is_null()).cloned();
        let is_error = v.get("isError").and_then(Value::as_bool).unwrap_or(false);
        Ok(McpCallResult {
            content,
            structured_content,
            is_error,
        })
    }
}

/// Rend un résultat : éléments `text` concaténés (`\n`), autres éléments remplacés par
/// `[<type> omis : <mime>, <n> octets]`, `structuredContent` en JSON s'il n'y a aucun
/// texte, sortie bornée à [`MCP_OUTPUT_MAX_BYTES`] (début et fin gardés). `isError` →
/// `Err(texte)`.
pub fn render_call_result(r: &McpCallResult) -> Result<String, String> {
    render_redacted(r, &[]).0
}

/// Comme [`render_call_result`], chaque élément expurgé de `secrets` **avant** la coupe ;
/// rend aussi si la sortie a été coupée.
pub(crate) fn render_redacted(
    r: &McpCallResult,
    secrets: &[String],
) -> (Result<String, String>, bool) {
    let mut parts: Vec<String> = Vec::new();
    let mut has_text = false;
    for item in &r.content {
        let kind = item.get("type").and_then(Value::as_str).unwrap_or("");
        // A note of neo's own (where a file was kept): shown, but not the connector's text.
        if kind == NOTE {
            parts.push(str_field(item, "text").unwrap_or("").to_string());
            continue;
        }
        if kind == "text" {
            has_text = true;
            parts.push(
                item.get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            );
            continue;
        }
        // A link: what it is, and its address, so that the agent can ask the connector for the file.
        if kind == "resource_link" {
            parts.push(link(item, secrets));
            continue;
        }
        let (mime, bytes) = match kind {
            "image" | "audio" => (str_field(item, "mimeType"), b64_len(item.get("data"))),
            "resource" => {
                let res = item.get("resource").unwrap_or(&Value::Null);
                let n = match res.get("text").and_then(Value::as_str) {
                    Some(t) => t.len() as u64,
                    None => b64_len(res.get("blob")),
                };
                (str_field(res, "mimeType"), n)
            }
            _ => (None, 0),
        };
        let kind = if kind.is_empty() { "unknown" } else { kind };
        parts.push(format!(
            "[{} omis : {}, {bytes} octets]",
            label(&super::redact(kind, secrets)),
            label(&super::redact(mime.unwrap_or("unknown"), secrets))
        ));
    }
    if !has_text {
        // Limite : expurgé après `to_string()` ; un secret contenant `"` ou `\` y est
        // échappé et n'est plus reconnu (rare pour un jeton).
        if let Some(s) = &r.structured_content {
            parts.push(s.to_string());
        }
    }
    let joined = parts
        .iter()
        .map(|p| super::redact(p, secrets))
        .collect::<Vec<_>>()
        .join("\n");
    let truncated = joined.len() > MCP_OUTPUT_MAX_BYTES;
    let text = head_tail(joined, MCP_OUTPUT_MAX_BYTES);
    let out = if r.is_error {
        if text.trim().is_empty() {
            Err("MCP tool returned an error".into())
        } else {
            Err(text)
        }
    } else {
        Ok(text)
    };
    (out, truncated)
}

fn link(item: &Value, secrets: &[String]) -> String {
    let field = |k: &str, max: usize| {
        let v = super::redact(str_field(item, k).unwrap_or(""), secrets);
        clean(&v, max)
    };
    let (name, mime, uri) = (field("name", 120), field("mimeType", 64), field("uri", 500));
    let mut said = vec![if name.is_empty() {
        "no name".into()
    } else {
        name
    }];
    if !mime.is_empty() {
        said.push(mime);
    }
    if let Some(size) = item.get("size").and_then(Value::as_u64) {
        said.push(format!("{size} bytes"));
    }
    format!(
        "[link to a file, not downloaded: {} | {uri}]",
        said.join(", ")
    )
}

fn str_field<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

/// Étiquette venue du serveur (type, mime) : 64 octets au plus, caractères de contrôle et
/// crochets remplacés (la ligne reste une seule ligne lisible).
fn label(s: &str) -> String {
    clean(s, 64)
}

fn clean(s: &str, max: usize) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| {
            if c.is_control() || c == '[' || c == ']' {
                '?'
            } else {
                c
            }
        })
        .collect();
    super::clip(&cleaned, max)
}

/// Octets décodés d'une chaîne base64 (estimation exacte pour une entrée bien formée).
fn b64_len(v: Option<&Value>) -> u64 {
    let Some(s) = v.and_then(Value::as_str) else {
        return 0;
    };
    let s = s.trim_end();
    let pad = s.bytes().rev().take_while(|&b| b == b'=').count();
    let n = s.len() - pad;
    (n as u64 * 3) / 4
}

/// Garde le début et la fin de `s` dans `max` octets, avec un marqueur.
pub(crate) fn head_tail(s: String, max: usize) -> String {
    if s.len() <= max {
        return s;
    }
    let marker_len = format!("\n[... {} bytes omitted ...]\n", s.len()).len();
    let room = max.saturating_sub(marker_len);
    let mut head = room / 2;
    while !s.is_char_boundary(head) {
        head -= 1;
    }
    let mut tail = s.len() - (room - room / 2);
    while !s.is_char_boundary(tail) {
        tail += 1;
    }
    let marker = format!("\n[... {} bytes omitted ...]\n", tail - head);
    let mut out = String::with_capacity(max);
    out.push_str(&s[..head]);
    out.push_str(&marker);
    out.push_str(&s[tail..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_link_to_a_file_says_what_it_is_and_where() {
        let item = json!({"type": "resource_link", "name": "Q3 [draft]\n", "mimeType": "application/pdf",
            "size": 1200, "uri": "crm://files/7?key=SECRET123"});
        let result = McpCallResult {
            content: vec![item],
            ..McpCallResult::default()
        };
        assert_eq!(
            render_redacted(&result, &["SECRET123".into()]).0.unwrap(),
            "[link to a file, not downloaded: Q3 ?draft??, application/pdf, 1200 bytes | crm://files/7?key=***]"
        );
    }
}
