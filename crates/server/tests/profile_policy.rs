//! Droits par profil de bout en bout : la politique d'un profil est résolue à la création
//! de la session, gelée avec elle, et s'applique aux cartes, au réseau et aux racines ; les runs
//! Kanban d'un profil suivent la politique de leur profil ; une surcharge qui assouplirait le global
//! est refusée.
#![cfg(unix)]

mod support;

use std::time::Duration;

use neo_core::roots::{RootMode, RootSpec};
use neo_core::{ApprovalMode, ApprovalSpec, CronMode};
use neo_store::config::Config;
use neo_store::profiles::{NewProfile, ProfileRegistry};
use neo_testkit::Scripted;
use serde_json::{json, Value};
use support::*;

fn spec(name: &str, path: &str, mode: RootMode) -> RootSpec {
    RootSpec {
        name: name.into(),
        path: path.into(),
        mode,
    }
}

fn shell(cmd: &str) -> Scripted {
    tool_call("t1", "shell_exec", json!({ "command": cmd }))
}

/// Un profil nommé dont le `config.yaml` est `yaml`, créé sur disque avant ou après le démarrage.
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

fn daemon_runs_shell(srv: &Srv) {
    srv.daemon
        .runner
        .scripted
        .lock()
        .unwrap()
        .insert("shell_exec".into(), (true, "ran ok".into()));
}

fn daemon_says_roots(srv: &Srv, roots: &[(&str, &str, bool)]) {
    let list: Vec<Value> = roots
        .iter()
        .map(|(n, m, ro)| json!({"name": n, "mode": m, "os_readonly": ro}))
        .collect();
    srv.daemon.runner.scripted.lock().unwrap().insert(
        "roots_info".into(),
        (true, json!({ "roots": list }).to_string()),
    );
}

fn execs_of(srv: &Srv, tool: &str) -> Vec<Value> {
    srv.daemon
        .execs()
        .into_iter()
        .filter(|(_, t, _)| t == tool)
        .map(|(_, _, a)| a)
        .collect()
}

/// Crée une session du profil `profile` (`None` : sans profil) ; `(runtime id, stored id)` ou la
/// réponse d'erreur.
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

async fn info_of(c: &mut Client, stored: &str) -> Value {
    let r = call(
        c,
        9,
        "session.resume",
        json!({"session_id": stored, "cols": 96}),
    )
    .await;
    r["result"]["info"].clone()
}

/// Un tour : les cartes sont vues, jamais répondues ; rend `(trames, cartes)`.
async fn run(c: &mut Client, rt: &str, prompt: &str) -> (Vec<Value>, Vec<Value>) {
    send(
        c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": prompt}),
    )
    .await;
    let (mut frames, mut cards) = (vec![], vec![]);
    loop {
        let f = next_json(c).await;
        let (idle, is_c) = (is_idle(&f), is_card(&f));
        if is_c {
            cards.push(f.clone());
        }
        frames.push(f);
        if idle || is_c {
            return (frames, cards);
        }
    }
}

fn error_of(frames: &[Value]) -> String {
    tool_result(frames)["error"]
        .as_str()
        .unwrap_or("")
        .to_owned()
}

fn global_smart(c: &mut Config) {
    c.approvals.mode = ApprovalMode::Smart;
}

// ------------------------------------------------------------------ non-régression

#[tokio::test]
async fn a_profile_without_override_behaves_exactly_as_the_default_one() {
    let dir = tempfile::tempdir().unwrap();
    make_profile(dir.path(), "plain", "default_model: fake-model\n");
    let srv = start_in(
        dir,
        vec![
            ("p-def", vec![shell("ls"), text("done")]),
            ("p-plain", vec![shell("ls"), text("done")]),
        ],
        |c| {
            global_smart(c);
            c.tools.network.mode = neo_core::netpolicy::NetMode::Deny;
        },
    )
    .await;
    daemon_runs_shell(&srv);
    let mut c = connect(&srv).await;
    let (rt_d, st_d) = create_in(&mut c, None).await.unwrap();
    let (rt_p, st_p) = create_in(&mut c, Some("plain")).await.unwrap();
    let (i_d, i_p) = (info_of(&mut c, &st_d).await, info_of(&mut c, &st_p).await);
    assert_eq!(i_d["approval_mode"], "smart");
    assert_eq!(i_p["approval_mode"], "smart");
    // Aucune clé de plus pour un profil sans surcharge.
    let keys = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    assert_eq!(keys(&i_d), keys(&i_p));
    assert!(i_p.get("permissions").is_none());
    for (rt, prompt) in [(&rt_d, "p-def"), (&rt_p, "p-plain")] {
        let (frames, cards) = run(&mut c, rt, prompt).await;
        assert!(cards.is_empty(), "smart runs `ls` without a card");
        assert_eq!(tool_result(&frames)["error"], Value::Null);
    }
    // Les deux appels du démon sont identiques (même `net`, pas de `hroots`).
    let calls = execs_of(&srv, "shell_exec");
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0], calls[1]);
    assert_eq!(calls[0]["net"]["mode"], "deny");
    assert!(calls[0].get("hroots").is_none());
    // Rien n'a été gelé pour ces sessions.
    for st in [&st_d, &st_p] {
        let id = neo_store::SessionId(st.clone());
        assert_eq!(srv.state.store.session_policy(&id).await.unwrap(), None);
    }
}

// ------------------------------------------------------------------ approbations

#[tokio::test]
async fn a_stricter_mode_applies_to_the_sessions_of_its_profile_only() {
    let dir = tempfile::tempdir().unwrap();
    make_profile(dir.path(), "careful", "approvals:\n  mode: manual\n");
    let srv = start_in(
        dir,
        vec![
            ("m-def", vec![shell("ls"), text("done")]),
            ("m-care", vec![shell("ls"), text("done")]),
        ],
        global_smart,
    )
    .await;
    daemon_runs_shell(&srv);
    let mut c = connect(&srv).await;
    let (rt_d, _) = create_in(&mut c, None).await.unwrap();
    let (rt_c, st_c) = create_in(&mut c, Some("careful")).await.unwrap();
    let (_, cards) = run(&mut c, &rt_d, "m-def").await;
    assert!(cards.is_empty(), "the default profile is still smart");
    let (_, cards) = run(&mut c, &rt_c, "m-care").await;
    assert_eq!(cards.len(), 1, "manual: a card for every shell command");
    // `session.info` dit la vérité, et un `permissions` apparaît pour ce profil seulement.
    let i = info_of(&mut c, &st_c).await;
    assert_eq!(i["approval_mode"], "manual", "{i}");
    assert_eq!(i["permissions"]["approval_mode"], "manual");
    assert_eq!(i["permissions"]["roots"], json!([]));
}

#[tokio::test]
async fn a_profile_deny_rule_blocks_without_a_card_only_there() {
    let dir = tempfile::tempdir().unwrap();
    make_profile(dir.path(), "nogit", "approvals:\n  deny: [\"git push*\"]\n");
    let srv = start_in(
        dir,
        vec![
            ("d-def", vec![shell("git push origin main"), text("done")]),
            ("d-nogit", vec![shell("git push origin main"), text("done")]),
        ],
        |c| c.approvals.mode = ApprovalMode::Off,
    )
    .await;
    daemon_runs_shell(&srv);
    let mut c = connect(&srv).await;
    let (rt_d, _) = create_in(&mut c, None).await.unwrap();
    let (rt_n, _) = create_in(&mut c, Some("nogit")).await.unwrap();
    let (frames, _) = run(&mut c, &rt_d, "d-def").await;
    assert_eq!(error_of(&frames), "", "off: runs");
    let (frames, cards) = run(&mut c, &rt_n, "d-nogit").await;
    assert!(cards.is_empty());
    assert!(error_of(&frames).contains("deny rule"), "{frames:?}");
    assert_eq!(
        execs_of(&srv, "shell_exec").len(),
        1,
        "only the default one ran"
    );
}

#[tokio::test]
async fn a_profile_allowlist_is_a_subset_and_the_rest_asks() {
    let dir = tempfile::tempdir().unwrap();
    make_profile(dir.path(), "few", "approvals:\n  allow: [\"ls\"]\n");
    let srv = start_in(
        dir,
        vec![
            ("a-few1", vec![shell("ls"), text("done")]),
            ("a-few2", vec![shell("cat /tmp/x"), text("done")]),
        ],
        |c| c.approvals.allow = vec!["ls".into(), "cat /tmp/x".into()],
    )
    .await;
    daemon_runs_shell(&srv);
    let mut c = connect(&srv).await;
    let (rt1, _) = create_in(&mut c, Some("few")).await.unwrap();
    let (rt2, _) = create_in(&mut c, Some("few")).await.unwrap();
    let (_, cards) = run(&mut c, &rt1, "a-few1").await;
    assert!(cards.is_empty(), "`ls` is still allowed");
    let (_, cards) = run(&mut c, &rt2, "a-few2").await;
    assert_eq!(cards.len(), 1, "`cat /tmp/x` is no longer allowed here");
}

#[tokio::test]
async fn an_always_answer_never_skips_the_card_of_a_profile_with_its_own_policy() {
    let dir = tempfile::tempdir().unwrap();
    make_profile(dir.path(), "careful", "approvals:\n  mode: manual\n");
    let srv = start_in(
        dir,
        vec![
            ("w-def", vec![shell("ls"), text("done")]),
            ("w-care", vec![shell("ls"), text("done")]),
        ],
        |c| c.tools.allow.always = vec!["shell_exec:ls".into()],
    )
    .await;
    daemon_runs_shell(&srv);
    let mut c = connect(&srv).await;
    let (rt_d, _) = create_in(&mut c, None).await.unwrap();
    let (rt_c, _) = create_in(&mut c, Some("careful")).await.unwrap();
    // Sans politique propre : la mémoire « toujours » compte comme sans politique.
    let (_, cards) = run(&mut c, &rt_d, "w-def").await;
    assert!(cards.is_empty());
    // Avec une politique propre : une carte, quoi qu'on ait approuvé ailleurs.
    let (_, cards) = run(&mut c, &rt_c, "w-care").await;
    assert_eq!(cards.len(), 1);
}

#[tokio::test]
async fn subagents_act_under_the_policy_of_their_parent_session() {
    // Un sous-agent agit sous l'id stocké de son parent : la passerelle d'approbation lit donc la
    // politique du parent (voir `subagents/registry.rs`).
    let dir = tempfile::tempdir().unwrap();
    make_profile(
        dir.path(),
        "nogit",
        "approvals:\n  mode: manual\n  deny: [\"git push*\"]\n",
    );
    let srv = start_in(dir, vec![], |c| c.approvals.mode = ApprovalMode::Off).await;
    let mut c = connect(&srv).await;
    let (_, st_d) = create_in(&mut c, None).await.unwrap();
    let (_, st_n) = create_in(&mut c, Some("nogit")).await.unwrap();
    let push = ApprovalSpec {
        command: "git push".into(),
        description: "d".into(),
        pattern_key: "shell_exec:git push origin main".into(),
        allow_session: true,
        allow_permanent: true,
        tainted_by: Vec::new(),
    };
    let inter = &srv.state.sessions.interaction;
    use neo_core::{ApprovalDecision, PolicyRefusal};
    assert_eq!(inter.gate(&st_d, &push), Some(ApprovalDecision::Once));
    assert_eq!(
        inter.gate(&st_n, &push),
        Some(ApprovalDecision::Refused(PolicyRefusal::DenyRule))
    );
    let ls = ApprovalSpec {
        pattern_key: "shell_exec:ls".into(),
        ..push.clone()
    };
    assert_eq!(inter.gate(&st_d, &ls), Some(ApprovalDecision::Once));
    assert_eq!(inter.gate(&st_n, &ls), None, "manual: a card");
}

// ------------------------------------------------------------------ gel avec la session

#[tokio::test]
async fn the_policy_is_frozen_with_the_session_and_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    make_profile(dir.path(), "careful", "approvals:\n  mode: manual\n");
    let routes = || {
        vec![
            ("f-old", vec![shell("ls"), text("done")]),
            ("f-new", vec![shell("ls"), text("done")]),
        ]
    };
    let srv = start_in(dir, routes(), global_smart).await;
    daemon_runs_shell(&srv);
    let mut c = connect(&srv).await;
    let (_, st_old) = create_in(&mut c, Some("careful")).await.unwrap();
    // La politique est écrite dans la base, avec la session.
    let id = neo_store::SessionId(st_old.clone());
    let frozen = srv.state.store.session_policy(&id).await.unwrap().unwrap();
    assert!(frozen.contains("manual"), "{frozen}");
    // Le profil est ensuite relâché (jusqu'au global) à la main : la session gardée reste manual.
    let path = srv._dir.path().join("profiles/careful/config.yaml");
    std::fs::write(&path, "").unwrap();
    // Redémarrage du serveur sur les mêmes données.
    let Srv { _dir: dir, .. } = srv;
    let srv = start_in(dir, routes(), global_smart).await;
    daemon_runs_shell(&srv);
    let mut c = connect(&srv).await;
    let i = info_of(&mut c, &st_old).await;
    assert_eq!(i["approval_mode"], "manual", "frozen with the session: {i}");
    let r = call(
        &mut c,
        10,
        "session.resume",
        json!({"session_id": st_old, "cols": 96}),
    )
    .await;
    let rt_old = r["result"]["session_id"].as_str().unwrap().to_owned();
    let (_, cards) = run(&mut c, &rt_old, "f-old").await;
    assert_eq!(cards.len(), 1, "still manual after the restart");
    // Une session créée maintenant, sous le profil relâché, a la politique du global.
    let (rt_new, st_new) = create_in(&mut c, Some("careful")).await.unwrap();
    assert_eq!(info_of(&mut c, &st_new).await["approval_mode"], "smart");
    let (_, cards) = run(&mut c, &rt_new, "f-new").await;
    assert!(cards.is_empty());
}

#[tokio::test]
async fn a_branch_of_a_session_keeps_the_policy_it_was_frozen_with() {
    let dir = tempfile::tempdir().unwrap();
    make_profile(dir.path(), "careful", "approvals:\n  mode: manual\n");
    let srv = start_in(dir, vec![], global_smart).await;
    let mut c = connect(&srv).await;
    let (_, st) = create_in(&mut c, Some("careful")).await.unwrap();
    let copy = srv
        .state
        .store
        .branch_session(&neo_store::SessionId(st), None, None)
        .await
        .unwrap();
    let frozen = srv.state.store.session_policy(&copy.id).await.unwrap();
    assert!(frozen.is_some_and(|j| j.contains("manual")));
    let i = info_of(&mut c, &copy.id.0).await;
    assert_eq!(i["approval_mode"], "manual", "{i}");
}

// ------------------------------------------------------------------ refus d'assouplissement

#[tokio::test]
async fn a_profile_looser_than_the_global_policy_opens_its_sessions_with_its_own_policy() {
    // Superposition : le profil remplace les clés qu'il donne, même vers plus permissif.
    let dir = tempfile::tempdir().unwrap();
    make_profile(dir.path(), "loose", "approvals:\n  mode: off\n");
    make_profile(
        dir.path(),
        "wide",
        "tools:\n  network: {mode: open}\n  packages: approve\n",
    );
    let srv = start_in(
        dir,
        vec![
            ("l-def", vec![shell("ls"), text("done")]),
            ("l-loose", vec![shell("ls"), text("done")]),
        ],
        |c| {
            c.approvals.mode = ApprovalMode::Manual;
            c.tools.network.mode = neo_core::netpolicy::NetMode::Deny;
        },
    )
    .await;
    daemon_runs_shell(&srv);
    let mut c = connect(&srv).await;
    let (rt_d, _) = create_in(&mut c, None).await.unwrap();
    let (rt_l, st_l) = create_in(&mut c, Some("loose")).await.unwrap();
    create_in(&mut c, Some("wide")).await.unwrap();
    // le global est `manual` : une carte ; le profil `loose` est `off` : aucune.
    let (_, cards) = run(&mut c, &rt_d, "l-def").await;
    assert_eq!(cards.len(), 1, "default: manual, a card for every command");
    let (_, cards) = run(&mut c, &rt_l, "l-loose").await;
    assert!(cards.is_empty(), "loose: its own mode off");
    assert_eq!(info_of(&mut c, &st_l).await["approval_mode"], "off");
    // Un profil inconnu, invalide ou supprimé reste refusé.
    for bad in ["nope", "../etc", "a b", "BOT-INCONNU"] {
        let e = create_in(&mut c, Some(bad)).await.unwrap_err();
        assert_eq!(e["message"], "Profile does not exist.", "{bad}");
    }
}

#[tokio::test]
async fn the_hard_floor_still_applies_to_a_profile_that_is_looser_than_the_global_policy() {
    // Un profil `off`, sans `deny` ni `allow`, reste borné par le plancher dur : aucun réglage de profil
    // ne l'atteint (hardline, fichiers sensibles, SSRF).
    let dir = tempfile::tempdir().unwrap();
    make_profile(
        dir.path(),
        "yolo",
        "approvals:\n  mode: off\n  deny: []\n  allow: []\n",
    );
    let srv = start_in(
        dir,
        vec![("wipe", vec![shell("rm -rf /"), text("done")])],
        |c| c.approvals.mode = ApprovalMode::Manual,
    )
    .await;
    daemon_runs_shell(&srv);
    let mut c = connect(&srv).await;
    let (rt, _) = create_in(&mut c, Some("yolo")).await.unwrap();
    let (frames, cards) = run(&mut c, &rt, "wipe").await;
    assert!(cards.is_empty(), "refused without a card");
    assert!(
        error_of(&frames).contains("BLOCKED (hardline)"),
        "{frames:?}"
    );
    assert!(
        execs_of(&srv, "shell_exec").is_empty(),
        "the daemon never received the command"
    );
}

#[tokio::test]
async fn an_unreadable_profile_config_opens_no_session_and_the_listing_survives() {
    let dir = tempfile::tempdir().unwrap();
    make_profile(dir.path(), "broken", "approvals: [oops\n");
    let srv = start_in(dir, vec![], |_| {}).await;
    let mut c = connect(&srv).await;
    let e = create_in(&mut c, Some("broken")).await.unwrap_err();
    assert!(e["message"].as_str().unwrap().contains("refused"), "{e}");
    let r = call(
        &mut c,
        5,
        "profiles.list",
        json!({"include_sessions": false}),
    )
    .await;
    let names: Vec<&str> = r["result"]["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["name"].as_str())
        .collect();
    assert!(
        names.contains(&"broken") && names.contains(&"default"),
        "{names:?}"
    );
}

#[tokio::test]
async fn a_deleted_profile_leaves_no_policy_behind() {
    let dir = tempfile::tempdir().unwrap();
    make_profile(dir.path(), "temp", "approvals:\n  mode: manual\n");
    let srv = start_in(dir, vec![], global_smart).await;
    let mut c = connect(&srv).await;
    assert!(create_in(&mut c, Some("temp")).await.is_ok());
    ProfileRegistry::new(srv._dir.path())
        .delete("temp")
        .unwrap();
    let e = create_in(&mut c, Some("temp")).await.unwrap_err();
    assert_eq!(e["message"], "Profile does not exist.");
    // Recréé sous le même nom : sans surcharge, donc la politique du global.
    ProfileRegistry::new(srv._dir.path())
        .create(
            NewProfile {
                name: "temp".into(),
                ..Default::default()
            },
            &[],
        )
        .unwrap();
    let (_, st) = create_in(&mut c, Some("temp")).await.unwrap();
    assert_eq!(info_of(&mut c, &st).await["approval_mode"], "smart");
}

// ------------------------------------------------------------------ profiles.configure / describe

#[tokio::test]
async fn profiles_configure_writes_validated_permissions_and_refuses_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    make_profile(dir.path(), "bot", "default_model: fake-model\n");
    let srv = start_in(dir, vec![], global_smart).await;
    let mut c = connect(&srv).await;
    let path = srv._dir.path().join("profiles/bot/config.yaml");

    // Plus strict : écrit, `applied.permissions` vrai, les autres clés conservées.
    let r = call(
        &mut c,
        3,
        "profiles.configure",
        json!({"name": "bot", "permissions": {"approvals": {"mode": "manual", "deny": ["curl *"]}}}),
    )
    .await;
    assert_eq!(r["result"]["ok"], true, "{r}");
    assert_eq!(r["result"]["applied"]["permissions"], true);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        text.contains("default_model") && text.contains("manual"),
        "{text}"
    );

    // Les formes invalides : refusées, rien n'est écrit, la raison est donnée. (Une section plus
    // permissive que le global est valide : le profil remplace, voir plus bas.)
    let before = std::fs::read_to_string(&path).unwrap();
    for bad in [
        json!({"approvals": {"mode": "OFF"}}),
        json!({"approvals": "off"}),
        // une racine qui n'existe pas dans le global : le profil choisit parmi celles de l'administrateur
        json!({"tools": {"roots": [{"name": "docs"}]}}),
        json!({"tools": {"network": {"mode": "open"}}, "extra": 1}),
        json!("off"),
    ] {
        let r = call(
            &mut c,
            4,
            "profiles.configure",
            json!({"name": "bot", "permissions": bad}),
        )
        .await;
        assert_eq!(r["result"]["applied"]["permissions"], false, "{bad}: {r}");
        assert!(r["result"]["permissions_error"].is_string(), "{bad}: {r}");
        assert_eq!(r["result"]["ok"], false);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before, "{bad}");
    }

    // `describe` : mode effectif et ce que dit la surcharge (jamais un chemin).
    let r = call(&mut c, 5, "profiles.describe", json!({"name": "bot"})).await;
    assert_eq!(r["result"]["approval_mode"], "manual", "{r}");
    assert_eq!(
        r["result"]["permissions"]["effective"]["approval_mode"],
        "manual"
    );
    assert_eq!(
        r["result"]["permissions"]["override"]["approvals"]["deny"],
        json!(["curl *"])
    );
    // Un profil sans surcharge répond comme avant (pas de clé `permissions`).
    let r = call(&mut c, 6, "profiles.describe", json!({"name": "default"})).await;
    assert!(r["result"].get("permissions").is_none());
    assert_eq!(r["result"]["approval_mode"], "smart");

    // Plus permissif que le global (`smart`) : accepté et écrit, `describe` le dit.
    let r = call(
        &mut c,
        10,
        "profiles.configure",
        json!({"name": "bot", "permissions": {"approvals": {"mode": "off", "cron_mode": "approve"}}}),
    )
    .await;
    assert_eq!(r["result"]["applied"]["permissions"], true, "{r}");
    let r = call(&mut c, 11, "profiles.describe", json!({"name": "bot"})).await;
    assert_eq!(r["result"]["approval_mode"], "off", "{r}");

    // `null` efface ; `default` n'a pas de surcharge ; un profil inconnu : introuvable.
    let r = call(
        &mut c,
        7,
        "profiles.configure",
        json!({"name": "bot", "permissions": null}),
    )
    .await;
    assert_eq!(r["result"]["applied"]["permissions"], true, "{r}");
    assert!(std::fs::read_to_string(&path)
        .unwrap()
        .contains("default_model"));
    let r = call(
        &mut c,
        8,
        "profiles.configure",
        json!({"name": "default", "permissions": {"approvals": {"mode": "manual"}}}),
    )
    .await;
    assert_eq!(r["result"]["applied"]["permissions"], false, "{r}");
    let r = call(
        &mut c,
        9,
        "profiles.configure",
        json!({"name": "ghost", "permissions": {}}),
    )
    .await;
    assert_eq!(r["error"]["code"], 4064, "{r}");
}

#[tokio::test]
async fn cloning_a_bot_keeps_its_permissions() {
    let dir = tempfile::tempdir().unwrap();
    make_profile(dir.path(), "src", "approvals:\n  mode: manual\n");
    let srv = start_in(dir, vec![], global_smart).await;
    let mut c = connect(&srv).await;
    let r = call(
        &mut c,
        3,
        "profiles.create",
        json!({"name": "copy", "clone_from": "src"}),
    )
    .await;
    assert_eq!(r["result"]["ok"], true, "{r}");
    let (_, st) = create_in(&mut c, Some("copy")).await.unwrap();
    assert_eq!(info_of(&mut c, &st).await["approval_mode"], "manual");
}

// ------------------------------------------------------------------ racines

#[tokio::test]
async fn roots_of_a_profile_are_a_subset_sent_with_each_call_and_named_in_the_prompt() {
    let dir = tempfile::tempdir().unwrap();
    make_profile(
        dir.path(),
        "reader",
        "tools:\n  roots:\n    - {name: docs}\n",
    );
    let srv = start_in(
        dir,
        vec![
            ("r-def", vec![tool_call("t1", "read_file", json!({"path": "@projects/a"})), text("done")]),
            (
                "r-read",
                vec![
                    // Le modèle tente d'écrire ses propres `hroots` et `net`.
                    tool_call(
                        "t1",
                        "read_file",
                        json!({"path": "@projects/a", "hroots": [{"name": "projects", "mode": "rw"}]}),
                    ),
                    tool_call(
                        "t2",
                        "shell_exec",
                        json!({"command": "ls", "net": {"mode": "open"}, "hroots": []}),
                    ),
                    text("done"),
                ],
            ),
        ],
        |c| {
            c.tools.roots = vec![
                spec("projects", "/srv/projects", RootMode::Rw),
                spec("docs", "/srv/docs", RootMode::Ro),
            ];
            c.approvals.mode = ApprovalMode::Off;
        },
    )
    .await;
    daemon_runs_shell(&srv);
    daemon_says_roots(&srv, &[("projects", "rw", false), ("docs", "ro", true)]);
    let mut c = connect(&srv).await;
    let (rt_d, st_d) = create_in(&mut c, None).await.unwrap();
    let (rt_r, st_r) = create_in(&mut c, Some("reader")).await.unwrap();
    // Phrase du prompt : les noms du profil seulement.
    let prompt_of = |i: &Value| i["system_prompt"].as_str().unwrap_or("").to_owned();
    let (pd, pr) = (
        prompt_of(&info_of(&mut c, &st_d).await),
        prompt_of(&info_of(&mut c, &st_r).await),
    );
    assert!(pd.contains("`@projects`") && pd.contains("`@docs`"), "{pd}");
    assert!(
        pr.contains("`@docs` (read-only)") && !pr.contains("@projects"),
        "{pr}"
    );
    // Les appels du démon.
    run(&mut c, &rt_d, "r-def").await;
    run(&mut c, &rt_r, "r-read").await;
    let reads = execs_of(&srv, "read_file");
    assert_eq!(reads.len(), 2);
    assert!(
        reads[0].get("hroots").is_none(),
        "default: nothing restricted"
    );
    assert_eq!(
        reads[1]["hroots"],
        json!([{"name": "docs", "mode": "ro"}]),
        "the server's grants replace the model's"
    );
    let shells = execs_of(&srv, "shell_exec");
    assert_eq!(shells[0]["hroots"], json!([{"name": "docs", "mode": "ro"}]));
    assert!(
        shells[0].get("net").is_none(),
        "the model's `net` is dropped"
    );
}

#[tokio::test]
async fn a_profile_without_any_root_sends_an_empty_grant_list() {
    let dir = tempfile::tempdir().unwrap();
    make_profile(dir.path(), "closed", "tools:\n  roots: []\n");
    let srv = start_in(
        dir,
        vec![(
            "c-go",
            vec![
                tool_call("t1", "list_dir", json!({"path": "@docs"})),
                text("x"),
            ],
        )],
        |c| c.tools.roots = vec![spec("docs", "/srv/docs", RootMode::Ro)],
    )
    .await;
    daemon_says_roots(&srv, &[("docs", "ro", true)]);
    let mut c = connect(&srv).await;
    let (rt, st) = create_in(&mut c, Some("closed")).await.unwrap();
    let p = info_of(&mut c, &st).await["system_prompt"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(!p.contains("@docs"), "{p}");
    run(&mut c, &rt, "c-go").await;
    assert_eq!(execs_of(&srv, "list_dir")[0]["hroots"], json!([]));
}

// ------------------------------------------------------------------ réseau, paquets

#[tokio::test]
async fn the_network_of_a_profile_replaces_the_global_one() {
    let dir = tempfile::tempdir().unwrap();
    make_profile(dir.path(), "offline", "tools:\n  network: {mode: deny}\n");
    make_profile(
        dir.path(),
        "pypi",
        "tools:\n  network: {mode: allowlist, allow: [\"pypi.org\"]}\n",
    );
    let srv = start_in(
        dir,
        vec![
            ("n-off", vec![shell("ls"), text("x")]),
            ("n-pypi", vec![shell("ls"), text("x")]),
            ("n-def", vec![shell("ls"), text("x")]),
        ],
        |c| c.approvals.mode = ApprovalMode::Off,
    )
    .await;
    daemon_runs_shell(&srv);
    let mut c = connect(&srv).await;
    for (profile, prompt) in [
        (Some("offline"), "n-off"),
        (Some("pypi"), "n-pypi"),
        (None, "n-def"),
    ] {
        let (rt, _) = create_in(&mut c, profile).await.unwrap();
        run(&mut c, &rt, prompt).await;
    }
    let calls = execs_of(&srv, "shell_exec");
    assert_eq!(calls[0]["net"]["mode"], "deny");
    assert_eq!(calls[1]["net"]["mode"], "allowlist");
    assert_eq!(calls[1]["net"]["allow"], json!(["pypi.org"]));
    assert!(
        calls[2].get("net").is_none(),
        "default: the global policy, open"
    );
}

#[tokio::test]
async fn packages_of_a_profile_replace_the_global_setting() {
    let dir = tempfile::tempdir().unwrap();
    make_profile(dir.path(), "nopkg", "tools:\n  packages: deny\n");
    let srv = start_in(
        dir,
        vec![
            ("k-def", vec![shell("pip install requests"), text("x")]),
            ("k-nopkg", vec![shell("pip install requests"), text("x")]),
        ],
        |c| {
            c.tools.packages = neo_core::PackagesMode::Approve;
            c.approvals.mode = ApprovalMode::Off;
        },
    )
    .await;
    daemon_runs_shell(&srv);
    let mut c = connect(&srv).await;
    let (rt_d, _) = create_in(&mut c, None).await.unwrap();
    let (rt_n, _) = create_in(&mut c, Some("nopkg")).await.unwrap();
    let (_, cards) = run(&mut c, &rt_d, "k-def").await;
    assert_eq!(cards.len(), 1, "approve: a card on each install");
    let (frames, cards) = run(&mut c, &rt_n, "k-nopkg").await;
    assert!(cards.is_empty());
    assert!(
        error_of(&frames).contains("installing packages is disabled"),
        "{frames:?}"
    );
}

// ------------------------------------------------------------------ concurrence

#[tokio::test]
async fn sessions_of_different_profiles_created_together_each_get_their_own_policy() {
    let dir = tempfile::tempdir().unwrap();
    make_profile(dir.path(), "a", "approvals:\n  mode: manual\n");
    make_profile(dir.path(), "b", "approvals:\n  cron_mode: deny\n");
    let srv = start_in(dir, vec![], global_smart).await;
    let mut handles = Vec::new();
    for i in 0..12 {
        let mut c = connect(&srv).await;
        let profile = ["a", "b", "default"][i % 3];
        handles.push(tokio::spawn(async move {
            let p = (profile != "default").then_some(profile);
            let (_, st) = create_in(&mut c, p).await.unwrap();
            let info = info_of(&mut c, &st).await;
            (profile, info["approval_mode"].as_str().unwrap().to_owned())
        }));
    }
    for h in handles {
        let (profile, mode) = h.await.unwrap();
        assert_eq!(
            mode,
            if profile == "a" { "manual" } else { "smart" },
            "{profile}"
        );
    }
}

// ------------------------------------------------------------------ runs Kanban

async fn kanban_srv(
    profiles: &[(&str, &str)],
    routes: Vec<(&str, Vec<Scripted>)>,
    tune: impl FnOnce(&mut Config),
) -> Srv {
    let dir = tempfile::tempdir().unwrap();
    for (n, y) in profiles {
        make_profile(dir.path(), n, y);
    }
    let srv = start_in(dir, routes, tune).await;
    daemon_runs_shell(&srv);
    srv.state.kanban.set_retry_delay(Duration::ZERO);
    tokio::spawn(srv.state.kanban.clone().run());
    eventually("the dispatcher is active", || srv.state.kanban.active()).await;
    srv
}

async fn task_for(srv: &Srv, title: &str, assignee: &str) -> neo_store::KanbanTask {
    let t = srv
        .state
        .store
        .kanban_create_task(neo_store::NewKanbanTask {
            board: "default".into(),
            title: title.into(),
            assignee: Some(assignee.into()),
            ..Default::default()
        })
        .await
        .unwrap();
    srv.state.kanban.nudge();
    t
}

async fn done(srv: &Srv, id: &str) -> neo_store::KanbanTask {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let t = srv.state.store.kanban_get_task(id).await.unwrap();
        if t.status == "done" {
            return t;
        }
        assert!(tokio::time::Instant::now() < deadline, "timed out: {t:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_kanban_worker_runs_under_the_policy_of_its_profile() {
    let srv = kanban_srv(
        &[("locked", "approvals:\n  cron_mode: deny\n"), ("free", "")],
        vec![
            ("Job locked", vec![shell("rm -rf build"), text("tried")]),
            ("Job free", vec![shell("rm -rf build"), text("ran")]),
        ],
        |c| c.approvals.cron_mode = CronMode::Approve,
    )
    .await;
    let locked = task_for(&srv, "Job locked", "locked").await;
    let free = task_for(&srv, "Job free", "free").await;
    done(&srv, &locked.id).await;
    done(&srv, &free.id).await;
    // Le profil sans surcharge suit le global (`approve`) ; l'autre est refusé sans carte.
    let commands = execs_of(&srv, "shell_exec");
    assert_eq!(commands.len(), 1, "{commands:?}");
    let told: Vec<String> = srv.fake.requests().iter().map(Value::to_string).collect();
    assert!(
        told.iter()
            .any(|t| t.contains("BLOCKED: this action needs an approval")),
        "the locked worker was told it was refused"
    );
}
