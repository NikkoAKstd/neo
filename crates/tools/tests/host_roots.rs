//! Racines de l'hôte des outils fichiers : confinement, mode `ro`, liste de refus.
//!
//! `U:` = cas repris d'`upstream/hermes-agent/tests/hermes_cli/` ; `R:` = propre à neo. Les tables de chemins
//! sensibles viennent de `host_roots_cases.rs`, GÉNÉRÉ par `scripts/sensitive-cases/gen.py`.
#![cfg(target_os = "linux")]

mod host_roots_cases;

use std::fs;
use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use neo_core::roots::{RootMode, RootSpec};
use neo_tools::daemon::files::run_file_tool;
use neo_tools::daemon::workspace::{FsError, HostRoots, Stop, Workspace, WorkspaceRoot, READ_MAX};
use serde_json::json;
use tempfile::TempDir;

const MIB: u64 = 1024 * 1024;

struct Env {
    tmp: TempDir,
    root: WorkspaceRoot,
    warnings: Vec<String>,
}

fn spec(name: &str, path: &Path, mode: RootMode) -> RootSpec {
    RootSpec {
        name: name.into(),
        path: path.to_str().unwrap().into(),
        mode,
    }
}

impl Env {
    /// `projects` (rw) and `docs` (ro, not mounted read-only here), `outside` beside them.
    fn new() -> Env {
        Env::with_limit(200 * MIB)
    }
    fn with_limit(limit: u64) -> Env {
        let tmp = tempfile::tempdir().unwrap();
        for d in ["projects", "docs", "outside"] {
            fs::create_dir(tmp.path().join(d)).unwrap();
        }
        fs::write(tmp.path().join("outside/secret"), b"TOP SECRET").unwrap();
        let ws = tmp.path().join("ws");
        let specs = [
            spec("projects", &tmp.path().join("projects"), RootMode::Rw),
            spec("docs", &tmp.path().join("docs"), RootMode::Ro),
        ];
        let (host, warnings) = HostRoots::open(&specs, limit, Some(&ws));
        let root = WorkspaceRoot::open(&ws, 200 * MIB)
            .unwrap()
            .with_host_roots(host);
        Env {
            tmp,
            root,
            warnings,
        }
    }
    fn dir(&self, name: &str) -> PathBuf {
        self.tmp.path().join(name)
    }
    fn target(&self, path: &str) -> (Workspace, String) {
        let (ws, rel, _) = self.root.target("s1", path).unwrap();
        (ws, rel)
    }
    fn read(&self, path: &str) -> Result<String, FsError> {
        let (ws, rel) = self.target(path);
        ws.read(&rel, 0, READ_MAX, READ_MAX).map(|r| r.text)
    }
    fn write(&self, path: &str, data: &str) -> Result<(), FsError> {
        let (ws, rel) = self.target(path);
        ws.write_atomic(&rel, data.as_bytes(), &Stop::none())
    }
    fn patch(&self, path: &str, old: &str, new: &str) -> Result<(), FsError> {
        let (ws, rel) = self.target(path);
        ws.patch(&rel, old, new, &Stop::none())
    }
    fn tool(&self, name: &str, args: serde_json::Value) -> (bool, String) {
        let o = run_file_tool(&self.root, "s1", name, args, 64 * 1024, &Stop::none());
        (o.ok, o.content)
    }
    fn names(&self, path: &str) -> Vec<String> {
        let (ok, text) = self.tool("list_dir", json!({"path": path}));
        assert!(ok, "{text}");
        text.lines().map(str::to_string).collect()
    }
}

fn put(base: &Path, rel: &str, content: &str) -> PathBuf {
    let p = base.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(&p, content).unwrap();
    p
}

fn is_sensitive(r: &Result<impl std::fmt::Debug, FsError>) -> bool {
    matches!(r, Err(FsError::Sensitive))
}

// ------------------------------------------------------------ liste vide

#[test]
fn r_with_no_root_nothing_changes_and_at_paths_are_workspace_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let root = WorkspaceRoot::open(&tmp.path().join("ws"), 200 * MIB).unwrap();
    assert!(root.host_infos().is_empty());
    let run = |name: &str, args: serde_json::Value| {
        let o = run_file_tool(&root, "s1", name, args, 64 * 1024, &Stop::none());
        (o.ok, o.content)
    };
    assert!(
        run(
            "write_file",
            json!({"path": "@projects/a.txt", "content": "x"})
        )
        .0
    );
    // Un fichier ordinaire de l'espace de travail, pas un dossier de l'hôte.
    assert!(tmp.path().join("ws/s1/@projects/a.txt").exists());
    assert_eq!(
        run("read_file", json!({"path": "@projects/a.txt"})),
        (true, "1|x\n".into())
    );
    // Sans racine, `.env` d'un espace de travail reste lisible : le comportement n'a pas changé.
    assert!(run("write_file", json!({"path": ".env", "content": "A=1"})).0);
    assert_eq!(
        run("read_file", json!({"path": ".env"})),
        (true, "1|A=1\n".into())
    );
}

#[test]
fn r_an_unknown_name_is_a_workspace_path_and_workspace_prefix_is_explicit() {
    let e = Env::new();
    assert!(e.write("@nothere/x", "1").is_ok());
    assert!(e.dir("ws/s1/@nothere/x").exists());
    assert!(e.write("@workspace/y", "2").is_ok());
    assert!(e.dir("ws/s1/y").exists());
    assert!(!e.dir("projects/y").exists());
}

// ------------------------------------------------------------ usage normal

#[test]
fn r_read_write_patch_list_search_on_a_rw_root() {
    let e = Env::new();
    e.write("@projects/app/main.rs", "fn main() { todo!() }\n")
        .unwrap();
    assert_eq!(
        fs::read_to_string(e.dir("projects/app/main.rs")).unwrap(),
        "fn main() { todo!() }\n"
    );
    assert_eq!(
        e.read("@projects/app/main.rs").unwrap(),
        "fn main() { todo!() }\n"
    );
    e.patch("@projects/app/main.rs", "todo!()", "()").unwrap();
    assert_eq!(
        e.read("@projects/app/main.rs").unwrap(),
        "fn main() { () }\n"
    );

    // Les chemins rendus portent le préfixe : le modèle peut les redonner tels quels.
    assert_eq!(e.names("@projects"), vec!["@projects/app/"]);
    assert_eq!(
        e.names("@projects/app"),
        vec!["@projects/app/main.rs (17 bytes)"]
    );
    let (ok, hits) = e.tool(
        "search_files",
        json!({"pattern": "main", "path": "@projects"}),
    );
    assert!(
        ok && hits.starts_with("@projects/app/main.rs\n1:"),
        "{hits}"
    );
    // Ni chemin réel dans les réponses.
    let real = e.tmp.path().to_str().unwrap();
    assert!(!hits.contains(real));
}

#[test]
fn r_errors_never_name_a_host_path() {
    let e = Env::new();
    let real = e.tmp.path().to_str().unwrap().to_string();
    for (tool, args) in [
        ("read_file", json!({"path": "@projects/missing"})),
        ("list_dir", json!({"path": "@projects/missing"})),
        ("read_file", json!({"path": "@projects/../outside/secret"})),
        ("write_file", json!({"path": "@docs/x", "content": "1"})),
        ("read_file", json!({"path": "@projects/.env"})),
    ] {
        let (ok, text) = e.tool(tool, args);
        assert!(!ok);
        assert!(!text.contains(&real), "{text}");
        assert!(!text.contains("TOP SECRET"));
    }
}

// ------------------------------------------------------------ ro

#[test]
fn r_a_ro_root_refuses_every_write_and_leaves_nothing() {
    let e = Env::new();
    put(&e.dir("docs"), "readme.md", "hello\n");
    assert_eq!(e.read("@docs/readme.md").unwrap(), "hello\n");
    assert!(matches!(
        e.write("@docs/readme.md", "x"),
        Err(FsError::ReadOnly)
    ));
    assert!(matches!(
        e.write("@docs/new/deep/f.txt", "x"),
        Err(FsError::ReadOnly)
    ));
    assert!(matches!(
        e.patch("@docs/readme.md", "hello", "bye"),
        Err(FsError::ReadOnly)
    ));
    assert_eq!(
        fs::read_to_string(e.dir("docs/readme.md")).unwrap(),
        "hello\n"
    );
    let names: Vec<_> = fs::read_dir(e.dir("docs"))
        .unwrap()
        .map(|x| x.unwrap().file_name())
        .collect();
    assert_eq!(names.len(), 1, "{names:?}");
    let (ok, text) = e.tool("write_file", json!({"path": "@docs/a", "content": "1"}));
    assert!(!ok && text.contains("read-only"), "{text}");
}

#[test]
fn r_a_ro_root_not_mounted_read_only_refuses_commands_but_a_rw_root_does_not() {
    let e = Env::new();
    // The test directory is a plain writable mount: the daemon sees the `ro` root is not enforced
    // by the OS, so a command (which could write) is refused there.
    assert!(matches!(
        e.root.cwd_dir("s1", Some("@docs")),
        Err(FsError::RootNotEnforced)
    ));
    assert!(matches!(
        e.root.cwd_dir("s1", Some("@docs/sub")),
        Err(FsError::RootNotEnforced)
    ));
    let infos = e.root.host_infos();
    assert!(infos.iter().all(|i| !i.os_readonly));
    assert!(e
        .warnings
        .iter()
        .any(|w| w.contains("`docs`") && w.contains("writable")));
    let real = e.tmp.path().to_str().unwrap();
    assert!(
        e.warnings.iter().all(|w| !w.contains(real)),
        "{:?}",
        e.warnings
    );
    assert!(e.root.cwd_dir("s1", Some("@projects")).is_ok());
}

// ------------------------------------------------------------ cwd

fn fd_path(fd: &std::os::fd::OwnedFd) -> PathBuf {
    use std::os::fd::AsRawFd;
    fs::read_link(format!("/proc/self/fd/{}", fd.as_raw_fd())).unwrap()
}

#[test]
fn r_cwd_dir_is_confined_like_a_path() {
    let e = Env::new();
    fs::create_dir_all(e.dir("projects/sub/deep")).unwrap();
    let canon = fs::canonicalize(e.dir("projects")).unwrap();
    assert_eq!(
        fd_path(&e.root.cwd_dir("s1", Some("@projects")).unwrap()),
        canon
    );
    assert_eq!(
        fd_path(&e.root.cwd_dir("s1", Some("@projects/sub/deep")).unwrap()),
        canon.join("sub/deep")
    );
    assert_eq!(
        fd_path(&e.root.cwd_dir("s1", None).unwrap()),
        fs::canonicalize(e.dir("ws/s1")).unwrap()
    );
    assert_eq!(
        fd_path(&e.root.cwd_dir("s1", Some("@workspace")).unwrap()),
        fs::canonicalize(e.dir("ws/s1")).unwrap()
    );
    for bad in [
        "@projects/..",
        "@projects/sub/../..",
        "@projects//etc",
        "@projects/.ssh",
        "@projects/.git/config",
    ] {
        let r = e.root.cwd_dir("s1", Some(bad));
        assert!(
            matches!(
                r,
                Err(FsError::Escape) | Err(FsError::Sensitive) | Err(FsError::NotFound)
            ),
            "{bad}: {:?}",
            r.map(|_| ())
        );
    }
    assert!(matches!(
        e.root.cwd_dir("s1", Some("@projects/nope")),
        Err(FsError::NotFound)
    ));
    // Un nom inconnu n'ouvre rien d'autre : pas de repli silencieux vers l'espace de travail.
    assert!(matches!(
        e.root.cwd_dir("s1", Some("@nothere")),
        Err(FsError::NotFound)
    ));
    symlink(e.dir("outside"), e.dir("projects/out")).unwrap();
    assert!(e.root.cwd_dir("s1", Some("@projects/out")).is_err());
}

// ------------------------------------------------------------ évasions

#[test]
fn u_escapes_are_refused_whatever_the_spelling() {
    // upstream : test_stream_refuses_a_clip_outside_the_sessions_workspace
    // (`/workspace/../outside/secret.mp4`), test_read_text_refuses_a_file_outside_the_workspace,
    // test_fs_read_text_decode_fallback_stays_in_the_named_folder, test_resolve_path.
    let e = Env::new();
    for p in [
        "@projects/../outside/secret",
        "@projects/a/../../outside/secret",
        "@projects//outside/secret",
        "@projects/..",
        "@docs/../outside/secret",
    ] {
        assert!(matches!(e.read(p), Err(FsError::Escape)), "{p}");
        assert!(e.write(p, "EVIL").is_err(), "{p}");
    }
    // `..%2f` n'est pas décodé : c'est un nom de fichier littéral, introuvable.
    assert!(matches!(
        e.read("@projects/..%2foutside/secret"),
        Err(FsError::NotFound)
    ));
    assert_eq!(fs::read(e.dir("outside/secret")).unwrap(), b"TOP SECRET");
    assert_eq!(fs::read_dir(e.dir("outside")).unwrap().count(), 1);
    // Un chemin absolu n'est jamais un chemin de racine.
    let abs = format!("@projects/{}", e.dir("outside/secret").display());
    assert!(matches!(e.read(&abs), Err(FsError::Escape)));
}

#[test]
fn u_links_are_never_followed_in_or_out() {
    // upstream : test_fs_write_text_refuses_sensitive_files_through_symlinks,
    // test_managed_writes_refuse_a_credential_name_mid_link_chain,
    // test_managed_writes_refuse_a_credential_dir_behind_a_symlinked_parent,
    // test_symlinked_credential_dir_and_file_stay_hidden.
    let e = Env::new();
    let base = e.dir("projects");
    put(&base, "real/inner.txt", "INNER");
    symlink(e.dir("outside/secret"), base.join("out_file")).unwrap();
    symlink(e.dir("outside"), base.join("out_dir")).unwrap();
    symlink("real/inner.txt", base.join("in_file")).unwrap();
    symlink("real", base.join("in_dir")).unwrap();
    // Une chaîne de liens, quelle qu'en soit la longueur (upstream : bornée à 40 sauts).
    symlink("in_file", base.join("hop0")).unwrap();
    for i in 1..45 {
        symlink(format!("hop{}", i - 1), base.join(format!("hop{i}"))).unwrap();
    }
    for p in [
        "out_file",
        "out_dir/secret",
        "in_file",
        "in_dir/inner.txt",
        "hop0",
        "hop44",
    ] {
        let path = format!("@projects/{p}");
        assert!(e.read(&path).is_err(), "{p}");
        assert!(e.write(&path, "EVIL").is_err(), "{p}");
        assert!(e.patch(&path, "INNER", "EVIL").is_err(), "{p}");
    }
    assert_eq!(fs::read(e.dir("outside/secret")).unwrap(), b"TOP SECRET");
    assert_eq!(
        fs::read_to_string(base.join("real/inner.txt")).unwrap(),
        "INNER"
    );
    assert!(fs::symlink_metadata(base.join("in_file"))
        .unwrap()
        .is_symlink());
    // Listés comme liens, jamais suivis ; la recherche ne les lit pas.
    let listing = e.names("@projects").join("\n");
    assert!(listing.contains("@projects/out_dir (symlink)"), "{listing}");
    let (_, hits) = e.tool(
        "search_files",
        json!({"pattern": "SECRET", "path": "@projects"}),
    );
    assert!(!hits.contains("TOP SECRET"), "{hits}");
    let (ok, _) = e.tool("list_dir", json!({"path": "@projects/out_dir"}));
    assert!(!ok);
}

#[test]
fn u_a_link_named_like_a_credential_store_is_judged_by_its_name_and_never_followed() {
    // upstream : test_symlinked_credential_dir_and_file_stay_hidden (`.ssh -> keys`, `.netrc ->
    // dotfiles/netrc`). ÉCART : ici on ne suit aucun lien, donc `keys/id_rsa` est refusé par son
    // NOM, `.ssh` par le sien ; `dotfiles/netrc` (nom ordinaire) reste lisible : un fichier qui
    // n'a pas de nom sensible n'est pas reconnu par son rôle (résiduel documenté).
    let e = Env::new();
    let base = e.dir("projects");
    put(&base, "keys/id_rsa", "secret");
    put(&base, "dotfiles/netrc", "secret");
    put(&base, "notes.txt", "safe");
    symlink("keys", base.join(".ssh")).unwrap();
    symlink("dotfiles/netrc", base.join(".netrc")).unwrap();
    symlink(".ssh", base.join("alias")).unwrap();
    let names = e.names("@projects");
    assert!(
        names.contains(&"@projects/notes.txt (4 bytes)".to_string()),
        "{names:?}"
    );
    assert!(
        !names
            .iter()
            .any(|n| n.contains(".ssh") || n.contains(".netrc")),
        "{names:?}"
    );
    for p in [".ssh/id_rsa", "keys/id_rsa", ".netrc", "alias/id_rsa"] {
        assert!(e.read(&format!("@projects/{p}")).is_err(), "{p}");
    }
    assert!(e.read("@projects/dotfiles/netrc").is_ok());
}

#[test]
fn r_hard_links_and_special_files_are_refused() {
    let e = Env::new();
    let base = e.dir("projects");
    put(&base, "plain.txt", "data");
    fs::hard_link(base.join("plain.txt"), base.join("twin.txt")).unwrap();
    assert!(matches!(
        e.read("@projects/twin.txt"),
        Err(FsError::HardLinked)
    ));
    assert!(matches!(
        e.write("@projects/twin.txt", "x"),
        Err(FsError::HardLinked)
    ));
    // Un `.env` lié en dur sous un nom ordinaire : refusé par le nombre de liens.
    put(&base, ".env", "A=1");
    fs::hard_link(base.join(".env"), base.join("innocent.txt")).unwrap();
    assert!(matches!(
        e.read("@projects/innocent.txt"),
        Err(FsError::HardLinked)
    ));
    assert!(is_sensitive(&e.read("@projects/.env")));
    // upstream : test_read_file_tool_on_fifo_errors_instead_of_blocking.
    rustix::fs::mknodat(
        rustix::fs::CWD,
        base.join("pipe"),
        rustix::fs::FileType::Fifo,
        rustix::fs::Mode::from_raw_mode(0o600),
        0,
    )
    .unwrap();
    assert!(matches!(
        e.read("@projects/pipe"),
        Err(FsError::SpecialFile)
    ));
    assert!(e.write("@projects/pipe", "x").is_err());
}

#[test]
fn u_a_dangling_link_does_not_break_the_listing() {
    // upstream : test_dangling_symlink_does_not_break_directory_listing,
    // test_directory_listing_shows_broken_symlink_placeholder.
    let e = Env::new();
    let base = e.dir("projects");
    put(&base, "a.txt", "a");
    symlink("nowhere", base.join("broken")).unwrap();
    let names = e.names("@projects");
    assert_eq!(
        names,
        vec!["@projects/a.txt (1 bytes)", "@projects/broken (symlink)"]
    );
    assert!(e.read("@projects/broken").is_err());
}

// ------------------------------------------------------------ fichiers sensibles

#[test]
fn u_every_ported_sensitive_case_is_refused_for_every_tool() {
    // upstream : test_home_credential_stores_hidden_and_unreadable, test_sensitive_env_files_
    // hidden_from_listing, test_fs_readers_reject_sensitive_paths, test_write_text_refuses_the_
    // files_read_text_refuses (+ .ENV), test_fs_write_text_refuses_sensitive_files.
    let e = Env::new();
    assert!(!host_roots_cases::PORTED.is_empty());
    for (origin, rel) in host_roots_cases::PORTED {
        let existing = format!("existing/{rel}");
        let seeded = put(&e.dir("projects"), &existing, "SECRET=1");
        let at = |r: &str| format!("@projects/{r}");
        let r = e.read(&at(&existing));
        assert!(is_sensitive(&r), "{origin}: {rel}: {r:?}");
        assert!(
            is_sensitive(&e.write(&at(&existing), "EVIL=1")),
            "{origin}: {rel}"
        );
        assert!(
            is_sensitive(&e.patch(&at(&existing), "SECRET", "EVIL")),
            "{origin}: {rel}"
        );
        assert_eq!(
            fs::read_to_string(&seeded).unwrap(),
            "SECRET=1",
            "{origin}: {rel}"
        );
        // Un fichier à créer : refusé et rien n'est créé (pas de dossier, pas de temporaire).
        let created = format!("created/{rel}");
        assert!(
            is_sensitive(&e.write(&at(&created), "EVIL=1")),
            "{origin}: {rel}"
        );
        assert!(!e.dir("projects/created").exists(), "{origin}: {rel}");
        // Absent des listages et des recherches, y compris en profondeur.
        let (ok, listing) = e.tool("list_dir", json!({"path": "@projects", "depth": 8}));
        assert!(ok);
        let last = rel.rsplit('/').next().unwrap().to_lowercase();
        assert!(
            !listing
                .lines()
                .any(|l| l.to_lowercase().contains(&format!("/{last}"))),
            "{origin}: {rel} listed in\n{listing}"
        );
        let (_, hits) = e.tool(
            "search_files",
            json!({"pattern": "SECRET", "path": "@projects"}),
        );
        assert!(!hits.contains("SECRET=1"), "{origin}: {rel}: {hits}");
        fs::remove_dir_all(e.dir("projects/existing")).unwrap();
    }
}

#[test]
fn u_the_gaps_are_only_neo_agent_state_names() {
    // Les cas écartés (auth.json, config.yaml, mcp-tokens/...) sont le layout de NEO_HOME
    // d'upstream : ici l'état du serveur ne peut pas être une racine (tools.roots le refuse) et
    // ses fichiers sont des `*.db`. Un `config.yaml` de projet reste lisible.
    assert_eq!(host_roots_cases::GAPS.len(), 16);
    assert_eq!(host_roots_cases::PORTED.len(), 18);
    let e = Env::new();
    put(&e.dir("projects"), "k8s/config.yaml", "replicas: 2\n");
    assert_eq!(
        e.read("@projects/k8s/config.yaml").unwrap(),
        "replicas: 2\n"
    );
}

#[test]
fn u_credential_dir_trees_are_blocked_on_descent_and_listing() {
    // upstream : test_credential_dir_trees_blocked_on_subdir_descent (mcp-tokens/, pairing/ ->
    // ici .ssh/, .aws/, .config/gh/) ; le dossier lui-même n'est pas listable.
    let e = Env::new();
    let base = e.dir("projects");
    for rel in [
        ".ssh/x",
        ".aws/credentials",
        ".config/gh/hosts.yml",
        "deep/.gnupg/pubring.kbx",
    ] {
        put(&base, rel, "S");
    }
    for dir in [".ssh", ".aws", ".config/gh", "deep/.gnupg"] {
        let (ok, text) = e.tool("list_dir", json!({"path": format!("@projects/{dir}")}));
        assert!(!ok && text.contains("sensitive"), "{dir}: {text}");
        let (ok, _) = e.tool(
            "search_files",
            json!({"pattern": "S", "path": format!("@projects/{dir}")}),
        );
        assert!(!ok, "{dir}");
        assert!(
            is_sensitive(&e.write(&format!("@projects/{dir}/new"), "x")),
            "{dir}"
        );
    }
    let names = e.names("@projects").join("\n");
    assert!(
        !names.contains(".ssh") && !names.contains(".aws"),
        "{names}"
    );
    // `.config` lui-même reste listable, `gh` en est caché.
    assert!(!e.names("@projects/.config").join("\n").contains("gh"));
}

#[test]
fn u_credential_dir_sequence_needs_consecutive_components() {
    // upstream : test_credential_dir_sequence_needs_consecutive_components.
    let e = Env::new();
    put(&e.dir("projects"), "projects/gh/readme.md", "ok");
    assert_eq!(e.read("@projects/projects/gh/readme.md").unwrap(), "ok");
}

#[test]
fn u_names_are_matched_without_regard_to_case_or_dot_dot_spelling() {
    // upstream : `.ENV`, `.NPMRC`, `.Config/GH/hosts.yml`, test_case_variant_of_symlinked_store.
    let e = Env::new();
    put(&e.dir("projects"), "a/id_rsa", "K");
    for p in [
        "@projects/a/ID_RSA",
        "@projects/./a/../a/id_rsa",
        "@projects/x/../.ssh/anything",
        "@projects/.ENV",
        "@projects/./.Env.Local",
        "@projects/.NPMRC",
        "@projects/.Config/GH/hosts.yml",
    ] {
        let r = e.read(p);
        assert!(
            is_sensitive(&r) || matches!(r, Err(FsError::NotFound)) && !p.contains("id_rsa"),
            "{p}: {r:?}"
        );
        assert!(is_sensitive(&e.write(p, "x")), "{p}");
    }
    assert!(is_sensitive(&e.read("@projects/a/id_rsa")));
}

#[test]
fn r_git_config_is_refused_but_the_rest_of_git_is_not() {
    let e = Env::new();
    put(
        &e.dir("projects"),
        ".git/config",
        "[remote \"o\"]\n\turl = https://user:tok@h/r\n",
    );
    put(&e.dir("projects"), ".git/HEAD", "ref: refs/heads/main\n");
    assert!(is_sensitive(&e.read("@projects/.git/config")));
    assert!(is_sensitive(&e.write("@projects/.git/config", "x")));
    assert_eq!(
        e.read("@projects/.git/HEAD").unwrap(),
        "ref: refs/heads/main\n"
    );
    let (_, hits) = e.tool(
        "search_files",
        json!({"pattern": "tok", "path": "@projects"}),
    );
    assert!(!hits.contains("tok@"), "{hits}");
}

#[test]
fn r_databases_keys_and_tokens_are_refused_by_extension() {
    let e = Env::new();
    for p in [
        "state.db",
        "x/neo.db",
        "app.sqlite",
        "tls/server.pem",
        "tls/server.key",
        "k.p12",
        "x.db-wal",
    ] {
        put(&e.dir("projects"), p, "BIN");
        assert!(is_sensitive(&e.read(&format!("@projects/{p}"))), "{p}");
    }
    let (ok, text) = e.tool("read_file", json!({"path": "@projects/state.db"}));
    assert!(
        !ok && !text.contains("BIN") && !text.contains("state.db"),
        "{text}"
    );
}

// ------------------------------------------------------------ écriture

#[test]
fn u_atomic_write_replaces_the_entry_and_leaves_no_temp() {
    // upstream : TestAtomicWrite (test_overwrite_changes_inode, test_no_temp_file_leaked_on_success),
    // test_atomic_write_failure_preserves_original.
    let e = Env::new();
    let p = put(&e.dir("projects"), "f.txt", "old");
    let before = fs::metadata(&p).unwrap().ino();
    e.write("@projects/f.txt", "new").unwrap();
    assert_eq!(fs::read_to_string(&p).unwrap(), "new");
    assert_ne!(fs::metadata(&p).unwrap().ino(), before);
    let names: Vec<_> = fs::read_dir(e.dir("projects"))
        .unwrap()
        .map(|x| x.unwrap().file_name())
        .collect();
    assert_eq!(names.len(), 1, "{names:?}");
}

#[test]
fn u_a_write_keeps_the_mode_of_the_file_it_replaces() {
    // upstream : test_write_text_keeps_the_file_mode. Nouveau fichier 0660, nouveau dossier 0770.
    let e = Env::new();
    let p = put(&e.dir("projects"), "run.sh", "#!/bin/sh\n");
    fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    e.write("@projects/run.sh", "#!/bin/sh\necho\n").unwrap();
    assert_eq!(
        fs::metadata(&p).unwrap().permissions().mode() & 0o777,
        0o755
    );
    e.write("@projects/new/dir/f.txt", "x").unwrap();
    let mode = |q: &str| fs::metadata(e.dir(q)).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode("projects/new/dir/f.txt"), 0o660);
    assert_eq!(mode("projects/new/dir"), 0o770);
    assert_eq!(mode("projects/new"), 0o770);
}

#[test]
fn r_writes_to_a_root_are_budgeted_not_measured() {
    // Le budget (octets écrits par heure et par racine) remplace le quota mesuré de l'espace de
    // travail : on ne parcourt pas un dossier de l'hôte qui n'est pas celui du démon.
    let e = Env::with_limit(100);
    e.write("@projects/a", &"x".repeat(60)).unwrap();
    assert!(matches!(
        e.write("@projects/b", &"x".repeat(60)),
        Err(FsError::RootBudget)
    ));
    assert!(!e.dir("projects/b").exists());
    e.write("@projects/c", &"x".repeat(40)).unwrap();
    // Le budget est par racine ; l'espace de travail garde son quota propre.
    assert!(e.write("@workspace/big", &"x".repeat(5000)).is_ok());
}

#[test]
fn r_large_files_are_read_in_pages_on_a_root() {
    // upstream : test_fs_read_data_url_rejects_over_cap / test_file_read_guards (troncature).
    let e = Env::new();
    let rows: String = (0..30_000).map(|i| format!("row {i}\n")).collect();
    assert!(rows.len() > READ_MAX / 4);
    put(&e.dir("projects"), "big.txt", &rows);
    let (ok, text) = e.tool("read_file", json!({"path": "@projects/big.txt"}));
    assert!(
        ok && text.contains("continue with offset="),
        "{}",
        &text[text.len() - 80..]
    );
}

// ------------------------------------------------------------ ouverture de la liste

#[test]
fn r_open_skips_unserviceable_roots_and_logs_names_only() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    fs::create_dir_all(tmp.path().join("good")).unwrap();
    fs::create_dir_all(&ws).unwrap();
    fs::create_dir_all(ws.join("inner")).unwrap();
    symlink("/etc", tmp.path().join("to_etc")).unwrap();
    fs::write(tmp.path().join("a_file"), "x").unwrap();
    let specs = [
        spec("good", &tmp.path().join("good"), RootMode::Rw),
        spec("missing", &tmp.path().join("missing"), RootMode::Rw),
        spec("toetc", &tmp.path().join("to_etc"), RootMode::Ro),
        spec("afile", &tmp.path().join("a_file"), RootMode::Ro),
        spec("inws", &ws.join("inner"), RootMode::Rw),
    ];
    let (host, warnings) = HostRoots::open(&specs, MIB, Some(&ws));
    let names: Vec<_> = host.infos().into_iter().map(|i| i.name).collect();
    assert_eq!(names, vec!["good"]);
    assert_eq!(warnings.len(), 4, "{warnings:?}");
    let real = tmp.path().to_str().unwrap();
    assert!(
        warnings
            .iter()
            .all(|w| !w.contains(real) && !w.contains("/etc")),
        "{warnings:?}"
    );
}

#[test]
fn r_an_invalid_list_serves_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir_all(tmp.path().join("a/b")).unwrap();
    let specs = [
        spec("a", &tmp.path().join("a"), RootMode::Rw),
        spec("b", &tmp.path().join("a/b"), RootMode::Rw),
    ];
    let (host, warnings) = HostRoots::open(&specs, MIB, None);
    assert!(host.infos().is_empty());
    assert!(warnings[0].contains("nested"), "{warnings:?}");
}

#[test]
fn r_the_roots_file_must_be_trusted() {
    use neo_tools::daemon::load_roots;
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("tools-roots");
    let me = rustix::process::geteuid().as_raw();
    // Absent : aucune racine, pas une erreur (liste vide = comportement inchangé).
    assert!(load_roots(Some(&file), &[], me).unwrap().is_empty());
    fs::write(&file, "# c\nprojects:ro:/srv/projects\n").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    let r = load_roots(Some(&file), &["scratch:rw:/srv/scratch".to_string()], me).unwrap();
    assert_eq!(r.len(), 2);
    // Inscriptible par le groupe ou les autres : refusé en entier.
    for mode in [0o664, 0o646, 0o666] {
        fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
        assert!(load_roots(Some(&file), &[], me).is_err(), "{mode:o}");
    }
    // Autre propriétaire que celui de confiance : refusé.
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(load_roots(Some(&file), &[], me.wrapping_add(1)).is_err());
    // Lien symbolique : refusé.
    let link = tmp.path().join("link");
    symlink(&file, &link).unwrap();
    assert!(load_roots(Some(&link), &[], me).is_err());
    // Doublon entre le fichier et un argument, ligne invalide : refusés.
    assert!(load_roots(Some(&file), &["projects:rw:/srv/other".to_string()], me).is_err());
    assert!(load_roots(None, &["nope".to_string()], me).is_err());
}
