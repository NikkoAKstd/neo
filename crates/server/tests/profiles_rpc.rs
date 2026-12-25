//! RPC `profiles.*` : ce que l'écran « Bots » de hermes-conduit appelle. Les paramètres rejoués ici sont
//! ceux de `BotCreateRequest.params` et de `HermesClient.swift` ; les lectures reprennent celles de
//! `BotRosterDecoder` et de `describeBotProfile`.

mod support;

use base64::Engine as _;
use neo_store::config::{Config, ModelEntry};
use neo_store::profiles::{NewProfile, ProfileRegistry};
use neo_store::{NewMessage, Role, SessionId};
use serde_json::{json, Value};
use support::*;

fn tune(cfg: &mut Config) {
    cfg.models.insert(
        "fast".into(),
        ModelEntry {
            provider: "default".into(),
            model: "fast-id".into(),
            fallbacks: vec![],
            ..Default::default()
        },
    );
    cfg.models.insert(
        "smart".into(),
        ModelEntry {
            provider: "default".into(),
            model: "smart-id".into(),
            fallbacks: vec![],
            ..Default::default()
        },
    );
}

fn dir_with_skills() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for n in ["demo", "other"] {
        let d = dir.path().join("skills").join(n);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("SKILL.md"),
            format!("---\nname: {n}\ndescription: skill {n}\n---\nbody\n"),
        )
        .unwrap();
    }
    dir
}

async fn server() -> Srv {
    start_in(dir_with_skills(), vec![], tune).await
}

async fn rpc(c: &mut Client, id: i64, method: &str, params: Value) -> Value {
    call(c, id, method, params).await
}

fn ok(r: &Value) -> &Value {
    assert!(r.get("error").is_none(), "{r}");
    &r["result"]
}

fn err_code(r: &Value) -> i64 {
    r["error"]["code"]
        .as_i64()
        .unwrap_or_else(|| panic!("no error: {r}"))
}

/// Les paramètres que l'app envoie pour créer un bot.
fn app_create(slug: &str) -> Value {
    json!({
        "name": slug,
        "description": "Gère la configuration",
        "soul": "Tu gères la configuration.",
        "no_skills": false,
        "share_auth": true,
    })
}

fn row<'a>(list: &'a Value, name: &str) -> &'a Value {
    list["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == name)
        .unwrap_or_else(|| panic!("{name} not listed: {list}"))
}

// --- profiles.list : la vue des bots de l'app -----------------------------------------------------

#[tokio::test]
async fn the_roster_is_a_profiles_envelope_the_app_can_decode() {
    let srv = server().await;
    let mut c = connect(&srv).await;
    let r = rpc(&mut c, 1, "profiles.list", Value::Null).await;
    let res = ok(&r);
    // `BotRosterDecoder.decode` refuses anything that is not `{profiles: [...]}`: that is « no bots »
    let rows = res["profiles"].as_array().expect("profiles array");
    assert_eq!(rows.len(), 1);
    let d = &rows[0];
    assert_eq!(
        (d["name"].as_str(), d["is_default"].as_bool()),
        (Some("default"), Some(true))
    );
    // fields the decoder reads, with the types it reads them as
    for (key, ok_type) in [
        ("description", "string"),
        ("display_name", "string"),
        ("model", "string"),
        ("provider", "string"),
        ("has_avatar", "bool"),
        ("previous_names", "array"),
        ("ui_meta_revisions", "object"),
        ("skill_count", "number"),
    ] {
        let v = &d[key];
        let good = match ok_type {
            "string" => v.is_string(),
            "bool" => v.is_boolean(),
            "array" => v.is_array(),
            "object" => v.is_object(),
            _ => v.is_number(),
        };
        assert!(good, "{key}: {v}");
    }
    // always present, possibly empty: it feature-detects compare-and-swap
    assert_eq!(d["ui_meta_revisions"], json!({}));
    // this server does not inject the teammate-messaging protocol: the app appends it to SOUL.md
    assert_eq!(res["bot_mode_protocol"], false);
    // never the host's path
    assert!(!r.to_string().contains(srv._dir.path().to_str().unwrap()));
}

#[tokio::test]
async fn the_roster_lists_default_then_profiles_with_their_own_data() {
    let dir = dir_with_skills();
    let reg = ProfileRegistry::new(dir.path());
    reg.create(
        NewProfile {
            name: "coder".into(),
            display_name: Some("Le Codeur".into()),
            description: Some("Écrit du code".into()),
            default_model: Some("smart".into()),
            ..Default::default()
        },
        &["smart".to_string()],
    )
    .unwrap();
    let srv = start_in(dir, vec![], tune).await;
    let mut c = connect(&srv).await;
    let r = rpc(&mut c, 1, "profiles.list", json!({})).await;
    let list = ok(&r);
    let names: Vec<_> = list["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["default", "coder"]);
    let coder = row(list, "coder");
    assert_eq!(
        (coder["model"].as_str(), coder["provider"].as_str()),
        (Some("smart-id"), Some("custom"))
    );
    assert_eq!(
        (
            coder["display_name"].as_str(),
            coder["description"].as_str(),
            coder["is_default"].as_bool()
        ),
        (Some("Le Codeur"), Some("Écrit du code"), Some(false))
    );
    assert_eq!(row(list, "default")["model"], "fake-model");
    assert_eq!(coder["skill_count"], 2);
}

#[tokio::test]
async fn the_roster_carries_the_last_session_and_the_canonical_bot_chat() {
    let dir = dir_with_skills();
    ProfileRegistry::new(dir.path())
        .create(
            NewProfile {
                name: "coder".into(),
                ..Default::default()
            },
            &[],
        )
        .unwrap();
    let srv = start_in(dir, vec![], tune).await;
    let mut c = connect(&srv).await;
    let r = rpc(&mut c, 1, "profiles.list", json!({})).await;
    assert!(
        row(ok(&r), "coder")["canonical_session"].is_null()
            && row(ok(&r), "coder")["last_session"].is_null()
    );
    // a session of the profile, titled `Bot Chat`, with a message
    let created = rpc(&mut c, 2, "session.create", json!({"profile": "coder"})).await;
    let stored = ok(&created)["stored_session_id"]
        .as_str()
        .unwrap()
        .to_string();
    rpc(
        &mut c,
        3,
        "session.title",
        json!({"session_id": ok(&created)["session_id"], "title": "Bot Chat"}),
    )
    .await;
    srv.state
        .store
        .append_message(
            &SessionId(stored.clone()),
            NewMessage {
                role: Role::User,
                content: "bonjour le bot".into(),
                tool_calls_json: None,
                tool_call_id: None,
                interrupted: false,
                display_kind: None,
            },
        )
        .await
        .unwrap();
    let r = rpc(&mut c, 4, "profiles.list", json!({})).await;
    let coder = row(ok(&r), "coder");
    let canon = &coder["canonical_session"];
    assert_eq!(
        (canon["id"].as_str(), canon["preview"].as_str()),
        (Some(stored.as_str()), Some("bonjour le bot"))
    );
    assert!(canon["last_active"].as_f64().unwrap() > 0.0);
    assert_eq!(coder["last_session"]["preview"], "bonjour le bot");
    // another profile does not see it
    assert!(row(ok(&r), "default")["canonical_session"].is_null());
    // include_sessions: false leaves the session fields out
    let r = rpc(
        &mut c,
        5,
        "profiles.list",
        json!({"include_sessions": false}),
    )
    .await;
    assert!(row(ok(&r), "coder").get("canonical_session").is_none());
}

// --- profiles.create : la création d'un bot -------------------------------------------------------

#[tokio::test]
async fn the_apps_create_request_creates_a_profile_the_roster_then_lists() {
    let srv = server().await;
    let mut c = connect(&srv).await;
    let r = rpc(&mut c, 1, "profiles.create", app_create("config")).await;
    let res = ok(&r);
    assert_eq!(
        (
            res["ok"].as_bool(),
            res["name"].as_str(),
            res["soul_written"].as_bool(),
            res["model_set"].as_bool()
        ),
        (Some(true), Some("config"), Some(true), Some(true))
    );
    assert_eq!(res["warnings"], json!([]));
    assert!(
        !r.to_string().contains(srv._dir.path().to_str().unwrap()),
        "no host path"
    );
    let info = ProfileRegistry::new(srv._dir.path()).get("config").unwrap();
    assert_eq!(info.meta.description, "Gère la configuration");
    assert!(
        !info.meta.description_auto,
        "written by the person using the app"
    );
    assert_eq!(
        ProfileRegistry::new(srv._dir.path())
            .soul("config")
            .as_deref(),
        Some("Tu gères la configuration.")
    );
    let list = rpc(&mut c, 2, "profiles.list", json!({})).await;
    assert_eq!(
        row(ok(&list), "config")["description"],
        "Gère la configuration"
    );
    // and sessions can be opened in it right away
    let s = rpc(&mut c, 3, "session.create", json!({"profile": "config"})).await;
    assert!(ok(&s)["session_id"].is_string());
}

#[tokio::test]
async fn a_model_pin_needs_both_a_model_and_a_provider_and_a_declared_model() {
    let srv = server().await;
    let mut c = connect(&srv).await;
    let mut p = app_create("pinned");
    p["provider"] = json!("custom");
    p["model"] = json!("smart-id");
    let r = rpc(&mut c, 1, "profiles.create", p).await;
    assert_eq!(ok(&r)["model_set"], true);
    assert_eq!(
        ProfileRegistry::new(srv._dir.path())
            .get("pinned")
            .unwrap()
            .default_model
            .as_deref(),
        Some("smart")
    );
    // an undeclared model: the profile is created, the app is told the pin failed (`model_set: false`)
    let mut p = app_create("unpinned");
    p["provider"] = json!("custom");
    p["model"] = json!("gpt-unknown");
    let r = rpc(&mut c, 2, "profiles.create", p).await;
    assert_eq!(ok(&r)["model_set"], false);
    assert!(ok(&r)["warnings"][0]
        .as_str()
        .unwrap()
        .contains("not declared"));
    assert_eq!(
        ProfileRegistry::new(srv._dir.path())
            .get("unpinned")
            .unwrap()
            .default_model,
        None
    );
    // one alone inherits: nothing was asked, nothing failed
    let mut p = app_create("alone");
    p["model"] = json!("smart-id");
    assert_eq!(
        ok(&rpc(&mut c, 3, "profiles.create", p).await)["model_set"],
        true
    );
    assert_eq!(
        ProfileRegistry::new(srv._dir.path())
            .get("alone")
            .unwrap()
            .default_model,
        None
    );
}

#[tokio::test]
async fn clone_from_seeds_the_persona_model_and_description() {
    let srv = server().await;
    let mut c = connect(&srv).await;
    let mut src = app_create("source");
    src["provider"] = json!("custom");
    src["model"] = json!("fast-id");
    ok(&rpc(&mut c, 1, "profiles.create", src).await);
    let r = rpc(
        &mut c,
        2,
        "profiles.create",
        json!({"name": "copy", "clone_from": "source"}),
    )
    .await;
    assert_eq!(ok(&r)["soul_written"], true);
    let reg = ProfileRegistry::new(srv._dir.path());
    let copy = reg.get("copy").unwrap();
    assert_eq!(
        (
            copy.default_model.as_deref(),
            copy.meta.description.as_str()
        ),
        (Some("fast"), "Gère la configuration")
    );
    assert_eq!(
        reg.soul("copy").as_deref(),
        Some("Tu gères la configuration.")
    );
    // what is asked explicitly wins over the source
    ok(&rpc(&mut c, 3, "profiles.create", json!({"name": "other", "clone_from": "source", "soul": "Autre persona", "description": "Autre"})).await);
    assert_eq!(reg.soul("other").as_deref(), Some("Autre persona"));
    assert_eq!(reg.get("other").unwrap().meta.description, "Autre");
    // the built-in profile can be cloned too
    ok(&rpc(
        &mut c,
        4,
        "profiles.create",
        json!({"name": "fromdefault", "clone_from": "default"}),
    )
    .await);
}

#[tokio::test]
async fn refusals_carry_the_shape_the_app_rereads() {
    let srv = server().await;
    let mut c = connect(&srv).await;
    ok(&rpc(&mut c, 1, "profiles.create", app_create("taken")).await);
    for (params, code, kind, needle) in [
        (json!({"name": ""}), 4061, "ValueError", "cannot be empty"),
        (
            json!({"name": "   "}),
            4061,
            "ValueError",
            "cannot be empty",
        ),
        (json!({}), 4061, "ValueError", "cannot be empty"),
        (
            json!({"name": "bad name"}),
            4062,
            "ValueError",
            "not a valid profile name",
        ),
        (json!({"name": "root"}), 4062, "ValueError", "reserved"),
        (
            json!({"name": "taken"}),
            4062,
            "FileExistsError",
            "already exists",
        ),
        (
            json!({"name": "x", "clone_from": "ghost"}),
            4062,
            "FileNotFoundError",
            "does not exist",
        ),
        (
            json!({"name": "x", "soul": "y".repeat(40_000)}),
            4062,
            "ValueError",
            "soul is too long",
        ),
    ] {
        let r = rpc(&mut c, 9, "profiles.create", params.clone()).await;
        assert_eq!(err_code(&r), code, "{params}: {r}");
        let msg = r["error"]["message"].as_str().unwrap();
        assert!(msg.contains(needle), "{params}: {msg}");
        // `data.type` and `data.message_parts` let a client re-raise the same error
        assert_eq!(r["error"]["data"]["type"], kind, "{params}");
        assert_eq!(r["error"]["data"]["message_parts"][0], msg, "{params}");
    }
    // nothing was created by a refused call
    let names: Vec<String> = ProfileRegistry::new(srv._dir.path())
        .list()
        .into_iter()
        .map(|p| p.name)
        .collect();
    assert_eq!(names, ["default", "taken"]);
}

#[tokio::test]
async fn unsupported_options_are_accepted_and_reported() {
    let srv = server().await;
    let mut c = connect(&srv).await;
    let mut p = app_create("opts");
    p["clone_all"] = json!(true);
    p["no_skills"] = json!("true");
    p["clone_channels"] = json!(1);
    let r = rpc(&mut c, 1, "profiles.create", p).await;
    let w: Vec<&str> = ok(&r)["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w.as_str().unwrap())
        .collect();
    assert_eq!(
        w,
        [
            "option not supported, ignored: clone_all",
            "option not supported, ignored: clone_channels",
            "option not supported, ignored: no_skills"
        ]
    );
}

// --- profiles.describe / configure ---------------------------------------------------------------

#[tokio::test]
async fn describe_gives_the_editor_snapshot() {
    let srv = server().await;
    let mut c = connect(&srv).await;
    let mut p = app_create("bot");
    p["provider"] = json!("custom");
    p["model"] = json!("smart-id");
    ok(&rpc(&mut c, 1, "profiles.create", p).await);
    let r = rpc(&mut c, 2, "profiles.describe", json!({"name": "bot"})).await;
    let d = ok(&r);
    assert_eq!(
        (
            d["name"].as_str(),
            d["description"].as_str(),
            d["soul"].as_str()
        ),
        (
            Some("bot"),
            Some("Gère la configuration"),
            Some("Tu gères la configuration.")
        )
    );
    // `BotProfileDetails`: the profile's OWN pin (empty without one)
    assert_eq!(
        (
            d["model"]["provider"].as_str(),
            d["model"]["default"].as_str()
        ),
        (Some("custom"), Some("smart-id"))
    );
    let skills: Vec<_> = d["skills"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["name"].as_str().unwrap(), s["enabled"].as_bool().unwrap()))
        .collect();
    assert_eq!(skills, [("demo", true), ("other", true)]);
    assert!(
        d["toolsets"].as_array().unwrap().is_empty()
            && d["mcp_servers"].as_array().unwrap().is_empty()
    );
    // no pin of its own: empty strings, not the server's default
    ok(&rpc(&mut c, 3, "profiles.create", json!({"name": "plain"})).await);
    let d = rpc(&mut c, 4, "profiles.describe", json!({"name": "plain"})).await;
    assert_eq!(
        (
            ok(&d)["model"]["provider"].as_str(),
            ok(&d)["model"]["default"].as_str()
        ),
        (Some(""), Some(""))
    );
    // errors
    assert_eq!(
        err_code(&rpc(&mut c, 5, "profiles.describe", json!({})).await),
        4063
    );
    assert_eq!(
        err_code(&rpc(&mut c, 6, "profiles.describe", json!({"name": "ghost"})).await),
        4064
    );
    assert_eq!(
        err_code(&rpc(&mut c, 7, "profiles.describe", json!({"name": "bad name"})).await),
        4064
    );
}

#[tokio::test]
async fn configure_writes_each_section_independently_and_reports_applied() {
    let srv = server().await;
    let mut c = connect(&srv).await;
    ok(&rpc(&mut c, 1, "profiles.create", app_create("bot")).await);
    let r = rpc(
        &mut c, 2, "profiles.configure",
        json!({"name": "bot", "soul": "Nouvelle persona", "description": "Nouvelle description", "provider": "custom", "model": "fast-id"}),
    )
    .await;
    let res = ok(&r);
    assert_eq!(res["ok"], true);
    assert_eq!(
        res["applied"],
        json!({"soul": true, "description": true, "model": true})
    );
    let reg = ProfileRegistry::new(srv._dir.path());
    assert_eq!(reg.soul("bot").as_deref(), Some("Nouvelle persona"));
    let info = reg.get("bot").unwrap();
    assert_eq!(
        (
            info.meta.description.as_str(),
            info.default_model.as_deref()
        ),
        ("Nouvelle description", Some("fast"))
    );
    // a failing section does not stop the others, and `ok` says so
    let r = rpc(
        &mut c,
        3,
        "profiles.configure",
        json!({"name": "bot", "soul": "Encore", "provider": "custom", "model": "undeclared"}),
    )
    .await;
    assert_eq!(ok(&r)["applied"], json!({"soul": true, "model": false}));
    assert_eq!(ok(&r)["ok"], false);
    assert_eq!(reg.soul("bot").as_deref(), Some("Encore"));
    assert_eq!(
        reg.get("bot").unwrap().default_model.as_deref(),
        Some("fast"),
        "a failed pin changes nothing"
    );
    // too long a persona is not applied
    let r = rpc(
        &mut c,
        4,
        "profiles.configure",
        json!({"name": "bot", "soul": "x".repeat(40_000)}),
    )
    .await;
    assert_eq!(ok(&r)["applied"], json!({"soul": false}));
    assert_eq!(reg.soul("bot").as_deref(), Some("Encore"));
    // nothing to do: ok
    assert_eq!(
        ok(&rpc(&mut c, 5, "profiles.configure", json!({"name": "bot"})).await),
        &json!({"ok": true, "applied": {}})
    );
    assert_eq!(
        err_code(
            &rpc(
                &mut c,
                6,
                "profiles.configure",
                json!({"name": "ghost", "soul": "x"})
            )
            .await
        ),
        4064
    );
}

#[tokio::test]
async fn ui_meta_is_compare_and_swap_through_the_roster_revisions() {
    let srv = server().await;
    let mut c = connect(&srv).await;
    ok(&rpc(&mut c, 1, "profiles.create", app_create("bot")).await);
    // the roster gives revision 0 (present-but-missing key): the app writes against it
    let write = |title: &str, rev: i64| json!({"name": "bot", "ui_meta": {"neo-bots": {"title": title, "pinned": true}}, "ui_meta_expected_revisions": {"neo-bots": rev}});
    let r = rpc(&mut c, 2, "profiles.configure", write("Config", 0)).await;
    assert_eq!(ok(&r)["applied"]["ui_meta"], true);
    assert_eq!(
        ok(&r)["applied"]["ui_meta_revisions"],
        json!({"neo-bots": 1})
    );
    let list = rpc(&mut c, 3, "profiles.list", json!({})).await;
    let bot = row(ok(&list), "bot");
    // `decodeRow` reads `ui_meta["neo-bots"]` and `ui_meta_revisions["neo-bots"]`
    assert_eq!(
        (
            bot["ui_meta"]["neo-bots"]["title"].as_str(),
            bot["ui_meta"]["neo-bots"]["pinned"].as_bool()
        ),
        (Some("Config"), Some(true))
    );
    assert_eq!(bot["ui_meta_revisions"], json!({"neo-bots": 1}));
    // a second device still on revision 0 loses: nothing written, the current revision comes back
    let r = rpc(&mut c, 4, "profiles.configure", write("Stale", 0)).await;
    let applied = &ok(&r)["applied"];
    assert_eq!(applied["ui_meta"], false);
    assert_eq!(
        applied["ui_meta_conflicts"],
        json!({"neo-bots": {"expected": 0, "actual": 1}})
    );
    assert_eq!(applied["ui_meta_revisions"], json!({"neo-bots": 1}));
    assert_eq!(ok(&r)["ok"], false);
    let list = rpc(&mut c, 5, "profiles.list", json!({})).await;
    assert_eq!(
        row(ok(&list), "bot")["ui_meta"]["neo-bots"]["title"],
        "Config"
    );
    // the right revision goes through
    assert_eq!(
        ok(&rpc(&mut c, 6, "profiles.configure", write("Renamed", 1)).await)["applied"]
            ["ui_meta_revisions"],
        json!({"neo-bots": 2})
    );
    // too large: not applied
    let big = json!({"name": "bot", "ui_meta": {"k": "x".repeat(70_000)}});
    assert_eq!(
        ok(&rpc(&mut c, 7, "profiles.configure", big).await)["applied"]["ui_meta"],
        false
    );
}

#[tokio::test]
async fn disabled_skills_become_the_profiles_own_activation() {
    let srv = server().await;
    let mut c = connect(&srv).await;
    ok(&rpc(&mut c, 1, "profiles.create", app_create("bot")).await);
    let r = rpc(
        &mut c,
        2,
        "profiles.configure",
        json!({"name": "bot", "disabled_skills": ["demo"]}),
    )
    .await;
    assert_eq!(ok(&r)["applied"], json!({"disabled_skills": true}));
    let d = rpc(&mut c, 3, "profiles.describe", json!({"name": "bot"})).await;
    let skills: Vec<_> = ok(&d)["skills"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["name"].as_str().unwrap(), s["enabled"].as_bool().unwrap()))
        .collect();
    assert_eq!(skills, [("demo", false), ("other", true)]);
    // only for this profile: the default profile still has both
    let d = rpc(&mut c, 4, "profiles.describe", json!({"name": "default"})).await;
    assert!(ok(&d)["skills"]
        .as_array()
        .unwrap()
        .iter()
        .all(|s| s["enabled"] == true));
    // and a new session of the profile follows it
    let s = rpc(&mut c, 5, "session.create", json!({"profile": "bot"})).await;
    let prompt = srv
        .state
        .store
        .get_session(&SessionId(
            ok(&s)["stored_session_id"].as_str().unwrap().into(),
        ))
        .await
        .unwrap()
        .system_prompt;
    assert!(
        !prompt.contains("skill demo") && prompt.contains("skill other"),
        "{prompt}"
    );
    // re-enabling
    rpc(
        &mut c,
        6,
        "profiles.configure",
        json!({"name": "bot", "disabled_skills": []}),
    )
    .await;
    let d = rpc(&mut c, 7, "profiles.describe", json!({"name": "bot"})).await;
    assert!(ok(&d)["skills"]
        .as_array()
        .unwrap()
        .iter()
        .all(|s| s["enabled"] == true));
}

#[tokio::test]
async fn toolsets_and_mcp_choices_are_reported_as_not_applied() {
    let srv = server().await;
    let mut c = connect(&srv).await;
    ok(&rpc(&mut c, 1, "profiles.create", app_create("bot")).await);
    let r = rpc(
        &mut c,
        2,
        "profiles.configure",
        json!({"name": "bot", "enabled_toolsets": ["web"], "enabled_mcp_servers": []}),
    )
    .await;
    assert_eq!(
        ok(&r)["applied"],
        json!({"enabled_toolsets": false, "enabled_mcp_servers": false})
    );
    assert_eq!(ok(&r)["ok"], false);
}

#[tokio::test]
async fn the_default_profiles_persona_applies_only_once_a_person_writes_it() {
    let srv = server().await;
    let mut c = connect(&srv).await;
    let before = rpc(&mut c, 1, "session.create", json!({})).await;
    let rec = srv
        .state
        .store
        .get_session(&SessionId(
            ok(&before)["stored_session_id"].as_str().unwrap().into(),
        ))
        .await
        .unwrap();
    assert!(
        !rec.system_prompt.contains("Persona"),
        "unchanged until a persona is written"
    );
    let r = rpc(
        &mut c,
        2,
        "profiles.configure",
        json!({"name": "default", "soul": "Je suis le profil principal."}),
    )
    .await;
    assert_eq!(ok(&r)["applied"], json!({"soul": true}));
    let after = rpc(&mut c, 3, "session.create", json!({})).await;
    let rec = srv
        .state
        .store
        .get_session(&SessionId(
            ok(&after)["stored_session_id"].as_str().unwrap().into(),
        ))
        .await
        .unwrap();
    assert!(
        rec.system_prompt
            .ends_with("# Persona\nJe suis le profil principal."),
        "{}",
        rec.system_prompt
    );
    // the built-in profile's model is config.yaml's: a pin is not applied
    let r = rpc(
        &mut c,
        4,
        "profiles.configure",
        json!({"name": "default", "provider": "custom", "model": "fast-id"}),
    )
    .await;
    assert_eq!(ok(&r)["applied"], json!({"model": false}));
}

// --- avatars -------------------------------------------------------------------------------------

fn png_data_url() -> (String, Vec<u8>) {
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    bytes.extend(b"fake image body");
    let url = format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&bytes)
    );
    (url, bytes)
}

#[tokio::test]
async fn an_avatar_round_trips_and_the_roster_flags_it() {
    let srv = server().await;
    let mut c = connect(&srv).await;
    ok(&rpc(&mut c, 1, "profiles.create", app_create("bot")).await);
    let none = rpc(
        &mut c,
        2,
        "profiles.get_asset",
        json!({"name": "bot", "asset": "avatar"}),
    )
    .await;
    assert_eq!(ok(&none), &json!({"found": false}));
    let (url, bytes) = png_data_url();
    let r = rpc(
        &mut c,
        3,
        "profiles.set_asset",
        json!({"name": "bot", "asset": "avatar", "data": url}),
    )
    .await;
    assert_eq!(
        ok(&r),
        &json!({"ok": true, "asset": "avatar", "size": bytes.len()})
    );
    let got = rpc(
        &mut c,
        4,
        "profiles.get_asset",
        json!({"name": "bot", "asset": "avatar"}),
    )
    .await;
    let g = ok(&got);
    assert_eq!(
        (g["found"].as_bool(), g["mime"].as_str(), g["size"].as_u64()),
        (Some(true), Some("image/png"), Some(bytes.len() as u64))
    );
    // `BotAvatarImage.imageData` strips the data URL prefix and decodes base64
    let payload = g["data"].as_str().unwrap().split_once(",").unwrap().1;
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(payload)
            .unwrap(),
        bytes
    );
    let list = rpc(&mut c, 5, "profiles.list", json!({})).await;
    assert_eq!(row(ok(&list), "bot")["has_avatar"], true);
    // bare base64 works too, and clearing removes it
    let bare = base64::engine::general_purpose::STANDARD.encode(&bytes);
    assert_eq!(
        ok(&rpc(
            &mut c,
            6,
            "profiles.set_asset",
            json!({"name": "bot", "data": bare})
        )
        .await)["ok"],
        true
    );
    let r = rpc(
        &mut c,
        7,
        "profiles.set_asset",
        json!({"name": "bot", "asset": "avatar", "clear": true}),
    )
    .await;
    assert_eq!(
        ok(&r),
        &json!({"ok": true, "asset": "avatar", "size": 0, "removed": true})
    );
    assert_eq!(
        ok(&rpc(&mut c, 8, "profiles.get_asset", json!({"name": "bot"})).await),
        &json!({"found": false})
    );
    assert_eq!(
        ok(&rpc(
            &mut c,
            9,
            "profiles.set_asset",
            json!({"name": "bot", "clear": true})
        )
        .await)["removed"],
        false
    );
}

#[tokio::test]
async fn avatar_errors_use_the_upstream_codes() {
    let srv = server().await;
    let mut c = connect(&srv).await;
    ok(&rpc(&mut c, 1, "profiles.create", app_create("bot")).await);
    let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    let mut big = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    big.resize(2_000_001, 0);
    for (params, code) in [
        (json!({"asset": "avatar"}), 4063),            // name required
        (json!({"name": "ghost", "data": "x"}), 4064), // unknown profile
        (json!({"name": "bot", "asset": "banner", "data": "x"}), 4066), // unknown asset
        (json!({"name": "bot", "asset": "avatar"}), 4067), // data required
        (json!({"name": "bot", "data": "not base64 !!"}), 4068), // bad base64
        (json!({"name": "bot", "data": b64(&big)}), 4069), // too large
        (
            json!({"name": "bot", "data": b64(b"GIF89a not supported")}),
            4070,
        ), // not PNG/JPEG/WebP
    ] {
        let r = rpc(&mut c, 9, "profiles.set_asset", params.clone()).await;
        assert_eq!(err_code(&r), code, "{params}: {r}");
    }
    let list = rpc(&mut c, 10, "profiles.list", json!({})).await;
    assert_eq!(
        row(ok(&list), "bot")["has_avatar"],
        false,
        "a refused call stores nothing"
    );
    // an unknown asset on read is simply absent
    assert_eq!(
        ok(&rpc(
            &mut c,
            11,
            "profiles.get_asset",
            json!({"name": "bot", "asset": "banner"})
        )
        .await),
        &json!({"found": false})
    );
    assert_eq!(
        err_code(&rpc(&mut c, 12, "profiles.get_asset", json!({"name": "ghost"})).await),
        4064
    );
}

// --- les formes de paramètres ----------------------------------------------------------------------

#[tokio::test]
async fn params_must_be_objects() {
    let srv = server().await;
    let mut c = connect(&srv).await;
    for method in [
        "profiles.list",
        "profiles.create",
        "profiles.describe",
        "profiles.configure",
        "profiles.get_asset",
        "profiles.set_asset",
    ] {
        let r = rpc(&mut c, 1, method, json!([1, 2])).await;
        assert_eq!(err_code(&r), -32602, "{method}: {r}");
    }
}
