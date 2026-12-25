//! `video_generate` de bout en bout : carte d'approbation, provider de vidéos local (API asynchrone),
//! écriture par `write_bytes` (démon factice). `R:` = propre à neo.
#![cfg(unix)]

mod a4w;
mod support;

use std::sync::Arc;

use a4w::*;
use neo_store::config::{write_secret, Config, ModelEntry, ProviderEntry};
use serde_json::{json, Value};
use support::*;

const MP4: &[u8] = b"\0\0\0\x18ftypisom\0\0\x02\0isomiso2mp41";
const KEY: &str = "sk-vid-SECRET-0123456789";

fn declare(c: &mut Config, base: &str) {
    c.providers.insert(
        "filmer".into(),
        ProviderEntry {
            kind: "openai-compatible".into(),
            base_url: format!("{base}/v1"),
            api_key_env: "A4W_VID_KEY".into(),
            ..Default::default()
        },
    );
    c.models.insert(
        "film".into(),
        ModelEntry {
            provider: "filmer".into(),
            model: "vid-1".into(),
            ..Default::default()
        },
    );
    c.routing.video = Some("film".into());
    write_secret(&c.data_dir, "A4W_VID_KEY", KEY).unwrap();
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
        .map(|(i, a)| tool_call(&format!("t{i}"), "video_generate", a))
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

/// A provider that accepts the job, says `in_progress` once, then `completed`, then serves `bytes`.
async fn provider(bytes: Vec<u8>) -> Http {
    let polls = std::sync::atomic::AtomicU32::new(0);
    http(move |req| {
        let line = req.request_line();
        if line.starts_with("POST /v1/videos ") {
            Reply::json(json!({"id": "vid_1", "status": "queued"}))
        } else if line.starts_with("GET /v1/videos/vid_1/content ") {
            Reply::bytes("video/mp4", bytes.clone())
        } else if line.starts_with("GET /v1/videos/vid_1 ") {
            let n = polls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Reply::json(
                json!({"id": "vid_1", "status": if n == 0 { "in_progress" } else { "completed" }}),
            )
        } else {
            Reply::status(404, "{}")
        }
    })
    .await
}

fn faster(c: &mut Config) {
    c.media.video.poll_s = 1;
}

#[tokio::test]
async fn r_offered_only_with_the_video_usage_an_openai_provider_and_its_key() {
    let vid = provider(MP4.to_vec()).await;
    let has = |s: &Srv| s.state.agent.tools().get("video_generate").is_some();
    let r = || Arc::new(MediaRunner::default());
    assert!(has(&boot(&vid, vec![], r(), |_| {}).await));
    assert!(!has(&start_with_runner(vec![], |_| {}, r()).await));
    let b = vid.base.clone();
    let srv = start_with_runner(
        vec![],
        move |c| {
            declare(c, &b);
            c.routing.video = None;
            c.routing.default = Some("film".into());
        },
        r(),
    )
    .await;
    assert!(!has(&srv), "routing.default never sets it");
    let b = vid.base.clone();
    let srv = start_with_runner(
        vec![],
        move |c| {
            declare(c, &b);
            c.providers.get_mut("filmer").unwrap().api_key_env = "A4W_VID_UNSET".into();
        },
        r(),
    )
    .await;
    assert!(!has(&srv), "no key");
    assert!(neo_core::forbidden_for_child("video_generate"));
    assert!(!neo_core::SUBAGENT_TOOLS.contains(&"video_generate"));
}

#[tokio::test]
async fn r_an_approved_video_is_submitted_polled_downloaded_and_written() {
    let vid = provider(MP4.to_vec()).await;
    let runner = Arc::new(MediaRunner::default());
    let srv = boot(
        &vid,
        vec![json!({"prompt": "a red fox", "size": "640x360", "seconds": 2, "filename": "../../My Fox.webm"})],
        runner.clone(),
        faster,
    )
    .await;
    let (card, out) = run(&srv, Some("once")).await;
    let p = &card.unwrap()["params"];
    assert!(
        p["command"]
            .as_str()
            .unwrap()
            .contains("video_generate film (640x360, 2s, paid)"),
        "{p}"
    );
    assert_eq!(p["choices"], json!(["once", "session", "deny"]), "{p}");
    assert_eq!(p["pattern_key"], "video_generate:film");
    let v: Value = serde_json::from_str(&out[0]).unwrap_or_else(|_| panic!("{out:?}"));
    assert_eq!(v["path"], "@workspace/videos/My-Fox.mp4");
    assert_eq!(v["mime"], "video/mp4");
    // The video is also an artifact of the session, pointing to the workspace file.
    assert_eq!(v["artifact"]["kind"], "video", "{v}");
    let list = srv
        .state
        .store
        .artifact_list(neo_store::ArtifactQuery {
            kind: Some("video".into()),
            limit: 10,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].title, "a red fox");
    let content = srv
        .state
        .store
        .artifact_version(&list[0].id, None)
        .await
        .unwrap()
        .content;
    assert_eq!(content, v["app_path"].as_str().unwrap());
    assert!(!out[0].contains(KEY) && !out[0].contains("/home"));
    let reqs = vid.requests();
    assert!(reqs[0].request_line().starts_with("POST /v1/videos "));
    assert_eq!(
        reqs[0].header("authorization").as_deref(),
        Some(format!("Bearer {KEY}").as_str())
    );
    let body: Value = serde_json::from_str(&reqs[0].body).unwrap();
    assert_eq!(body["model"], "vid-1");
    assert_eq!(body["size"], "640x360");
    assert_eq!(body["seconds"], "2");
    assert!(!reqs[0].body.contains(KEY));
    assert!(reqs
        .last()
        .unwrap()
        .request_line()
        .starts_with("GET /v1/videos/vid_1/content "));
    assert_eq!(
        runner.written("@workspace/videos/My-Fox.mp4").as_deref(),
        Some(MP4)
    );
}

#[tokio::test]
async fn r_a_denied_card_sends_nothing_and_writes_nothing() {
    let vid = provider(MP4.to_vec()).await;
    let runner = Arc::new(MediaRunner::default());
    let srv = boot(&vid, vec![json!({"prompt": "x"})], runner.clone(), faster).await;
    let _ = run(&srv, Some("deny")).await;
    assert!(vid.requests().is_empty());
    assert!(runner.calls("write_bytes").is_empty());
}

#[tokio::test]
async fn r_only_real_videos_are_written() {
    let vid = provider(b"<html><script>alert(1)</script></html>".to_vec()).await;
    let runner = Arc::new(MediaRunner::default());
    let srv = boot(&vid, vec![json!({"prompt": "x"})], runner.clone(), faster).await;
    let (_, out) = run(&srv, Some("once")).await;
    assert!(out[0].contains("not a video"), "{out:?}");
    assert!(runner.calls("write_bytes").is_empty());
}

#[tokio::test]
async fn r_failed_jobs_and_http_errors_are_readable_and_never_echo_the_key() {
    let failed = http(|req| {
        if req.request_line().starts_with("POST ") {
            Reply::json(json!({"id": "v", "status": "failed", "error": {"message": format!("blocked {KEY} by the safety system")}}))
        } else {
            Reply::status(404, "{}")
        }
    })
    .await;
    let srv = boot(
        &failed,
        vec![json!({"prompt": "x"})],
        Arc::new(MediaRunner::default()),
        faster,
    )
    .await;
    let (_, out) = run(&srv, Some("once")).await;
    assert!(out[0].contains("could not make the video"), "{out:?}");
    assert!(
        !out[0].contains(KEY) && !out[0].contains("0123456789"),
        "{out:?}"
    );
    for (code, needle) in [(401, "API key"), (429, "rate limiting"), (500, "500")] {
        let vid = http(move |_| {
            Reply::status(
                code,
                &format!("{{\"error\":{{\"message\":\"bad {KEY}\"}}}}"),
            )
        })
        .await;
        let srv = boot(
            &vid,
            vec![json!({"prompt": "x"})],
            Arc::new(MediaRunner::default()),
            faster,
        )
        .await;
        let (_, out) = run(&srv, Some("once")).await;
        assert!(out[0].contains(needle), "{code}: {out:?}");
        assert!(
            !out[0].contains(KEY) && !out[0].contains("0123456789"),
            "{out:?}"
        );
    }
}

#[tokio::test]
async fn r_limits_per_session_are_enforced_before_any_request() {
    let vid = provider(MP4.to_vec()).await;
    let srv = boot(
        &vid,
        vec![json!({"prompt": "a"}), json!({"prompt": "b"})],
        Arc::new(MediaRunner::default()),
        |c| {
            faster(c);
            c.media.video.max_per_session = 1;
        },
    )
    .await;
    let (_, out) = run(&srv, Some("once")).await;
    assert!(out[0].contains("videos/"), "{out:?}");
    assert!(out[1].contains("limit reached for this session"), "{out:?}");
    assert_eq!(
        vid.requests()
            .iter()
            .filter(|r| r.request_line().starts_with("POST "))
            .count(),
        1
    );
}

#[tokio::test]
async fn r_size_and_arguments_are_validated_before_the_request() {
    let vid = provider(MP4.to_vec()).await;
    let srv = boot(
        &vid,
        vec![
            json!({"prompt": "x", "size": "4096x4096"}),
            json!({"prompt": "x", "size": "huge"}),
            json!({"prompt": "x", "seconds": 30}),
            json!({"prompt": "   "}),
        ],
        Arc::new(MediaRunner::default()),
        faster,
    )
    .await;
    let (_, out) = run(&srv, Some("once")).await;
    assert!(out[0].contains("larger than the limit"), "{out:?}");
    assert!(out[1].contains("WIDTHxHEIGHT"), "{out:?}");
    assert!(out[2].contains("`seconds`"), "{out:?}");
    assert!(out[3].contains("`prompt`"), "{out:?}");
    assert!(vid.requests().is_empty());
}

#[tokio::test]
async fn r_an_oversized_video_is_refused() {
    let mut big = MP4.to_vec();
    big.extend(vec![7u8; 70_000]);
    let vid = provider(big).await;
    let runner = Arc::new(MediaRunner::default());
    let srv = boot(&vid, vec![json!({"prompt": "x"})], runner.clone(), |c| {
        faster(c);
        c.media.video.max_bytes = 65_536;
    })
    .await;
    let (_, out) = run(&srv, Some("once")).await;
    assert!(out[0].contains("larger than 65536"), "{out:?}");
    assert!(runner.calls("write_bytes").is_empty());
}

#[tokio::test]
async fn r_the_cost_of_a_finished_video_reaches_the_ledger() {
    let vid = http(|req| {
        let line = req.request_line();
        if line.starts_with("POST /v1/videos ") {
            Reply::json(json!({"id": "vid_1", "status": "queued"}))
        } else if line.starts_with("GET /v1/videos/vid_1/content ") {
            Reply::bytes("video/mp4", MP4.to_vec())
        } else {
            Reply::json(json!({"id": "vid_1", "status": "completed", "usage": {"cost": 0.25}}))
        }
    })
    .await;
    let srv = boot(
        &vid,
        vec![json!({"prompt": "x"})],
        Arc::new(MediaRunner::default()),
        faster,
    )
    .await;
    run(&srv, Some("once")).await;
    assert_eq!(ledger_of(&srv, "film").await, Some((0, 0, 250_000_000)));
}
