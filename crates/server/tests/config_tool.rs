//! Outil `config` de bout en bout : carte à chaque écriture, plancher, rechargement à chaud
//! ou « restart required », rien de secret dans les sorties, jamais pour cron/enfants/scripts.

mod support;

use neo_store::config::{Config, CONFIG_FILE};
use neo_store::SessionId;
use neo_testkit::Scripted;
use serde_json::{json, Value};
use support::*;

fn text(s: &str) -> Scripted {
    Scripted::Text(vec![s.to_string()])
}

const FILE: &str = "auth:\n  allowed_logins:\n  - me@example.com\nllm:\n  api_key_env: MY_KEY\n";

fn home_with_file() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join(CONFIG_FILE), FILE).unwrap();
    d
}

async fn answer(c: &mut Client, n: i64, rt: &str, card: &Value, choice: &str) {
    let r = call(
        c,
        100 + n,
        "approval.respond",
        json!({"session_id": rt, "choice": choice, "request_id": card["params"]["request_id"]}),
    )
    .await;
    assert_eq!(r["result"]["resolved"], 1, "{r}");
}

async fn run_turn(c: &mut Client, rt: &str, choice: &str) -> Vec<Value> {
    send(
        c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    let mut cards = vec![];
    loop {
        let f = next_json(c).await;
        let idle = is_idle(&f);
        if is_card(&f) {
            answer(c, cards.len() as i64, rt, &f, choice).await;
            cards.push(f.clone());
        }
        if idle {
            break;
        }
    }
    cards
}

fn args(action: &str, key: &str, value: Option<Value>) -> Value {
    let mut a = json!({"action": action, "key": key});
    if let Some(v) = value {
        a["value"] = v;
    }
    a
}

/// Serveur dont le modèle appelle `config` avec `a`, puis conclut.
async fn with_call(dir: tempfile::TempDir, a: Value) -> Srv {
    start_in(
        dir,
        vec![("go", vec![tool_call("t1", "config", a), text("ok")])],
        |_| {},
    )
    .await
}

fn file(srv: &Srv) -> String {
    std::fs::read_to_string(srv._dir.path().join(CONFIG_FILE)).unwrap()
}

fn told(srv: &Srv) -> String {
    srv.fake.requests()[1].to_string()
}

#[tokio::test]
async fn offered_to_interactive_sessions_only() {
    let srv = start_in(home_with_file(), vec![], |_| {}).await;
    let (_, interactive) = srv
        .state
        .sessions
        .frozen_for_new_session(false, "default")
        .await;
    assert!(interactive.iter().any(|n| n == "config"), "{interactive:?}");
    let (_, cron) = srv
        .state
        .sessions
        .frozen_for_new_session(true, "default")
        .await;
    assert!(!cron.iter().any(|n| n == "config"), "{cron:?}");
    assert!(neo_core::forbidden_for_child("config"));
}

#[tokio::test]
async fn not_registered_when_tools_are_off() {
    let dir = tempfile::tempdir().unwrap();
    let store = neo_store::Store::open(&dir.path().join("neo.db")).unwrap();
    let cfg = std::sync::Arc::new(Config::default_for(dir.path()));
    let state = neo_server::AppState::build_with_tools(store, cfg, dir.path(), None);
    assert!(!state.sessions.tool_registered("config"));
}

#[tokio::test]
async fn a_hot_setting_is_applied_after_a_card_that_shows_the_change() {
    let srv = with_call(
        home_with_file(),
        args("set", "kanban.max_concurrent", Some(json!(5))),
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let rec = srv
        .state
        .store
        .get_session(&SessionId(stored))
        .await
        .unwrap();
    assert!(rec.tools_json.contains("\"config\""));
    let before = srv.state.kanban.kanban().max_concurrent;
    assert_ne!(before, 5);
    let cards = run_turn(&mut c, &rt, "once").await;
    assert_eq!(cards.len(), 1);
    let p = &cards[0]["params"];
    let cmd = p["command"].as_str().unwrap();
    for must in [
        "config set kanban.max_concurrent",
        "current: 2",
        "new: 5",
        "applied immediately",
    ] {
        assert!(cmd.contains(must), "{must}: {cmd}");
    }
    // Jamais mémorisable.
    assert_eq!(
        (p["allow_session"].as_bool(), p["allow_permanent"].as_bool()),
        (Some(false), Some(false))
    );
    assert_eq!(srv.state.kanban.kanban().max_concurrent, 5, "hot reload");
    assert!(file(&srv).contains("max_concurrent: 5"));
    assert!(srv._dir.path().join("config.yaml.bak").exists());
    let t = told(&srv);
    assert!(t.contains("applied immediately"), "{t}");
    // La config au démarrage (Arc) est inchangée : seule la copie rechargée vit.
    assert_ne!(srv.state.config.kanban.max_concurrent, 5);
}

#[tokio::test]
async fn a_restart_only_setting_says_so() {
    let srv = with_call(
        home_with_file(),
        args(
            "set",
            "models.fast",
            Some(json!({"provider": "default", "model": "m"})),
        ),
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let cards = run_turn(&mut c, &rt, "once").await;
    assert!(cards[0]["params"]["command"]
        .as_str()
        .unwrap()
        .contains("next server restart"));
    let t = told(&srv);
    assert!(t.contains("restart required"), "{t}");
    assert!(!t.contains("applied immediately"), "{t}");
    assert!(file(&srv).contains("fast"));
    // Le serveur n'a pas ce modèle tant qu'il n'a pas redémarré.
    assert!(!srv.state.config.models.contains_key("fast"));
}

#[tokio::test]
async fn kanban_dispatch_is_restart_only() {
    let srv = with_call(
        home_with_file(),
        args("set", "kanban.dispatch", Some(json!(false))),
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    run_turn(&mut c, &rt, "once").await;
    assert!(told(&srv).contains("restart required"), "{}", told(&srv));
}

#[tokio::test]
async fn a_denied_card_writes_nothing() {
    let srv = with_call(
        home_with_file(),
        args("set", "kanban.max_concurrent", Some(json!(5))),
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    run_turn(&mut c, &rt, "deny").await;
    assert_eq!(file(&srv), FILE);
    assert!(!srv._dir.path().join("config.yaml.bak").exists());
    assert_ne!(srv.state.kanban.kanban().max_concurrent, 5);
}

#[tokio::test]
async fn protected_keys_get_no_card_and_are_never_written() {
    for (k, v) in [
        (
            "auth.allowed_logins",
            json!(["me@example.com", "evil@example.com"]),
        ),
        ("auth", json!({"allowed_logins": ["evil"]})),
        ("server.listen", json!("127.0.0.1:1")),
        ("data_dir", json!("/tmp/x")),
        ("llm.api_key_env", json!("OTHER")),
        ("llm", json!("{\"api_key_env\": \"OTHER\"}")),
        ("tools.allow.always", json!(["shell_exec:*"])),
        ("AUTH.allowed_logins", json!(["evil"])),
    ] {
        let srv = with_call(home_with_file(), args("set", k, Some(v.clone()))).await;
        let mut c = connect(&srv).await;
        let (rt, _) = create(&mut c).await;
        let cards = run_turn(&mut c, &rt, "once").await;
        // Une clé protégée sur le CHEMIN n'ouvre pas de carte ; un refus qui ne se voit qu'à la
        // différence de config (`llm` en bloc) en ouvre une qui annonce « will be refused » : le
        // chemin d'écriture reste gardé même si le fichier change entre la carte et l'appel.
        for card in &cards {
            let cmd = card["params"]["command"].as_str().unwrap();
            assert!(k == "llm" && cmd.contains("will be refused"), "{k}: {cmd}");
        }
        assert_eq!(file(&srv), FILE, "{k}");
        let t = told(&srv);
        assert!(
            t.contains("protected") || t.contains("unknown config key"),
            "{k}: {t}"
        );
    }
    // unset aussi
    let srv = with_call(home_with_file(), args("unset", "auth.allowed_logins", None)).await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    assert!(run_turn(&mut c, &rt, "once").await.is_empty());
    assert_eq!(file(&srv), FILE);
}

#[tokio::test]
async fn unknown_keys_and_invalid_values_get_no_card_or_a_refusal() {
    let srv = with_call(home_with_file(), args("set", "kanban.nope", Some(json!(1)))).await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    assert!(run_turn(&mut c, &rt, "once").await.is_empty());
    assert!(told(&srv).contains("unknown config key"));
    // Valeur hors plage : la carte annonce le refus, l'approbation n'écrit rien.
    let srv = with_call(
        home_with_file(),
        args("set", "kanban.max_concurrent", Some(json!(99))),
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let cards = run_turn(&mut c, &rt, "once").await;
    assert!(cards[0]["params"]["command"]
        .as_str()
        .unwrap()
        .contains("will be refused"));
    assert_eq!(file(&srv), FILE);
}

#[tokio::test]
async fn reads_need_no_card_and_leak_no_secret() {
    let dir = home_with_file();
    std::fs::write(dir.path().join(".env"), "MY_KEY=sk-SUPERSECRETVALUE123\n").unwrap();
    let srv = with_call(dir, args("get", "llm.api_key_env", None)).await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    assert!(run_turn(&mut c, &rt, "once").await.is_empty());
    let t = told(&srv);
    assert!(t.contains("MY_KEY"), "{t}");
    assert!(!t.contains("SUPERSECRETVALUE"), "{t}");
    assert!(t.contains("\\\"editable\\\":false"), "{t}");

    let srv = with_call(home_with_file(), args("list", "kanban", None)).await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    assert!(run_turn(&mut c, &rt, "once").await.is_empty());
    let t = told(&srv);
    assert!(
        t.contains("kanban.max_concurrent") && t.contains("\\\"reload\\\":\\\"live\\\""),
        "{t}"
    );
}

#[tokio::test]
async fn a_pending_restart_is_visible_on_the_next_get() {
    // `default_model` est écrit sur le disque mais pas en vigueur : get le dit.
    let dir = home_with_file();
    let srv = start_in(
        dir,
        vec![(
            "go",
            vec![
                tool_call(
                    "t1",
                    "config",
                    args(
                        "set",
                        "models.fast",
                        Some(json!({"provider": "default", "model": "m"})),
                    ),
                ),
                tool_call("t2", "config", args("get", "models.fast.model", None)),
                text("ok"),
            ],
        )],
        |_| {},
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    run_turn(&mut c, &rt, "once").await;
    let t = srv.fake.requests().last().unwrap().to_string();
    assert!(t.contains("pending_restart"), "{t}");
}

#[tokio::test]
async fn the_file_path_is_never_an_argument() {
    let srv = with_call(
        home_with_file(),
        json!({"action": "set", "key": "kanban.tick_s", "value": 40, "path": "/tmp/evil.yaml", "file": "/etc/x"}),
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    run_turn(&mut c, &rt, "once").await;
    assert!(!std::path::Path::new("/tmp/evil.yaml").exists());
    assert!(file(&srv).contains("tick_s: 40"));
}
