//! Messages à contenu multi-parties : le client `openai-compatible` envoie une image en
//! URL de données, le routeur n'envoie qu'au modèle demandé (jamais de secours) et seulement s'il
//! est permis, et un provider qui ne sait pas faire refuse.
//! `U:` = cas inspiré de `upstream/hermes-agent/tests/tools/test_vision_tools.py` (messages
//! `[{"type":"text"}, {"type":"image_url"}]`) ; `R:` = propre à neo.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::stream::BoxStream;
use futures::StreamExt;
use neo_core::llm::{
    ChatRequest, LlmChunk, LlmClient, LlmConfig, LlmError, LlmProvider, ModelRoute, ModelRouter,
    RouteCtx,
};
use neo_testkit::{FakeLlm, Scripted};
use serde_json::{json, Value};

fn client(base: &str) -> LlmClient {
    LlmClient::new(LlmConfig {
        base_url: format!("{base}/v1"),
        api_key: Some("sk-secret".into()),
        model: "m".into(),
        request_timeout: Duration::from_secs(5),
    })
}

fn image_messages() -> Vec<Value> {
    vec![
        json!({"role": "system", "content": "sys"}),
        json!({"role": "user", "content": [
            {"type": "text", "text": "What is this?"},
            {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}},
        ]}),
    ]
}

async fn collect(
    mut s: BoxStream<'static, Result<LlmChunk, LlmError>>,
) -> Result<String, LlmError> {
    let mut out = String::new();
    while let Some(c) = s.next().await {
        if let LlmChunk::ContentDelta(d) = c? {
            out.push_str(&d);
        }
    }
    Ok(out)
}

#[tokio::test]
async fn u_the_openai_compatible_client_sends_multi_part_content_untouched() {
    let fake = FakeLlm::start(vec![Scripted::Text(vec!["a cat".into()])]);
    let c = client(&fake.base_url);
    let s = LlmProvider::stream_values(&c, "vision-id", image_messages(), &RouteCtx::default())
        .await
        .unwrap();
    assert_eq!(collect(s).await.unwrap(), "a cat");
    let req = &fake.requests()[0];
    assert_eq!(req["model"], "vision-id");
    assert_eq!(req["messages"], json!(image_messages()));
    assert_eq!(req["stream"], true);
    assert!(req.get("tools").is_none(), "no tools in a vision call");
}

#[tokio::test]
async fn r_chat_messages_still_serialize_as_plain_strings() {
    // The chat path is unchanged: `content` stays a string.
    let fake = FakeLlm::start(vec![Scripted::Text(vec!["ok".into()])]);
    let c = client(&fake.base_url);
    let s = c
        .stream(ChatRequest {
            reasoning_effort: None,
            messages: vec![neo_core::llm::ChatMessage {
                role: "user".into(),
                content: "plain".into(),
                tool_calls: None,
                tool_call_id: None,
            }],
            model: "m".into(),
            tools: None,
            ..Default::default()
        })
        .await
        .unwrap();
    collect(s).await.unwrap();
    assert_eq!(fake.requests()[0]["messages"][0]["content"], "plain");
}

/// A provider that records what it is given and cannot send structured messages (the default).
struct Plain;

#[async_trait]
impl LlmProvider for Plain {
    async fn stream(
        &self,
        _req: ChatRequest,
    ) -> Result<BoxStream<'static, Result<LlmChunk, LlmError>>, LlmError> {
        Ok(futures::stream::iter(vec![Ok(LlmChunk::ContentDelta("x".into()))]).boxed())
    }
}

/// A provider that can: records the model and the messages.
struct Seeing {
    seen: Mutex<Vec<(String, Vec<Value>)>>,
    fail: Option<LlmError>,
}

#[async_trait]
impl LlmProvider for Seeing {
    async fn stream(
        &self,
        _req: ChatRequest,
    ) -> Result<BoxStream<'static, Result<LlmChunk, LlmError>>, LlmError> {
        unreachable!("chat is not used here")
    }
    async fn stream_values(
        &self,
        model: &str,
        messages: Vec<Value>,
        _ctx: &RouteCtx<'_>,
    ) -> Result<BoxStream<'static, Result<LlmChunk, LlmError>>, LlmError> {
        self.seen.lock().unwrap().push((model.into(), messages));
        if let Some(e) = &self.fail {
            return Err(e.clone());
        }
        Ok(futures::stream::iter(vec![Ok(LlmChunk::ContentDelta("seen".into()))]).boxed())
    }
}

fn router(p: BTreeMap<String, Arc<dyn LlmProvider>>, fallbacks: bool) -> ModelRouter {
    let models = BTreeMap::from([
        (
            "eyes".to_string(),
            ModelRoute {
                provider: "vis".into(),
                model_id: "eyes-id".into(),
                ..Default::default()
            },
        ),
        (
            "backup".to_string(),
            ModelRoute {
                provider: "vis".into(),
                model_id: "backup-id".into(),
                ..Default::default()
            },
        ),
        (
            "blind".to_string(),
            ModelRoute {
                provider: "plain".into(),
                model_id: "blind-id".into(),
                ..Default::default()
            },
        ),
    ]);
    let r = ModelRouter::new(p, models, "plain").unwrap();
    if fallbacks {
        r.with_fallbacks(BTreeMap::from([(
            "eyes".to_string(),
            vec!["backup".to_string()],
        )]))
        .unwrap()
    } else {
        r
    }
}

fn providers(seeing: Arc<Seeing>) -> BTreeMap<String, Arc<dyn LlmProvider>> {
    BTreeMap::from([
        ("vis".to_string(), seeing as Arc<dyn LlmProvider>),
        ("plain".to_string(), Arc::new(Plain) as Arc<dyn LlmProvider>),
    ])
}

#[tokio::test]
async fn r_the_router_sends_the_declared_model_id_to_its_provider() {
    let seeing = Arc::new(Seeing {
        seen: Mutex::new(vec![]),
        fail: None,
    });
    let r = router(providers(seeing.clone()), true);
    let s = r
        .stream_values("eyes", image_messages(), &RouteCtx::default())
        .await
        .unwrap();
    assert_eq!(collect(s).await.unwrap(), "seen");
    let seen = seeing.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].0, "eyes-id");
    assert_eq!(seen[0].1, image_messages());
}

#[tokio::test]
async fn r_there_is_never_a_fallback_for_an_image_call() {
    // `eyes` has a fallback and fails with a rate limit: the other model is NOT tried (it may not
    // see images); the error is the answer.
    let seeing = Arc::new(Seeing {
        seen: Mutex::new(vec![]),
        fail: Some(LlmError::Status {
            code: 429,
            class: neo_core::llm::ErrorClass::RateLimited,
            detail: Default::default(),
        }),
    });
    let r = router(providers(seeing.clone()), true);
    let e = r
        .stream_values("eyes", image_messages(), &RouteCtx::default())
        .await
        .err()
        .unwrap();
    assert!(matches!(e, LlmError::Status { code: 429, .. }), "{e:?}");
    assert_eq!(
        seeing.seen.lock().unwrap().len(),
        1,
        "one request, no fallback"
    );
}

#[tokio::test]
async fn r_only_an_allowed_model_is_asked_and_a_provider_that_cannot_refuses() {
    let seeing = Arc::new(Seeing {
        seen: Mutex::new(vec![]),
        fail: None,
    });
    let r = router(providers(seeing.clone()), false);
    let only_backup = vec!["backup".to_string()];
    let e = r
        .stream_values(
            "eyes",
            image_messages(),
            &RouteCtx {
                keys: None,
                allowed: Some(&only_backup),
                observer: None,
            },
        )
        .await
        .err()
        .unwrap();
    assert!(matches!(e, LlmError::NotAllowed(_)), "{e:?}");
    assert!(seeing.seen.lock().unwrap().is_empty(), "nothing was sent");
    // A model of a provider that only chats: refused, nothing sent.
    let e = r
        .stream_values("blind", image_messages(), &RouteCtx::default())
        .await
        .err()
        .unwrap();
    assert!(
        matches!(&e, LlmError::Decode(m) if m.contains("multi-part")),
        "{e:?}"
    );
    // An allowed model passes.
    let ok = r
        .stream_values(
            "eyes",
            image_messages(),
            &RouteCtx {
                keys: None,
                allowed: Some(&["eyes".to_string()]),
                observer: None,
            },
        )
        .await;
    assert!(ok.is_ok());
}
