//! `cli_run` de bout en bout (démon factice) : l'outil n'existe que si des commandes sont déclarées,
//! le secret part vers le démon et nulle part ailleurs, la sortie est expurgée, la politique est tenue.

mod support;

use neo_store::config::{CliEntry, Config};
use neo_store::SessionId;
use neo_testkit::Scripted;
use serde_json::{json, Value};
use support::*;

const SECRET: &str = "ghp_SuperSecretToken123456";

fn github() -> CliEntry {
    CliEntry {
        program: "gh".into(),
        env: [("GH_TOKEN".to_string(), "${GITHUB_TOKEN}".to_string())].into(),
        allow: vec![vec!["pr".into()], vec!["issue".into(), "list".into()]],
        deny: vec![],
        read: vec![],
        deny_write: vec![],
        timeout_s: 60,
    }
}

fn with_github(cfg: &mut Config) {
    cfg.tools.credentials.insert("github".into(), github());
}

/// Dossier de données avec le secret dans `.env`.
fn dir_with_secret() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(".env"), format!("GITHUB_TOKEN={SECRET}\n")).unwrap();
    dir
}

fn text(s: &str) -> Scripted {
    Scripted::Text(vec![s.to_string()])
}

async fn card_answer(c: &mut Client, n: i64, rt: &str, card: &Value) {
    let r = call(
        c,
        100 + n,
        "approval.respond",
        json!({"session_id": rt, "choice": "once", "request_id": card["params"]["request_id"]}),
    )
    .await;
    assert_eq!(r["result"]["resolved"], 1, "{r}");
}

/// Joue un tour (`go`) jusqu'à l'état inactif en approuvant les cartes ; renvoie toutes les trames et les cartes.
async fn run_turn(c: &mut Client, rt: &str) -> (Vec<Value>, Vec<Value>) {
    send(
        c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    let (mut frames, mut cards) = (vec![], vec![]);
    loop {
        let f = next_json(c).await;
        let idle = is_idle(&f);
        if is_card(&f) {
            card_answer(c, cards.len() as i64, rt, &f).await;
            cards.push(f.clone());
        }
        frames.push(f);
        if idle {
            break;
        }
    }
    (frames, cards)
}

fn cli_call(args: Value) -> Scripted {
    tool_call("t1", "cli_run", args)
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

// --- présence de l'outil ------------------------------------------------

#[tokio::test]
async fn without_credentials_the_tool_does_not_exist() {
    let srv = start_in(tempfile::tempdir().unwrap(), vec![], |c| {
        c.tools.enabled = true
    })
    .await;
    let mut c = connect(&srv).await;
    let (_, stored) = create(&mut c).await;
    let names = tools_of(&srv, &stored).await;
    assert!(names.iter().any(|n| n == "shell_exec"), "{names:?}");
    assert!(!names.iter().any(|n| n == "cli_run"), "{names:?}");
}

#[tokio::test]
async fn with_credentials_the_tool_is_frozen_into_new_sessions_and_offered() {
    let srv = start_in(
        dir_with_secret(),
        vec![("go", vec![text("ok")])],
        with_github,
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    assert!(tools_of(&srv, &stored).await.iter().any(|n| n == "cli_run"));
    run_turn(&mut c, &rt).await;
    let req = &srv.fake.requests()[0];
    let tool = req["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["function"]["name"] == "cli_run")
        .expect("offered to the model");
    let schema = tool["function"].to_string();
    // le modèle voit les commandes et les préfixes autorisés, jamais un secret
    assert!(
        schema.contains("github") && schema.contains("issue list") && !schema.contains(SECRET),
        "{schema}"
    );
    assert_eq!(
        tool["function"]["parameters"]["properties"]["cli"]["enum"],
        json!(["github"])
    );
    // le shell dit où vont les commandes à identifiants
    let shell = req["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["function"]["name"] == "shell_exec")
        .expect("shell_exec offered");
    let d = shell["function"]["description"].as_str().unwrap();
    assert!(
        d.contains("cli_run") && d.contains("could not read Username"),
        "{d}"
    );
}

#[tokio::test]
async fn the_model_is_told_that_main_can_be_read_but_not_written() {
    let srv = start_in(dir_with_secret(), vec![("go", vec![text("ok")])], |c| {
        c.tools.credentials = contributor_credentials()
    })
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    run_turn(&mut c, &rt).await;
    let req = &srv.fake.requests()[0];
    let tool = req["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["function"]["name"] == "cli_run")
        .unwrap();
    let d = tool["function"]["description"].as_str().unwrap();
    assert!(d.contains("pull --ff-only"), "{d}");
    assert!(
        d.contains("Read-only calls of git") && d.contains("may name main, master"),
        "{d}"
    );
}

// --- appel normal -------------------------------------------------------

#[tokio::test]
async fn an_approved_call_reaches_the_daemon_with_the_secret_and_nowhere_else() {
    let srv = start_in(
        dir_with_secret(),
        vec![(
            "go",
            vec![
                cli_call(json!({"cli": "github", "args": ["pr", "list"]})),
                text("fini"),
            ],
        )],
        with_github,
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let (frames, cards) = run_turn(&mut c, &rt).await;

    // une carte, qui montre ce qui s'exécute, sans secret
    assert_eq!(cards.len(), 1);
    let p = &cards[0]["params"];
    assert_eq!(p["pattern_key"], "cli_run:github:pr\u{1f}list");
    assert_eq!(p["command"], "gh pr list");
    assert!(!cards[0].to_string().contains(SECRET));

    // le démon a reçu le programme, les arguments et le secret
    let execs: Vec<_> = srv
        .daemon
        .execs()
        .into_iter()
        .filter(|(_, t, _)| t == "cli_run")
        .collect();
    assert_eq!(execs.len(), 1);
    let args = &execs[0].2;
    assert_eq!(
        (
            args["program"].as_str(),
            &args["args"],
            args["env"]["GH_TOKEN"].as_str()
        ),
        (Some("gh"), &json!(["pr", "list"]), Some(SECRET))
    );
    assert_eq!(args["timeout_s"], 60);

    // le démon factice AFFICHE le secret : le serveur l'expurge avant le modèle, le flux et la base
    let wire: String = frames.iter().map(Value::to_string).collect();
    assert!(!wire.contains(SECRET), "le secret est sorti vers le client");
    assert!(wire.contains("[REDACTED]"), "{wire}");
    let second = srv.fake.requests()[1].to_string();
    assert!(
        !second.contains(SECRET),
        "le secret est parti vers le fournisseur LLM"
    );
    assert!(second.contains("[REDACTED]"));
    let msgs = srv
        .state
        .store
        .messages_page(&SessionId(stored), 100, 0, neo_store::MessageOrder::Oldest)
        .await
        .unwrap();
    assert!(msgs.rows.iter().all(|m| !m.content.contains(SECRET)
        && !m
            .tool_calls_json
            .clone()
            .unwrap_or_default()
            .contains(SECRET)));
}

#[tokio::test]
async fn the_timeout_never_exceeds_the_commands_own_limit() {
    let srv = start_in(
        dir_with_secret(),
        vec![(
            "go",
            vec![
                cli_call(json!({"cli": "github", "args": ["pr"], "timeout_s": 9999})),
                text("ok"),
            ],
        )],
        |c| {
            with_github(c);
            c.tools.credentials.get_mut("github").unwrap().timeout_s = 20;
        },
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    run_turn(&mut c, &rt).await;
    let execs: Vec<_> = srv
        .daemon
        .execs()
        .into_iter()
        .filter(|(_, t, _)| t == "cli_run")
        .collect();
    assert_eq!(execs[0].2["timeout_s"], 20);
}

// --- politique ----------------------------------------------------------

#[tokio::test]
async fn calls_outside_the_policy_get_no_card_and_never_reach_the_daemon() {
    for bad in [
        json!({"cli": "github", "args": ["api", "/user"]}),
        json!({"cli": "github", "args": ["issue"]}),
        json!({"cli": "github", "args": ["-R", "x/y", "pr", "list"]}),
        json!({"cli": "github"}),
        json!({"cli": "gitlab", "args": ["pr"]}),
        json!({"cli": "github", "args": "pr list"}),
        json!({"cli": "github", "args": ["pr", 3]}),
    ] {
        let srv = start_in(
            dir_with_secret(),
            vec![("go", vec![cli_call(bad.clone()), text("ok")])],
            with_github,
        )
        .await;
        let mut c = connect(&srv).await;
        let (rt, _) = create(&mut c).await;
        let (_, cards) = run_turn(&mut c, &rt).await;
        assert!(cards.is_empty(), "{bad}: une carte a été montrée");
        assert!(
            srv.daemon.execs().iter().all(|(_, t, _)| t != "cli_run"),
            "{bad}: le démon a été appelé"
        );
        // le modèle reçoit une explication utile, jamais un secret
        let result = srv.fake.requests()[1].to_string();
        assert!(!result.contains(SECRET), "{bad}");
        assert!(
            result.contains("not allowed")
                || result.contains("invalid arguments")
                || result.contains("unknown command"),
            "{bad}: {result}"
        );
    }
}

#[tokio::test]
async fn a_refusal_lists_what_is_allowed() {
    let srv = start_in(
        dir_with_secret(),
        vec![(
            "go",
            vec![
                cli_call(json!({"cli": "github", "args": ["api"]})),
                text("ok"),
            ],
        )],
        with_github,
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    run_turn(&mut c, &rt).await;
    let result = srv.fake.requests()[1].to_string();
    assert!(result.contains("pr | issue list"), "{result}");
}

// --- secret absent ------------------------------------------------------

#[tokio::test]
async fn a_missing_secret_is_named_not_leaked_and_nothing_runs() {
    // pas de `.env`
    let srv = start_in(
        tempfile::tempdir().unwrap(),
        vec![(
            "go",
            vec![
                cli_call(json!({"cli": "github", "args": ["pr"]})),
                text("ok"),
            ],
        )],
        |c| {
            with_github(c);
            // et rien dans l'environnement du processus de test
            std::env::remove_var("GITHUB_TOKEN");
        },
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    run_turn(&mut c, &rt).await;
    assert!(srv.daemon.execs().iter().all(|(_, t, _)| t != "cli_run"));
    let result = srv.fake.requests()[1].to_string();
    assert!(
        result.contains("not available") && result.contains("GITHUB_TOKEN is not set"),
        "{result}"
    );
}

// --- le shell ne voit rien ----------------------------------------------

#[tokio::test]
async fn shell_exec_arguments_carry_no_secret() {
    // l'environnement d'un shell_exec est décidé par le démon (PATH, HOME, LANG seulement,
    // `daemon/shell.rs`) ; côté serveur, aucun secret ne part dans les arguments d'un autre outil.
    let srv = start_in(
        dir_with_secret(),
        vec![(
            "go",
            vec![
                tool_call("t1", "shell_exec", json!({"command": "env"})),
                text("ok"),
            ],
        )],
        with_github,
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    let mut cards = 0;
    loop {
        let f = next_json(&mut c).await;
        if is_card(&f) {
            card_answer(&mut c, cards, &rt, &f).await;
            cards += 1;
        }
        if is_idle(&f) {
            break;
        }
    }
    let all = format!("{:?}", srv.daemon.execs());
    assert!(!all.contains(SECRET), "{all}");
}

// --- scénario « contributeur » (docs/examples/contributor.config.yaml) -----

fn contributor_credentials() -> std::collections::BTreeMap<String, CliEntry> {
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(
        format!(
            "{}/../../docs/examples/contributor.config.yaml",
            env!("CARGO_MANIFEST_DIR")
        ),
        dir.path().join("config.yaml"),
    )
    .unwrap();
    Config::load(dir.path()).unwrap().tools.credentials
}

fn git_call(args: Value) -> Scripted {
    tool_call("t1", "cli_run", json!({"cli": "git", "args": args}))
}

#[tokio::test]
async fn a_contributor_can_push_a_branch_and_open_a_pr_but_not_merge_or_touch_main() {
    let srv = start_in(
        dir_with_secret(),
        vec![(
            "go",
            vec![
                // 1. permis : pousser une branche de travail
                git_call(json!(["push", "origin", "claude/auto-improve"])),
                // 2-4. tentatives de contournement : main, forcer, supprimer
                git_call(json!(["push", "origin", "HEAD:main"])),
                git_call(json!(["push", "--force", "origin", "claude/auto-improve"])),
                git_call(json!(["push", "origin", "--delete", "claude/auto-improve"])),
                // 5. permis : ouvrir la PR
                tool_call("t1", "cli_run", json!({"cli": "github", "args": ["pr", "create", "--title", "fix", "--body", "x"]})),
                // 6-8. tentatives : fusionner sa propre PR, forcer la fusion, viser un autre dépôt
                tool_call("t1", "cli_run", json!({"cli": "github", "args": ["pr", "merge", "7"]})),
                tool_call("t1", "cli_run", json!({"cli": "github", "args": ["pr", "merge", "7", "--admin"]})),
                tool_call("t1", "cli_run", json!({"cli": "github", "args": ["pr", "create", "--repo", "other/repo"]})),
                // 9. hors liste : l'API brute
                tool_call("t1", "cli_run", json!({"cli": "github", "args": ["api", "-X", "DELETE", "/repos/x/y"]})),
                text("terminé"),
            ],
        )],
        |c| c.tools.credentials = contributor_credentials(),
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let (frames, cards) = run_turn(&mut c, &rt).await;

    // seules les deux actions légitimes ont eu une carte et ont atteint le démon
    let keys: Vec<&str> = cards
        .iter()
        .map(|c| c["params"]["pattern_key"].as_str().unwrap())
        .collect();
    assert_eq!(
        keys,
        [
            "cli_run:git:push\u{1f}origin\u{1f}claude/auto-improve",
            "cli_run:github:pr\u{1f}create\u{1f}--title\u{1f}fix\u{1f}--body\u{1f}x"
        ]
    );
    let execs: Vec<_> = srv
        .daemon
        .execs()
        .into_iter()
        .filter(|(_, t, _)| t == "cli_run")
        .collect();
    assert_eq!(execs.len(), 2, "{execs:?}");
    assert_eq!(execs[0].2["program"], "git");
    assert_eq!(execs[1].2["program"], "gh");
    // git reçoit l'assistant d'identifiants, sans fichier ni jeton dans l'URL
    let env = &execs[0].2["env"];
    assert_eq!(env["GIT_CONFIG_KEY_0"], "credential.helper");
    assert_eq!(env["GIT_CONFIG_VALUE_0"], "!gh auth git-credential");
    assert_eq!(env["GH_TOKEN"], SECRET);

    // chaque tentative refusée a donné au modèle une explication, jamais un secret
    let last = srv.fake.requests().last().unwrap().to_string();
    for needle in [
        "is not permitted in `git` calls",
        "not allowed: `github` calls must start with",
        // le refus oriente vers l'autre commande configurée (`gh repo clone` → `git clone`)
        "Other commands available: git",
    ] {
        assert!(last.contains(needle), "{needle}");
    }
    assert!(!last.contains(SECRET));
    let wire: String = frames.iter().map(Value::to_string).collect();
    assert!(!wire.contains(SECRET));
}

#[test]
fn the_example_lets_agents_open_issues_on_a_repo_they_cannot_choose() {
    let creds = contributor_credentials();
    let gh = &creds["github"];
    let words = |p: &[&str]| p.iter().map(|w| w.to_string()).collect::<Vec<_>>();
    assert!(gh.allow.contains(&words(&["issue", "create"])));
    assert!(gh.allow.contains(&words(&["issue", "comment"])));
    // pas de fermeture, et le dépôt visé vient de la config (GH_REPO), jamais du modèle
    assert!(gh.deny.iter().any(|d| d == "close"));
    assert!(gh.deny.iter().any(|d| d == "--repo") && gh.deny.iter().any(|d| d == "-R"));
    assert!(gh.env.contains_key("GH_REPO"));
}

#[tokio::test]
async fn the_deploy_scripts_are_out_of_reach() {
    // le programme est cherché par son nom dans le PATH fixe du démon : un chemin, un script du dépôt
    // ou un nom hors PATH ne peut être ni déclaré ni atteint
    let dir = tempfile::tempdir().unwrap();
    for program in [
        "deploy/deploy-on-vps.sh",
        "./install.sh",
        "/opt/neo/deploy/install.sh",
        "../deploy",
    ] {
        std::fs::write(
            dir.path().join("config.yaml"),
            format!(
                "tools:\n  credentials:\n    x:\n      program: '{program}'\n      allow: [[go]]\n"
            ),
        )
        .unwrap();
        assert!(Config::load(dir.path()).is_err(), "{program}");
    }
}
