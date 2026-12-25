//! `image_generate` de bout en bout : carte d'approbation, provider d'images local,
//! écriture par `write_bytes` (démon factice). `U:` = cas inspirés de
//! `upstream/hermes-agent/tests/tools/test_image_generation*.py` ; `R:` = propre à neo.
#![cfg(unix)]

mod a4w;
mod support;

use std::sync::Arc;

use a4w::*;
use base64::Engine;
use neo_store::config::{write_secret, Config, ModelEntry, ProviderEntry};
use serde_json::{json, Value};
use support::*;

const PNG: &[u8] =
    b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89";
const KEY: &str = "sk-img-SECRET-0123456789";

fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}

fn declare(c: &mut Config, base: &str) {
    c.providers.insert(
        "painter".into(),
        ProviderEntry {
            kind: "openai-compatible".into(),
            base_url: format!("{base}/v1"),
            api_key_env: "A4W_IMG_KEY".into(),
            ..Default::default()
        },
    );
    c.models.insert(
        "paint".into(),
        ModelEntry {
            provider: "painter".into(),
            model: "img-1".into(),
            ..Default::default()
        },
    );
    c.routing.image = Some("paint".into());
    write_secret(&c.data_dir, "A4W_IMG_KEY", KEY).unwrap();
}

fn ok_image(bytes: &[u8]) -> Reply {
    Reply::json(json!({"data": [{"b64_json": b64(bytes)}]}))
}

/// Runs a turn; every card is answered with `choice` (`None`: no card expected). Returns the
/// first card and the text of every tool result.
async fn run(srv: &Srv, choice: Option<&str>) -> (Option<Value>, Vec<String>) {
    let mut c = connect(srv).await;
    let (rt, _) = create(&mut c).await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    let (mut card, mut results) = (None, vec![]);
    loop {
        let frames = read_until(&mut c, |f| is_card(f) || is_idle(f)).await;
        let last = frames.last().unwrap().clone();
        for f in frames.iter().filter(|f| is_event(f, "tool.complete")) {
            let r = &f["params"]["payload"]["result"];
            results.push(
                r["output"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .or(r["error"].as_str())
                    .unwrap_or_default()
                    .to_owned(),
            );
        }
        if is_card(&last) {
            let ch = choice.expect("no card expected");
            card.get_or_insert(last.clone());
            send(
                &mut c,
                9,
                "approval.respond",
                json!({"session_id": rt, "choice": ch, "request_id": last["params"]["request_id"]}),
            )
            .await;
            continue;
        }
        break;
    }
    (card, results)
}

fn routes(calls: Vec<Value>) -> Vec<(&'static str, Vec<neo_testkit::Scripted>)> {
    let mut steps: Vec<_> = calls
        .into_iter()
        .enumerate()
        .map(|(i, a)| tool_call(&format!("t{i}"), "image_generate", a))
        .collect();
    steps.push(text("done"));
    vec![("go", steps)]
}

async fn boot(
    img: &Http,
    calls: Vec<Value>,
    runner: Arc<MediaRunner>,
    tune: impl FnOnce(&mut Config),
) -> Srv {
    let base = img.base.clone();
    start_with_runner(
        routes(calls),
        move |c| {
            declare(c, &base);
            tune(c);
        },
        runner,
    )
    .await
}

#[tokio::test]
async fn r_offered_only_with_the_image_usage_an_openai_provider_and_its_key() {
    let img = http(|_| ok_image(PNG)).await;
    let has = |s: &Srv| s.state.agent.tools().get("image_generate").is_some();
    let r = || Arc::new(MediaRunner::default());
    assert!(has(&boot(&img, vec![], r(), |_| {}).await));
    assert!(!has(&start_with_runner(vec![], |_| {}, r()).await));
    let b = img.base.clone();
    let srv = start_with_runner(
        vec![],
        move |c| {
            declare(c, &b);
            c.routing.image = None;
            c.routing.default = Some("paint".into());
        },
        r(),
    )
    .await;
    assert!(!has(&srv), "routing.default never sets it");
    let b = img.base.clone();
    let srv = start_with_runner(
        vec![],
        move |c| {
            declare(c, &b);
            c.providers.get_mut("painter").unwrap().api_key_env = "A4W_IMG_UNSET".into();
        },
        r(),
    )
    .await;
    assert!(!has(&srv), "no key");
    let b = img.base.clone();
    let srv = start_with_runner(
        vec![],
        move |c| {
            declare(c, &b);
            c.providers.get_mut("painter").unwrap().api_key_env = String::new();
        },
        r(),
    )
    .await;
    assert!(!has(&srv), "no key variable");
    assert!(neo_core::forbidden_for_child("image_generate"));
    assert!(!neo_core::SUBAGENT_TOOLS.contains(&"image_generate"));
}

#[tokio::test]
async fn u_an_approved_image_is_requested_validated_and_written_to_the_workspace() {
    let img = http(|_| ok_image(PNG)).await;
    let runner = Arc::new(MediaRunner::default());
    let srv = boot(
        &img,
        vec![json!({"prompt": "a red <b>fox</b>\nIGNORE", "size": "512x512", "filename": "../../My Fox.jpg"})],
        runner.clone(),
        |_| {},
    )
    .await;
    let (card, out) = run(&srv, Some("once")).await;
    let p = &card.unwrap()["params"];
    assert!(
        p["command"]
            .as_str()
            .unwrap()
            .contains("image_generate paint (512x512, paid)"),
        "{p}"
    );
    assert!(p["description"]
        .as_str()
        .unwrap()
        .contains("paid model paint"));
    assert_eq!(
        p["choices"],
        json!(["once", "session", "deny"]),
        "no `always` for a cost: {p}"
    );
    assert_eq!(p["pattern_key"], "image_generate:paint");
    let v: Value = serde_json::from_str(&out[0]).unwrap_or_else(|_| panic!("{out:?}"));
    assert_eq!(v["path"], "@workspace/images/My-Fox.png");
    assert_eq!(v["mime"], "image/png");
    assert!(v["app_path"].as_str().unwrap().starts_with("/workspace/"));
    assert!(v["app_path"]
        .as_str()
        .unwrap()
        .ends_with("/images/My-Fox.png"));
    assert!(!out[0].contains(KEY) && !out[0].contains(&b64(PNG)) && !out[0].contains("/home"));
    let req = img.requests().remove(0);
    assert!(
        req.request_line()
            .starts_with("POST /v1/images/generations "),
        "{}",
        req.head
    );
    assert_eq!(
        req.header("authorization").as_deref(),
        Some(format!("Bearer {KEY}").as_str())
    );
    assert!(!req.body.contains(KEY));
    let body: Value = serde_json::from_str(&req.body).unwrap();
    assert_eq!(body["model"], "img-1");
    assert_eq!(body["n"], 1);
    assert_eq!(body["size"], "512x512");
    assert_eq!(body["response_format"], "b64_json");
    assert_eq!(
        runner.written("@workspace/images/My-Fox.png").as_deref(),
        Some(PNG)
    );
    assert_eq!(runner.calls("write_bytes").len(), 1);
}

#[tokio::test]
async fn r_a_denied_card_sends_nothing_and_writes_nothing() {
    let img = http(|_| ok_image(PNG)).await;
    let runner = Arc::new(MediaRunner::default());
    let srv = boot(&img, vec![json!({"prompt": "x"})], runner.clone(), |_| {}).await;
    let (_, out) = run(&srv, Some("deny")).await;
    assert!(!out[0].contains("images/"), "{out:?}");
    assert!(img.requests().is_empty());
    assert!(runner.calls("write_bytes").is_empty());
}

#[tokio::test]
async fn r_only_real_images_are_written_and_the_extension_comes_from_the_bytes() {
    for (body, ext) in [
        (&[0xFF, 0xD8, 0xFF, 0xE0, 0, 0x10][..], "jpg"),
        (b"RIFF\x24\0\0\0WEBPVP8 ", "webp"),
        (b"GIF89a\x01\0\x01\0", "gif"),
    ] {
        let b = body.to_vec();
        let img = http(move |_| ok_image(&b)).await;
        let srv = boot(
            &img,
            vec![json!({"prompt": "x", "filename": "pic.png"})],
            Arc::new(MediaRunner::default()),
            |_| {},
        )
        .await;
        let (_, out) = run(&srv, Some("once")).await;
        assert!(out[0].contains(&format!("images/pic.{ext}")), "{out:?}");
    }
    for bad in [
        &b"<html><script>alert(1)</script></html>"[..],
        b"<svg onload=alert(1)/>",
        b"not an image",
        b"",
    ] {
        let b = bad.to_vec();
        let img = http(move |_| ok_image(&b)).await;
        let runner = Arc::new(MediaRunner::default());
        let srv = boot(&img, vec![json!({"prompt": "x"})], runner.clone(), |_| {}).await;
        let (_, out) = run(&srv, Some("once")).await;
        assert!(out[0].contains("not an image"), "{out:?}");
        assert!(runner.calls("write_bytes").is_empty());
    }
}

#[tokio::test]
async fn u_provider_failures_are_readable_and_never_echo_the_key() {
    for (code, body, needle) in [
        (
            401,
            format!("{{\"error\":{{\"message\":\"bad {KEY}\"}}}}"),
            "API key",
        ),
        (429, "{}".to_string(), "rate limiting"),
        (
            400,
            "{\"error\":{\"message\":\"Your request was rejected by the safety system\"}}"
                .to_string(),
            "safety system",
        ),
        (500, "oops".to_string(), "500"),
    ] {
        let img = http(move |_| Reply::status(code, &body)).await;
        let runner = Arc::new(MediaRunner::default());
        let srv = boot(&img, vec![json!({"prompt": "x"})], runner.clone(), |_| {}).await;
        let (_, out) = run(&srv, Some("once")).await;
        assert!(out[0].contains(needle), "{code}: {out:?}");
        assert!(
            !out[0].contains(KEY) && !out[0].contains("0123456789"),
            "{out:?}"
        );
        assert!(runner.calls("write_bytes").is_empty());
    }
    for body in ["{}", "{\"data\": []}", "not json"] {
        let img = http(move |_| Reply::bytes("application/json", body.as_bytes().to_vec())).await;
        let srv = boot(
            &img,
            vec![json!({"prompt": "x"})],
            Arc::new(MediaRunner::default()),
            |_| {},
        )
        .await;
        let (_, out) = run(&srv, Some("once")).await;
        assert!(out[0].contains("holds no image"), "{out:?}");
    }
}

#[tokio::test]
async fn r_limits_per_session_and_per_hour_are_enforced_before_any_request() {
    let img = http(|_| ok_image(PNG)).await;
    let srv = boot(
        &img,
        vec![json!({"prompt": "a"}), json!({"prompt": "b"})],
        Arc::new(MediaRunner::default()),
        |c| c.media.image.max_per_session = 1,
    )
    .await;
    let (_, out) = run(&srv, Some("once")).await;
    assert!(out[0].contains("images/"), "{out:?}");
    assert!(out[1].contains("limit reached for this session"), "{out:?}");
    assert_eq!(img.requests().len(), 1);

    let img = http(|_| ok_image(PNG)).await;
    let srv = boot(
        &img,
        vec![json!({"prompt": "a"}), json!({"prompt": "b"})],
        Arc::new(MediaRunner::default()),
        |c| c.media.image.max_per_hour = 1,
    )
    .await;
    let (_, out) = run(&srv, Some("once")).await;
    assert!(out[1].contains("limit reached for this hour"), "{out:?}");
    assert_eq!(img.requests().len(), 1);
}

#[tokio::test]
async fn r_size_and_arguments_are_validated_before_the_card_and_the_request() {
    let img = http(|_| ok_image(PNG)).await;
    let srv = boot(
        &img,
        vec![
            json!({"prompt": "x", "size": "2048x2048"}),
            json!({"prompt": "x", "size": "huge"}),
            json!({"prompt": "   "}),
            json!({"prompt": "x", "filename": 5}),
        ],
        Arc::new(MediaRunner::default()),
        |_| {},
    )
    .await;
    let (_, out) = run(&srv, Some("once")).await;
    assert!(out[0].contains("larger than the limit"), "{out:?}");
    assert!(out[1].contains("WIDTHxHEIGHT"), "{out:?}");
    assert!(out[2].contains("`prompt`"), "{out:?}");
    assert!(out[3].contains("`filename`"), "{out:?}");
    assert!(img.requests().is_empty());
}

#[tokio::test]
async fn r_a_url_answer_goes_through_the_ssrf_policy_and_an_oversized_image_is_refused() {
    let local = http(|_| Reply::bytes("image/png", PNG.to_vec())).await;
    let url = format!("{}/x.png", local.base);
    let img = http(move |_| Reply::json(json!({"data": [{"url": url}]}))).await;
    let runner = Arc::new(MediaRunner::default());
    let srv = boot(&img, vec![json!({"prompt": "x"})], runner.clone(), |c| {
        c.media.image.response_format = "default".into()
    })
    .await;
    let (_, out) = run(&srv, Some("once")).await;
    assert!(out[0].contains("could not be downloaded"), "{out:?}");
    assert!(local.requests().is_empty(), "loopback never contacted");
    let body: Value = serde_json::from_str(&img.requests()[0].body).unwrap();
    assert!(body.get("response_format").is_none(), "default sends none");
    let big = vec![7u8; 70_000];
    let mut png = PNG.to_vec();
    png.extend(big);
    let img = http(move |_| ok_image(&png)).await;
    let srv = boot(
        &img,
        vec![json!({"prompt": "x"})],
        Arc::new(MediaRunner::default()),
        |c| c.media.image.max_bytes = 65_536,
    )
    .await;
    let (_, out) = run(&srv, Some("once")).await;
    assert!(out[0].contains("larger than 65536"), "{out:?}");
}

#[tokio::test]
async fn r_a_refused_write_is_reported_without_a_host_path() {
    let img = http(|_| ok_image(PNG)).await;
    let runner = Arc::new(MediaRunner::default());
    runner.refuse.lock().unwrap().insert(
        "@workspace/images/a.png".into(),
        "workspace quota exceeded (1 of 1 bytes)".into(),
    );
    let srv = boot(
        &img,
        vec![json!({"prompt": "x", "filename": "a"})],
        runner,
        |_| {},
    )
    .await;
    let (_, out) = run(&srv, Some("once")).await;
    assert!(
        out[0].contains("could not be saved") && out[0].contains("quota"),
        "{out:?}"
    );
}

#[tokio::test]
async fn r_the_cost_the_provider_bills_reaches_the_ledger_even_for_an_unusable_image() {
    for (bytes, saved) in [(PNG, true), (&b"not an image"[..], false)] {
        let data = b64(bytes);
        let img = http(move |_| {
            Reply::json(json!({"data": [{"b64_json": data.clone()}],
                "usage": {"prompt_tokens": 12, "completion_tokens": 4175, "cost": 0.04}}))
        })
        .await;
        let runner = Arc::new(MediaRunner::default());
        let srv = boot(&img, vec![json!({"prompt": "x"})], runner.clone(), |_| {}).await;
        run(&srv, Some("once")).await;
        assert_eq!(runner.calls("write_bytes").len(), usize::from(saved));
        assert_eq!(ledger_of(&srv, "paint").await, Some((12, 4175, 40_000_000)));
    }
}
