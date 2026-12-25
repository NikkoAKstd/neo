//! La retouche d'image (`image_api::edit`) contre un faux fournisseur local : les deux protocoles
//! (`/chat/completions` avec sortie image, `/images/edits` en multipart), le coût rapporté et les erreurs.
#![cfg(unix)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use neo_tools::image_api::{edit, Billed, EditApi, EditRequest};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const PNG: &[u8] =
    b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89";
const KEY: &str = "sk-edit-SECRET-0123456789";

fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}

/// Un serveur HTTP qui garde la dernière requête (ligne, en-têtes, corps) et répond `(status, body)`.
async fn fake(status: u16, body: Value) -> (String, Arc<Mutex<Vec<u8>>>) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = l.accept().await else {
                return;
            };
            let mut buf = Vec::new();
            let mut tmp = [0u8; 8192];
            loop {
                let n = sock.read(&mut tmp).await.unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
                if let Some(h) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..h]).to_ascii_lowercase();
                    let len = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length: "))
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    if buf.len() >= h + 4 + len {
                        break;
                    }
                }
            }
            *s2.lock().unwrap() = buf;
            let payload = body.to_string();
            let resp = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{payload}",
                payload.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
            let _ = sock.shutdown().await;
        }
    });
    (base, seen)
}

fn req<'a>(
    base: &'a str,
    api: EditApi,
    mask: Option<&'a [u8]>,
    marked: Option<&'a [u8]>,
) -> EditRequest<'a> {
    EditRequest {
        base_url: base,
        key: KEY,
        headers: &[],
        query: &[],
        model_id: "google/gemini-2.5-flash-image",
        prompt: "make the sky purple",
        api,
        image: PNG,
        mask,
        marked,
        max_bytes: 1024 * 1024,
        timeout: Duration::from_secs(10),
        site: None,
    }
}

#[tokio::test]
async fn the_chat_protocol_sends_the_image_and_reads_the_one_that_comes_back() {
    let out = b"\x89PNG\r\n\x1a\nresult";
    let (base, seen) = fake(
        200,
        json!({
            "choices": [{"message": {"role": "assistant", "content": "ok",
                "images": [{"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{}", b64(out))}}]}}],
            "usage": {"prompt_tokens": 12, "completion_tokens": 1290, "cost": 0.039}
        }),
    )
    .await;
    let marked = b"\x89PNG\r\n\x1a\nmarked";
    let mut billed = Billed::default();
    let got = edit(&req(&base, EditApi::Chat, None, Some(marked)), &mut billed)
        .await
        .unwrap();
    assert_eq!(got, out);
    assert_eq!(
        (billed.input, billed.output, billed.cost_nusd),
        (12, 1290, 39_000_000)
    );
    let raw = String::from_utf8_lossy(&seen.lock().unwrap()).into_owned();
    assert!(raw.starts_with("POST /chat/completions"), "{raw}");
    assert!(raw.to_ascii_lowercase().contains(&format!(
        "authorization: bearer {}",
        KEY.to_ascii_lowercase()
    )));
    let body: Value = serde_json::from_str(raw.split("\r\n\r\n").nth(1).unwrap()).unwrap();
    assert_eq!(body["modalities"], json!(["image", "text"]));
    assert_eq!(body["model"], "google/gemini-2.5-flash-image");
    let parts = body["messages"][0]["content"].as_array().unwrap();
    assert!(parts[0]["text"]
        .as_str()
        .unwrap()
        .contains("make the sky purple"));
    assert!(
        parts[0]["text"].as_str().unwrap().contains("red"),
        "a marked image says what the red is"
    );
    assert_eq!(
        parts[1]["image_url"]["url"],
        format!("data:image/png;base64,{}", b64(marked))
    );
}

#[tokio::test]
async fn the_images_protocol_is_a_multipart_with_the_mask() {
    let out = b"\x89PNG\r\n\x1a\nedited";
    let (base, seen) = fake(200, json!({"data": [{"b64_json": b64(out)}]})).await;
    let mask = b"\x89PNG\r\n\x1a\nmask!";
    let mut billed = Billed::default();
    let got = edit(&req(&base, EditApi::Images, Some(mask), None), &mut billed)
        .await
        .unwrap();
    assert_eq!(got, out);
    let raw = seen.lock().unwrap().clone();
    let text = String::from_utf8_lossy(&raw).into_owned();
    assert!(text.starts_with("POST /images/edits"), "{text}");
    assert!(text
        .to_ascii_lowercase()
        .contains("multipart/form-data; boundary=neo"));
    for needle in [
        "name=\"model\"",
        "name=\"prompt\"",
        "make the sky purple",
        "name=\"image\"; filename=\"image.png\"",
        "name=\"mask\"; filename=\"mask.png\"",
    ] {
        assert!(text.contains(needle), "{needle} in {text}");
    }
    assert!(
        raw.windows(mask.len()).any(|w| w == mask),
        "the mask bytes travel as they are"
    );
}

#[tokio::test]
async fn provider_errors_are_cleaned_and_never_carry_the_key() {
    let (base, _) = fake(401, json!({"error": {"message": format!("bad key {KEY}")}})).await;
    let e = edit(
        &req(&base, EditApi::Chat, None, None),
        &mut Billed::default(),
    )
    .await
    .unwrap_err();
    assert!(
        e.contains("rejected the API key") && !e.contains(KEY),
        "{e}"
    );
    let (base, _) = fake(400, json!({"error": {"message": "content policy"}})).await;
    let e = edit(
        &req(&base, EditApi::Chat, None, None),
        &mut Billed::default(),
    )
    .await
    .unwrap_err();
    assert!(
        e.contains("HTTP 400") && e.contains("content policy"),
        "{e}"
    );
    let (base, _) = fake(200, json!({"choices": [{"message": {"content": "sorry"}}]})).await;
    let e = edit(
        &req(&base, EditApi::Chat, None, None),
        &mut Billed::default(),
    )
    .await
    .unwrap_err();
    assert!(e.contains("holds no image"), "{e}");
}

#[test]
fn the_protocol_follows_the_setting_then_the_model() {
    assert_eq!(EditApi::choose("images", "anything"), EditApi::Images);
    assert_eq!(EditApi::choose("chat", "gpt-image-1"), EditApi::Chat);
    for m in ["gpt-image-1", "openai/gpt-image-1", "dall-e-2"] {
        assert_eq!(EditApi::choose("auto", m), EditApi::Images, "{m}");
    }
    for m in [
        "google/gemini-2.5-flash-image",
        "black-forest-labs/flux-1.1",
        "x",
    ] {
        assert_eq!(EditApi::choose("auto", m), EditApi::Chat, "{m}");
    }
}

#[tokio::test]
async fn a_declared_service_gets_the_image_as_multipart_or_raw_and_answers_with_one() {
    use neo_tools::image_api::service_call;
    let out = b"\x89PNG\r\n\x1a\ncutout";
    let (base, seen) = fake(200, json!({})).await;
    // The fake answers JSON: not an image, but the bytes come back untouched (the caller judges them).
    let got = service_call(
        &format!("{base}/api/remove"),
        "multipart",
        "file",
        PNG,
        Duration::from_secs(5),
        1 << 20,
    )
    .await
    .unwrap();
    assert_eq!(got, b"{}");
    let raw = seen.lock().unwrap().clone();
    let text = String::from_utf8_lossy(&raw).into_owned();
    assert!(text.starts_with("POST /api/remove"), "{text}");
    assert!(
        text.contains("name=\"file\"; filename=\"image.png\""),
        "{text}"
    );
    assert!(
        !text.to_ascii_lowercase().contains("authorization"),
        "no key goes to a local service"
    );
    assert!(raw.windows(PNG.len()).any(|w| w == PNG));
    let _ = out;
    let (base, seen) = fake(200, json!({})).await;
    service_call(
        &format!("{base}/up"),
        "raw",
        "file",
        PNG,
        Duration::from_secs(5),
        1 << 20,
    )
    .await
    .unwrap();
    let raw = seen.lock().unwrap().clone();
    let text = String::from_utf8_lossy(&raw).to_ascii_lowercase();
    assert!(text.contains("content-type: image/png"), "{text}");
    assert!(raw.ends_with(PNG), "the image is the whole body");
}

#[tokio::test]
async fn a_service_failure_or_an_oversized_answer_is_an_error() {
    use neo_tools::image_api::service_call;
    let (base, _) = fake(500, json!({"detail": "secret internals"})).await;
    let e = service_call(&base, "raw", "file", PNG, Duration::from_secs(5), 1 << 20)
        .await
        .unwrap_err();
    assert!(e.contains("HTTP 500") && !e.contains("secret"), "{e}");
    let (base, _) = fake(200, json!({"pad": "x".repeat(5000)})).await;
    let e = service_call(&base, "raw", "file", PNG, Duration::from_secs(5), 100)
        .await
        .unwrap_err();
    assert!(e.contains("larger than"), "{e}");
    let e = service_call(
        "http://127.0.0.1:1/x",
        "raw",
        "file",
        PNG,
        Duration::from_secs(2),
        100,
    )
    .await
    .unwrap_err();
    assert!(e.contains("could not reach"), "{e}");
}
