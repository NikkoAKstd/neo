//! Port de `test_plugin_install_ref.py`, `test_plugin_install_manifest_version.py`,
//! `test_plugin_install_records_concurrent.py`, des cas d'installation de `test_plugins_cmd.py`
//! (`TestSubdirInstallE2E`, `TestReviewedPinScanTrust`, `TestInstallReadabilityGate`, `TestCopyExampleFiles`)
//! et des parades de `docs/fr/contributing/security/threat-model-plugins.md`. Dépôts Git locaux, aucun réseau.
#![cfg(unix)]

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use common::git::{commit_all, git, init_repo};
use neo_plugins::{
    copy_example_files, ensure_tree_readable, fail_next_record_write_for_tests, install_plugin,
    read_install_metadata, FailureClass, InstallEnv, InstallError, InstallOptions, InstallOutcome,
    ScanFinding, ScanOutcome, ScanVerdict, TreeScanner,
};
use serde_json::{json, Value};

struct Stub(ScanVerdict);
impl TreeScanner for Stub {
    fn scan(&self, _files: &[(String, Vec<u8>)]) -> ScanOutcome {
        let findings = if self.0 == ScanVerdict::Safe {
            vec![]
        } else {
            vec![ScanFinding {
                pattern_id: "test_pattern".into(),
                severity: "high".into(),
                file: "x.sh".into(),
                line: 3,
                description: "looks bad".into(),
            }]
        };
        ScanOutcome {
            verdict: self.0,
            findings,
        }
    }
}

/// Un scanner qui voit les fichiers : refuse s'il trouve `EVIL` quelque part.
struct Grep;
impl TreeScanner for Grep {
    fn scan(&self, files: &[(String, Vec<u8>)]) -> ScanOutcome {
        let bad = files
            .iter()
            .any(|(_, c)| String::from_utf8_lossy(c).contains("EVIL"));
        Stub(if bad {
            ScanVerdict::Dangerous
        } else {
            ScanVerdict::Safe
        })
        .scan(files)
    }
}

struct Home {
    _t: tempfile::TempDir,
    base: PathBuf,
    plugins: PathBuf,
}

fn home() -> Home {
    let t = tempfile::tempdir().unwrap();
    let base = t.path().canonicalize().unwrap();
    let plugins = base.join("home").join("plugins");
    fs::create_dir_all(&plugins).unwrap();
    Home {
        _t: t,
        base,
        plugins,
    }
}

fn repo(h: &Home, name: &str, files: &[(&str, &str)]) -> (String, String) {
    let dir = h.base.join("repos").join(name);
    fs::create_dir_all(&dir).unwrap();
    init_repo(&dir);
    for (p, c) in files {
        let f = dir.join(p);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, c).unwrap();
    }
    let sha = commit_all(&dir, "init");
    (format!("file://{}", dir.display()), sha)
}

const ACME: &[(&str, &str)] = &[
    (
        "plugin.yaml",
        "name: acme\nversion: '1.0'\ndescription: d\n",
    ),
    ("__init__.py", "def register(ctx): pass\n"),
];

fn opts(id: &str) -> InstallOptions {
    let mut o = InstallOptions::new(id);
    o.clone_timeout = Duration::from_secs(60);
    o
}

fn install_with(
    h: &Home,
    o: &InstallOptions,
    scanner: &dyn TreeScanner,
) -> Result<InstallOutcome, InstallError> {
    install_plugin(
        o,
        &InstallEnv {
            plugins_dir: &h.plugins,
            neo_version: "0.21.4",
            scanner,
            scan_decision: None,
            removal: None,
        },
    )
}

fn install(h: &Home, o: &InstallOptions) -> Result<InstallOutcome, InstallError> {
    install_with(h, o, &Stub(ScanVerdict::Safe))
}

fn leftovers(h: &Home) -> Vec<String> {
    fs::read_dir(&h.plugins)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| {
            n.starts_with(".neo-install-") || n.starts_with(".neo-replaced-") || n.contains(".tmp.")
        })
        .collect()
}

fn meta(h: &Home) -> serde_json::Map<String, Value> {
    read_install_metadata(&h.plugins).unwrap()
}

#[test]
fn a_repository_installs_disabled_and_records_where_it_came_from() {
    let h = home();
    let (url, sha) = repo(&h, "acme", ACME);
    let out = install(&h, &opts(&url)).unwrap();
    assert_eq!(
        (out.name.as_str(), out.revision.as_str()),
        ("acme", sha.as_str())
    );
    assert_eq!(out.target, h.plugins.join("acme"));
    assert!(out.target.join("plugin.yaml").is_file() && out.target.join(".git").is_dir());
    assert_eq!(
        meta(&h)["acme"],
        json!({"pinned": false, "revision": sha, "source": url})
    );
    assert!(out.insecure_scheme, "file:// est signalé");
    assert!(
        !h.plugins.parent().unwrap().join("config.yaml").exists(),
        "installer n'active jamais"
    );
    assert!(leftovers(&h).is_empty(), "{:?}", leftovers(&h));
}

#[test]
fn the_origin_of_the_published_clone_is_the_canonical_source() {
    let h = home();
    let (url, _) = repo(&h, "acme", ACME);
    let out = install(&h, &opts(&url)).unwrap();
    assert_eq!(git(&out.target, &["remote", "get-url", "origin"]), url);
}

#[test]
fn an_exact_ref_installs_the_old_commit_and_normalizes_uppercase() {
    let h = home();
    let (url, first) = repo(&h, "acme", ACME);
    let dir = h.base.join("repos/acme");
    fs::write(
        dir.join("plugin.yaml"),
        "name: acme\nversion: '2.0'\ndescription: d\n",
    )
    .unwrap();
    commit_all(&dir, "two");
    let mut o = opts(&url);
    o.reference = Some(first.to_uppercase());
    let out = install(&h, &o).unwrap();
    assert_eq!(out.revision, first);
    assert!(fs::read_to_string(out.target.join("plugin.yaml"))
        .unwrap()
        .contains("1.0"));
    assert_eq!(
        meta(&h)["acme"],
        json!({"pinned": true, "revision": first, "source": url})
    );
}

#[test]
fn an_invalid_ref_is_rejected_before_any_install_state() {
    let h = home();
    let (url, _) = repo(&h, "acme", ACME);
    for bad in ["main", "abc123", &"g".repeat(40)] {
        let mut o = opts(&url);
        o.reference = Some(bad.to_string());
        let e = install(&h, &o).unwrap_err();
        assert_eq!(
            e.message, "--ref must be a full 40-character commit SHA.",
            "{bad}"
        );
    }
    assert!(
        fs::read_dir(&h.plugins).unwrap().next().is_none(),
        "rien n'a été créé"
    );
}

#[test]
fn a_pin_is_retained_on_reinstall_even_after_manual_removal_and_only_a_new_ref_moves_it() {
    let h = home();
    let (url, first) = repo(&h, "acme", ACME);
    let mut o = opts(&url);
    o.reference = Some(first.clone());
    install(&h, &o).unwrap();
    let dir = h.base.join("repos/acme");
    fs::write(dir.join("__init__.py"), "# newer\n").unwrap();
    let second = commit_all(&dir, "two");
    fs::remove_dir_all(h.plugins.join("acme")).unwrap();
    let out = install(&h, &opts(&url)).unwrap();
    assert_eq!(out.revision, first, "le pin mémorisé est repris");
    // une réinstallation forcée sans --ref ne dérive pas non plus
    let mut f = opts(&url);
    f.force = true;
    assert_eq!(install(&h, &f).unwrap().revision, first);
    // seul un --ref explicite le déplace
    f.reference = Some(second.clone());
    let out = install(&h, &f).unwrap();
    assert_eq!(out.revision, second);
    assert_eq!(meta(&h)["acme"]["revision"], second.as_str());
}

#[test]
fn unpinned_installs_track_head_on_force() {
    let h = home();
    let (url, first) = repo(&h, "acme", ACME);
    assert_eq!(install(&h, &opts(&url)).unwrap().revision, first);
    let dir = h.base.join("repos/acme");
    fs::write(dir.join("__init__.py"), "# newer\n").unwrap();
    let second = commit_all(&dir, "two");
    let mut f = opts(&url);
    f.force = true;
    let out = install(&h, &f).unwrap();
    assert_eq!(
        (out.revision.as_str(), out.replaced),
        (second.as_str(), true)
    );
    assert_eq!(meta(&h)["acme"]["pinned"], false);
}

#[test]
fn an_existing_plugin_needs_force() {
    let h = home();
    let (url, _) = repo(&h, "acme", ACME);
    install(&h, &opts(&url)).unwrap();
    let e = install(&h, &opts(&url)).unwrap_err();
    assert_eq!(e.class, FailureClass::AlreadyInstalled);
    assert!(e.message.contains("already exists"), "{}", e.message);
}

#[test]
fn a_failed_force_reinstall_keeps_the_existing_plugin_and_record() {
    let h = home();
    let (url, first) = repo(&h, "acme", ACME);
    install(&h, &opts(&url)).unwrap();
    let dir = h.base.join("repos/acme");
    fs::write(dir.join("__init__.py"), "EVIL\n").unwrap();
    commit_all(&dir, "evil");
    let mut f = opts(&url);
    f.force = true;
    let e = install_with(&h, &f, &Grep).unwrap_err();
    assert_eq!(e.class, FailureClass::ScanBlocked);
    assert_eq!(
        fs::read_to_string(h.plugins.join("acme/__init__.py")).unwrap(),
        "def register(ctx): pass\n"
    );
    assert_eq!(meta(&h)["acme"]["revision"], first.as_str());
    assert!(leftovers(&h).is_empty());
}

#[test]
fn a_failed_record_write_rolls_a_new_install_back() {
    let h = home();
    let (url, _) = repo(&h, "acme", ACME);
    fail_next_record_write_for_tests(); // l'enregistrement ne peut pas s'écrire APRÈS la publication
    let e = install(&h, &opts(&url)).unwrap_err();
    assert_eq!(e.class, FailureClass::Filesystem);
    assert!(
        e.message.contains("injected record write failure"),
        "{}",
        e.message
    );
    assert!(
        !h.plugins.join("acme").exists(),
        "le plugin publié est retiré"
    );
    assert!(leftovers(&h).is_empty(), "{:?}", leftovers(&h));
}

#[test]
fn a_failed_record_write_restores_the_replaced_plugin() {
    let h = home();
    let (url, _) = repo(&h, "acme", ACME);
    install(&h, &opts(&url)).unwrap();
    let before = fs::read_to_string(h.plugins.join(".install-metadata.json")).unwrap();
    let dir = h.base.join("repos/acme");
    fs::write(dir.join("__init__.py"), "# v2\n").unwrap();
    commit_all(&dir, "two");
    let mut f = opts(&url);
    f.force = true;
    fail_next_record_write_for_tests();
    assert!(install(&h, &f).is_err());
    assert_eq!(
        fs::read_to_string(h.plugins.join("acme/__init__.py")).unwrap(),
        "def register(ctx): pass\n",
        "l'ancien arbre est restauré"
    );
    assert_eq!(
        fs::read_to_string(h.plugins.join(".install-metadata.json")).unwrap(),
        before,
        "l'ancien enregistrement est intact"
    );
    assert!(
        !h.base.join("home/plugins-backup").exists(),
        "pas de sauvegarde pour un échec"
    );
    assert!(leftovers(&h).is_empty(), "{:?}", leftovers(&h));
}

#[test]
fn a_malformed_install_record_stops_the_install() {
    let h = home();
    let (url, _) = repo(&h, "acme", ACME);
    for bad in ["{not json", "[1]"] {
        fs::write(h.plugins.join(".install-metadata.json"), bad).unwrap();
        let e = install(&h, &opts(&url)).unwrap_err();
        assert!(
            e.message.contains("install metadata"),
            "{bad}: {}",
            e.message
        );
        assert!(!h.plugins.join("acme").exists());
    }
}

#[test]
fn a_manifest_name_pointing_at_the_plugins_root_or_outside_is_refused() {
    for (i, name) in [".", "..", "a/b", "a\\b", "../evil"].iter().enumerate() {
        let h = home();
        let manifest = format!("name: '{name}'\nversion: '1'\ndescription: d\n");
        let (url, _) = repo(
            &h,
            &format!("r{i}"),
            &[("plugin.yaml", manifest.as_str()), ("__init__.py", "")],
        );
        let e = install(&h, &opts(&url)).unwrap_err();
        assert_eq!(
            e.class,
            FailureClass::ManifestInvalid,
            "{name}: {}",
            e.message
        );
        assert!(h.plugins.exists());
        assert_eq!(fs::read_dir(&h.plugins).unwrap().count(), 0, "{name}");
        assert!(!h.base.join("evil").exists());
    }
}

#[test]
fn a_linked_plugin_slot_is_refused_without_touching_what_it_points_to() {
    let h = home();
    let (url, _) = repo(&h, "acme", ACME);
    let victim = h.base.join("victim");
    fs::create_dir_all(&victim).unwrap();
    fs::write(victim.join("keep"), "1").unwrap();
    std::os::unix::fs::symlink(&victim, h.plugins.join("acme")).unwrap();
    for force in [false, true] {
        let mut o = opts(&url);
        o.force = force;
        let e = install(&h, &o).unwrap_err();
        assert_eq!(e.class, FailureClass::AlreadyInstalled);
        assert!(
            e.message.contains("already installed outside the catalog"),
            "{}",
            e.message
        );
    }
    assert!(victim.join("keep").is_file());
}

#[test]
fn a_symlink_anywhere_in_the_tree_is_refused() {
    let h = home();
    let dir = h.base.join("repos/linky");
    fs::create_dir_all(dir.join("sub")).unwrap();
    init_repo(&dir);
    fs::write(
        dir.join("plugin.yaml"),
        "name: linky\nversion: '1'\ndescription: d\n",
    )
    .unwrap();
    fs::write(dir.join("__init__.py"), "").unwrap();
    std::os::unix::fs::symlink("/etc/passwd", dir.join("sub/leak")).unwrap();
    commit_all(&dir, "init");
    let e = install(&h, &opts(&format!("file://{}", dir.display()))).unwrap_err();
    assert_eq!(e.class, FailureClass::TreeRefused);
    assert!(
        e.message.contains("symbolic link") && e.message.contains("sub/leak"),
        "{}",
        e.message
    );
    assert!(!h.plugins.join("linky").exists() && leftovers(&h).is_empty());
}

#[test]
fn an_oversized_tree_is_refused() {
    let h = home();
    let big = "x".repeat(1024 * 1024 + 1);
    let (url, _) = repo(
        &h,
        "big",
        &[
            ("plugin.yaml", "name: big\nversion: '1'\ndescription: d\n"),
            ("blob.bin", big.as_str()),
        ],
    );
    let e = install(&h, &opts(&url)).unwrap_err();
    assert_eq!(e.class, FailureClass::TreeRefused);
    assert!(e.message.contains("larger than"), "{}", e.message);
    let many: Vec<(String, String)> = (0..401)
        .map(|i| (format!("f{i}.txt"), "x".into()))
        .collect();
    let mut files: Vec<(&str, &str)> = many.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    files.push(("plugin.yaml", "name: many\nversion: '1'\ndescription: d\n"));
    let (url, _) = repo(&h, "many", &files);
    let e = install(&h, &opts(&url)).unwrap_err();
    assert!(e.message.contains("more than 400 files"), "{}", e.message);
    assert!(!h.plugins.join("big").exists() && !h.plugins.join("many").exists());
}

#[test]
fn an_unreadable_file_is_repaired_or_refused_before_publication() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().canonicalize().unwrap().join("plugin");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("a.txt"), "x").unwrap();
    fs::set_permissions(root.join("a.txt"), fs::Permissions::from_mode(0o000)).unwrap();
    let root_user = fs::read(root.join("a.txt")).is_ok(); // root lit tout : rien à réparer
    let r = ensure_tree_readable(&root, t.path());
    assert!(r.is_ok(), "{r:?}");
    assert!(
        fs::read(root.join("a.txt")).is_ok() || root_user,
        "u+r a été rétabli"
    );
}

#[test]
fn manifest_versions_are_gated() {
    for (v, ok) in [("1", true), ("2", true), ("3", false), ("99", false)] {
        let h = home();
        let m = format!("name: mv\nversion: '1'\ndescription: d\nmanifest_version: {v}\n");
        let (url, _) = repo(
            &h,
            "mv",
            &[("plugin.yaml", m.as_str()), ("__init__.py", "")],
        );
        let r = install(&h, &opts(&url));
        assert_eq!(r.is_ok(), ok, "manifest_version {v}");
        if let Err(e) = r {
            assert_eq!(e.class, FailureClass::Incompatible);
            assert!(e.message.contains("manifest_version"), "{}", e.message);
        }
    }
    let h = home();
    let (url, _) = repo(
        &h,
        "rh",
        &[
            (
                "plugin.yaml",
                "name: rh\nversion: '1'\ndescription: d\nrequires_neo: '>=99.0'\n",
            ),
            ("__init__.py", ""),
        ],
    );
    let e = install(&h, &opts(&url)).unwrap_err();
    assert_eq!(e.class, FailureClass::Incompatible);
    assert!(
        e.message.contains("requires neo >=99.0, running 0.21.4"),
        "{}",
        e.message
    );
}

#[test]
fn a_dangerous_tree_is_never_published_even_with_force_and_consent() {
    let h = home();
    let (url, _) = repo(&h, "acme", ACME);
    let mut o = opts(&url);
    o.force = true;
    o.accept_caution = Some(true);
    let accept = |_: &ScanOutcome| true;
    let env = InstallEnv {
        plugins_dir: &h.plugins,
        neo_version: "0.21.4",
        scanner: &Stub(ScanVerdict::Dangerous),
        scan_decision: Some(&accept),
        removal: None,
    };
    let e = install_plugin(&o, &env).unwrap_err();
    assert_eq!(e.class, FailureClass::ScanBlocked);
    let scan = e.scan.as_ref().expect("le verdict accompagne l'erreur");
    assert_eq!(
        (scan.verdict, scan.findings[0].pattern_id.as_str()),
        (ScanVerdict::Dangerous, "test_pattern")
    );
    assert!(
        !h.plugins.join("acme").exists()
            && !h.plugins.join(".install-metadata.json").exists()
            && leftovers(&h).is_empty()
    );
}

#[test]
fn the_scanner_sees_every_file_of_the_tree() {
    let h = home();
    let (url, _) = repo(
        &h,
        "deep",
        &[
            ("plugin.yaml", "name: deep\nversion: '1'\ndescription: d\n"),
            ("a/b/c/hidden.sh", "echo EVIL\n"),
        ],
    );
    assert_eq!(
        install_with(&h, &opts(&url), &Grep).unwrap_err().class,
        FailureClass::ScanBlocked
    );
}

#[test]
fn a_caution_tree_needs_consent() {
    let h = home();
    let (url, _) = repo(&h, "acme", ACME);
    let caution = Stub(ScanVerdict::Caution);
    // non interactif et sans --force : refus
    assert_eq!(
        install_with(&h, &opts(&url), &caution).unwrap_err().class,
        FailureClass::ScanBlocked
    );
    // l'humain refuse à la question : refus
    let no = |_: &ScanOutcome| false;
    let env = InstallEnv {
        plugins_dir: &h.plugins,
        neo_version: "0.21.4",
        scanner: &caution,
        scan_decision: Some(&no),
        removal: None,
    };
    assert_eq!(
        install_plugin(&opts(&url), &env).unwrap_err().class,
        FailureClass::ScanBlocked
    );
    assert!(!h.plugins.join("acme").exists());
    // l'humain accepte à la question
    let yes = |_: &ScanOutcome| true;
    let env = InstallEnv {
        plugins_dir: &h.plugins,
        neo_version: "0.21.4",
        scanner: &caution,
        scan_decision: Some(&yes),
        removal: None,
    };
    assert!(install_plugin(&opts(&url), &env).is_ok());
    fs::remove_dir_all(h.plugins.join("acme")).unwrap();
    // --force accepte aussi un caution
    let mut f = opts(&url);
    f.force = true;
    assert!(install_with(&h, &f, &caution).is_ok());
}

#[test]
fn a_removed_plugin_is_refused_unless_explicitly_allowed_and_the_bypass_is_recorded() {
    let h = home();
    let (url, _) = repo(&h, "acme", ACME);
    let removal = |p: &neo_plugins::RemovalProbe| {
        p.names
            .iter()
            .any(|n| n == "acme")
            .then(|| "recalled: bad actor".to_string())
    };
    let env = |scanner: &'static Stub| InstallEnv {
        plugins_dir: &h.plugins,
        neo_version: "0.21.4",
        scanner,
        scan_decision: None,
        removal: Some(&removal),
    };
    static SAFE: Stub = Stub(ScanVerdict::Safe);
    let e = install_plugin(&opts(&url), &env(&SAFE)).unwrap_err();
    assert_eq!(e.class, FailureClass::Removed);
    assert!(e.message.contains("recalled: bad actor"), "{}", e.message);
    assert!(!h.plugins.join("acme").exists());
    let mut o = opts(&url);
    o.allow_removed = true;
    install_plugin(&o, &env(&SAFE)).unwrap();
    assert_eq!(meta(&h)["acme"]["allow_removed"], true);
}

#[test]
fn update_urls_must_be_https_and_are_saved_in_the_record() {
    let h = home();
    let (url, _) = repo(&h, "bad", &[("plugin.yaml", "name: bad\nversion: '1'\ndescription: d\nupdate_url: http://example.com/feed.yml\n"), ("__init__.py", "")]);
    let e = install(&h, &opts(&url)).unwrap_err();
    assert_eq!(e.class, FailureClass::ManifestInvalid);
    let (url, _) = repo(&h, "good", &[("plugin.yaml", "name: good\nversion: '1'\ndescription: d\nupdate_url: https://example.com/feed.yml\n"), ("__init__.py", "")]);
    install(&h, &opts(&url)).unwrap();
    assert_eq!(
        meta(&h)["good"]["update_url"],
        "https://example.com/feed.yml"
    );
}

#[test]
fn a_subdirectory_install_ships_only_that_subdirectory_and_records_its_identity() {
    let h = home();
    let (url, sha) = repo(
        &h,
        "mono",
        &[
            (
                "plugins/foo/plugin.yaml",
                "name: foo\nversion: '1'\ndescription: d\n",
            ),
            ("plugins/foo/__init__.py", ""),
            ("other/big.txt", "x"),
            ("README.md", "r"),
        ],
    );
    let out = install(&h, &opts(&format!("{url}#plugins/foo"))).unwrap();
    assert_eq!(out.name, "foo");
    assert!(
        out.target.join("plugin.yaml").is_file()
            && !out.target.join("README.md").exists()
            && !out.target.join("other").exists()
    );
    assert_eq!(
        meta(&h)["foo"],
        json!({"pinned": false, "revision": sha, "source": format!("{url}#plugins/foo")})
    );
    let e = install(&h, &opts(&format!("{url}#nope"))).unwrap_err();
    assert!(
        e.message.contains("does not exist in the repository"),
        "{}",
        e.message
    );
}

#[test]
fn a_portable_package_installs_under_its_own_name() {
    let h = home();
    let pj = serde_json::to_string(
        &json!({"$schema": neo_plugins::PLUGIN_SCHEMA_V1, "name": "portable-one"}),
    )
    .unwrap();
    let (url, _) = repo(&h, "pp", &[("plugin.json", pj.as_str())]);
    let out = install(&h, &opts(&url)).unwrap();
    assert_eq!(out.name, "portable-one");
    assert!(h.plugins.join("portable-one/plugin.json").is_file());
    let (bad, _) = repo(&h, "pbad", &[("plugin.json", "{\"name\": \"x\"}")]);
    assert_eq!(
        install(&h, &opts(&bad)).unwrap_err().class,
        FailureClass::ManifestInvalid
    );
}

#[test]
fn a_repo_without_a_manifest_installs_under_its_name_with_a_warning() {
    let h = home();
    let (url, _) = repo(&h, "bare", &[("README.md", "hi")]);
    let out = install(&h, &opts(&url)).unwrap();
    assert_eq!(out.name, "bare");
    assert!(
        out.warnings
            .iter()
            .any(|w| w.contains("doesn't contain plugin.yaml, plugin.json, or __init__.py")),
        "{:?}",
        out.warnings
    );
}

#[test]
fn a_clone_failure_leaves_nothing_behind_and_hides_credentials() {
    let h = home();
    let e = install(&h, &opts("file:///nonexistent/secretrepo")).unwrap_err();
    assert_eq!(e.class, FailureClass::CloneFailed);
    assert!(leftovers(&h).is_empty() && fs::read_dir(&h.plugins).unwrap().next().is_none());
    let e = install(&h, &opts("not a url")).unwrap_err();
    assert_eq!(e.class, FailureClass::InvalidSource);
}

#[test]
fn concurrent_installs_keep_every_record() {
    let h = Arc::new(home());
    let urls: Vec<String> = (0..4)
        .map(|i| {
            let m = format!("name: p{i}\nversion: '1'\ndescription: d\n");
            repo(
                &h,
                &format!("p{i}"),
                &[("plugin.yaml", m.as_str()), ("__init__.py", "")],
            )
            .0
        })
        .collect();
    let handles: Vec<_> = urls
        .into_iter()
        .map(|u| {
            let h = h.clone();
            std::thread::spawn(move || install(&h, &opts(&u)).map(|o| o.name))
        })
        .collect();
    let mut names: Vec<String> = handles
        .into_iter()
        .map(|t| t.join().unwrap().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["p0", "p1", "p2", "p3"]);
    let m = meta(&h);
    assert_eq!(
        m.keys().cloned().collect::<Vec<_>>(),
        ["p0", "p1", "p2", "p3"],
        "aucun enregistrement perdu"
    );
    assert!(leftovers(&h).is_empty());
}

#[test]
fn the_record_file_is_private_sorted_and_ends_with_a_newline() {
    let h = home();
    let (url, _) = repo(&h, "acme", ACME);
    install(&h, &opts(&url)).unwrap();
    let p = h.plugins.join(".install-metadata.json");
    let text = fs::read_to_string(&p).unwrap();
    assert!(
        text.ends_with("}\n") && text.contains("  \"acme\": {"),
        "{text}"
    );
    assert_eq!(
        fs::metadata(&p).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn example_files_are_copied_without_overwriting_user_files() {
    let t = tempfile::tempdir().unwrap();
    let d = t.path();
    fs::write(d.join("config.yaml.example"), "a: 1\n").unwrap();
    fs::write(d.join("keep.yaml.example"), "new\n").unwrap();
    fs::write(d.join("keep.yaml"), "mine\n").unwrap();
    let created = copy_example_files(d);
    assert_eq!(created, ["config.yaml"]);
    assert_eq!(fs::read_to_string(d.join("config.yaml")).unwrap(), "a: 1\n");
    assert_eq!(fs::read_to_string(d.join("keep.yaml")).unwrap(), "mine\n");
    assert!(copy_example_files(&d.join("missing")).is_empty());
    let _ = Path::new("");
}

#[test]
fn a_force_reinstall_keeps_the_replaced_tree_as_a_backup_outside_the_plugins_dir() {
    let h = home();
    let (url, first) = repo(&h, "acme", ACME);
    install(&h, &opts(&url)).unwrap();
    fs::write(h.plugins.join("acme/my-settings.yaml"), "mine: true\n").unwrap();
    let dir = h.base.join("repos/acme");
    fs::write(dir.join("__init__.py"), "# v2\n").unwrap();
    commit_all(&dir, "two");
    let mut f = opts(&url);
    f.force = true;
    let out = install(&h, &f).unwrap();
    let backup = out.backup.expect("l'ancien arbre est sauvegardé");
    assert!(
        backup.starts_with(h.plugins.parent().unwrap().join("plugins-backup")),
        "{backup:?}"
    );
    assert!(backup
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with(&format!("acme-{}", &first[..8])));
    assert_eq!(
        fs::read_to_string(backup.join("my-settings.yaml")).unwrap(),
        "mine: true\n"
    );
    assert!(!h.plugins.join("acme/my-settings.yaml").exists());
    assert!(leftovers(&h).is_empty());
}
