//! Outils HTTP sans code d'un profil : `http_call` n'est offert qu'au profil qui en déclare, ses
//! instructions les listent (jamais l'adresse ni un secret), chaque appel passe par une carte, et la
//! réponse (ici : l'échec d'un hôte injoignable) ne contient jamais le secret des en-têtes.
#![cfg(unix)]

mod support;

use std::collections::BTreeMap;

use neo_store::http_tools::{HttpParam, HttpToolEntry};
use neo_store::profiles::{NewProfile, ProfileRegistry};
use neo_store::SessionId;
use serde_json::{json, Value};
use support::*;

fn text(s: &str) -> neo_testkit::Scripted {
    neo_testkit::Scripted::Text(vec![s.to_string()])
}

fn seeded() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let reg = ProfileRegistry::new(dir.path());
    reg.create(
        NewProfile {
            name: "api".into(),
            description: None,
            display_name: None,
            soul: None,
            default_model: None,
            description_auto: false,
        },
        &[],
    )
    .unwrap();
    let tool = HttpToolEntry {
        description: "Météo d'une ville".into(),
        url: "https://api.neo-test.invalid/v1/weather?city={{city}}".into(),
        headers: BTreeMap::from([("Authorization".into(), "Bearer ${WEATHER_KEY}".into())]),
        params: vec![HttpParam {
            name: "city".into(),
            description: "La ville".into(),
            required: true,
        }],
        ..Default::default()
    };
    reg.set_http_tools("api", Some(&BTreeMap::from([("weather".to_owned(), tool)])))
        .unwrap();
    std::fs::write(dir.path().join(".env"), "WEATHER_KEY=sekret-value-123\n").unwrap();
    dir
}

#[tokio::test]
async fn only_the_declaring_profile_gets_the_tool_and_a_call_asks_for_a_card() {
    let srv = start_in(
        seeded(),
        vec![(
            "go",
            vec![
                tool_call(
                    "h1",
                    "http_call",
                    json!({"tool": "weather", "params": {"city": "Paris & co"}}),
                ),
                text("done"),
            ],
        )],
        |_| {},
    )
    .await;
    let mut c = connect(&srv).await;

    // The default profile: no `http_call`, no paragraph.
    let (_, plain) = create(&mut c).await;
    let rec = srv
        .state
        .store
        .get_session(&SessionId(plain))
        .await
        .unwrap();
    assert!(!rec.tools_json.contains("http_call"), "{}", rec.tools_json);
    assert!(!rec.system_prompt.contains("## HTTP tools"));

    // The declaring profile: the tool and its list (name and parameters, nothing else).
    let r = call(&mut c, 3, "session.create", json!({"profile": "api"})).await;
    let rt = r["result"]["session_id"].as_str().unwrap().to_owned();
    let stored = r["result"]["stored_session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let rec = srv
        .state
        .store
        .get_session(&SessionId(stored))
        .await
        .unwrap();
    assert!(rec.tools_json.contains("http_call"), "{}", rec.tools_json);
    assert!(
        rec.system_prompt.contains("`weather` (city)"),
        "{}",
        rec.system_prompt
    );
    assert!(
        !rec.system_prompt.contains("neo-test.invalid")
            && !rec.system_prompt.contains("WEATHER_KEY"),
        "{}",
        rec.system_prompt
    );

    // A call asks for a card that names the tool; approved, it fails on the unreachable host and
    // the secret is nowhere in what the model gets back.
    send(
        &mut c,
        4,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    let mut cards: Vec<Value> = vec![];
    loop {
        let f = next_json(&mut c).await;
        let idle = is_idle(&f);
        if is_card(&f) {
            assert!(
                f["params"]["command"]
                    .as_str()
                    .unwrap()
                    .contains("http_call weather"),
                "{f}"
            );
            call(
                &mut c,
                100,
                "approval.respond",
                json!({"session_id": rt, "choice": "once", "request_id": f["params"]["request_id"]}),
            )
            .await;
            cards.push(f);
        }
        if idle {
            break;
        }
    }
    assert_eq!(cards.len(), 1);
    let last =
        serde_json::to_string(&srv.fake.requests_for("go").last().unwrap()["messages"]).unwrap();
    assert!(
        last.contains("http_call") || last.contains("request failed") || last.contains("refused"),
        "{last}"
    );
    assert!(!last.contains("sekret-value-123"), "{last}");
}

#[tokio::test]
async fn a_call_to_an_unknown_tool_or_with_a_missing_parameter_is_an_error_the_model_sees() {
    let srv = start_in(
        seeded(),
        vec![(
            "go",
            vec![
                tool_call("h1", "http_call", json!({"tool": "nope"})),
                tool_call("h2", "http_call", json!({"tool": "weather", "params": {}})),
                text("done"),
            ],
        )],
        |_| {},
    )
    .await;
    let mut c = connect(&srv).await;
    let r = call(&mut c, 3, "session.create", json!({"profile": "api"})).await;
    let rt = r["result"]["session_id"].as_str().unwrap().to_owned();
    send(
        &mut c,
        4,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    loop {
        let f = next_json(&mut c).await;
        if is_card(&f) {
            call(
                &mut c,
                100,
                "approval.respond",
                json!({"session_id": rt, "choice": "once", "request_id": f["params"]["request_id"]}),
            )
            .await;
        }
        if is_idle(&f) {
            break;
        }
    }
    let last =
        serde_json::to_string(&srv.fake.requests_for("go").last().unwrap()["messages"]).unwrap();
    assert!(
        last.contains("unknown HTTP tool") && last.contains("weather"),
        "{last}"
    );
    assert!(last.contains("missing parameter"), "{last}");
}
