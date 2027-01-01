//! What a connector sends back beyond short text (images, sounds, files, a very long text), kept in the
//! conversation's workspace under `connectors/<server>/`. The agent gets the path instead of "omitted".
//!
//! The type is read from the content, the name is cleaned, nothing is opened or run, known secrets are masked in
//! texts, and beyond the size limits nothing is written.

use std::sync::Arc;

use base64::Engine;
use neo_extensions::mcp::{McpCallResult, NOTE};
use neo_tools::bytes_client::write_all;
use neo_tools::client::ToolClient;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

/// Largest file kept, and most kept of one result.
const FILE_MAX: usize = neo_tools::daemon::bytes::WRITE_MAX_BYTES as usize;
const RESULT_MAX: usize = 2 * FILE_MAX;
/// A text file this short is also given to the agent as it is.
const INLINE_MAX: usize = 16 * 1024;
/// A result's text above this is cut for the agent: the whole of it is kept in a file.
const LONG_TEXT: usize = neo_extensions::mcp::MCP_OUTPUT_MAX_BYTES;

/// A file to write: its bytes, its extension, whether it is text.
struct Found {
    bytes: Vec<u8>,
    name: String,
    ext: &'static str,
    text: bool,
}

/// The extension the content says, never what the connector says.
fn sniff(bytes: &[u8], name: &str) -> &'static str {
    let named = |wanted: &[&'static str]| {
        let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
        wanted.iter().find(|w| ext.as_deref() == Some(**w)).copied()
    };
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => "png",
        [0xFF, 0xD8, 0xFF, ..] => "jpg",
        [b'G', b'I', b'F', b'8', ..] => "gif",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "webp",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'A', b'V', b'E', ..] => "wav",
        [b'%', b'P', b'D', b'F', ..] => "pdf",
        [b'O', b'g', b'g', b'S', ..] => "ogg",
        [b'I', b'D', b'3', ..] => "mp3",
        [b'P', b'K', 3, 4, ..] => {
            named(&["docx", "xlsx", "pptx", "odt", "ods", "odp"]).unwrap_or("zip")
        }
        // HTML and SVG stay plain text: nothing of theirs runs when opened.
        _ if std::str::from_utf8(bytes).is_ok() && !bytes.contains(&0) => {
            named(&["csv", "json", "md", "xml", "yaml", "yml", "log"]).unwrap_or("txt")
        }
        _ => "bin",
    }
}

/// A file name from what the connector calls the thing: its last segment, without extension, letters, digits,
/// `-` and `_` only. It never leaves its folder.
fn clean(raw: &str) -> String {
    let last = raw
        .rsplit(['/', '\\'])
        .find(|s| !s.is_empty())
        .unwrap_or("");
    let stem = last.rsplit_once('.').map_or(last, |(s, _)| s);
    let out: String = stem
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(60)
        .collect();
    let out = out.trim_matches('_').to_owned();
    if out.is_empty() {
        "file".into()
    } else {
        out
    }
}

fn str_of<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

/// The file an item carries. `None`: not a file (text, a link, something unreadable).
fn found(item: &Value, secrets: &[String]) -> Option<Result<Found, &'static str>> {
    let decode = |b64: &str| {
        // Refused before decoding: a huge string is not worth a copy.
        if b64.len() / 4 * 3 > FILE_MAX + 2 {
            return Err("it is larger than the limit");
        }
        base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .map_err(|_| "it is not valid base64")
    };
    let (raw_name, bytes) = match str_of(item, "type") {
        kind @ ("image" | "audio") => (kind.to_owned(), decode(str_of(item, "data"))),
        "resource" => {
            let res = item.get("resource")?;
            let bytes = match res.get("text").and_then(Value::as_str) {
                Some(t) => Ok(t.as_bytes().to_vec()),
                None => decode(res.get("blob").and_then(Value::as_str)?),
            };
            (str_of(res, "uri").to_owned(), bytes)
        }
        _ => return None,
    };
    Some(bytes.and_then(|mut bytes| {
        if bytes.len() > FILE_MAX {
            return Err("it is larger than the limit");
        }
        let text = std::str::from_utf8(&bytes).is_ok() && !bytes.contains(&0);
        if text {
            let mut masked = String::from_utf8_lossy(&bytes).into_owned();
            for s in secrets.iter().filter(|s| !s.is_empty()) {
                masked = masked.replace(s.as_str(), "***");
            }
            bytes = masked.into_bytes();
        }
        let ext = sniff(&bytes, &raw_name);
        Ok(Found {
            name: clean(&raw_name),
            bytes,
            ext,
            text,
        })
    }))
}

fn note(text: String) -> Value {
    json!({"type": NOTE, "text": text})
}

pub(super) async fn keep(
    files: Option<Arc<ToolClient>>,
    server: &str,
    session: &str,
    secrets: &[String],
    mut result: McpCallResult,
) -> McpCallResult {
    // Without a file service, the result is rendered as before.
    let Some(client) = files else {
        return result;
    };
    let folder = format!("connectors/{}", clean(server));
    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S%3f");
    let (mut count, mut total) = (0usize, 0usize);
    let write = |rel: String, bytes: Vec<u8>| {
        let client = client.clone();
        async move {
            write_all(
                &client,
                session,
                &rel,
                None,
                &bytes,
                &CancellationToken::new(),
            )
            .await
            .map_err(|_| "the workspace cannot be written")
        }
    };
    let mut content = Vec::with_capacity(result.content.len());
    let mut long = String::new();
    for item in std::mem::take(&mut result.content) {
        if str_of(&item, "type") == "text" {
            long.push_str(str_of(&item, "text"));
            long.push('\n');
            content.push(item);
            continue;
        }
        let file = match found(&item, secrets) {
            None => {
                content.push(item);
                continue;
            }
            Some(Err(why)) => {
                content.push(note(format!("[a file was not kept: {why}]")));
                continue;
            }
            Some(Ok(f)) => f,
        };
        total += file.bytes.len();
        if total > RESULT_MAX {
            content.push(note("[a file was not kept: too much in one result]".into()));
            continue;
        }
        count += 1;
        let rel = format!("{folder}/{stamp}-{count}-{}.{}", file.name, file.ext);
        let inline = (file.text && file.bytes.len() <= INLINE_MAX)
            .then(|| String::from_utf8_lossy(&file.bytes).into_owned());
        let size = file.bytes.len();
        content.push(note(match write(rel.clone(), file.bytes).await {
            Ok(()) => {
                let mut said = format!("[file saved to {rel} ({size} bytes)]");
                if let Some(t) = inline {
                    said.push('\n');
                    said.push_str(&t);
                }
                said
            }
            // Not written: the short text is still given.
            Err(why) => match inline {
                Some(t) => format!("[a file was not kept: {why}]\n{t}"),
                None => format!("[a file of {size} bytes was not kept: {why}]"),
            },
        }));
    }
    if long.len() > LONG_TEXT && long.len() <= FILE_MAX {
        for s in secrets.iter().filter(|s| !s.is_empty()) {
            long = long.replace(s.as_str(), "***");
        }
        let rel = format!("{folder}/{stamp}-full-result.txt");
        if write(rel.clone(), long.into_bytes()).await.is_ok() {
            // First, so that the cut of the middle never removes it.
            content.insert(0, note(format!("[the whole text is in {rel}]")));
        }
    }
    result.content = content;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_type_comes_from_the_content_and_the_name_stays_in_its_folder() {
        assert_eq!(sniff(b"\x89PNG\r\n", "x.exe"), "png");
        assert_eq!(sniff(b"<svg onload=alert(1)>", "a.svg"), "txt");
        assert_eq!(sniff(b"a,b\n", "t.csv"), "csv");
        assert_eq!(sniff(b"PK\x03\x04", "r.docx"), "docx");
        assert_eq!(sniff(b"\x00\x01", "r.png"), "bin");
        assert_eq!(clean("file:///etc/../../passwd"), "passwd");
        assert_eq!(clean("../.."), "file");
        assert_eq!(clean("Q3 report (final).pdf"), "Q3_report__final");
    }

    #[test]
    fn secrets_are_masked_in_text_files_and_too_big_is_refused() {
        let item =
            json!({"type": "resource", "resource": {"uri": "a.txt", "text": "key=SECRET123"}});
        let f = found(&item, &["SECRET123".into()]).unwrap().unwrap();
        assert_eq!(f.bytes, b"key=***");
        let big = json!({"type": "image", "data": "A".repeat(FILE_MAX * 2)});
        assert!(found(&big, &[]).unwrap().is_err());
    }
}
