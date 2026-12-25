//! Registre des profils et sessions par profil : persistance et sélection.

use neo_store::profile::ProfileError;
use neo_store::profiles::{NewProfile, ProfileRegistry, RegistryError, MAX_SOUL_BYTES};
use neo_store::{
    ArchivedFilter, NewMessage, NewSession, Role, SessionOrder, SessionQuery, SourceFilter, Store,
};
use std::fs;

const MODELS: &[&str] = &["fast", "smart"];

fn models() -> Vec<String> {
    MODELS.iter().map(|s| s.to_string()).collect()
}

fn new_profile(name: &str) -> NewProfile {
    NewProfile {
        name: name.into(),
        ..Default::default()
    }
}

fn session() -> NewSession {
    NewSession {
        model: "m".into(),
        system_prompt: "sys".into(),
        tools_json: "[]".into(),
        mcp_tools_json: "[]".into(),
        cwd: None,
    }
}

fn query() -> SessionQuery {
    SessionQuery {
        limit: 100,
        offset: 0,
        min_messages: 0,
        archived: ArchivedFilter::Exclude,
        order: SessionOrder::Recent,
    }
}

// --- registre : identifiant stable et configuration propre ---------------

#[test]
fn only_default_exists_at_first() {
    let dir = tempfile::tempdir().unwrap();
    let reg = ProfileRegistry::new(dir.path());
    let list = reg.list();
    assert_eq!(list.len(), 1);
    assert!(list[0].is_default && list[0].name == "default" && list[0].path == dir.path());
    assert!(reg.exists("default") && reg.exists("DEFAULT") && !reg.exists("coder"));
}

#[test]
fn created_profile_persists_across_registry_instances() {
    let dir = tempfile::tempdir().unwrap();
    let created = ProfileRegistry::new(dir.path())
        .create(
            NewProfile {
                name: "Coder".into(), // normalisé
                display_name: Some("Le Codeur".into()),
                description: Some("Écrit du Rust: \"vite\"".into()),
                soul: Some("Tu es un relecteur strict.".into()),
                default_model: Some("fast".into()),
                description_auto: false,
            },
            &models(),
        )
        .unwrap();
    assert_eq!(created.name, "coder");
    // une autre instance (redémarrage) relit tout à l'identique
    let again = ProfileRegistry::new(dir.path()).get("coder").unwrap();
    assert_eq!(again, created);
    assert_eq!(again.meta.display_name, "Le Codeur");
    assert_eq!(again.meta.description, "Écrit du Rust: \"vite\"");
    assert_eq!(again.default_model.as_deref(), Some("fast"));
    assert!(again.has_soul && !again.has_env && again.warnings.is_empty());
    assert_eq!(
        ProfileRegistry::new(dir.path()).soul("coder").as_deref(),
        Some("Tu es un relecteur strict.")
    );
}

#[test]
fn list_is_default_first_then_sorted() {
    let dir = tempfile::tempdir().unwrap();
    let reg = ProfileRegistry::new(dir.path());
    for n in ["zeta", "alpha", "mid"] {
        reg.create(new_profile(n), &models()).unwrap();
    }
    let names: Vec<_> = reg.list().into_iter().map(|p| p.name).collect();
    assert_eq!(names, ["default", "alpha", "mid", "zeta"]);
}

#[test]
fn list_ignores_non_profiles() {
    let dir = tempfile::tempdir().unwrap();
    let reg = ProfileRegistry::new(dir.path());
    reg.create(new_profile("ok"), &models()).unwrap();
    let pd = reg.profiles_dir();
    fs::create_dir(pd.join("Bad Name")).unwrap();
    fs::create_dir(pd.join(".hidden")).unwrap();
    fs::write(pd.join("afile"), "x").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("/tmp", pd.join("linked")).unwrap();
    let names: Vec<_> = reg.list().into_iter().map(|p| p.name).collect();
    assert_eq!(names, ["default", "ok"]);
    assert!(!reg.exists("linked"));
}

#[test]
fn duplicate_and_default_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let reg = ProfileRegistry::new(dir.path());
    reg.create(new_profile("a"), &models()).unwrap();
    assert!(matches!(
        reg.create(new_profile("A"), &models()),
        Err(RegistryError::Exists(n)) if n == "a"
    ));
    assert!(matches!(
        reg.create(new_profile("default"), &models()),
        Err(RegistryError::Exists(_))
    ));
}

#[test]
fn invalid_requests_leave_nothing_behind() {
    let dir = tempfile::tempdir().unwrap();
    let reg = ProfileRegistry::new(dir.path());
    assert!(matches!(
        reg.create(new_profile("bad name"), &models()),
        Err(RegistryError::Profile(ProfileError::InvalidName { .. }))
    ));
    assert!(matches!(
        reg.create(new_profile("root"), &models()),
        Err(RegistryError::Profile(ProfileError::Reserved(_)))
    ));
    let unknown_model = NewProfile {
        name: "m".into(),
        default_model: Some("ghost".into()),
        ..Default::default()
    };
    assert!(matches!(
        reg.create(unknown_model, &models()),
        Err(RegistryError::Invalid(_))
    ));
    let huge_soul = NewProfile {
        name: "s".into(),
        soul: Some("x".repeat(MAX_SOUL_BYTES + 1)),
        ..Default::default()
    };
    assert!(matches!(
        reg.create(huge_soul, &models()),
        Err(RegistryError::Invalid(_))
    ));
    assert_eq!(reg.list().len(), 1);
    assert!(!reg.exists("m") && !reg.exists("s"));
}

#[test]
fn get_unknown_or_invalid_profile() {
    let dir = tempfile::tempdir().unwrap();
    let reg = ProfileRegistry::new(dir.path());
    assert!(matches!(reg.get("nope"), Err(RegistryError::NotFound(_))));
    assert!(matches!(
        reg.get("bad name"),
        Err(RegistryError::Profile(_))
    ));
    reg.create(new_profile("tmp1"), &models()).unwrap(); // seul `tmp` est réservé
    assert_eq!(reg.get("TMP1").unwrap().name, "tmp1");
    assert!(reg.get("default").unwrap().is_default);
}

#[test]
fn delete_removes_the_directory_and_protects_default() {
    let dir = tempfile::tempdir().unwrap();
    let reg = ProfileRegistry::new(dir.path());
    reg.create(new_profile("gone"), &models()).unwrap();
    reg.delete("gone").unwrap();
    assert!(!reg.exists("gone") && !reg.profiles_dir().join("gone").exists());
    assert!(matches!(
        reg.delete("gone"),
        Err(RegistryError::NotFound(_))
    ));
    assert!(matches!(
        reg.delete("default"),
        Err(RegistryError::DefaultProtected)
    ));
    assert!(dir.path().exists());
}

#[test]
fn the_default_profile_has_a_soul_only_when_a_person_wrote_one() {
    let dir = tempfile::tempdir().unwrap();
    let reg = ProfileRegistry::new(dir.path());
    // nothing written: the prompt of `default` sessions stays what it was before profiles
    assert_eq!(reg.soul("default"), None);
    reg.set_soul("default", "Tu es le profil principal.")
        .unwrap();
    assert_eq!(
        reg.soul("default").as_deref(),
        Some("Tu es le profil principal.")
    );
    assert!(dir.path().join("SOUL.md").is_file());
}

#[test]
fn unsupported_profile_options_are_kept_but_warned() {
    let dir = tempfile::tempdir().unwrap();
    let reg = ProfileRegistry::new(dir.path());
    reg.create(new_profile("w"), &models()).unwrap();
    fs::write(
        reg.dir("w").join("config.yaml"),
        "default_model: smart\nserver:\n  listen: 0.0.0.0:1\nauth:\n  allowed_logins: [x]\n",
    )
    .unwrap();
    let p = reg.get("w").unwrap();
    assert_eq!(p.default_model.as_deref(), Some("smart"));
    assert_eq!(
        p.warnings,
        [
            "unsupported option in profile config.yaml: auth",
            "unsupported option in profile config.yaml: server"
        ]
    );
}

#[test]
fn corrupt_profile_files_never_break_the_list() {
    let dir = tempfile::tempdir().unwrap();
    let reg = ProfileRegistry::new(dir.path());
    reg.create(new_profile("c"), &models()).unwrap();
    fs::write(reg.dir("c").join("config.yaml"), "default_model: [oups").unwrap();
    fs::write(reg.dir("c").join("profile.yaml"), "- not a mapping").unwrap();
    let p = reg.list().into_iter().find(|p| p.name == "c").unwrap();
    assert_eq!(p.default_model, None);
    assert_eq!(p.warnings.len(), 2);
}

// --- sessions : association à un profil ---------------------------------

#[tokio::test]
async fn sessions_default_to_the_default_profile() {
    let store = Store::open(&tempfile::tempdir().unwrap().path().join("h.db")).unwrap();
    let rec = store.create_session(session()).await.unwrap();
    assert_eq!(rec.profile, "default");
    assert_eq!(store.get_session(&rec.id).await.unwrap().profile, "default");
}

#[tokio::test]
async fn session_profile_persists_across_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("h.db");
    let id = {
        let store = Store::open(&path).unwrap();
        store
            .create_session_in_profile(session(), "coder")
            .await
            .unwrap()
            .id
    };
    let store = Store::open(&path).unwrap();
    assert_eq!(store.get_session(&id).await.unwrap().profile, "coder");
}

#[tokio::test]
async fn invalid_profile_name_is_refused_at_creation() {
    let store = Store::open(&tempfile::tempdir().unwrap().path().join("h.db")).unwrap();
    for bad in ["Bad", "a b", "", "root"] {
        assert!(
            store
                .create_session_in_profile(session(), bad)
                .await
                .is_err(),
            "{bad}"
        );
    }
}

async fn seed(store: &Store) -> (String, String, String) {
    let a = store
        .create_session_in_profile(session(), "alpha")
        .await
        .unwrap()
        .id
        .0;
    let b = store
        .create_session_in_profile(session(), "beta")
        .await
        .unwrap()
        .id
        .0;
    let d = store.create_session(session()).await.unwrap().id.0;
    (a, b, d)
}

#[tokio::test]
async fn page_selects_by_profile() {
    let store = Store::open(&tempfile::tempdir().unwrap().path().join("h.db")).unwrap();
    let (a, b, d) = seed(&store).await;
    let ids = |profile: Option<&str>| {
        let store = store.clone();
        let profile = profile.map(str::to_string);
        async move {
            let page = store
                .session_page_for_profile(query(), &SourceFilter::default(), profile.as_deref())
                .await
                .unwrap();
            let mut v: Vec<_> = page
                .rows
                .iter()
                .map(|r| (r.id.0.clone(), r.profile.clone()))
                .collect();
            v.sort();
            (v, page.total)
        }
    };
    let (rows, total) = ids(Some("alpha")).await;
    assert_eq!((rows, total), (vec![(a.clone(), "alpha".into())], 1));
    let (rows, total) = ids(Some("default")).await;
    assert_eq!((rows, total), (vec![(d.clone(), "default".into())], 1));
    assert_eq!(ids(Some("ghost")).await, (vec![], 0));
    // sans profil : tout, comme avant
    let (rows, total) = ids(None).await;
    assert_eq!(total, 3);
    assert_eq!(rows.len(), 3);
    let _ = b;
}

#[tokio::test]
async fn existing_page_api_still_lists_every_profile() {
    let store = Store::open(&tempfile::tempdir().unwrap().path().join("h.db")).unwrap();
    seed(&store).await;
    assert_eq!(store.session_page(query()).await.unwrap().total, 3);
}

#[tokio::test]
async fn counts_per_profile() {
    let store = Store::open(&tempfile::tempdir().unwrap().path().join("h.db")).unwrap();
    seed(&store).await;
    store
        .create_session_in_profile(session(), "alpha")
        .await
        .unwrap();
    assert_eq!(
        store.profile_session_counts().await.unwrap(),
        [
            ("alpha".to_string(), 2),
            ("beta".to_string(), 1),
            ("default".to_string(), 1)
        ]
    );
    assert_eq!(store.count_profile_sessions("alpha").await.unwrap(), 2);
    assert_eq!(store.count_profile_sessions("ghost").await.unwrap(), 0);
}

#[tokio::test]
async fn messages_do_not_change_the_profile() {
    let store = Store::open(&tempfile::tempdir().unwrap().path().join("h.db")).unwrap();
    let rec = store
        .create_session_in_profile(session(), "alpha")
        .await
        .unwrap();
    store
        .append_message(
            &rec.id,
            NewMessage {
                role: Role::User,
                content: "salut".into(),
                tool_calls_json: None,
                tool_call_id: None,
                interrupted: false,
                display_kind: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(store.get_session(&rec.id).await.unwrap().profile, "alpha");
}

#[test]
fn existing_databases_migrate_with_default_profile() {
    // SQLite itself (its file, PRAGMAs, an old schema): nothing to check on PostgreSQL.
    if neo_store::testing_on_postgres() {
        return;
    }
    // Une base au schéma 6 (avant les profils) reçoit la colonne avec la valeur `default`.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.db");
    {
        let mut c = rusqlite::Connection::open(&path).unwrap();
        for (v, sql) in neo_store::MIGRATIONS.iter().filter(|(v, _)| *v <= 6) {
            c.execute_batch(sql).unwrap();
            c.pragma_update(None, "user_version", *v).unwrap();
        }
        c.execute(
            "INSERT INTO sessions (id, model, system_prompt, tools_json, mcp_tools_json, created_at, updated_at) \
             VALUES ('old', 'm', 's', '[]', '[]', 1, 1)",
            [],
        )
        .unwrap();
        let _ = &mut c;
    }
    let store = Store::open(&path).unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let rec = rt
        .block_on(store.get_session(&neo_store::SessionId("old".into())))
        .unwrap();
    assert_eq!(rec.profile, "default");
}

// --- création par l'agent : validations préalables, plafond, marquage ---------------------

#[test]
fn check_new_validates_without_writing() {
    let dir = tempfile::tempdir().unwrap();
    let reg = ProfileRegistry::new(dir.path());
    assert_eq!(
        reg.check_new(&new_profile("Coder"), &models()).unwrap(),
        "coder"
    );
    assert!(!reg.profiles_dir().exists(), "rien ne doit être écrit");
    reg.create(new_profile("coder"), &models()).unwrap();
    assert!(matches!(
        reg.check_new(&new_profile("CODER"), &models()),
        Err(RegistryError::Exists(_))
    ));
    assert!(matches!(
        reg.check_new(&new_profile("bad name"), &models()),
        Err(RegistryError::Profile(_))
    ));
    let m = NewProfile {
        name: "z".into(),
        default_model: Some("ghost".into()),
        ..Default::default()
    };
    assert!(matches!(
        reg.check_new(&m, &models()),
        Err(RegistryError::Invalid(_))
    ));
}

#[test]
fn the_number_of_profiles_is_bounded() {
    use neo_store::profiles::MAX_PROFILES;
    let dir = tempfile::tempdir().unwrap();
    let reg = ProfileRegistry::new(dir.path());
    for i in 0..MAX_PROFILES {
        reg.create(new_profile(&format!("p{i}")), &models())
            .unwrap();
    }
    let e = reg.create(new_profile("one-more"), &models()).unwrap_err();
    assert!(
        matches!(&e, RegistryError::Invalid(m) if m.contains("too many profiles")),
        "{e}"
    );
    assert!(!reg.exists("one-more"));
    // supprimer en libère un
    reg.delete("p0").unwrap();
    reg.create(new_profile("one-more"), &models()).unwrap();
}

#[test]
fn an_agent_written_description_is_marked_for_review() {
    let dir = tempfile::tempdir().unwrap();
    let reg = ProfileRegistry::new(dir.path());
    let by_agent = NewProfile {
        name: "bot".into(),
        description: Some("Écrit par l'agent".into()),
        description_auto: true,
        ..Default::default()
    };
    let created = reg.create(by_agent, &models()).unwrap();
    assert!(created.meta.description_auto);
    // persistant : relu par une autre instance
    assert!(
        ProfileRegistry::new(dir.path())
            .get("bot")
            .unwrap()
            .meta
            .description_auto
    );
    // écrit par une personne : pas de marque
    let by_hand = NewProfile {
        name: "hand".into(),
        description: Some("d".into()),
        ..Default::default()
    };
    assert!(
        !reg.create(by_hand, &models())
            .unwrap()
            .meta
            .description_auto
    );
    // pas de description, pas de marque
    let none = NewProfile {
        name: "none".into(),
        description_auto: true,
        ..Default::default()
    };
    assert!(!reg.create(none, &models()).unwrap().meta.description_auto);
}

// --- écriture par l'éditeur de bots de l'app ----------------------------------------------------

mod editing {
    use super::*;
    use neo_store::profiles::{MAX_ASSET_BYTES, MAX_SOUL_BYTES, MAX_UI_META_BYTES};
    use serde_json::{json, Map, Value};

    fn reg() -> (ProfileRegistry, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let reg = ProfileRegistry::new(dir.path());
        reg.create(new_profile("bot"), &models()).unwrap();
        (reg, dir)
    }
    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }
    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0];

    #[test]
    fn soul_and_description_are_replaced_atomically_and_persist() {
        let (reg, dir) = reg();
        reg.set_soul("bot", "Persona v1").unwrap();
        reg.set_soul("bot", "Persona v2").unwrap();
        assert_eq!(
            ProfileRegistry::new(dir.path()).soul("bot").as_deref(),
            Some("Persona v2")
        );
        reg.set_description("bot", "  Fait des choses  ").unwrap();
        assert_eq!(reg.get("bot").unwrap().meta.description, "Fait des choses");
        // an empty description clears it
        reg.set_description("bot", "").unwrap();
        assert_eq!(reg.get("bot").unwrap().meta.description, "");
        // no temporary file is left behind
        let names: Vec<_> = std::fs::read_dir(reg.dir("bot"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.iter().all(|n| !n.contains(".tmp")), "{names:?}");
    }

    #[test]
    fn a_description_set_by_a_person_is_no_longer_marked_for_review() {
        let (reg, _d) = reg();
        reg.create(
            NewProfile {
                name: "auto".into(),
                description: Some("agent".into()),
                description_auto: true,
                ..Default::default()
            },
            &models(),
        )
        .unwrap();
        assert!(reg.get("auto").unwrap().meta.description_auto);
        reg.set_description("auto", "revue").unwrap();
        assert!(!reg.get("auto").unwrap().meta.description_auto);
    }

    #[test]
    fn limits_and_unknown_profiles_are_refused() {
        let (reg, _d) = reg();
        assert!(matches!(
            reg.set_soul("bot", &"x".repeat(MAX_SOUL_BYTES + 1)),
            Err(RegistryError::Invalid(_))
        ));
        assert!(matches!(
            reg.set_soul("bot", "a\0b"),
            Err(RegistryError::Invalid(_))
        ));
        assert!(matches!(
            reg.set_soul("ghost", "x"),
            Err(RegistryError::NotFound(_))
        ));
        assert!(matches!(
            reg.set_description("ghost", "x"),
            Err(RegistryError::NotFound(_))
        ));
        assert!(matches!(
            reg.set_soul("bad name", "x"),
            Err(RegistryError::Profile(_))
        ));
    }

    #[test]
    fn the_default_model_is_set_cleared_and_validated() {
        let (reg, _d) = reg();
        reg.set_default_model("bot", Some("smart"), &models())
            .unwrap();
        assert_eq!(
            reg.get("bot").unwrap().default_model.as_deref(),
            Some("smart")
        );
        reg.set_default_model("bot", None, &models()).unwrap();
        assert_eq!(reg.get("bot").unwrap().default_model, None);
        assert!(matches!(
            reg.set_default_model("bot", Some("ghost"), &models()),
            Err(RegistryError::Invalid(_))
        ));
        // the built-in profile has no config of its own
        assert!(matches!(
            reg.set_default_model("default", Some("fast"), &models()),
            Err(RegistryError::Invalid(_))
        ));
    }

    #[test]
    fn other_keys_of_the_profile_files_survive_a_rewrite() {
        let (reg, _d) = reg();
        std::fs::write(
            reg.dir("bot").join("profile.yaml"),
            "display_name: Bot\nfuture_key: 42\n",
        )
        .unwrap();
        reg.set_description("bot", "d").unwrap();
        let yaml = std::fs::read_to_string(reg.dir("bot").join("profile.yaml")).unwrap();
        assert!(
            yaml.contains("display_name")
                && yaml.contains("future_key")
                && yaml.contains("description"),
            "{yaml}"
        );
    }

    // ---- ui_meta : comparaison-échange par clé ------------------------------------------------

    #[test]
    fn ui_meta_merges_key_wise_and_counts_revisions() {
        let (reg, d) = reg();
        let o = reg
            .configure_ui_meta(
                "bot",
                &obj(json!({"neo-bots": {"title": "A", "color": "red"}})),
                None,
            )
            .unwrap();
        assert!(o.applied);
        assert_eq!(o.revisions["neo-bots"], 1);
        let o = reg
            .configure_ui_meta(
                "bot",
                &obj(json!({"neo-bots": {"title": "B"}, "other": {"x": 1}})),
                None,
            )
            .unwrap();
        assert_eq!((o.revisions["neo-bots"], o.revisions["other"]), (2, 1));
        let info = ProfileRegistry::new(d.path()).get("bot").unwrap();
        // the roster exposes only the bots key; the other key stays in the file
        assert_eq!(info.meta.ui_meta, json!({"neo-bots": {"title": "B"}}));
        assert_eq!(info.meta.bot_title, "B");
        assert_eq!(info.meta.ui_meta_revisions["neo-bots"], 2);
        assert!(info.warnings.is_empty(), "{:?}", info.warnings);
        assert!(std::fs::read_to_string(reg.dir("bot").join("profile.yaml"))
            .unwrap()
            .contains("other"));
    }

    #[test]
    fn an_expected_revision_that_does_not_match_rejects_the_whole_write() {
        let (reg, _d) = reg();
        reg.configure_ui_meta(
            "bot",
            &obj(json!({"neo-bots": {"title": "A"}})),
            Some(&json!({"neo-bots": 0})),
        )
        .unwrap();
        // a stale client still believes revision 0
        let o = reg
            .configure_ui_meta(
                "bot",
                &obj(json!({"neo-bots": {"title": "STALE"}, "new-key": 1})),
                Some(&json!({"neo-bots": 0, "new-key": 0})),
            )
            .unwrap();
        assert!(!o.applied);
        assert_eq!(o.conflicts["neo-bots"], (Some(0), 1));
        assert!(
            !o.conflicts.contains_key("new-key"),
            "only the mismatching key conflicts"
        );
        assert_eq!(o.revisions["neo-bots"], 1);
        // nothing was written, not even the key that matched
        let info = reg.get("bot").unwrap();
        assert_eq!(info.meta.bot_title, "A");
        assert!(!info.meta.ui_meta.to_string().contains("new-key"));
        // a missing expected revision for a written key is a conflict too
        let o = reg
            .configure_ui_meta(
                "bot",
                &obj(json!({"neo-bots": {"title": "C"}})),
                Some(&json!({})),
            )
            .unwrap();
        assert!(!o.applied && o.conflicts["neo-bots"].0.is_none());
        // the right revision goes through
        let o = reg
            .configure_ui_meta(
                "bot",
                &obj(json!({"neo-bots": {"title": "D"}})),
                Some(&json!({"neo-bots": 1})),
            )
            .unwrap();
        assert!(o.applied && o.revisions["neo-bots"] == 2);
    }

    #[test]
    fn deleting_a_key_keeps_its_revision_so_a_stale_client_cannot_recreate_it() {
        let (reg, _d) = reg();
        reg.configure_ui_meta("bot", &obj(json!({"k": {"a": 1}})), None)
            .unwrap();
        let o = reg
            .configure_ui_meta("bot", &obj(json!({"k": null})), None)
            .unwrap();
        assert_eq!(o.revisions["k"], 2);
        assert!(reg
            .get("bot")
            .unwrap()
            .meta
            .ui_meta
            .as_object()
            .unwrap()
            .is_empty());
        let o = reg
            .configure_ui_meta("bot", &obj(json!({"k": {"a": 9}})), Some(&json!({"k": 1})))
            .unwrap();
        assert!(!o.applied, "revision 1 is stale: the key was deleted at 2");
    }

    #[test]
    fn ui_meta_input_is_bounded_and_checked() {
        let (reg, _d) = reg();
        let big = obj(json!({"k": "x".repeat(MAX_UI_META_BYTES)}));
        assert!(matches!(
            reg.configure_ui_meta("bot", &big, None),
            Err(RegistryError::Invalid(_))
        ));
        assert!(matches!(
            reg.configure_ui_meta("bot", &obj(json!({"k": 1})), Some(&json!([1]))),
            Err(RegistryError::Invalid(_))
        ));
        assert!(matches!(
            reg.configure_ui_meta("ghost", &obj(json!({"k": 1})), None),
            Err(RegistryError::NotFound(_))
        ));
    }

    #[test]
    fn concurrent_writers_never_lose_a_revision() {
        let (reg, _d) = reg();
        let reg = std::sync::Arc::new(reg);
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let reg = reg.clone();
                std::thread::spawn(move || {
                    for j in 0..5 {
                        reg.configure_ui_meta("bot", &obj(json!({"k": {"w": i, "n": j}})), None)
                            .unwrap();
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(reg.get("bot").unwrap().meta.ui_meta_revisions["k"], 40);
    }

    // ---- avatar --------------------------------------------------------------------------------

    #[test]
    fn an_avatar_is_stored_sniffed_read_back_and_replaced() {
        let (reg, d) = reg();
        assert!(!reg.has_avatar("bot") && reg.avatar("bot").is_none());
        assert_eq!(reg.set_avatar("bot", PNG).unwrap(), PNG.len());
        assert!(reg.has_avatar("bot"));
        assert_eq!(
            ProfileRegistry::new(d.path()).avatar("bot"),
            Some(("image/png", PNG.to_vec()))
        );
        // a different format replaces it: one file per profile
        let jpg = [0xff, 0xd8, 0xff, 0xe0, 1, 2];
        reg.set_avatar("bot", &jpg).unwrap();
        assert_eq!(reg.avatar("bot"), Some(("image/jpeg", jpg.to_vec())));
        let files: Vec<_> = std::fs::read_dir(reg.dir("bot").join("assets"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(files, ["avatar.jpg"]);
        let mut webp = b"RIFF\0\0\0\0WEBP".to_vec();
        webp.extend([1, 2, 3]);
        reg.set_avatar("bot", &webp).unwrap();
        assert_eq!(reg.avatar("bot").unwrap().0, "image/webp");
        assert!(reg.clear_avatar("bot").unwrap());
        assert!(!reg.clear_avatar("bot").unwrap());
        assert!(!reg.has_avatar("bot"));
    }

    #[test]
    fn avatars_are_validated() {
        let (reg, _d) = reg();
        assert!(
            matches!(reg.set_avatar("bot", b"GIF89a....."), Err(RegistryError::Invalid(m)) if m.contains("unsupported image"))
        );
        assert!(matches!(
            reg.set_avatar("bot", b""),
            Err(RegistryError::Invalid(_))
        ));
        let mut big = PNG.to_vec();
        big.resize(MAX_ASSET_BYTES + 1, 0);
        assert!(
            matches!(reg.set_avatar("bot", &big), Err(RegistryError::Invalid(m)) if m.contains("too large"))
        );
        assert!(!reg.has_avatar("bot"));
        assert!(matches!(
            reg.set_avatar("ghost", PNG),
            Err(RegistryError::NotFound(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_avatar_is_never_followed() {
        let (reg, _d) = reg();
        let secret = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(secret.path(), PNG).unwrap();
        std::fs::create_dir_all(reg.dir("bot").join("assets")).unwrap();
        std::os::unix::fs::symlink(secret.path(), reg.dir("bot").join("assets/avatar.png"))
            .unwrap();
        assert!(!reg.has_avatar("bot") && reg.avatar("bot").is_none());
    }
}
