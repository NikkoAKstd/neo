//! Routage par nom de modèle : alias déclaré, identifiant brut hérité, erreurs.

use async_trait::async_trait;
use futures::stream::BoxStream;
use futures::StreamExt;
use neo_core::llm::{
    ChatMessage, ChatRequest, LlmChunk, LlmError, LlmProvider, ModelRoute, ModelRouter, RouterError,
};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// `(wire_levels, service_tier)` of one request.
type WireSeen = (Option<Vec<String>>, Option<String>);

/// Provider factice : mémorise les modèles reçus et répond `ok` ou une erreur.
struct Fake {
    name: &'static str,
    seen: Mutex<Vec<String>>,
    /// `(wire_levels, service_tier)` of every request that reached this provider.
    wire: Mutex<Vec<WireSeen>>,
    fail: Option<LlmError>,
}

impl Fake {
    fn new(name: &'static str) -> Arc<Fake> {
        Arc::new(Fake {
            name,
            seen: Mutex::new(vec![]),
            wire: Mutex::new(vec![]),
            fail: None,
        })
    }
    fn failing(name: &'static str, e: LlmError) -> Arc<Fake> {
        Arc::new(Fake {
            name,
            seen: Mutex::new(vec![]),
            wire: Mutex::new(vec![]),
            fail: Some(e),
        })
    }
    fn seen(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
}

#[async_trait]
impl LlmProvider for Fake {
    async fn stream(
        &self,
        req: ChatRequest,
    ) -> Result<BoxStream<'static, Result<LlmChunk, LlmError>>, LlmError> {
        self.wire
            .lock()
            .unwrap()
            .push((req.wire_levels.clone(), req.service_tier.clone()));
        self.seen.lock().unwrap().push(req.model);
        if let Some(e) = &self.fail {
            return Err(e.clone());
        }
        let text = format!("from-{}", self.name);
        Ok(futures::stream::iter(vec![Ok(LlmChunk::ContentDelta(text))]).boxed())
    }
}

fn req(model: &str) -> ChatRequest {
    ChatRequest {
        reasoning_effort: None,
        messages: vec![ChatMessage {
            role: "user".into(),
            content: "hi".into(),
            tool_calls: None,
            tool_call_id: None,
        }],
        model: model.into(),
        tools: None,
        ..Default::default()
    }
}

async fn answer(r: &ModelRouter, model: &str) -> Result<String, LlmError> {
    let mut s = r.stream(req(model)).await?;
    match s.next().await {
        Some(Ok(LlmChunk::ContentDelta(t))) => Ok(t),
        other => panic!("{other:?}"),
    }
}

fn route(p: &str, m: &str) -> ModelRoute {
    ModelRoute {
        provider: p.into(),
        model_id: m.into(),
        ..Default::default()
    }
}

fn router(a: Arc<Fake>, b: Arc<Fake>) -> ModelRouter {
    let mut providers: BTreeMap<String, Arc<dyn LlmProvider>> = BTreeMap::new();
    providers.insert("a".into(), a);
    providers.insert("b".into(), b);
    let models = BTreeMap::from([
        ("fast".to_string(), route("b", "b-model-7")),
        ("smart".to_string(), route("a", "a-model-1")),
    ]);
    ModelRouter::new(providers, models, "a").unwrap()
}

#[tokio::test]
async fn declared_alias_goes_to_its_provider_with_the_provider_id() {
    let (a, b) = (Fake::new("a"), Fake::new("b"));
    let r = router(a.clone(), b.clone());
    assert_eq!(answer(&r, "fast").await.unwrap(), "from-b");
    assert_eq!(b.seen(), ["b-model-7"]);
    assert!(a.seen().is_empty());
    assert_eq!(answer(&r, "smart").await.unwrap(), "from-a");
    assert_eq!(a.seen(), ["a-model-1"]);
}

#[tokio::test]
async fn raw_model_id_goes_unchanged_to_the_default_provider() {
    // sessions existantes : l'identifiant brut est mémorisé
    let (a, b) = (Fake::new("a"), Fake::new("b"));
    let r = router(a.clone(), b.clone());
    assert_eq!(answer(&r, "openai/gpt-4o-mini").await.unwrap(), "from-a");
    assert_eq!(a.seen(), ["openai/gpt-4o-mini"]);
    assert!(b.seen().is_empty());
}

#[tokio::test]
async fn provider_errors_pass_through_untouched() {
    use neo_core::llm::ErrorClass;
    let e = LlmError::Status {
        code: 429,
        class: ErrorClass::RateLimited,
        detail: Default::default(),
    };
    let a = Fake::failing("a", e.clone());
    let r = router(a, Fake::new("b"));
    assert_eq!(answer(&r, "smart").await.unwrap_err(), e);
}

#[test]
fn route_reports_the_destination() {
    let r = router(Fake::new("a"), Fake::new("b"));
    assert_eq!(r.route("fast"), ("b", "b-model-7".to_string()));
    assert_eq!(r.route("whatever"), ("a", "whatever".to_string()));
}

/// The whole way to the screen: a declared name, its provider behind an `Arc`, then the levels of the model.
#[tokio::test]
async fn the_effort_levels_of_a_declared_model_reach_the_screen() {
    let client = |host: &str| {
        let c = LlmClient::new(LlmConfig {
            base_url: format!("https://{host}/v1"),
            api_key: None,
            model: String::new(),
            request_timeout: Duration::from_secs(1),
        });
        Arc::new(c) as Arc<dyn LlmProvider>
    };
    let providers = BTreeMap::from([
        ("openai".to_string(), client("api.openai.com")),
        ("deepseek".to_string(), client("api.deepseek.com")),
        ("gateway".to_string(), client("llm.example.org")),
    ]);
    let models = BTreeMap::from([
        ("gpt".to_string(), route("openai", "gpt-5.6")),
        ("ds".to_string(), route("deepseek", "deepseek-v4-pro")),
        ("qwen".to_string(), route("gateway", "qwen/qwen3.8-max")),
        ("home".to_string(), route("gateway", "home-made")),
    ]);
    let r = ModelRouter::new(providers, models, "openai").unwrap();
    for (name, levels) in [
        ("gpt", "none low medium high xhigh max"),
        ("ds", "low high max"),
        ("qwen", "low medium xhigh"),
    ] {
        let got = r.effort_scale(name).await.levels.unwrap();
        assert_eq!(got.join(" "), levels, "{name}");
    }
    assert_eq!(r.effort_scale("home").await.levels, None);
}

#[test]
fn construction_rejects_unknown_providers() {
    let providers: BTreeMap<String, Arc<dyn LlmProvider>> =
        BTreeMap::from([("a".to_string(), Fake::new("a") as Arc<dyn LlmProvider>)]);
    assert!(matches!(
        ModelRouter::new(providers.clone(), BTreeMap::new(), "zzz"),
        Err(RouterError::UnknownDefaultProvider(_))
    ));
    let models = BTreeMap::from([("m".to_string(), route("ghost", "x"))]);
    assert!(matches!(
        ModelRouter::new(providers, models, "a"),
        Err(RouterError::UnknownProvider { .. })
    ));
}

// --- fallback sur HTTP 429 ----------------------------------------------

use neo_core::llm::{
    ErrorClass, FallbackEvent, FallbackReason, FallbackSettings, LlmClient, LlmConfig,
    MAX_FALLBACKS,
};

fn rate_limited() -> LlmError {
    LlmError::Status {
        code: 429,
        class: ErrorClass::RateLimited,
        detail: Default::default(),
    }
}

fn status(code: u16, class: ErrorClass) -> LlmError {
    LlmError::Status {
        code,
        class,
        detail: Default::default(),
    }
}

/// Trois modèles `m1`, `m2`, `m3`, chacun sur son provider ; `m1` a pour secours `m2` puis `m3`.
/// Sans refroidissement (les tests de cette section décrivent la chaîne seule ; le
/// refroidissement est testé dans model_fallback.rs).
fn chain(fakes: [Arc<Fake>; 3]) -> (ModelRouter, Arc<Mutex<Vec<FallbackEvent>>>) {
    let mut providers: BTreeMap<String, Arc<dyn LlmProvider>> = BTreeMap::new();
    let mut models = BTreeMap::new();
    for (i, f) in fakes.into_iter().enumerate() {
        providers.insert(format!("p{}", i + 1), f);
        models.insert(
            format!("m{}", i + 1),
            route(&format!("p{}", i + 1), &format!("id{}", i + 1)),
        );
    }
    let events = Arc::new(Mutex::new(vec![]));
    let sink = events.clone();
    let router = ModelRouter::new(providers, models, "p1")
        .unwrap()
        .with_fallbacks(BTreeMap::from([(
            "m1".to_string(),
            vec!["m2".to_string(), "m3".to_string()],
        )]))
        .unwrap()
        .with_settings(FallbackSettings {
            cooldown: Duration::ZERO,
            ..FallbackSettings::default()
        })
        .unwrap()
        .with_observer(Arc::new(move |e| sink.lock().unwrap().push(e.clone())));
    (router, events)
}

#[tokio::test]
async fn a_429_retries_with_the_first_fallback() {
    let (a, b, c) = (
        Fake::failing("p1", rate_limited()),
        Fake::new("p2"),
        Fake::new("p3"),
    );
    let (r, events) = chain([a.clone(), b.clone(), c.clone()]);
    assert_eq!(answer(&r, "m1").await.unwrap(), "from-p2");
    assert_eq!(
        (a.seen(), b.seen(), c.seen()),
        (vec!["id1".into()], vec!["id2".into()], vec![])
    );
    assert_eq!(
        *events.lock().unwrap(),
        [FallbackEvent::Switched {
            from: "m1".into(),
            to: "m2".into(),
            reason: FallbackReason::RateLimit
        }]
    );
}

#[tokio::test]
async fn fallbacks_are_tried_in_declared_order() {
    let (a, b, c) = (
        Fake::failing("p1", rate_limited()),
        Fake::failing("p2", rate_limited()),
        Fake::new("p3"),
    );
    let (r, events) = chain([a, b, c.clone()]);
    assert_eq!(answer(&r, "m1").await.unwrap(), "from-p3");
    assert_eq!(c.seen(), ["id3"]);
    assert_eq!(
        *events.lock().unwrap(),
        [
            FallbackEvent::Switched {
                from: "m1".into(),
                to: "m2".into(),
                reason: FallbackReason::RateLimit
            },
            FallbackEvent::Switched {
                from: "m2".into(),
                to: "m3".into(),
                reason: FallbackReason::RateLimit
            },
        ]
    );
}

#[tokio::test]
async fn the_order_is_the_same_on_every_request() {
    let (a, b, c) = (
        Fake::failing("p1", rate_limited()),
        Fake::failing("p2", rate_limited()),
        Fake::new("p3"),
    );
    let (r, _) = chain([a.clone(), b.clone(), c.clone()]);
    for _ in 0..3 {
        assert_eq!(answer(&r, "m1").await.unwrap(), "from-p3");
    }
    assert_eq!((a.seen().len(), b.seen().len(), c.seen().len()), (3, 3, 3));
}

#[tokio::test]
async fn exhausted_chain_reports_every_model_tried() {
    let (a, b, c) = (
        Fake::failing("p1", rate_limited()),
        Fake::failing("p2", rate_limited()),
        Fake::failing("p3", rate_limited()),
    );
    let (r, events) = chain([a.clone(), b.clone(), c.clone()]);
    let err = answer(&r, "m1").await.unwrap_err();
    assert_eq!(
        err,
        LlmError::FallbackExhausted {
            models: vec!["m1".into(), "m2".into(), "m3".into()],
            last: FallbackReason::RateLimit
        }
    );
    // Volontairement modifié : le message ne parle plus du seul HTTP 429, il nomme
    // la raison du dernier échec.
    assert!(err.to_string().contains("m1, m2, m3") && err.to_string().contains("rate_limit"));
    // chaque modèle essayé une seule fois : tentatives bornées
    assert_eq!((a.seen().len(), b.seen().len(), c.seen().len()), (1, 1, 1));
    assert_eq!(
        events.lock().unwrap().last(),
        Some(&FallbackEvent::Exhausted {
            tried: vec!["m1".into(), "m2".into(), "m3".into()],
            reason: FallbackReason::RateLimit
        })
    );
}

#[tokio::test]
async fn no_fallback_declared_returns_the_429_unchanged() {
    let (a, b, c) = (
        Fake::failing("p1", rate_limited()),
        Fake::new("p2"),
        Fake::new("p3"),
    );
    let (r, events) = chain([a, b.clone(), c.clone()]);
    // m2 n'a pas de secours : son 429 (ici simulé sur p2) sort tel quel
    let (a2, b2, c2) = (
        Fake::new("p1"),
        Fake::failing("p2", rate_limited()),
        Fake::new("p3"),
    );
    let (r2, events2) = chain([a2, b2, c2.clone()]);
    assert_eq!(answer(&r2, "m2").await.unwrap_err(), rate_limited());
    assert!(c2.seen().is_empty() && events2.lock().unwrap().is_empty());
    // un identifiant brut (hors alias) n'a jamais de secours
    assert_eq!(answer(&r, "raw/model").await.unwrap_err(), rate_limited());
    assert!(b.seen().is_empty() && c.seen().is_empty() && events.lock().unwrap().is_empty());
}

#[tokio::test]
async fn errors_that_are_not_default_triggers_go_through_untouched() {
    // Volontairement modifié : avant, SEUL le 429 basculait ; maintenant 5xx, délai
    // et réseau aussi (voir model_fallback.rs). Restent sans bascule par défaut : auth,
    // fenêtre dépassée, 4xx ordinaires, réponse illisible.
    let errors = [
        status(401, ErrorClass::Auth),
        status(400, ErrorClass::ContextExceeded),
        status(404, ErrorClass::Other),
        // « RateLimited » sans code 429 ne déclenche rien non plus
        status(400, ErrorClass::RateLimited),
        LlmError::Decode("bad".into()),
        LlmError::Truncated,
    ];
    for e in errors {
        let (b, c) = (Fake::new("p2"), Fake::new("p3"));
        let (r, events) = chain([Fake::failing("p1", e.clone()), b.clone(), c.clone()]);
        assert_eq!(answer(&r, "m1").await.unwrap_err(), e, "{e:?}");
        assert!(b.seen().is_empty() && c.seen().is_empty(), "{e:?}");
        assert!(events.lock().unwrap().is_empty(), "{e:?}");
    }
}

#[tokio::test]
async fn an_ordinary_error_from_a_fallback_stops_the_chain() {
    let (b, c) = (
        Fake::failing("p2", status(404, ErrorClass::Other)),
        Fake::new("p3"),
    );
    let (r, _) = chain([Fake::failing("p1", rate_limited()), b, c.clone()]);
    assert_eq!(
        answer(&r, "m1").await.unwrap_err(),
        status(404, ErrorClass::Other)
    );
    assert!(c.seen().is_empty());
}

#[test]
fn fallback_declarations_are_validated() {
    let build = |fb: Vec<(&str, Vec<&str>)>| {
        let providers: BTreeMap<String, Arc<dyn LlmProvider>> =
            BTreeMap::from([("a".to_string(), Fake::new("a") as Arc<dyn LlmProvider>)]);
        let models = ["m1", "m2", "m3", "m4", "m5", "m6"]
            .map(|m| (m.to_string(), route("a", m)))
            .into();
        ModelRouter::new(providers, models, "a")
            .unwrap()
            .with_fallbacks(
                fb.into_iter()
                    .map(|(k, v)| (k.to_string(), v.into_iter().map(String::from).collect()))
                    .collect(),
            )
    };
    assert!(build(vec![("m1", vec!["m2", "m3"])]).is_ok());
    assert_eq!(MAX_FALLBACKS, 4);
    assert!(build(vec![("m1", vec!["m2", "m3", "m4", "m5"])]).is_ok());
    for bad in [
        vec![("m1", vec!["m2", "m3", "m4", "m5", "m6"])], // trop long
        vec![("m1", vec!["m1"])],                         // lui-même
        vec![("m1", vec!["m2", "m2"])],                   // doublon
        vec![("m1", vec!["ghost"])],                      // inconnu
        vec![("ghost", vec!["m1"])],                      // modèle inconnu
    ] {
        assert!(matches!(build(bad), Err(RouterError::BadFallback { .. })));
    }
}

#[tokio::test]
async fn cycles_between_fallback_lists_cannot_loop() {
    // m1 → m2 et m2 → m1 : seule la liste du modèle demandé est suivie
    let (a, b) = (
        Fake::failing("p1", rate_limited()),
        Fake::failing("p2", rate_limited()),
    );
    let mut providers: BTreeMap<String, Arc<dyn LlmProvider>> = BTreeMap::new();
    providers.insert("p1".into(), a.clone());
    providers.insert("p2".into(), b.clone());
    let models = BTreeMap::from([
        ("m1".to_string(), route("p1", "id1")),
        ("m2".to_string(), route("p2", "id2")),
    ]);
    let r = ModelRouter::new(providers, models, "p1")
        .unwrap()
        .with_fallbacks(BTreeMap::from([
            ("m1".to_string(), vec!["m2".to_string()]),
            ("m2".to_string(), vec!["m1".to_string()]),
        ]))
        .unwrap();
    assert!(matches!(
        answer(&r, "m1").await.unwrap_err(),
        LlmError::FallbackExhausted { .. }
    ));
    assert_eq!((a.seen().len(), b.seen().len()), (1, 1));
}

#[tokio::test]
async fn events_carry_declared_names_only() {
    let (a, b, c) = (
        Fake::failing("p1", rate_limited()),
        Fake::new("p2"),
        Fake::new("p3"),
    );
    let (r, events) = chain([a, b, c]);
    answer(&r, "m1").await.unwrap();
    let dump = format!("{:?}", events.lock().unwrap());
    // ni identifiant fournisseur, ni clé, ni URL
    assert!(!dump.contains("id1") && !dump.contains("id2") && !dump.contains("http"));
}

// --- de bout en bout, vrais clients HTTP --------------------------------

use neo_testkit::{FakeLlm, Scripted};

fn http_provider(fake: &FakeLlm, key: &str) -> Arc<dyn LlmProvider> {
    Arc::new(LlmClient::new(LlmConfig {
        base_url: format!("{}/v1", fake.base_url),
        api_key: Some(key.into()),
        model: "unused".into(),
        request_timeout: Duration::from_secs(5),
    }))
}

#[tokio::test]
async fn http_429_then_fallback_provider_answers() {
    let limited = FakeLlm::start(vec![Scripted::Status(429)]);
    let backup = FakeLlm::start(vec![Scripted::Text(vec!["salut".into()])]);
    let providers = BTreeMap::from([
        ("main".to_string(), http_provider(&limited, "key-main")),
        ("backup".to_string(), http_provider(&backup, "key-backup")),
    ]);
    let models = BTreeMap::from([
        ("fast".to_string(), route("main", "vendor/fast")),
        ("spare".to_string(), route("backup", "other/spare")),
    ]);
    let r = ModelRouter::new(providers, models, "main")
        .unwrap()
        .with_fallbacks(BTreeMap::from([(
            "fast".to_string(),
            vec!["spare".to_string()],
        )]))
        .unwrap();
    assert_eq!(answer(&r, "fast").await.unwrap(), "salut");
    // chaque provider a reçu SON identifiant de modèle, une seule requête chacun
    assert_eq!(limited.requests()[0]["model"], "vendor/fast");
    assert_eq!(backup.requests()[0]["model"], "other/spare");
    assert_eq!((limited.requests().len(), backup.requests().len()), (1, 1));
}

#[tokio::test]
async fn http_429_everywhere_is_reported_once_per_model() {
    let one = FakeLlm::start(vec![Scripted::Status(429)]);
    let two = FakeLlm::start(vec![Scripted::Status(429)]);
    let providers = BTreeMap::from([
        ("one".to_string(), http_provider(&one, "k1")),
        ("two".to_string(), http_provider(&two, "k2")),
    ]);
    let models = BTreeMap::from([
        ("a".to_string(), route("one", "x")),
        ("b".to_string(), route("two", "y")),
    ]);
    let r = ModelRouter::new(providers, models, "one")
        .unwrap()
        .with_fallbacks(BTreeMap::from([("a".to_string(), vec!["b".to_string()])]))
        .unwrap();
    assert_eq!(
        answer(&r, "a").await.unwrap_err(),
        LlmError::FallbackExhausted {
            models: vec!["a".into(), "b".into()],
            last: FallbackReason::RateLimit
        }
    );
    assert_eq!((one.requests().len(), two.requests().len()), (1, 1));
}

#[tokio::test]
async fn a_models_levels_and_fast_tier_reach_its_provider_only_when_the_session_is_fast() {
    let (a, b) = (Fake::new("a"), Fake::new("b"));
    let mut providers: BTreeMap<String, Arc<dyn LlmProvider>> = BTreeMap::new();
    providers.insert("a".into(), a.clone());
    providers.insert("b".into(), b.clone());
    let models = BTreeMap::from([
        (
            "quick".to_string(),
            ModelRoute {
                provider: "a".into(),
                model_id: "a-1".into(),
                levels: Some(vec!["low".into(), "high".into(), "xhigh".into()]),
                fast_tier: Some("priority".into()),
                ..Default::default()
            },
        ),
        ("plain".to_string(), route("b", "b-1")),
    ]);
    let r = ModelRouter::new(providers, models, "b").unwrap();
    let mut normal = req("quick");
    normal.fast = false;
    r.stream(normal).await.unwrap().next().await;
    let mut fast = req("quick");
    fast.fast = true;
    r.stream(fast).await.unwrap().next().await;
    let mut other = req("plain");
    other.fast = true;
    r.stream(other).await.unwrap().next().await;
    let levels = Some(vec![
        "low".to_string(),
        "high".to_string(),
        "xhigh".to_string(),
    ]);
    assert_eq!(
        *a.wire.lock().unwrap(),
        [
            (levels.clone(), None),
            (levels, Some("priority".to_string()))
        ]
    );
    // A model without a fast tier sends none, whatever the session asked.
    assert_eq!(*b.wire.lock().unwrap(), [(None, None)]);
}
