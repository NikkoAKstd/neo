//! Synchronisation des skills fournis. Cas portés de `tests/tools/test_skills_sync.py`
//! d'upstream, plus les cas propres à neo :
//! jeu embarqué, journal de suppression, jamais de chemin hors de la racine.

use std::fs;
use std::path::Path;

use neo_extensions::skills::fsutil::{
    read_skill_dir, remove_skill_dir, valid_file_rel, valid_skill_rel, write_skill_dir,
};
use neo_extensions::skills::guard::{scan_skill, Verdict};
use neo_extensions::skills::sync::{
    deleted_names, embedded_bundle, is_bundled, load_bundle_dir, merge_bundles, note_deleted,
    reset_bundled, sync_bundled, BundledSkill, Manifest, DELETED_FILE, PROVENANCE_FILE,
};
use neo_extensions::skills::SkillCatalog;

fn skill(name: &str, rel: &str, body: &str) -> BundledSkill {
    BundledSkill {
        name: name.into(),
        rel: rel.into(),
        files: vec![(
            "SKILL.md".into(),
            format!("---\nname: {name}\ndescription: test\n---\n{body}\n").into_bytes(),
        )],
    }
}

fn root() -> (tempfile::TempDir, std::path::PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let r = d.path().join("skills");
    (d, r)
}

fn text(root: &Path, rel: &str) -> String {
    fs::read_to_string(root.join(rel).join("SKILL.md")).unwrap()
}

// ---- l'embarqué

#[test]
fn the_embedded_skills_are_clean_and_load_in_the_catalog() {
    let b = embedded_bundle();
    assert!(b.len() >= 2);
    for s in &b {
        assert_eq!(
            scan_skill(&s.name, &s.files).verdict,
            Verdict::Safe,
            "{}",
            s.name
        );
    }
    let (_d, r) = root();
    let rep = sync_bundled(&r, &b);
    assert_eq!(rep.copied.len(), b.len(), "{rep:?}");
    let cat = SkillCatalog::scan(&r);
    assert!(cat.rejected().is_empty(), "{:?}", cat.rejected());
    for s in &b {
        assert!(cat.get(&s.name).is_some(), "{}", s.name);
    }
}

// ---- copie initiale (test_fresh_install_copies_all_and_records_origin_hashes)

#[test]
fn a_fresh_install_copies_all_and_records_the_origin_hashes() {
    let (_d, r) = root();
    let b = vec![skill("a", "cat/a", "one"), skill("b", "b", "two")];
    let rep = sync_bundled(&r, &b);
    assert_eq!((rep.copied.len(), rep.total_bundled), (2, 2));
    assert!(text(&r, "cat/a").contains("one"));
    let m = Manifest::read(&r);
    assert_eq!(m.0["a"], (b[0].hash(), "cat/a".to_string()));
    assert!(is_bundled(&r, "b"));
    // Idempotent.
    let again = sync_bundled(&r, &b);
    assert_eq!(
        (again.copied.len(), again.updated.len(), again.unchanged),
        (0, 0, 2)
    );
    // La provenance est journalisée, sans contenu.
    let prov = fs::read_to_string(r.join(PROVENANCE_FILE)).unwrap();
    assert!(prov.contains("\"copied\"") && !prov.contains("one"));
}

// ---- mise à jour (user copy intact vs modifié)

#[test]
fn an_unmodified_copy_is_updated_and_a_modified_one_is_never_touched() {
    let (_d, r) = root();
    let v1 = vec![skill("a", "a", "v1"), skill("b", "b", "v1")];
    sync_bundled(&r, &v1);
    fs::write(
        r.join("b/SKILL.md"),
        "---\nname: b\ndescription: mine\n---\nmy edit\n",
    )
    .unwrap();
    let v2 = vec![skill("a", "a", "v2"), skill("b", "b", "v2")];
    let rep = sync_bundled(&r, &v2);
    assert_eq!(rep.updated, vec!["a".to_string()]);
    assert_eq!(rep.user_modified, vec!["b".to_string()]);
    assert!(text(&r, "a").contains("v2"));
    assert!(text(&r, "b").contains("my edit"));
    // L'empreinte d'origine de `b` n'a pas bougé : la modification reste détectée ensuite.
    assert_eq!(Manifest::read(&r).0["b"].0, v1[1].hash());
    assert_eq!(sync_bundled(&r, &v2).user_modified, vec!["b".to_string()]);
}

#[test]
fn an_added_file_in_the_local_copy_counts_as_a_modification() {
    let (_d, r) = root();
    sync_bundled(&r, &[skill("a", "a", "v1")]);
    fs::create_dir_all(r.join("a/references")).unwrap();
    fs::write(r.join("a/references/x.md"), "mine").unwrap();
    let rep = sync_bundled(&r, &[skill("a", "a", "v2")]);
    assert_eq!(rep.user_modified, vec!["a".to_string()]);
    assert!(r.join("a/references/x.md").exists());
}

// ---- suppression volontaire (test_user_deleted_skill_not_re_added…)

#[test]
fn a_skill_the_user_deleted_is_never_re_added() {
    let (_d, r) = root();
    let b = vec![skill("a", "a", "v1"), skill("b", "b", "v1")];
    sync_bundled(&r, &b);
    fs::remove_dir_all(r.join("a")).unwrap();
    let rep = sync_bundled(&r, &b);
    assert_eq!(rep.deleted_kept, vec!["a".to_string()]);
    assert!(!r.join("a").exists());
    assert!(deleted_names(&r).contains("a"));
    // Même quand la version fournie change : le journal tient.
    let rep = sync_bundled(&r, &[skill("a", "a", "v2"), skill("b", "b", "v1")]);
    assert_eq!(rep.deleted_kept, vec!["a".to_string()]);
    assert!(!r.join("a").exists());
}

#[test]
fn an_explicit_deletion_is_journaled_even_before_the_next_sync() {
    let (_d, r) = root();
    sync_bundled(&r, &[skill("a", "a", "v1")]);
    assert!(note_deleted(&r, "a"));
    assert!(
        !note_deleted(&r, "unknown"),
        "only bundled skills are journaled"
    );
    fs::remove_dir_all(r.join("a")).unwrap();
    // Le manifeste a pu être perdu : le journal suffit.
    fs::remove_file(r.join(".bundled_manifest")).unwrap();
    let rep = sync_bundled(&r, &[skill("a", "a", "v1")]);
    assert_eq!(rep.deleted_kept, vec!["a".to_string()]);
    assert!(!r.join("a").exists());
}

#[test]
fn reset_restores_a_bundled_skill_and_clears_the_deletion() {
    let (_d, r) = root();
    let b = vec![skill("a", "a", "v1")];
    sync_bundled(&r, &b);
    fs::write(r.join("a/SKILL.md"), "broken").unwrap();
    note_deleted(&r, "a");
    reset_bundled(&r, &b, "a").unwrap();
    assert!(text(&r, "a").contains("v1"));
    assert!(!deleted_names(&r).contains("a"));
    assert_eq!(sync_bundled(&r, &b).unchanged, 1);
    assert!(reset_bundled(&r, &b, "unknown").is_err());
}

// ---- collisions avec des skills de l'utilisateur

#[test]
fn a_user_skill_with_the_same_path_is_never_overwritten() {
    let (_d, r) = root();
    fs::create_dir_all(r.join("a")).unwrap();
    fs::write(r.join("a/SKILL.md"), "---\nname: a\n---\nmine\n").unwrap();
    let rep = sync_bundled(&r, &[skill("a", "a", "bundled")]);
    assert_eq!(rep.conflicts, vec!["a".to_string()]);
    assert!(text(&r, "a").contains("mine"));
    assert!(!is_bundled(&r, "a"), "not adopted: it differs");
}

#[test]
fn an_identical_existing_copy_is_adopted() {
    let (_d, r) = root();
    let b = skill("a", "a", "same");
    write_skill_dir(&r, "a", &b.files, false).unwrap();
    let rep = sync_bundled(&r, &[b]);
    assert_eq!(
        (rep.copied.len(), rep.conflicts.len(), rep.unchanged),
        (0, 0, 1)
    );
    assert!(is_bundled(&r, "a"));
}

#[test]
fn a_symlinked_destination_is_left_alone() {
    let (d, r) = root();
    fs::create_dir_all(&r).unwrap();
    let other = d.path().join("elsewhere");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("SKILL.md"), "x").unwrap();
    std::os::unix::fs::symlink(&other, r.join("a")).unwrap();
    let rep = sync_bundled(&r, &[skill("a", "a", "v")]);
    assert_eq!(rep.conflicts, vec!["a".to_string()]);
    assert_eq!(fs::read_to_string(other.join("SKILL.md")).unwrap(), "x");
}

// ---- échecs (test_copy_failure_does_not_poison_manifest…, test_partial_copy_failure…)

#[test]
fn a_copy_failure_does_not_poison_the_manifest_nor_leave_staging_files() {
    let (_d, r) = root();
    fs::create_dir_all(&r).unwrap();
    // `cat` est un fichier : le dossier de catégorie ne peut pas être créé.
    fs::write(r.join("cat"), "i am a file").unwrap();
    let rep = sync_bundled(&r, &[skill("a", "cat/a", "v"), skill("b", "b", "v")]);
    assert_eq!(rep.failed.len(), 1, "{rep:?}");
    assert_eq!(rep.copied, vec!["b".to_string()]);
    assert!(!Manifest::read(&r).0.contains_key("a"));
    assert!(fs::read_dir(&r)
        .unwrap()
        .flatten()
        .all(|e| !e.file_name().to_string_lossy().starts_with(".tmp-")));
    assert_eq!(fs::read_to_string(r.join("cat")).unwrap(), "i am a file");
    // Le prochain passage réessaie quand l'obstacle disparaît.
    fs::remove_file(r.join("cat")).unwrap();
    assert_eq!(
        sync_bundled(&r, &[skill("a", "cat/a", "v"), skill("b", "b", "v")]).copied,
        vec!["a".to_string()]
    );
}

#[test]
fn an_update_that_fails_keeps_the_user_copy() {
    let (_d, r) = root();
    sync_bundled(&r, &[skill("a", "a", "v1")]);
    // La nouvelle version contient un chemin invalide : refusée avant toute écriture.
    let mut bad = skill("a", "a", "v2");
    bad.files.push(("../x.md".into(), b"x".to_vec()));
    let rep = sync_bundled(&r, &[bad]);
    assert_eq!(rep.failed.len(), 1);
    assert!(text(&r, "a").contains("v1"));
}

// ---- retrait amont (test_catalog_drop_keeps_builtin_provenance_while_a_copy_exists)

#[test]
fn a_skill_dropped_upstream_leaves_the_manifest_only_when_no_copy_remains() {
    let (_d, r) = root();
    sync_bundled(&r, &[skill("a", "a", "v1"), skill("b", "b", "v1")]);
    fs::remove_dir_all(r.join("b")).unwrap();
    let rep = sync_bundled(&r, &[]);
    assert_eq!(rep.cleaned, vec!["b".to_string()]);
    assert!(
        is_bundled(&r, "a"),
        "a copy remains: the provenance record stays"
    );
    assert!(!is_bundled(&r, "b"));
}

// ---- lecture d'un dossier fourni (test_finds_skill_dirs…, test_name_from_frontmatter…)

#[test]
fn the_bundle_directory_is_read_at_depth_two_and_bounded() {
    let d = tempfile::tempdir().unwrap();
    let b = d.path().join("bundled");
    for (p, c) in [
        ("top/SKILL.md", "---\nname: top\n---\nx"),
        ("cat/one/SKILL.md", "---\nname: renamed\n---\nx"),
        ("cat/one/references/r.md", "ref"),
        ("cat/two/SKILL.md", "no frontmatter"),
        ("cat/notaskill/readme.md", "x"),
        (".hidden/SKILL.md", "x"),
        (
            "cat/one/support/nested/SKILL.md",
            "---\nname: nested\n---\nx",
        ),
        ("bad name!/SKILL.md", "x"),
    ] {
        let p = b.join(p);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, c).unwrap();
    }
    let (skills, skipped) = load_bundle_dir(&b);
    let names: Vec<(&str, &str)> = skills
        .iter()
        .map(|s| (s.name.as_str(), s.rel.as_str()))
        .collect();
    assert_eq!(
        names,
        vec![("renamed", "cat/one"), ("two", "cat/two"), ("top", "top")]
    );
    // Le paquet imbriqué n'est qu'un fichier du skill : le catalogue ne le voit pas (profondeur 2).
    assert_eq!(skills[0].files.len(), 3);
    assert!(
        skipped.iter().any(|s| s.contains("bad name!")),
        "{skipped:?}"
    );
    // Un lien dans un skill : le skill est écarté, pas copié à moitié.
    std::os::unix::fs::symlink("/etc/passwd", b.join("top/link")).unwrap();
    let (skills, skipped) = load_bundle_dir(&b);
    assert!(!skills.iter().any(|s| s.name == "top"));
    assert!(skipped.iter().any(|s| s.contains("symbolic link")));
}

#[test]
fn a_missing_or_linked_bundle_directory_gives_nothing() {
    let d = tempfile::tempdir().unwrap();
    assert!(load_bundle_dir(&d.path().join("nope")).0.is_empty());
    let real = d.path().join("real");
    fs::create_dir_all(real.join("a")).unwrap();
    fs::write(real.join("a/SKILL.md"), "x").unwrap();
    std::os::unix::fs::symlink(&real, d.path().join("link")).unwrap();
    assert!(load_bundle_dir(&d.path().join("link")).0.is_empty());
}

#[test]
fn the_operator_directory_wins_over_the_embedded_set_on_the_same_name() {
    let merged = merge_bundles(
        vec![
            skill("a", "meta/a", "embedded"),
            skill("b", "b", "embedded"),
        ],
        vec![skill("a", "other/a", "operator")],
    );
    assert_eq!(merged.len(), 2);
    assert!(String::from_utf8_lossy(&merged[0].files[0].1).contains("operator"));
}

// ---- garde-fous des chemins (test_refuses_anything_that_is_not_a_strict_child_of_skills…)

#[test]
fn paths_outside_the_skills_root_are_refused_everywhere() {
    for rel in [
        "", ".", "..", "../x", "a/../b", "/abs", "a/b/c", "a b", ".hidden", "a\\b", "a//b",
    ] {
        assert!(!valid_skill_rel(rel), "{rel:?}");
    }
    for rel in [
        "", "../x", "/x", "a/../b", ".hidden", "a\\b", "a//b", "C:/x", "a/./b", "a\0b",
    ] {
        assert!(!valid_file_rel(rel), "{rel:?}");
    }
    assert!(valid_file_rel("references/api.md") && valid_skill_rel("cat/name"));
    let (_d, r) = root();
    fs::create_dir_all(&r).unwrap();
    for rel in ["..", "../x", "/etc", "a/b/c"] {
        assert!(remove_skill_dir(&r, rel).is_err(), "{rel}");
    }
    let f = vec![("SKILL.md".to_string(), b"x".to_vec())];
    assert!(write_skill_dir(&r, "../x", &f, false).is_err());
    assert!(write_skill_dir(&r, "a", &vec![("../SKILL.md".into(), b"x".to_vec())], false).is_err());
}

#[test]
fn write_and_remove_never_follow_links() {
    let (d, r) = root();
    fs::create_dir_all(&r).unwrap();
    let outside = d.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, r.join("cat")).unwrap();
    let f = vec![("SKILL.md".to_string(), b"x".to_vec())];
    assert!(write_skill_dir(&r, "cat/a", &f, false).is_err());
    assert!(fs::read_dir(&outside).unwrap().next().is_none());
    fs::create_dir_all(outside.join("victim")).unwrap();
    assert!(remove_skill_dir(&r, "cat/victim").is_err());
    assert!(outside.join("victim").exists());
    // Un skill existant n'est pas remplacé sans `replace`.
    write_skill_dir(&r, "ok", &f, false).unwrap();
    assert!(write_skill_dir(&r, "ok", &f, false).is_err());
    write_skill_dir(&r, "ok", &vec![("SKILL.md".into(), b"y".to_vec())], true).unwrap();
    assert_eq!(read_skill_dir(&r.join("ok")).unwrap()[0].1, b"y");
    assert!(remove_skill_dir(&r, "ok").unwrap());
    assert!(!remove_skill_dir(&r, "ok").unwrap());
}

#[test]
fn the_state_files_are_hidden_from_the_catalog_and_private() {
    use std::os::unix::fs::PermissionsExt;
    let (_d, r) = root();
    sync_bundled(&r, &[skill("a", "a", "v")]);
    note_deleted(&r, "a");
    let cat = SkillCatalog::scan(&r);
    assert!(cat.skills().iter().all(|s| s.name == "a"));
    assert!(cat.rejected().is_empty());
    for f in [".bundled_manifest", DELETED_FILE, PROVENANCE_FILE] {
        let mode = fs::metadata(r.join(f)).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "{f}");
    }
    let dir_mode = fs::metadata(r.join("a")).unwrap().permissions().mode() & 0o777;
    assert_eq!(dir_mode, 0o700);
}

#[test]
fn the_provenance_journal_is_bounded() {
    let (_d, r) = root();
    for i in 0..450 {
        let b = vec![skill("a", "a", &format!("v{i}"))];
        sync_bundled(&r, &b);
    }
    let n = fs::read_to_string(r.join(PROVENANCE_FILE))
        .unwrap()
        .lines()
        .count();
    assert!(n <= 400, "{n}");
}

#[test]
fn a_plugin_tree_may_hold_more_files_than_a_skill() {
    let d = tempfile::tempdir().unwrap();
    for i in 0..250 {
        std::fs::write(d.path().join(format!("f{i}.md")), b"x").unwrap();
    }
    let why = neo_extensions::skills::fsutil::read_skill_dir(d.path()).unwrap_err();
    assert!(why.contains("more than 200 files"), "{why}");
    let files = neo_extensions::skills::fsutil::read_plugin_dir(d.path()).unwrap();
    assert_eq!(files.len(), 250);
}
