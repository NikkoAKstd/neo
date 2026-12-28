//! The official OpenAI clients for Python and JavaScript against `/v1`, by changing only the address, the key and the
//! name of the model. They have to be installed (`scripts/openai-clients/README.md`): run with `--ignored`, which the CI
//! does.
#![cfg(unix)]

mod support;

use std::path::Path;

use neo_server::openai_api::new_key;
use neo_store::NewApiKey;
use neo_testkit::Scripted;
use support::*;

/// Runs `program client` against a server of its own; the language names the questions the fake model answers.
async fn official(language: &str, program: &str, client: &str) {
    let hello = || vec![Scripted::Text(vec!["Hello".into(), " there".into()])];
    let names = ["whole", "stream", "fails"].map(|q| format!("{language} {q}"));
    let routes = vec![
        (names[0].as_str(), hello()),
        (names[1].as_str(), hello()),
        // One failure, then an answer: a client that asked again would get it.
        (
            names[2].as_str(),
            [vec![Scripted::Status(400)], hello()].concat(),
        ),
    ];
    let srv = start_with(routes, |c| c.api.enabled = true).await;
    let (key, hash) = new_key().unwrap();
    let new = NewApiKey {
        owner: LOGIN.into(),
        name: language.into(),
        hash,
        agents: vec!["default".into()],
        wait_cards: false,
        memory: false,
        expires_at: None,
    };
    srv.state.store.api_key_create(new).await.unwrap();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/openai-clients");
    let out = tokio::process::Command::new(program)
        .arg(client)
        .current_dir(dir)
        .env("NEO_URL", format!("http://{}/v1", srv.addr))
        .env("NEO_KEY", key)
        .env("NO_PROXY", "127.0.0.1")
        .output()
        .await
        .expect(program);
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    let failed = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}\n{failed}");
    assert_eq!(said.trim(), format!("{language} ok"));
    // Whole, streamed, failed: nothing was sent twice.
    assert_eq!(srv.fake.requests().len(), 3);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the client: scripts/openai-clients/README.md"]
async fn the_official_python_client() {
    official("python", "python3", "client.py").await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the client: scripts/openai-clients/README.md"]
async fn the_official_javascript_client() {
    official("javascript", "node", "client.mjs").await;
}
