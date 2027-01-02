//! Chaîne de secours élargie : déclencheurs configurables, ordre, bornes, fenêtre de
//! contexte plus grande, flux commencé jamais rejoué, annulation, refroidissement, liste de modèles
//! autorisés. Les cas viennent de l'upstream (`tests/agent/test_provider_fallback.py`,
//! `test_fallback_exhaustion_cooldown.py`, `test_auth_fallback_opt_out.py`, `test_error_classifier.py`,
//! `test_fallback_chain_alias_dedup.py`, `test_stream_retry_route_switch.py`).

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::stream::BoxStream;
use futures::StreamExt;
use neo_core::llm::{
    ChatMessage, ChatRequest, ErrorClass, FallbackEvent, FallbackReason, FallbackSettings,
    LlmChunk, LlmClient, LlmConfig, LlmError, LlmProvider, ModelRoute, ModelRouter, RouteCtx,
};
use neo_testkit::{FakeLlm, Scripted};

type Opened = Result<BoxStream<'static, Result<LlmChunk, LlmError>>, LlmError>;

/// Provider scripté : une réponse par appel (la dernière se répète), ou un blocage éternel.
struct Fake {
    name: &'static str,
    script: Mutex<VecDeque<Reply>>,
    seen: Mutex<Vec<String>>,
}

#[derive(Clone)]
enum Reply {
    Ok,
    Err(LlmError),
    /// Un morceau de texte puis une erreur DANS le flux.
    StreamThenErr(LlmError),
    Hang,
}

impl Fake {
    fn new(name: &'static str, script: Vec<Reply>) -> Arc<Fake> {
        Arc::new(Fake {
            name,
            script: Mutex::new(script.into()),
            seen: Mutex::new(vec![]),
        })
    }
    fn ok(name: &'static str) -> Arc<Fake> {
        Fake::new(name, vec![Reply::Ok])
    }
    fn failing(name: &'static str, e: LlmError) -> Arc<Fake> {
        Fake::new(name, vec![Reply::Err(e)])
    }
    fn seen(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
    fn calls(&self) -> usize {
        self.seen.lock().unwrap().len()
    }
}

#[async_trait]
impl LlmProvider for Fake {
    async fn stream(&self, req: ChatRequest) -> Opened {
        self.seen.lock().unwrap().push(req.model);
        let reply = {
            let mut q = self.script.lock().unwrap();
            if q.len() > 1 {
                q.pop_front().unwrap()
            } else {
                q.front().cloned().unwrap_or(Reply::Ok)
            }
        };
        let text = format!("from-{}", self.name);
        match reply {
            Reply::Ok => Ok(futures::stream::iter(vec![Ok(LlmChunk::ContentDelta(text))]).boxed()),
            Reply::Err(e) => Err(e),
            Reply::StreamThenErr(e) => {
                Ok(futures::stream::iter(vec![Ok(LlmChunk::ContentDelta(text)), Err(e)]).boxed())
            }
            Reply::Hang => futures::future::pending().await,
        }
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

fn status(code: u16, class: ErrorClass) -> LlmError {
    LlmError::Status {
        code,
        class,
        detail: Default::default(),
    }
}
fn rate_limited() -> LlmError {
    status(429, ErrorClass::RateLimited)
}
fn server() -> LlmError {
    status(500, ErrorClass::Server)
}
fn auth() -> LlmError {
    status(401, ErrorClass::Auth)
}
fn too_long() -> LlmError {
    status(400, ErrorClass::ContextExceeded)
}

async fn answer(r: &ModelRouter, model: &str) -> Result<String, LlmError> {
    answer_ctx(r, model, &RouteCtx::default()).await
}

async fn answer_ctx(r: &ModelRouter, model: &str, ctx: &RouteCtx<'_>) -> Result<String, LlmError> {
    let mut s = r.stream_routed(req(model), ctx).await?;
    match s.next().await {
        Some(Ok(LlmChunk::ContentDelta(t))) => Ok(t),
        Some(Err(e)) => Err(e),
        other => panic!("{other:?}"),
    }
}

type Events = Arc<Mutex<Vec<FallbackEvent>>>;

/// `m1` (secours `m2`, `m3`, `m4`) sur quatre providers `p1`..`p4` ; identifiants `id1`..`id4`.
/// Fenêtres : m1 = 8k, m2 = 8k (égale), m3 = 4k (plus petite), m4 = 128k.
fn build(fakes: &[Arc<Fake>; 4], settings: FallbackSettings) -> (ModelRouter, Events) {
    let mut providers: BTreeMap<String, Arc<dyn LlmProvider>> = BTreeMap::new();
    let mut models = BTreeMap::new();
    for (i, f) in fakes.iter().enumerate() {
        providers.insert(format!("p{}", i + 1), f.clone());
        models.insert(
            format!("m{}", i + 1),
            ModelRoute {
                provider: format!("p{}", i + 1),
                model_id: format!("id{}", i + 1),
                ..Default::default()
            },
        );
    }
    let events: Events = Arc::new(Mutex::new(vec![]));
    let sink = events.clone();
    let router = ModelRouter::new(providers, models, "p1")
        .unwrap()
        .with_fallbacks(BTreeMap::from([(
            "m1".to_string(),
            vec!["m2".to_string(), "m3".to_string(), "m4".to_string()],
        )]))
        .unwrap()
        .with_settings(settings)
        .unwrap()
        .with_windows(BTreeMap::from([
            ("m1".to_string(), 8_000),
            ("m2".to_string(), 8_000),
            ("m3".to_string(), 4_000),
            ("m4".to_string(), 128_000),
        ]))
        .with_observer(Arc::new(move |e| sink.lock().unwrap().push(e.clone())));
    (router, events)
}

fn no_cooldown() -> FallbackSettings {
    FallbackSettings {
        cooldown: Duration::ZERO,
        ..FallbackSettings::default()
    }
}

fn with_on(on: &[FallbackReason]) -> FallbackSettings {
    FallbackSettings {
        on: on.to_vec(),
        cooldown: Duration::ZERO,
        ..FallbackSettings::default()
    }
}

fn four(first: Arc<Fake>) -> [Arc<Fake>; 4] {
    [first, Fake::ok("p2"), Fake::ok("p3"), Fake::ok("p4")]
}

// --- classification -------------------------------------------------------------------------

#[test]
fn every_error_class_maps_to_its_reason() {
    // upstream test_error_classifier : 429, 500/502/503, 408, erreurs de transport, 401/403,
    // dépassement de contexte ; 400/404 ordinaires et réponses illisibles : aucune raison.
    use FallbackReason::*;
    let cases: Vec<(LlmError, Option<FallbackReason>)> = vec![
        (rate_limited(), Some(RateLimit)),
        (status(500, ErrorClass::Server), Some(ServerError)),
        (status(502, ErrorClass::Server), Some(ServerError)),
        (status(503, ErrorClass::Server), Some(ServerError)),
        (status(408, ErrorClass::Other), Some(Timeout)),
        (LlmError::Timeout("t".into()), Some(Timeout)),
        (LlmError::Network("reset".into()), Some(Network)),
        (auth(), Some(Auth)),
        (status(403, ErrorClass::Auth), Some(Auth)),
        (too_long(), Some(ContextExceeded)),
        (
            status(413, ErrorClass::ContextExceeded),
            Some(ContextExceeded),
        ),
        (status(400, ErrorClass::Other), None),
        (status(404, ErrorClass::Other), None),
        (status(400, ErrorClass::RateLimited), None),
        (LlmError::Decode("x".into()), None),
        (LlmError::Truncated, None),
        (LlmError::NotAllowed("m".into()), None),
    ];
    for (e, want) in cases {
        assert_eq!(e.fallback_reason(), want, "{e:?}");
    }
    // Les noms de `fallback.on` font l'aller-retour.
    for r in FallbackReason::ALL {
        assert_eq!(FallbackReason::parse(r.as_str()), Some(r));
    }
    assert_eq!(FallbackReason::parse("429"), None);
    assert_eq!(
        FallbackReason::DEFAULT_ON,
        [
            FallbackReason::RateLimit,
            FallbackReason::ServerError,
            FallbackReason::Timeout,
            FallbackReason::Network
        ]
    );
}

// --- déclencheurs ---------------------------------------------------------------------------

#[tokio::test]
async fn the_default_triggers_are_rate_limit_server_error_timeout_and_network() {
    for (e, reason) in [
        (rate_limited(), FallbackReason::RateLimit),
        (server(), FallbackReason::ServerError),
        (status(503, ErrorClass::Server), FallbackReason::ServerError),
        (LlmError::Timeout("t".into()), FallbackReason::Timeout),
        (status(408, ErrorClass::Other), FallbackReason::Timeout),
        (LlmError::Network("reset".into()), FallbackReason::Network),
    ] {
        let fakes = four(Fake::failing("p1", e.clone()));
        let (r, events) = build(&fakes, no_cooldown());
        assert_eq!(answer(&r, "m1").await.unwrap(), "from-p2", "{e:?}");
        assert_eq!(
            *events.lock().unwrap(),
            [FallbackEvent::Switched {
                from: "m1".into(),
                to: "m2".into(),
                reason
            }]
        );
    }
}

#[tokio::test]
async fn auth_never_falls_back_by_default_but_can_be_asked_to() {
    // upstream test_auth_fallback_opt_out : un secours ne masque pas une clé périmée sans choix explicite.
    let fakes = four(Fake::failing("p1", auth()));
    let (r, events) = build(&fakes, no_cooldown());
    assert_eq!(answer(&r, "m1").await.unwrap_err(), auth());
    assert_eq!(fakes[1].calls(), 0);
    assert!(events.lock().unwrap().is_empty());

    let fakes = four(Fake::failing("p1", auth()));
    let (r, _) = build(
        &fakes,
        with_on(&[FallbackReason::RateLimit, FallbackReason::Auth]),
    );
    assert_eq!(answer(&r, "m1").await.unwrap(), "from-p2");
}

#[tokio::test]
async fn an_empty_trigger_list_turns_the_fallback_off() {
    let fakes = four(Fake::failing("p1", rate_limited()));
    let (r, events) = build(&fakes, with_on(&[]));
    assert_eq!(answer(&r, "m1").await.unwrap_err(), rate_limited());
    assert_eq!(fakes[1].calls(), 0);
    assert!(events.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_model_can_have_its_own_triggers() {
    // `models.<n>.fallback_on` remplace `fallback.on` pour ce modèle.
    let settings = FallbackSettings {
        per_model: BTreeMap::from([("m1".to_string(), vec![FallbackReason::Auth])]),
        cooldown: Duration::ZERO,
        ..FallbackSettings::default()
    };
    // m1 : seul `auth` bascule, le 429 (global) ne bascule plus.
    let fakes = four(Fake::failing("p1", rate_limited()));
    let (r, _) = build(&fakes, settings.clone());
    assert_eq!(answer(&r, "m1").await.unwrap_err(), rate_limited());
    let fakes = four(Fake::failing("p1", auth()));
    let (r, _) = build(&fakes, settings);
    assert_eq!(answer(&r, "m1").await.unwrap(), "from-p2");
}

#[tokio::test]
async fn the_triggers_of_the_failing_model_decide_for_each_step() {
    // m1 -> 429 -> m2 ; m2 échoue en 500 et SES déclencheurs (rate_limit seul) l'arrêtent.
    let settings = FallbackSettings {
        per_model: BTreeMap::from([("m2".to_string(), vec![FallbackReason::RateLimit])]),
        cooldown: Duration::ZERO,
        ..FallbackSettings::default()
    };
    let fakes = [
        Fake::failing("p1", rate_limited()),
        Fake::failing("p2", server()),
        Fake::ok("p3"),
        Fake::ok("p4"),
    ];
    let (r, _) = build(&fakes, settings);
    assert_eq!(answer(&r, "m1").await.unwrap_err(), server());
    assert_eq!(fakes[2].calls(), 0);
}

// --- fenêtre de contexte --------------------------------------------------------------------

#[tokio::test]
async fn context_exceeded_goes_to_the_first_model_with_a_larger_window() {
    let on = with_on(&[FallbackReason::ContextExceeded]);
    let fakes = four(Fake::failing("p1", too_long()));
    let (r, events) = build(&fakes, on);
    // m2 (égale) et m3 (plus petite) sont sautés : jamais envoyés ; m4 répond.
    assert_eq!(answer(&r, "m1").await.unwrap(), "from-p4");
    assert_eq!(
        (fakes[1].calls(), fakes[2].calls(), fakes[3].calls()),
        (0, 0, 1)
    );
    assert_eq!(
        *events.lock().unwrap(),
        [FallbackEvent::Switched {
            from: "m1".into(),
            to: "m4".into(),
            reason: FallbackReason::ContextExceeded
        }]
    );
}

#[tokio::test]
async fn context_exceeded_without_a_larger_window_returns_the_original_error_and_sends_nothing() {
    let on = with_on(&[FallbackReason::ContextExceeded]);
    let fakes = [
        Fake::failing("p1", too_long()),
        Fake::ok("p2"),
        Fake::ok("p3"),
        Fake::ok("p4"),
    ];
    let mut providers_windows = BTreeMap::new();
    providers_windows.insert("m4".to_string(), 8_000u64); // plus de grande fenêtre
    let (r, events) = build(&fakes, on);
    let r = r.with_windows(BTreeMap::from([
        ("m1".to_string(), 8_000),
        ("m2".to_string(), 8_000),
        ("m3".to_string(), 4_000),
        ("m4".to_string(), 8_000),
    ]));
    assert_eq!(answer(&r, "m1").await.unwrap_err(), too_long());
    assert_eq!(fakes[1].calls() + fakes[2].calls() + fakes[3].calls(), 0);
    assert!(events.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_unknown_window_is_never_assumed_larger() {
    let on = with_on(&[FallbackReason::ContextExceeded]);
    let fakes = four(Fake::failing("p1", too_long()));
    let (r, _) = build(&fakes, on);
    let r = r.with_windows(BTreeMap::from([("m1".to_string(), 8_000)])); // les autres : inconnues
    assert_eq!(answer(&r, "m1").await.unwrap_err(), too_long());
    assert_eq!(fakes[3].calls(), 0);
}

#[tokio::test]
async fn context_exceeded_is_not_a_default_trigger() {
    let fakes = four(Fake::failing("p1", too_long()));
    let (r, _) = build(&fakes, no_cooldown());
    assert_eq!(answer(&r, "m1").await.unwrap_err(), too_long());
    assert_eq!(fakes[3].calls(), 0);
}

// --- ordre, doublons, bornes ----------------------------------------------------------------

#[tokio::test]
async fn the_fallbacks_are_tried_in_order_and_each_model_once() {
    let fakes = [
        Fake::failing("p1", server()),
        Fake::failing("p2", rate_limited()),
        Fake::failing("p3", LlmError::Network("x".into())),
        Fake::failing("p4", LlmError::Timeout("t".into())),
    ];
    let (r, events) = build(&fakes, no_cooldown());
    let err = answer(&r, "m1").await.unwrap_err();
    assert_eq!(
        err,
        LlmError::FallbackExhausted {
            models: vec!["m1".into(), "m2".into(), "m3".into(), "m4".into()],
            last: FallbackReason::Timeout
        }
    );
    assert_eq!(fakes.each(Fake::calls), [1, 1, 1, 1]);
    let ev = events.lock().unwrap();
    assert_eq!(ev.len(), 4); // trois bascules puis l'épuisement
    assert_eq!(
        ev[3],
        FallbackEvent::Exhausted {
            tried: vec!["m1".into(), "m2".into(), "m3".into(), "m4".into()],
            reason: FallbackReason::Timeout
        }
    );
}

trait Each {
    fn each(&self, f: fn(&Fake) -> usize) -> Vec<usize>;
}
impl Each for [Arc<Fake>; 4] {
    fn each(&self, f: fn(&Fake) -> usize) -> Vec<usize> {
        self.iter().map(|x| f(x)).collect()
    }
}

#[tokio::test]
async fn the_number_of_switches_per_call_is_bounded() {
    let fakes = [
        Fake::failing("p1", server()),
        Fake::failing("p2", server()),
        Fake::failing("p3", server()),
        Fake::ok("p4"),
    ];
    let settings = FallbackSettings {
        max_switches: 2,
        cooldown: Duration::ZERO,
        ..FallbackSettings::default()
    };
    let (r, _) = build(&fakes, settings);
    // Deux bascules : m1, m2, m3 sont essayés, m4 ne l'est jamais.
    assert_eq!(
        answer(&r, "m1").await.unwrap_err(),
        LlmError::FallbackExhausted {
            models: vec!["m1".into(), "m2".into(), "m3".into()],
            last: FallbackReason::ServerError
        }
    );
    assert_eq!(fakes.each(Fake::calls), [1, 1, 1, 0]);
}

#[tokio::test]
async fn zero_switches_means_no_fallback_at_all() {
    let fakes = four(Fake::failing("p1", server()));
    let settings = FallbackSettings {
        max_switches: 0,
        cooldown: Duration::ZERO,
        ..FallbackSettings::default()
    };
    let (r, events) = build(&fakes, settings);
    assert_eq!(answer(&r, "m1").await.unwrap_err(), server());
    assert_eq!(fakes[1].calls(), 0);
    assert!(events.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_fallback_that_is_the_same_provider_model_under_another_name_is_not_tried() {
    // upstream test_fallback_chain_alias_dedup : l'identifiant et son alias ne comptent qu'une fois.
    let a = Fake::failing("a", server());
    let b = Fake::ok("b");
    let providers: BTreeMap<String, Arc<dyn LlmProvider>> = BTreeMap::from([
        ("a".to_string(), a.clone() as Arc<dyn LlmProvider>),
        ("b".to_string(), b.clone()),
    ]);
    let models = BTreeMap::from([
        (
            "main".to_string(),
            ModelRoute {
                provider: "a".into(),
                model_id: "vendor/x".into(),
                ..Default::default()
            },
        ),
        (
            "twin".to_string(),
            ModelRoute {
                provider: "a".into(),
                model_id: "vendor/x".into(),
                ..Default::default()
            },
        ),
        (
            "other".to_string(),
            ModelRoute {
                provider: "b".into(),
                model_id: "vendor/y".into(),
                ..Default::default()
            },
        ),
    ]);
    let r = ModelRouter::new(providers, models, "a")
        .unwrap()
        .with_fallbacks(BTreeMap::from([(
            "main".to_string(),
            vec!["twin".to_string(), "other".to_string()],
        )]))
        .unwrap()
        .with_settings(no_cooldown())
        .unwrap();
    assert_eq!(answer(&r, "main").await.unwrap(), "from-b");
    assert_eq!(a.seen(), ["vendor/x"]); // une seule fois
    assert_eq!(b.seen(), ["vendor/y"]);
}

#[test]
fn settings_are_validated() {
    let providers: BTreeMap<String, Arc<dyn LlmProvider>> =
        BTreeMap::from([("a".to_string(), Fake::ok("a") as Arc<dyn LlmProvider>)]);
    let models = BTreeMap::from([(
        "m".to_string(),
        ModelRoute {
            provider: "a".into(),
            model_id: "x".into(),
            ..Default::default()
        },
    )]);
    let router = || ModelRouter::new(providers.clone(), models.clone(), "a").unwrap();
    assert!(router().with_settings(FallbackSettings::default()).is_ok());
    let unknown = FallbackSettings {
        per_model: BTreeMap::from([("ghost".to_string(), vec![])]),
        ..FallbackSettings::default()
    };
    assert!(router().with_settings(unknown).is_err());
    let wide = FallbackSettings {
        max_switches: 5,
        ..FallbackSettings::default()
    };
    assert!(router().with_settings(wide).is_err());
    let long = FallbackSettings {
        cooldown: Duration::from_secs(601),
        ..FallbackSettings::default()
    };
    assert!(router().with_settings(long).is_err());
}

// --- flux commencé, annulation --------------------------------------------------------------

#[tokio::test]
async fn a_stream_that_started_is_never_replayed() {
    // Un morceau de réponse est parti, puis le flux casse : c'est l'erreur normale du flux, le
    // secours n'est pas appelé (rejouer ferait deux réponses mêlées).
    let fakes = [
        Fake::new(
            "p1",
            vec![Reply::StreamThenErr(LlmError::Network("cut".into()))],
        ),
        Fake::ok("p2"),
        Fake::ok("p3"),
        Fake::ok("p4"),
    ];
    let (r, events) = build(&fakes, no_cooldown());
    let mut s = r.stream(req("m1")).await.unwrap();
    assert_eq!(
        s.next().await.unwrap().unwrap(),
        LlmChunk::ContentDelta("from-p1".into())
    );
    assert_eq!(
        s.next().await.unwrap().unwrap_err(),
        LlmError::Network("cut".into())
    );
    assert_eq!(fakes[1].calls(), 0);
    assert!(events.lock().unwrap().is_empty());
}

#[tokio::test]
async fn dropping_the_call_stops_the_walk() {
    // Annulation : le premier modèle ne répond jamais ; abandonner l'appel n'envoie rien aux secours.
    let fakes = [
        Fake::new("p1", vec![Reply::Hang]),
        Fake::ok("p2"),
        Fake::ok("p3"),
        Fake::ok("p4"),
    ];
    let (r, _) = build(&fakes, no_cooldown());
    let call = r.stream(req("m1"));
    let timed = tokio::time::timeout(Duration::from_millis(100), call).await;
    assert!(timed.is_err());
    assert_eq!(fakes[0].calls(), 1);
    assert_eq!(fakes[1].calls(), 0);
}

// --- refroidissement ------------------------------------------------------------------------

fn clocked(
    fakes: &[Arc<Fake>; 4],
    settings: FallbackSettings,
) -> (ModelRouter, Events, Arc<AtomicU64>) {
    let ms = Arc::new(AtomicU64::new(0));
    let clock = ms.clone();
    let (r, e) = build(fakes, settings);
    (
        r.with_clock(Arc::new(move || {
            Duration::from_millis(clock.load(Ordering::SeqCst))
        })),
        e,
        ms,
    )
}

#[tokio::test]
async fn a_failing_model_is_left_alone_during_its_cooldown() {
    // upstream test_fallback_exhaustion_cooldown : le modèle en panne n'est pas retapé à chaque appel.
    let fakes = four(Fake::failing("p1", server()));
    let (r, events, ms) = clocked(&fakes, FallbackSettings::default()); // 30 s
    assert_eq!(answer(&r, "m1").await.unwrap(), "from-p2");
    assert_eq!(fakes[0].calls(), 1);
    assert_eq!(
        r.cooling_models(),
        [("m1".to_string(), FallbackReason::ServerError)]
    );
    // Appels suivants : m1 n'est plus envoyé, le secours répond directement.
    for _ in 0..3 {
        assert_eq!(answer(&r, "m1").await.unwrap(), "from-p2");
    }
    assert_eq!(fakes[0].calls(), 1);
    assert_eq!(fakes[1].calls(), 4);
    // L'événement est émis aussi quand le modèle est évité (l'app voit pourquoi le secours répond).
    assert_eq!(events.lock().unwrap().len(), 4);
    // Le délai écoulé, m1 est réessayé.
    ms.store(30_001, Ordering::SeqCst);
    assert!(r.cooling_models().is_empty());
    assert_eq!(answer(&r, "m1").await.unwrap(), "from-p2");
    assert_eq!(fakes[0].calls(), 2);
}

#[tokio::test]
async fn a_recovered_model_is_back_at_once() {
    let fakes = [
        Fake::new("p1", vec![Reply::Err(server()), Reply::Ok]),
        Fake::ok("p2"),
        Fake::ok("p3"),
        Fake::ok("p4"),
    ];
    let (r, _, ms) = clocked(&fakes, FallbackSettings::default());
    assert_eq!(answer(&r, "m1").await.unwrap(), "from-p2");
    ms.store(31_000, Ordering::SeqCst);
    assert_eq!(answer(&r, "m1").await.unwrap(), "from-p1");
    assert!(r.cooling_models().is_empty());
}

#[tokio::test]
async fn when_every_model_is_cooling_the_whole_chain_is_tried_again() {
    let fakes = [
        Fake::failing("p1", server()),
        Fake::failing("p2", server()),
        Fake::failing("p3", server()),
        Fake::failing("p4", server()),
    ];
    let (r, _, _) = clocked(&fakes, FallbackSettings::default());
    assert!(answer(&r, "m1").await.is_err());
    assert_eq!(r.cooling_models().len(), 4);
    // Tous froids : on ne refuse pas pour autant, la chaîne entière est retentée.
    assert!(answer(&r, "m1").await.is_err());
    assert_eq!(fakes.each(Fake::calls), [2, 2, 2, 2]);
}

#[tokio::test]
async fn context_exceeded_does_not_cool_the_model_down() {
    // La requête était trop grosse, le modèle n'est pas malade.
    let fakes = four(Fake::failing("p1", too_long()));
    let (r, _, _) = clocked(&fakes, with_on(&FallbackReason::ALL));
    let r = r;
    assert_eq!(answer(&r, "m1").await.unwrap(), "from-p4");
    assert!(r.cooling_models().is_empty());
}

#[tokio::test]
async fn the_cooldown_can_be_turned_off_and_is_bounded() {
    let fakes = four(Fake::failing("p1", server()));
    let (r, _, _) = clocked(&fakes, no_cooldown());
    for _ in 0..3 {
        answer(&r, "m1").await.unwrap();
    }
    assert_eq!(fakes[0].calls(), 3); // retapé à chaque fois
    assert!(r.cooling_models().is_empty());
    // Borné : au plus un enregistrement par modèle déclaré, quel que soit le nombre d'appels.
    let fakes = four(Fake::failing("p1", server()));
    let (r, _, ms) = clocked(&fakes, FallbackSettings::default());
    for i in 0..50 {
        ms.store(i * 40_000, Ordering::SeqCst);
        answer(&r, "m1").await.unwrap();
        assert!(r.cooling_models().len() <= 4);
    }
}

// --- liste de modèles autorisés -------------------------------------------------------------

#[tokio::test]
async fn a_model_outside_the_allowed_list_is_refused_before_any_request() {
    let fakes = four(Fake::ok("p1"));
    let (r, _) = build(&fakes, no_cooldown());
    let allowed = ["m2".to_string()];
    let ctx = RouteCtx {
        keys: None,
        allowed: Some(&allowed),
        observer: None,
    };
    assert_eq!(
        answer_ctx(&r, "m1", &ctx).await.unwrap_err(),
        LlmError::NotAllowed("m1".into())
    );
    // Un identifiant brut inconnu n'est pas permis non plus.
    assert_eq!(
        answer_ctx(&r, "vendor/raw", &ctx).await.unwrap_err(),
        LlmError::NotAllowed("vendor/raw".into())
    );
    assert_eq!(fakes.each(Fake::calls), [0, 0, 0, 0]);
}

#[tokio::test]
async fn the_fallbacks_are_limited_to_the_allowed_models() {
    let fakes = four(Fake::failing("p1", server()));
    let (r, events) = build(&fakes, no_cooldown());
    // m1 et m4 seulement : m2 et m3 sont sautés.
    let allowed = ["m1".to_string(), "m4".to_string()];
    let ctx = RouteCtx {
        keys: None,
        allowed: Some(&allowed),
        observer: None,
    };
    assert_eq!(answer_ctx(&r, "m1", &ctx).await.unwrap(), "from-p4");
    assert_eq!(fakes.each(Fake::calls), [1, 0, 0, 1]);
    assert_eq!(
        *events.lock().unwrap(),
        [FallbackEvent::Switched {
            from: "m1".into(),
            to: "m4".into(),
            reason: FallbackReason::ServerError
        }]
    );
    // Seul m1 permis : plus aucun secours, l'erreur sort telle quelle.
    let only = ["m1".to_string()];
    let ctx = RouteCtx {
        keys: None,
        allowed: Some(&only),
        observer: None,
    };
    assert_eq!(answer_ctx(&r, "m1", &ctx).await.unwrap_err(), server());
}

#[tokio::test]
async fn a_raw_provider_id_of_an_allowed_model_is_allowed() {
    // Les sessions anciennes mémorisent l'identifiant brut : permis s'il est celui d'un modèle permis.
    let fakes = four(Fake::ok("p1"));
    let (r, _) = build(&fakes, no_cooldown());
    let allowed = ["m1".to_string()];
    let ctx = RouteCtx {
        keys: None,
        allowed: Some(&allowed),
        observer: None,
    };
    assert!(answer_ctx(&r, "id1", &ctx).await.is_ok());
    assert!(answer_ctx(&r, "id2", &ctx).await.is_err());
}

// --- observateur de l'appel, journal --------------------------------------------------------

#[tokio::test]
async fn the_caller_is_told_of_every_switch_with_declared_names_only() {
    let fakes = [
        Fake::failing("p1", rate_limited()),
        Fake::failing("p2", LlmError::Network("secret-token http://x".into())),
        Fake::ok("p3"),
        Fake::ok("p4"),
    ];
    let (r, _) = build(&fakes, no_cooldown());
    let seen: Events = Arc::new(Mutex::new(vec![]));
    let sink = seen.clone();
    let note = move |e: &FallbackEvent| sink.lock().unwrap().push(e.clone());
    let ctx = RouteCtx {
        keys: None,
        allowed: None,
        observer: Some(&note),
    };
    assert_eq!(answer_ctx(&r, "m1", &ctx).await.unwrap(), "from-p3");
    let dump = format!("{:?}", seen.lock().unwrap());
    assert!(dump.contains("RateLimit") && dump.contains("Network"));
    // ni le texte de l'erreur, ni identifiant fournisseur, ni URL
    assert!(!dump.contains("secret") && !dump.contains("http") && !dump.contains("id2"));
}

// --- de bout en bout, vrais clients HTTP ----------------------------------------------------

fn http(fake: &FakeLlm) -> Arc<dyn LlmProvider> {
    Arc::new(LlmClient::new(LlmConfig {
        base_url: format!("{}/v1", fake.base_url),
        api_key: Some("key".into()),
        model: "unused".into(),
        request_timeout: Duration::from_secs(5),
    }))
}

fn route(p: &str, m: &str) -> ModelRoute {
    ModelRoute {
        provider: p.into(),
        model_id: m.into(),
        ..Default::default()
    }
}

fn two_http(a: Arc<dyn LlmProvider>, b: Arc<dyn LlmProvider>, s: FallbackSettings) -> ModelRouter {
    ModelRouter::new(
        BTreeMap::from([("pa".to_string(), a), ("pb".to_string(), b)]),
        BTreeMap::from([
            ("small".to_string(), route("pa", "vendor/small")),
            ("large".to_string(), route("pb", "vendor/large")),
        ]),
        "pa",
    )
    .unwrap()
    .with_fallbacks(BTreeMap::from([(
        "small".to_string(),
        vec!["large".to_string()],
    )]))
    .unwrap()
    .with_settings(s)
    .unwrap()
    .with_windows(BTreeMap::from([
        ("small".to_string(), 8_000),
        ("large".to_string(), 200_000),
    ]))
}

#[tokio::test]
async fn http_500_then_the_fallback_answers_with_its_own_model_id() {
    let broken = FakeLlm::start(vec![Scripted::Status(500)]);
    let spare = FakeLlm::start(vec![Scripted::Text(vec!["ok".into()])]);
    let r = two_http(http(&broken), http(&spare), no_cooldown());
    assert_eq!(answer(&r, "small").await.unwrap(), "ok");
    assert_eq!(broken.requests()[0]["model"], "vendor/small");
    assert_eq!(spare.requests()[0]["model"], "vendor/large");
    assert_eq!((broken.requests().len(), spare.requests().len()), (1, 1));
}

#[tokio::test]
async fn http_context_length_error_goes_to_the_larger_window_model() {
    let body = r#"{"error":{"code":"context_length_exceeded","message":"too long"}}"#;
    let small = FakeLlm::start(vec![Scripted::Error {
        status: 400,
        body: body.into(),
    }]);
    let large = FakeLlm::start(vec![Scripted::Text(vec!["big".into()])]);
    let r = two_http(
        http(&small),
        http(&large),
        with_on(&[FallbackReason::ContextExceeded]),
    );
    assert_eq!(answer(&r, "small").await.unwrap(), "big");
    assert_eq!(large.requests()[0]["model"], "vendor/large");
}

#[tokio::test]
async fn a_refused_connection_is_a_network_failure_that_falls_back() {
    // Un port fermé : l'erreur de connexion est `Network`, donc déclencheur par défaut.
    let closed = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let dead: Arc<dyn LlmProvider> = Arc::new(LlmClient::new(LlmConfig {
        base_url: format!("http://127.0.0.1:{closed}/v1"),
        api_key: None,
        model: "unused".into(),
        request_timeout: Duration::from_secs(2),
    }));
    let spare = FakeLlm::start(vec![Scripted::Text(vec!["ok".into()])]);
    let r = two_http(dead, http(&spare), no_cooldown());
    assert_eq!(answer(&r, "small").await.unwrap(), "ok");
}

#[tokio::test]
async fn http_401_does_not_fall_back_by_default() {
    let bad_key = FakeLlm::start(vec![Scripted::Status(401)]);
    let spare = FakeLlm::start(vec![Scripted::Text(vec!["ok".into()])]);
    let r = two_http(http(&bad_key), http(&spare), no_cooldown());
    assert_eq!(answer(&r, "small").await.unwrap_err(), auth());
    assert!(spare.requests().is_empty());
}

#[tokio::test]
async fn a_silent_provider_times_out_and_falls_back() {
    // Un serveur qui accepte la connexion et ne répond jamais : `LlmError::Timeout`, puis le secours.
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = silent.local_addr().unwrap().port();
    let held = std::thread::spawn(move || {
        let conn = silent.accept().ok();
        std::thread::sleep(Duration::from_secs(2));
        drop(conn);
    });
    let slow: Arc<dyn LlmProvider> = Arc::new(LlmClient::new(LlmConfig {
        base_url: format!("http://127.0.0.1:{port}/v1"),
        api_key: None,
        model: "unused".into(),
        request_timeout: Duration::from_millis(300),
    }));
    // Sans secours, l'erreur est bien un délai.
    let alone = two_http(slow.clone(), Fake::ok("x"), no_cooldown());
    let mut direct = ModelRouter::new(
        BTreeMap::from([("pa".to_string(), slow.clone())]),
        BTreeMap::new(),
        "pa",
    )
    .unwrap();
    direct = direct.with_settings(no_cooldown()).unwrap();
    assert!(matches!(
        direct.stream(req("any")).await.err(),
        Some(LlmError::Timeout(_))
    ));
    drop(alone);
    let spare = FakeLlm::start(vec![Scripted::Text(vec!["ok".into()])]);
    let r = two_http(slow, http(&spare), no_cooldown());
    assert_eq!(answer(&r, "small").await.unwrap(), "ok");
    held.join().unwrap();
}

// --- choix du secours -----------------------------------------------------------------------

fn caps(list: &[(&str, neo_core::llm::ModelCaps)]) -> BTreeMap<String, neo_core::llm::ModelCaps> {
    list.iter().map(|(n, c)| (n.to_string(), *c)).collect()
}

fn skipped(events: &Events) -> Vec<String> {
    let v = events.lock().unwrap();
    v.iter()
        .filter_map(|e| match e {
            FallbackEvent::Skipped { model, why } => Some(format!("{model}: {why}")),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_fallback_known_to_be_unable_to_answer_is_skipped_and_said_so() {
    use neo_core::llm::ModelCaps;
    let blind = ModelCaps {
        vision: Some(false),
        ..ModelCaps::default()
    };
    let small = ModelCaps {
        window: Some(100),
        ..ModelCaps::default()
    };
    let fakes = four(Fake::failing("p1", server()));
    let (r, events) = build(&fakes, no_cooldown());
    let r = r.with_caps(caps(&[("m2", small), ("m3", blind)]));
    let mut long = req("m1");
    long.messages[0].content = "word ".repeat(1_000);
    long.images
        .insert("c1".into(), vec!["data:image/png;base64,AA==".into()]);
    let mut s = r.stream_routed(long, &RouteCtx::default()).await.unwrap();
    assert!(matches!(s.next().await, Some(Ok(LlmChunk::ContentDelta(t))) if t == "from-p4"));
    assert_eq!((fakes[1].calls(), fakes[2].calls()), (0, 0));
    assert_eq!(
        skipped(&events),
        ["m2: window too small", "m3: does not read images"]
    );
    // The same models answer a request they can take.
    assert_eq!(answer(&r, "m1").await.unwrap(), "from-p2");

    // A model that calls no tool is no use to a request that offers some.
    let deaf = ModelCaps {
        tools: Some(false),
        ..ModelCaps::default()
    };
    let r = r.with_caps(caps(&[("m2", deaf)]));
    let mut with_tools = req("m1");
    with_tools.tools = Some(vec![serde_json::json!({"type": "function"})]);
    let mut s = r
        .stream_routed(with_tools, &RouteCtx::default())
        .await
        .unwrap();
    assert!(matches!(s.next().await, Some(Ok(LlmChunk::ContentDelta(t))) if t == "from-p3"));
}

#[tokio::test]
async fn nothing_is_said_of_the_fallbacks_while_the_model_answers() {
    let fakes = four(Fake::ok("p1"));
    let (r, events) = build(&fakes, no_cooldown());
    let r = r.with_caps(caps(&[(
        "m2",
        neo_core::llm::ModelCaps {
            window: Some(1),
            ..Default::default()
        },
    )]));
    assert_eq!(answer(&r, "m1").await.unwrap(), "from-p1");
    assert!(events.lock().unwrap().is_empty());
}

#[tokio::test]
async fn the_cheapest_fallback_goes_first_when_asked() {
    let price = |p: f64| neo_core::llm::ModelCaps {
        price: Some(p),
        ..Default::default()
    };
    // m4 has no known price: after the others.
    let prices = caps(&[("m2", price(9.0)), ("m3", price(0.5))]);
    for (cheapest_first, want) in [(false, "from-p2"), (true, "from-p3")] {
        let fakes = four(Fake::failing("p1", server()));
        let (r, _) = build(
            &fakes,
            FallbackSettings {
                cheapest_first,
                ..no_cooldown()
            },
        );
        let r = r.with_caps(prices.clone());
        assert_eq!(answer(&r, "m1").await.unwrap(), want);
    }
}

// --- santé d'un provider --------------------------------------------------------------------

/// A router whose clock the test moves, in seconds.
fn timed(fakes: &[Arc<Fake>; 4]) -> (ModelRouter, Arc<std::sync::atomic::AtomicU64>) {
    let clock = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let c = clock.clone();
    let (r, _) = build(fakes, FallbackSettings::default());
    let r = r.with_clock(Arc::new(move || {
        Duration::from_secs(c.load(std::sync::atomic::Ordering::SeqCst))
    }));
    (r, clock)
}

#[tokio::test]
async fn a_model_is_avoided_as_long_as_its_provider_asked() {
    let at = std::sync::atomic::Ordering::SeqCst;
    let fakes = four(Fake::failing(
        "p1",
        LlmError::Throttled { retry_after_s: 120 },
    ));
    let (r, clock) = timed(&fakes);
    answer(&r, "m1").await.unwrap();
    // Past the ordinary cooldown (30 s), not past what the provider said.
    clock.store(100, at);
    answer(&r, "m1").await.unwrap();
    assert_eq!(fakes[0].calls(), 1);
    clock.store(121, at);
    answer(&r, "m1").await.unwrap();
    assert_eq!(fakes[0].calls(), 2);

    // Asked for a day: ten minutes at most, a model always comes back.
    let fakes = four(Fake::failing(
        "p1",
        LlmError::Throttled {
            retry_after_s: 86_400,
        },
    ));
    let (r, clock) = timed(&fakes);
    answer(&r, "m1").await.unwrap();
    clock.store(601, at);
    answer(&r, "m1").await.unwrap();
    assert_eq!(fakes[0].calls(), 2);
}

#[tokio::test]
async fn an_answer_cut_in_the_middle_counts_against_the_model() {
    let fakes = four(Fake::new(
        "p1",
        vec![Reply::StreamThenErr(LlmError::Truncated), Reply::Ok],
    ));
    let (r, clock) = timed(&fakes);
    let mut s = r
        .stream_routed(req("m1"), &RouteCtx::default())
        .await
        .unwrap();
    // The cut is the reader's: nothing is replayed behind its back.
    assert!(matches!(s.next().await, Some(Ok(_))));
    assert_eq!(s.next().await, Some(Err(LlmError::Truncated)));
    assert_eq!(
        r.cooling_models(),
        [("m1".to_string(), FallbackReason::ServerError)]
    );
    assert_eq!(answer(&r, "m1").await.unwrap(), "from-p2");
    // It comes back after its rest, and an answer clears it.
    clock.store(31, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(answer(&r, "m1").await.unwrap(), "from-p1");
    assert!(r.cooling_models().is_empty());
}

#[tokio::test]
async fn a_provider_out_of_reach_is_avoided_for_all_its_models() {
    // m1 and m2 at p1, m3 at p2.
    let (down, up) = (
        Fake::failing("p1", LlmError::Network("refused".into())),
        Fake::ok("p2"),
    );
    let providers: BTreeMap<String, Arc<dyn LlmProvider>> = BTreeMap::from([
        ("p1".to_string(), down.clone() as Arc<dyn LlmProvider>),
        ("p2".to_string(), up.clone() as Arc<dyn LlmProvider>),
    ]);
    let route = |p: &str, id: &str| ModelRoute {
        provider: p.into(),
        model_id: id.into(),
        ..Default::default()
    };
    let r = ModelRouter::new(
        providers,
        BTreeMap::from([
            ("m1".to_string(), route("p1", "id1")),
            ("m2".to_string(), route("p1", "id2")),
            ("m3".to_string(), route("p2", "id3")),
        ]),
        "p1",
    )
    .unwrap()
    .with_fallbacks(BTreeMap::from([
        ("m1".to_string(), vec!["m3".to_string()]),
        ("m2".to_string(), vec!["m3".to_string()]),
    ]))
    .unwrap();
    assert_eq!(answer(&r, "m1").await.unwrap(), "from-p2");
    assert_eq!(down.calls(), 1);
    // The other model of the same provider is not even tried.
    assert_eq!(answer(&r, "m2").await.unwrap(), "from-p2");
    assert_eq!(down.calls(), 1);
}
