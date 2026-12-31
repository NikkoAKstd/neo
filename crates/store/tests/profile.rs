//! Validation du format des profils / bots. Contrat : `docs/fr/contributing/contract/bot-profiles.md`.

use neo_store::profile::*;
use serde_json::json;
use std::fs;
use std::path::PathBuf;

fn example(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/contract/profiles")
        .join(name);
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

// --- identifiants -------------------------------------------------------

#[test]
fn valid_ids_are_accepted() {
    for id in [
        "a", "0", "coder", "my-work", "my_work", "a1-b2_c3", "default",
    ] {
        assert_eq!(canonical_profile_name(id).as_deref(), Ok(id), "{id}");
    }
}

#[test]
fn length_boundaries() {
    let ok = format!("a{}", "b".repeat(63));
    assert_eq!(ok.len(), 64);
    assert_eq!(canonical_profile_name(&ok), Ok(ok.clone()));
    let too_long = format!("{ok}c");
    assert!(matches!(
        canonical_profile_name(&too_long),
        Err(ProfileError::InvalidName { .. })
    ));
}

#[test]
fn normalization_lowercases_and_trims() {
    assert_eq!(canonical_profile_name("  Coder ").unwrap(), "coder");
    assert_eq!(canonical_profile_name("DEFAULT").unwrap(), "default");
    assert_eq!(canonical_profile_name("Default").unwrap(), "default");
}

#[test]
fn invalid_ids_are_rejected_with_a_suggestion() {
    for bad in [
        "my work", "-lead", "_lead", "a/b", "../x", "a.b", "é", "a\nb",
    ] {
        let err = canonical_profile_name(bad).unwrap_err();
        assert!(
            matches!(err, ProfileError::InvalidName { .. }),
            "{bad}: {err:?}"
        );
    }
    match canonical_profile_name("My Work") {
        // la normalisation passe en minuscules, l'espace reste invalide
        Err(ProfileError::InvalidName { suggestion, .. }) => assert_eq!(suggestion, "my-work"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn empty_name_is_rejected() {
    assert_eq!(canonical_profile_name(""), Err(ProfileError::Empty));
    assert_eq!(canonical_profile_name("   "), Err(ProfileError::Empty));
}

#[test]
fn reserved_names_are_rejected_but_default_is_valid() {
    for r in RESERVED_NAMES.into_iter().filter(|r| *r != "neo") {
        assert_eq!(
            canonical_profile_name(r),
            Err(ProfileError::Reserved(r.to_string()))
        );
    }
    assert!(validate_profile_name("default").is_ok());
}

#[test]
fn neo_is_the_name_of_the_root_profile() {
    for typed in ["neo", " Neo ", "NEO"] {
        assert_eq!(canonical_profile_name(typed).unwrap(), "default");
    }
    // The strict form stays reserved: nobody can have a directory of that name.
    assert!(validate_profile_name("neo").is_err());
}

#[test]
fn validate_is_strict_about_case() {
    assert!(matches!(
        validate_profile_name("Coder"),
        Err(ProfileError::InvalidName { .. })
    ));
}

#[test]
fn suggestions_are_always_valid_ids() {
    for input in [
        "My Work",
        "  ",
        "!!!",
        "Équipe Â",
        "a  b",
        "-x-",
        &"z".repeat(200),
    ] {
        let s = suggest_profile_name(input);
        assert!(validate_profile_name(&s).is_ok(), "{input:?} -> {s:?}");
    }
    assert_eq!(suggest_profile_name("My Work"), "my-work");
    assert_eq!(suggest_profile_name("!!!"), "my-work");
    assert_eq!(suggest_profile_name(&"z".repeat(200)).len(), 64);
}

// --- profile.yaml -------------------------------------------------------

#[test]
fn minimal_example() {
    let r = parse_profile_meta(&example("valid-minimal.profile.yaml"));
    assert!(r.warnings.is_empty());
    assert_eq!(r.meta.description, "Assistant de revue de code");
    assert_eq!(r.meta.display_name, "");
    assert_eq!(r.meta.ui_meta, json!({}));
}

#[test]
fn full_example_keeps_only_the_bots_section() {
    let r = parse_profile_meta(&example("valid-full.profile.yaml"));
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let m = r.meta;
    assert_eq!(m.display_name, "Relecteur");
    assert!(m.description_auto);
    assert_eq!(m.bot_title, "Code Reviewer");
    // dédoublonné, espaces retirés, ordre conservé
    assert_eq!(m.previous_names, ["reviewer", "old-reviewer"]);
    // la section d'un autre plugin n'est pas exposée ; celle des bots l'est telle quelle
    assert_eq!(
        m.ui_meta,
        json!({"neo-bots": {"title": "Code Reviewer", "portrait": "reviewer.png"}})
    );
}

#[test]
fn unknown_field_is_kept_out_but_warned() {
    let r = parse_profile_meta(&example("unknown-field.profile.yaml"));
    assert_eq!(r.meta.description, "Avec un champ inconnu");
    assert_eq!(r.warnings, ["unknown field in profile.yaml: future_option"]);
}

#[test]
fn not_a_mapping_gives_defaults_and_a_warning() {
    let r = parse_profile_meta(&example("not-a-mapping.profile.yaml"));
    assert_eq!(r.meta, ProfileMeta::default());
    assert_eq!(r.warnings.len(), 1);
}

#[test]
fn corrupt_file_never_fails() {
    let r = parse_profile_meta(&example("corrupt.profile.yaml"));
    assert_eq!(r.meta, ProfileMeta::default());
    assert_eq!(r.warnings.len(), 1);
    assert!(r.warnings[0].starts_with("profile.yaml unreadable"));
}

#[test]
fn empty_file_is_the_default() {
    assert_eq!(parse_profile_meta(""), ProfileMetaReport::default());
    assert_eq!(parse_profile_meta("# rien\n"), ProfileMetaReport::default());
}

#[test]
fn wrongly_typed_values_fall_back_without_failing() {
    let r = parse_profile_meta("description: 3\ndescription_auto: yes-please\nprevious_names: x\n");
    assert_eq!(r.meta, ProfileMeta::default());
    assert!(r.warnings.is_empty());
}

// --- import d'archive ---------------------------------------------------

#[test]
fn import_infers_the_name_from_the_single_root() {
    assert_eq!(
        validate_import(&["Reviewer"], &["Reviewer/config.yaml"], None),
        Ok("reviewer".into())
    );
}

#[test]
fn explicit_name_wins_over_the_root() {
    assert_eq!(
        validate_import(&["reviewer"], &["reviewer/SOUL.md"], Some(" other ")),
        Ok("other".into())
    );
}

#[test]
fn import_refuses_zero_or_several_roots() {
    assert_eq!(
        validate_import(&[], &[], Some("x")),
        Err(ProfileError::ArchiveRoots)
    );
    assert_eq!(
        validate_import(&["a", "b"], &[], Some("x")),
        Err(ProfileError::ArchiveRoots)
    );
}

#[test]
fn import_as_default_is_refused() {
    assert_eq!(
        validate_import(&["default"], &["default/config.yaml"], None),
        Err(ProfileError::ImportAsDefault)
    );
    assert_eq!(
        validate_import(&["x"], &["x/a"], Some("Default")),
        Err(ProfileError::ImportAsDefault)
    );
}

#[test]
fn import_refuses_invalid_and_reserved_names() {
    assert!(matches!(
        validate_import(&["x"], &["x/a"], Some("bad name")),
        Err(ProfileError::InvalidName { .. })
    ));
    assert_eq!(
        validate_import(&["root"], &["root/a"], None),
        Err(ProfileError::Reserved("root".into()))
    );
}

#[test]
fn import_refuses_unsafe_paths() {
    for bad in [
        "x/../../etc/passwd",
        "/etc/passwd",
        "x//y",
        "x\\y",
        "C:/x",
        "",
        "x/\0y",
    ] {
        assert!(!archive_path_is_safe(bad), "{bad:?}");
        assert_eq!(
            validate_import(&["x"], &["x/ok", bad], None),
            Err(ProfileError::UnsafeArchivePath(bad.to_string()))
        );
    }
    assert!(archive_path_is_safe("x/skills/a/SKILL.md"));
}
