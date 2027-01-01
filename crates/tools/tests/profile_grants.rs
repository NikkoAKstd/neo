//! Droits par profil, côté outils : ce que le serveur envoie par appel (`hroots`, `net`)
//! et ce que le démon en fait. Le démon applique le PLUS STRICT de ce qu'il reçoit et de sa propre
//! liste ; une valeur du modèle n'est jamais gardée ; une valeur mal formée est un refus.
#![cfg(target_os = "linux")]

use std::fs;
use std::path::Path;
use std::sync::Arc;

use neo_core::netpolicy::{NetMode, NetSettings};
use neo_core::profile_policy::RootGrant;
use neo_core::roots::{RootMode, RootSpec};
use neo_core::Tool;
use neo_tools::client::{ClientCaps, ToolClient};
use neo_tools::daemon::files::{run_file_tool_in, take_grants};
use neo_tools::daemon::workspace::{FsError, HostRoots, Stop, WorkspaceRoot};
use neo_tools::proxy::{ProxyTool, RootsView};
use serde_json::{json, Value};
use tempfile::TempDir;

const MIB: u64 = 1024 * 1024;

fn spec(name: &str, path: &Path, mode: RootMode) -> RootSpec {
    RootSpec {
        name: name.into(),
        path: path.to_str().unwrap().into(),
        mode,
    }
}

struct Env {
    _tmp: TempDir,
    root: WorkspaceRoot,
}

impl Env {
    /// `projects` (rw) et `docs` (ro) servis par le démon.
    fn new() -> Env {
        let tmp = tempfile::tempdir().unwrap();
        for d in ["projects", "docs"] {
            fs::create_dir(tmp.path().join(d)).unwrap();
            fs::write(tmp.path().join(d).join("note.txt"), format!("in {d}")).unwrap();
        }
        let ws = tmp.path().join("ws");
        let specs = [
            spec("projects", &tmp.path().join("projects"), RootMode::Rw),
            spec("docs", &tmp.path().join("docs"), RootMode::Ro),
        ];
        let (host, _) = HostRoots::open(&specs, 200 * MIB, Some(&ws));
        let root = WorkspaceRoot::open(&ws, 200 * MIB)
            .unwrap()
            .with_host_roots(host);
        Env { _tmp: tmp, root }
    }

    fn tool(&self, name: &str, args: Value, grants: Option<&[RootGrant]>) -> (bool, String) {
        let o = run_file_tool_in(
            &self.root,
            "s1",
            name,
            args,
            64 * 1024,
            &Stop::none(),
            grants,
        );
        (o.ok, o.content)
    }
}

fn grant(name: &str, mode: RootMode) -> RootGrant {
    RootGrant {
        name: name.into(),
        mode,
    }
}

#[test]
fn without_grants_the_daemon_list_applies_as_before() {
    let e = Env::new();
    let (ok, t) = e.tool("read_file", json!({"path": "@projects/note.txt"}), None);
    assert!(ok && t == "1|in projects\n", "{t}");
    let (ok, t) = e.tool("read_file", json!({"path": "@docs/note.txt"}), None);
    assert!(ok && t == "1|in docs\n", "{t}");
    let (ok, _) = e.tool(
        "write_file",
        json!({"path": "@projects/new.txt", "content": "x"}),
        None,
    );
    assert!(ok);
}

#[test]
fn only_granted_roots_are_reachable() {
    let e = Env::new();
    let only_docs = [grant("docs", RootMode::Ro)];
    let (ok, t) = e.tool(
        "read_file",
        json!({"path": "@docs/note.txt"}),
        Some(&only_docs),
    );
    assert!(ok && t == "1|in docs\n", "{t}");
    // Une racine servie mais non accordée : refusée, même message qu'un chemin absent.
    for tool in [
        "read_file",
        "list_dir",
        "search_files",
        "write_file",
        "patch_file",
    ] {
        let args = match tool {
            "read_file" => json!({"path": "@projects/note.txt"}),
            "list_dir" => json!({"path": "@projects"}),
            "search_files" => json!({"pattern": "in", "path": "@projects"}),
            "write_file" => json!({"path": "@projects/x.txt", "content": "x"}),
            _ => json!({"path": "@projects/note.txt", "old_string": "in", "new_string": "out"}),
        };
        let (ok, t) = e.tool(tool, args, Some(&only_docs));
        assert!(!ok, "{tool}: {t}");
        assert_eq!(t, FsError::NotFound.to_string(), "{tool}");
    }
    // Rien n'a été écrit dans la racine non accordée.
    assert!(!Path::new(&e._tmp.path().join("projects/x.txt")).exists());
    assert_eq!(
        fs::read_to_string(e._tmp.path().join("projects/note.txt")).unwrap(),
        "in projects"
    );
}

#[test]
fn an_empty_grant_list_means_no_root_at_all() {
    let e = Env::new();
    for p in ["@projects/note.txt", "@docs/note.txt"] {
        let (ok, t) = e.tool("read_file", json!({"path": p}), Some(&[]));
        assert!(!ok && t == FsError::NotFound.to_string(), "{p}: {t}");
    }
    // L'espace de travail reste utilisable.
    let (ok, _) = e.tool(
        "write_file",
        json!({"path": "mine.txt", "content": "hi"}),
        Some(&[]),
    );
    assert!(ok);
    let (ok, t) = e.tool(
        "read_file",
        json!({"path": "@workspace/mine.txt"}),
        Some(&[]),
    );
    assert!(ok && t == "1|hi\n", "{t}");
}

#[test]
fn the_stricter_mode_wins_in_both_directions() {
    let e = Env::new();
    // Le démon dit rw, l'appel dit ro : écriture refusée.
    let ro = [grant("projects", RootMode::Ro)];
    let (ok, t) = e.tool(
        "write_file",
        json!({"path": "@projects/new.txt", "content": "x"}),
        Some(&ro),
    );
    assert!(!ok, "{t}");
    assert_eq!(t, FsError::ReadOnly.to_string());
    let (ok, _) = e.tool(
        "read_file",
        json!({"path": "@projects/note.txt"}),
        Some(&ro),
    );
    assert!(ok);
    // Le démon dit ro, l'appel dit rw : le serveur ne peut pas ouvrir ce que le démon ferme.
    let rw = [grant("docs", RootMode::Rw)];
    let (ok, t) = e.tool(
        "write_file",
        json!({"path": "@docs/new.txt", "content": "x"}),
        Some(&rw),
    );
    assert!(!ok && t == FsError::ReadOnly.to_string(), "{t}");
    assert!(!e._tmp.path().join("docs/new.txt").exists());
}

#[test]
fn a_grant_for_a_root_the_daemon_does_not_serve_adds_nothing() {
    let e = Env::new();
    let extra = [grant("secret", RootMode::Rw), grant("docs", RootMode::Ro)];
    // `@secret/...` reste un chemin d'espace de travail (comme une racine inconnue).
    let (ok, _) = e.tool(
        "write_file",
        json!({"path": "@secret/a.txt", "content": "x"}),
        Some(&extra),
    );
    assert!(ok);
    assert!(!e._tmp.path().join("secret").exists());
}

#[test]
fn grants_are_taken_out_of_the_arguments_and_bad_ones_refuse_the_call() {
    let mut a = json!({"path": "a", "hroots": [{"name": "docs", "mode": "ro"}]});
    let g = take_grants(&mut a).unwrap().unwrap();
    assert_eq!(g, vec![grant("docs", RootMode::Ro)]);
    assert!(a.get("hroots").is_none());
    let mut a = json!({"path": "a"});
    assert_eq!(take_grants(&mut a).unwrap(), None);
    let mut a = json!({"path": "a", "hroots": null});
    assert_eq!(take_grants(&mut a).unwrap(), None);
    // Mal formé : une erreur (l'appel est refusé), jamais « aucune restriction ».
    for bad in [
        json!("docs"),
        json!({"docs": "ro"}),
        json!([{"name": "docs", "mode": "RW"}]),
        json!([{"name": "docs", "mode": "rw", "extra": 1}]),
        json!([1]),
        json!(true),
    ] {
        let mut a = json!({"path": "a", "hroots": bad});
        assert!(take_grants(&mut a).is_err(), "{bad}");
    }
}

#[test]
fn a_command_folder_follows_the_grants() {
    let e = Env::new();
    let none: [RootGrant; 0] = [];
    // Non accordée : refusée.
    assert!(matches!(
        e.root.check_cwd_grants(Some("@projects"), Some(&none)),
        Err(FsError::NotFound)
    ));
    assert!(e
        .root
        .check_cwd_grants(Some("@projects/sub"), Some(&[grant("docs", RootMode::Ro)]))
        .is_err());
    // Accordée, ou non restreinte, ou l'espace de travail : permise ici (le reste est dans cwd_dir).
    assert!(e
        .root
        .check_cwd_grants(Some("@projects"), Some(&[grant("projects", RootMode::Rw)]))
        .is_ok());
    assert!(e.root.check_cwd_grants(Some("@projects"), None).is_ok());
    assert!(e.root.check_cwd_grants(None, Some(&none)).is_ok());
    assert!(e
        .root
        .check_cwd_grants(Some("@workspace/x"), Some(&none))
        .is_ok());
    assert!(e
        .root
        .check_cwd_grants(Some("plain/dir"), Some(&none))
        .is_ok());
    // `ro` accordé sur une racine `rw` du démon : le montage doit être en lecture seule (les
    // dossiers de ce test ne le sont pas), sinon une commande pourrait écrire.
    assert!(matches!(
        e.root
            .check_cwd_grants(Some("@projects"), Some(&[grant("projects", RootMode::Ro)])),
        Err(FsError::RootNotEnforced)
    ));
}

// ----- côté serveur : ce que `ProxyTool` envoie -----

struct View {
    net: Option<NetSettings>,
    grants: Option<Vec<RootGrant>>,
}

impl RootsView for View {
    fn has_roots(&self) -> bool {
        true
    }
    fn root_cwd(&self, _session: &str) -> Option<String> {
        None
    }
    fn net_for(&self, _session: &str) -> Option<NetSettings> {
        self.net.clone()
    }
    fn grants_for(&self, _session: &str) -> Option<Vec<RootGrant>> {
        self.grants.clone()
    }
}

fn client() -> Arc<ToolClient> {
    Arc::new(ToolClient::connect(
        "/nonexistent/neo-test.sock",
        ClientCaps::default(),
    ))
}

fn tool(name: &str, view: View, net: NetSettings) -> ProxyTool {
    neo_tools::proxy::proxy_tools_with_roots(client(), 30, Some(Arc::new(view)))
        .into_iter()
        .find(|t| t.name() == name)
        .unwrap()
        .with_net(net)
}

#[tokio::test]
async fn the_server_sets_hroots_and_drops_the_models_value() {
    let g = vec![grant("docs", RootMode::Ro)];
    for name in [
        "read_file",
        "list_dir",
        "search_files",
        "write_file",
        "patch_file",
        "shell_exec",
    ] {
        let t = tool(
            name,
            View {
                net: None,
                grants: Some(g.clone()),
            },
            NetSettings::default(),
        );
        // Ce que le modèle a écrit sous ce nom est remplacé par la décision du serveur.
        let out = t.prepare_args(
            "s",
            json!({"hroots": [{"name": "everything", "mode": "rw"}]}),
        );
        assert_eq!(
            out["hroots"],
            json!([{"name": "docs", "mode": "ro"}]),
            "{name}"
        );
        // Sans restriction du serveur : retiré (le démon applique sa liste).
        let t = tool(
            name,
            View {
                net: None,
                grants: None,
            },
            NetSettings::default(),
        );
        let out = t.prepare_args("s", json!({"hroots": []}));
        assert!(out.get("hroots").is_none(), "{name}: {out}");
    }
    // web_fetch n'a pas de dossier.
    let t = tool(
        "web_fetch",
        View {
            net: None,
            grants: Some(g),
        },
        NetSettings::default(),
    );
    assert!(t
        .prepare_args("s", json!({"url": "u"}))
        .get("hroots")
        .is_none());
}

#[tokio::test]
async fn the_session_network_replaces_the_tool_network_and_the_daemon_keeps_its_ceiling() {
    // Superposition : le réseau de la session (celui de son profil, plus ouvert ou plus fermé que
    // celui de l'outil) REMPLACE celui de l'outil. Le plafond du démon (`daemon::net`) s'applique
    // ensuite à ce qui lui est envoyé : il n'est pas dans la portée de ce test.
    let list = |h: &str| NetSettings {
        mode: NetMode::Allowlist,
        allow: vec![h.into()],
        ..Default::default()
    };
    let deny = NetSettings {
        mode: NetMode::Deny,
        allow: vec![],
        ..Default::default()
    };
    // outil open + session deny -> deny
    let t = tool(
        "shell_exec",
        View {
            net: Some(deny.clone()),
            grants: None,
        },
        NetSettings::default(),
    );
    assert_eq!(
        t.prepare_args("s", json!({"command": "ls"}))["net"]["mode"],
        "deny"
    );
    // outil deny + session open -> open (aucun `net` : le démon lit « pas de demande » et applique
    // son propre plafond)
    let t = tool(
        "shell_exec",
        View {
            net: Some(NetSettings::default()),
            grants: None,
        },
        deny.clone(),
    );
    assert!(
        t.prepare_args("s", json!({"command": "ls", "net": {"mode": "deny"}}))
            .get("net")
            .is_none(),
        "la valeur du modèle est écartée, la session est ouverte"
    );
    // outil allowlist(a) + session allowlist(b) -> allowlist(b) : la liste du profil remplace
    let t = tool(
        "shell_exec",
        View {
            net: Some(list("b.org")),
            grants: None,
        },
        list("a.org"),
    );
    let out = t.prepare_args("s", json!({"command": "ls"}));
    assert_eq!(out["net"]["mode"], "allowlist");
    assert_eq!(out["net"]["allow"], json!(["b.org"]));
    // outil allowlist(a) + session open -> open
    let t = tool(
        "shell_exec",
        View {
            net: Some(NetSettings::default()),
            grants: None,
        },
        list("a.org"),
    );
    assert!(t
        .prepare_args("s", json!({"command": "ls", "net": {"mode": "open"}}))
        .get("net")
        .is_none());
    // Sans politique de session : l'outil seul comme sans politique.
    let t = tool(
        "shell_exec",
        View {
            net: None,
            grants: None,
        },
        list("a.org"),
    );
    let out = t.prepare_args("s", json!({"command": "ls", "net": {"mode": "open"}}));
    assert_eq!(out["net"]["mode"], "allowlist");
    assert_eq!(out["net"]["allow"], json!(["a.org"]));
}
