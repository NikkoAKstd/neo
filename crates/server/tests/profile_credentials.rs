//! Identifiants par profil (`tools.credentials` dans la `config.yaml` d'un profil) : un profil qui
//! en déclare REMPLACE les commandes du global (superposition : une section absente reprend le
//! global), le secret vient du `.env` PARTAGÉ, une déclaration invalide refuse la session.

mod support;

use neo_store::config::{CliEntry, Config};
use neo_store::profiles::{NewProfile, ProfileRegistry};
use neo_store::SessionId;
use neo_testkit::Scripted;
use serde_json::{json, Value};
use support::*;

const SECRET: &str = "ghp_SuperSecretToken123456";

fn github() -> CliEntry {
    CliEntry {
        program: "gh".into(),
        env: [("GH_TOKEN".to_string(), "${GITHUB_TOKEN}".to_string())].into(),
        allow: vec![vec!["pr".into()]],
        deny: vec![],
        read: vec![],
        deny_write: vec![],
        timeout_s: 60,
    }
}

fn global_github(cfg: &mut Config) {
    cfg.tools.credentials.insert("github".into(), github());
}

fn text(s: &str) -> Scripted {
    Scripted::Text(vec![s.to_string()])
}

/// Dossier de données avec le secret dans le `.env` (partagé par tous les profils).
fn dir_with_secret() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(".env"), format!("GITHUB_TOKEN={SECRET}\n")).unwrap();
    dir
}

fn make_profile(dir: &std::path::Path, name: &str, yaml: &str) {
    let reg = ProfileRegistry::new(dir);
    reg.create(
        NewProfile {
            name: name.into(),
            ..Default::default()
        },
        &[],
    )
    .unwrap();
    std::fs::write(reg.dir(name).join("config.yaml"), yaml).unwrap();
}

const OPS: &str = "\
tools:
  credentials:
    deploy:
      program: gh
      env: {GH_TOKEN: \"${GITHUB_TOKEN}\"}
      allow: [[repo]]
";

async fn create_in(c: &mut Client, profile: Option<&str>) -> Result<(String, String), Value> {
    let mut p = json!({"cols": 96, "source": "desktop"});
    if let Some(n) = profile {
        p["profile"] = json!(n);
    }
    let r = call(c, 7, "session.create", p).await;
    if r.get("error").is_some() {
        return Err(r["error"].clone());
    }
    Ok((
        r["result"]["session_id"].as_str().unwrap().to_owned(),
        r["result"]["stored_session_id"]
            .as_str()
            .unwrap()
            .to_owned(),
    ))
}

async fn run_turn(c: &mut Client, rt: &str) -> Vec<Value> {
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
            let r = call(
                c,
                100 + cards.len() as i64,
                "approval.respond",
                json!({"session_id": rt, "choice": "once", "request_id": f["params"]["request_id"]}),
            )
            .await;
            assert_eq!(r["result"]["resolved"], 1, "{r}");
            cards.push(f);
        }
        if idle {
            return cards;
        }
    }
}

async fn tools_of(srv: &Srv, stored: &str) -> Vec<String> {
    let rec = srv
        .state
        .store
        .get_session(&SessionId(stored.into()))
        .await
        .unwrap();
    serde_json::from_str(&rec.tools_json).unwrap()
}

#[tokio::test]
async fn a_profile_runs_its_own_command_with_the_shared_env_secret() {
    let dir = dir_with_secret();
    make_profile(dir.path(), "ops", OPS);
    let srv = start_in(
        dir,
        vec![(
            "go",
            vec![
                tool_call(
                    "t1",
                    "cli_run",
                    json!({"cli": "deploy", "args": ["repo", "view"]}),
                ),
                text("fini"),
            ],
        )],
        global_github,
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create_in(&mut c, Some("ops")).await.unwrap();
    let cards = run_turn(&mut c, &rt).await;
    assert_eq!(cards.len(), 1);
    assert_eq!(
        cards[0]["params"]["pattern_key"],
        "cli_run:deploy:repo\u{1f}view"
    );
    let execs: Vec<_> = srv
        .daemon
        .execs()
        .into_iter()
        .filter(|(_, t, _)| t == "cli_run")
        .collect();
    assert_eq!(execs.len(), 1);
    assert_eq!(execs[0].2["program"], "gh");
    assert_eq!(execs[0].2["env"]["GH_TOKEN"], SECRET);
}

#[tokio::test]
async fn a_profile_list_replaces_the_global_one() {
    let dir = dir_with_secret();
    make_profile(dir.path(), "ops", OPS);
    let srv = start_in(
        dir,
        vec![(
            "go",
            vec![
                // `ops` n'a plus `github` : sa liste remplace celle du global
                tool_call(
                    "t1",
                    "cli_run",
                    json!({"cli": "github", "args": ["pr", "list"]}),
                ),
                text("fini"),
            ],
        )],
        global_github,
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create_in(&mut c, Some("ops")).await.unwrap();
    let cards = run_turn(&mut c, &rt).await;
    assert!(
        cards.is_empty(),
        "une commande hors catalogue n'ouvre pas de carte"
    );
    assert!(srv.daemon.execs().iter().all(|(_, t, _)| t != "cli_run"));
    let told = srv.fake.requests()[1].to_string();
    assert!(
        told.contains("unknown command") && told.contains("deploy"),
        "{told}"
    );
}

#[tokio::test]
async fn profiles_without_the_section_and_default_keep_the_global_commands() {
    let dir = dir_with_secret();
    make_profile(dir.path(), "ops", OPS);
    make_profile(dir.path(), "plain", "default_model: fake-model\n");
    let srv = start_in(dir, vec![], global_github).await;
    let mut c = connect(&srv).await;
    let (_, plain) = create_in(&mut c, Some("plain")).await.unwrap();
    assert!(tools_of(&srv, &plain).await.iter().any(|n| n == "cli_run"));
    let (_, default) = create_in(&mut c, None).await.unwrap();
    assert!(tools_of(&srv, &default)
        .await
        .iter()
        .any(|n| n == "cli_run"));
}

#[tokio::test]
async fn an_empty_list_removes_the_tool_and_it_exists_without_any_global_command() {
    let dir = dir_with_secret();
    make_profile(dir.path(), "none", "tools:\n  credentials: {}\n");
    make_profile(dir.path(), "ops", OPS);
    // aucun identifiant au global : l'outil existe parce qu'un profil en déclare
    let srv = start_in(dir, vec![], |c| c.tools.enabled = true).await;
    let mut c = connect(&srv).await;
    let (_, none) = create_in(&mut c, Some("none")).await.unwrap();
    assert!(!tools_of(&srv, &none).await.iter().any(|n| n == "cli_run"));
    let (_, ops) = create_in(&mut c, Some("ops")).await.unwrap();
    assert!(tools_of(&srv, &ops).await.iter().any(|n| n == "cli_run"));
    let (_, default) = create_in(&mut c, None).await.unwrap();
    assert!(
        !tools_of(&srv, &default)
            .await
            .iter()
            .any(|n| n == "cli_run"),
        "le global n'a aucune commande"
    );
}

#[tokio::test]
async fn an_invalid_declaration_opens_no_session() {
    let dir = dir_with_secret();
    make_profile(
        dir.path(),
        "bad",
        "tools:\n  credentials:\n    sh:\n      program: bash\n      allow: [[-c]]\n",
    );
    let srv = start_in(dir, vec![], global_github).await;
    let mut c = connect(&srv).await;
    let e = create_in(&mut c, Some("bad")).await.unwrap_err();
    assert!(
        e["message"]
            .as_str()
            .unwrap()
            .contains("permissions of this profile are refused"),
        "{e}"
    );
}

#[tokio::test]
async fn a_command_can_run_with_the_persons_own_code_sign_in_and_never_the_shared_token() {
    use sha2::{Digest, Sha256};
    std::env::set_var(
        "NEO_VAULT_KEY",
        "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=",
    );
    let call_gh = |id: &str| {
        tool_call(
            id,
            "cli_run",
            json!({"cli": "github", "args": ["pr", "list"]}),
        )
    };
    let srv = start_in(
        dir_with_secret(),
        vec![(
            "go",
            vec![call_gh("t1"), text("no"), call_gh("t2"), text("fini")],
        )],
        |c| {
            global_github(c);
            // No forge to reach: nothing of this test leaves the machine.
            c.code.api_url = "https://127.0.0.1:9".into();

            c.tools
                .credentials
                .get_mut("github")
                .unwrap()
                .env
                .insert("GH_TOKEN".into(), "${CODE_GITHUB_TOKEN}".into());
        },
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create_in(&mut c, None).await.unwrap();
    // Not signed in: nothing runs, and the server's token does not stand in.
    run_turn(&mut c, &rt).await;
    assert!(srv.daemon.execs().iter().all(|(_, t, _)| t != "cli_run"));
    let told = srv.fake.requests()[1].to_string();
    assert!(told.contains("not signed in with GitHub"), "{told}");

    let who: String = Sha256::digest(LOGIN.as_bytes())[..12]
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect();
    srv.state
        .secrets
        .vault
        .set(&format!("CODE_GITHUB_{who}"), "gho_my_own_token")
        .unwrap();
    let cards = run_turn(&mut c, &rt).await;
    let said = cards[0]["params"]["description"].as_str().unwrap();
    assert!(said.contains("under your own GitHub sign-in"), "{said}");
    let execs = srv.daemon.execs();
    let ran = execs.iter().find(|(_, t, _)| t == "cli_run").unwrap();
    assert_eq!(ran.2["env"]["GH_TOKEN"], "gho_my_own_token");
    // The forge does not know this token: no name, so Git commits nothing under the server's.
    assert_eq!(ran.2["env"]["GIT_AUTHOR_NAME"], "");
    assert_eq!(ran.2["env"]["GIT_COMMITTER_EMAIL"], "");
}

#[tokio::test]
async fn git_itself_gets_the_persons_sign_in_for_the_address_of_the_forge_only() {
    std::env::set_var(
        "NEO_VAULT_KEY",
        "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=",
    );
    let srv = start_in(
        dir_with_secret(),
        vec![(
            "go",
            vec![
                tool_call(
                    "t1",
                    "cli_run",
                    json!({"cli": "github", "args": ["pr", "list"]}),
                ),
                text("fini"),
            ],
        )],
        |c| {
            global_github(c);
            c.code.api_url = "https://127.0.0.1:9".into();
            let entry = c.tools.credentials.get_mut("github").unwrap();
            entry.program = "git".into();
            entry
                .env
                .insert("GH_TOKEN".into(), "${CODE_GITHUB_TOKEN}".into());
        },
    )
    .await;
    use sha2::{Digest, Sha256};
    let who: String = Sha256::digest(LOGIN.as_bytes())[..12]
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect();
    srv.state
        .secrets
        .vault
        .set(&format!("CODE_GITHUB_{who}"), "gho_my_own_token")
        .unwrap();
    let mut c = connect(&srv).await;
    let (rt, _) = create_in(&mut c, None).await.unwrap();
    run_turn(&mut c, &rt).await;
    let execs = srv.daemon.execs();
    let ran = execs.iter().find(|(_, t, _)| t == "cli_run").unwrap();
    let env = &ran.2["env"];
    assert_eq!(env["GIT_CONFIG_COUNT"], "1", "{env}");
    assert_eq!(
        env["GIT_CONFIG_KEY_0"],
        "http.https://github.com/.extraHeader"
    );
    // x-access-token:gho_my_own_token
    assert_eq!(
        env["GIT_CONFIG_VALUE_0"],
        "Authorization: Basic eC1hY2Nlc3MtdG9rZW46Z2hvX215X293bl90b2tlbg=="
    );
}
