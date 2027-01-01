//! Droits par profil : surcharge de politique dans le `config.yaml` d'un profil, héritage
//! du global et règle « plus strict seulement ».
//!
//! Cas upstream portés : héritage
//! (`test_fresh_profile_inherits_*`, `test_profile_inherit_offline`), clone
//! (`test_clone_config_copies_files`, `test_clone_from_named_profile`), nom invalide
//! (`test_invalid_names_rejected`, `test_traversal_and_invalid_names_rejected`), profil inconnu
//! (`test_web_unknown_profile_404`, `test_missing_named_profile_still_raises`), profil supprimé
//! (`test_deleted_profile_tombstone`), écriture qui garde les autres champs
//! (`test_failed_write_does_not_silently_drop_unspecified_fields`), configuration illisible qui ne
//! casse pas la liste (`test_standalone_malformed_config_does_not_break_roster`), isolation entre
//! profils (`test_profile_isolation_runtime`).

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use neo_core::approval::PackagesMode;
use neo_core::netpolicy::NetMode;
use neo_core::roots::RootMode;
use neo_core::{ApprovalMode, CronMode};
use neo_store::config::{Config, CONFIG_FILE};
use neo_store::config_edit::{apply, EditOp};
use neo_store::profile_policy::{ProfileApprovals, ProfilePolicyDoc, ProfileTools};
use neo_store::profiles::{NewProfile, ProfileRegistry};
use serde_json::json;
use tempfile::TempDir;

/// Racines du global : `docs` en `rw`, `data` en `ro`.
const ROOTS: &str = "  roots:\n    - {name: docs, path: /srv/docs, mode: rw}\n    - {name: data, path: /srv/data, mode: ro}\n";

fn home(yaml: &str) -> TempDir {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join(CONFIG_FILE);
    fs::write(&p, yaml).unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
    d
}

fn cfg(d: &TempDir) -> Config {
    Config::load(d.path()).unwrap()
}

fn new_profile(reg: &ProfileRegistry, name: &str, config_yaml: &str) {
    reg.create(
        NewProfile {
            name: name.into(),
            ..Default::default()
        },
        &[],
    )
    .unwrap();
    fs::write(reg.dir(name).join("config.yaml"), config_yaml).unwrap();
}

/// Une surcharge `yaml` sous le global `global_yaml` : `Ok(effective)` ou le message de refus.
fn resolve(
    global_yaml: &str,
    profile_yaml: &str,
) -> Result<neo_core::profile_policy::EffectivePolicy, String> {
    let d = home(global_yaml);
    let reg = ProfileRegistry::new(d.path());
    new_profile(&reg, "bot", profile_yaml);
    reg.effective_policy("bot", &cfg(&d)).map_err(|e| e.0)
}

fn refused(global_yaml: &str, profile_yaml: &str) -> String {
    match resolve(global_yaml, profile_yaml) {
        Ok(e) => panic!("must be refused, got {e:?} for\n{profile_yaml}"),
        Err(m) => m,
    }
}

// ---------------------------------------------------------------------------------------------
// Héritage et non-régression

#[test]
fn a_profile_without_override_behaves_exactly_as_before() {
    let g = format!(
        "approvals:\n  mode: smart\n  deny: [\"rm *\"]\n  allow: [\"ls\"]\n  cron_mode: deny\ntools:\n{ROOTS}  network: {{mode: allowlist, allow: [\"@pypi\"]}}\n  packages: approve\n"
    );
    let d = home(&g);
    let c = cfg(&d);
    let global = neo_core::profile_policy::EffectivePolicy::global(
        c.approval_policy(),
        c.tools.roots.clone(),
        c.tools.network.clone(),
    );
    for yaml in [
        "",
        "default_model: x\n",
        "description: hello\nunrelated: 1\n",
    ] {
        let reg = ProfileRegistry::new(d.path());
        let name = format!("b{}", yaml.len());
        new_profile(&reg, &name, yaml);
        let e = reg.effective_policy(&name, &c).unwrap();
        assert_eq!(e, global, "{yaml:?}");
        assert!(!e.overridden && !e.roots_restricted && e.grants().is_none());
        assert!(reg.policy_doc(&name).unwrap().is_none());
    }
}

#[test]
fn default_profile_policy_is_the_global_one_even_with_approvals_in_the_root_config() {
    let d = home("approvals:\n  mode: off\n");
    let reg = ProfileRegistry::new(d.path());
    assert!(reg.policy_doc("default").unwrap().is_none());
    let e = reg.effective_policy("default", &cfg(&d)).unwrap();
    assert_eq!(e.approvals.mode, ApprovalMode::Off);
    assert!(!e.overridden);
}

#[test]
fn partial_override_inherits_the_rest() {
    let g = format!(
        "approvals:\n  mode: smart\n  deny: [\"rm *\"]\n  allow: [\"ls\", \"cargo *\"]\ntools:\n{ROOTS}  packages: approve\n"
    );
    let e = resolve(&g, "approvals:\n  mode: manual\n").unwrap();
    assert_eq!(e.approvals.mode, ApprovalMode::Manual);
    // Le reste vient du global.
    assert_eq!(e.approvals.deny, vec!["rm *"]);
    assert_eq!(e.approvals.allow, vec!["ls", "cargo *"]);
    assert_eq!(e.approvals.cron_mode, CronMode::Card);
    assert_eq!(e.approvals.packages, PackagesMode::Approve);
    assert_eq!(e.roots.len(), 2);
    assert!(!e.roots_restricted);
    assert!(e.overridden);
}

// ---------------------------------------------------------------------------------------------
// Mode d'approbation

#[test]
fn mode_follows_the_profile_in_both_directions() {
    // Superposition : le mode du profil remplace celui du global, plus permissif ou plus strict.
    use ApprovalMode::*;
    for global in [Manual, Smart, Off] {
        for wanted in [Manual, Smart, Off] {
            let e = resolve(
                &format!("approvals:\n  mode: {}\n", global.as_str()),
                &format!("approvals:\n  mode: {}\n", wanted.as_str()),
            )
            .unwrap_or_else(|m| panic!("global {global:?} profile {wanted:?}: {m}"));
            assert_eq!(e.approvals.mode, wanted, "global {global:?}");
            assert!(e.overridden);
        }
    }
    // Sans la clé : le mode du global.
    let e = resolve(
        "approvals:\n  mode: smart\n",
        "approvals:\n  cron_mode: deny\n",
    )
    .unwrap();
    assert_eq!(e.approvals.mode, Smart);
}

#[test]
fn a_mode_with_an_unknown_spelling_is_refused() {
    // Casse, alias, espaces, valeurs en chaîne JSON, types inattendus : refusés, jamais devinés
    // (`yes`, `no`, `0`... ne sont pas des modes).
    for bad in [
        "OFF",
        "Off",
        "\"OFF\"",
        "yes",
        "no",
        "false",
        "true",
        "0",
        "1",
        "disabled",
        "none",
        "yolo",
        "auto",
        "\"smart;off\"",
        "[off]",
        "{mode: off}",
        "null-ish",
    ] {
        let m = refused(
            "approvals:\n  mode: manual\n",
            &format!("approvals:\n  mode: {bad}\n"),
        );
        assert!(m.contains("approvals"), "{bad}: {m}");
    }
    // Une chaîne valide entre guillemets est le mode lui-même, même plus ouvert que le global.
    let e = resolve(
        "approvals:\n  mode: manual\n",
        "approvals:\n  mode: \"off\"\n",
    )
    .unwrap();
    assert_eq!(e.approvals.mode, ApprovalMode::Off);
}

#[test]
fn json_string_in_place_of_a_section_is_refused() {
    // L'app envoie du JSON : une chaîne qui CONTIENT du JSON n'est pas la section.
    for yaml in [
        "approvals: '{\"mode\": \"off\"}'\n",
        "tools: '{\"packages\": \"approve\"}'\n",
        "approvals: off\n",
        "approvals: [mode, off]\n",
        "tools: true\n",
        "tools:\n  network: deny\n",
        "tools:\n  network: '{\"mode\":\"open\"}'\n",
        "tools:\n  roots: docs\n",
        "tools:\n  roots: '[{\"name\":\"docs\"}]'\n",
        "tools:\n  packages: true\n",
        "approvals:\n  deny: \"rm *\"\n",
        "approvals:\n  allow: \"ls\"\n",
        "approvals:\n  deny: {a: b}\n",
    ] {
        let m = refused("approvals:\n  mode: manual\n", yaml);
        assert!(m.contains("invalid"), "{yaml}: {m}");
    }
}

#[test]
fn unknown_keys_are_refused_not_ignored() {
    for yaml in [
        "approvals:\n  yolo: true\n",
        "approvals:\n  modes: off\n",
        "approvals:\n  Mode: off\n",
        "tools:\n  socket: /tmp/x\n",
        "tools:\n  enabled: true\n",
        // `tools.credentials` n'est plus une clé inconnue : un profil a ses propres commandes
        // (voir `a_profile_can_declare_its_own_credentials`).
        "tools:\n  allow: {always: [x]}\n",
        "tools:\n  shell: {timeout_s: 1}\n",
        "tools:\n  Roots: []\n",
    ] {
        let m = refused("", yaml);
        assert!(m.contains("invalid"), "{yaml}: {m}");
    }
}

// ---------------------------------------------------------------------------------------------
// credentials : les commandes propres d'un profil (superposition : présentes, elles remplacent)

#[test]
fn a_profile_can_declare_its_own_credentials() {
    let e = resolve("", "tools:\n  credentials: {}\n").unwrap();
    assert_eq!(e.credentials, Some(vec![]), "`{{}}` : aucune commande");
    assert!(e.overridden);
    let yaml = "tools:\n  credentials:\n    deploy:\n      program: gh\n      env: {GH_TOKEN: \"${GITHUB_TOKEN}\"}\n      allow: [[repo, view]]\n";
    let e = resolve("", yaml).unwrap();
    let list = e.credentials.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(
        (list[0].name.as_str(), list[0].program.as_str()),
        ("deploy", "gh")
    );
    // seules des références `${NOM}` figurent dans la politique, jamais une valeur
    assert_eq!(list[0].env["GH_TOKEN"], "${GITHUB_TOKEN}");
    // sans la clé : le profil reprend les commandes du global
    assert_eq!(
        resolve("", "approvals:\n  mode: manual\n")
            .unwrap()
            .credentials,
        None
    );
}

#[test]
fn an_invalid_credentials_declaration_is_refused_like_the_global_one() {
    for yaml in [
        // un interpréteur ne porte jamais de secret
        "tools:\n  credentials:\n    sh:\n      program: bash\n      allow: [[-c]]\n",
        // `allow` vide
        "tools:\n  credentials:\n    gh:\n      program: gh\n      allow: []\n",
        // variable réservée
        "tools:\n  credentials:\n    gh:\n      program: gh\n      env: {PATH: x}\n      allow: [[pr]]\n",
    ] {
        let m = refused("", yaml);
        assert!(m.contains("tools.credentials"), "{yaml}: {m}");
    }
}

// ---------------------------------------------------------------------------------------------
// deny : union

#[test]
fn deny_replaces_the_global_list() {
    let g = "approvals:\n  deny: [\"rm *\", \"git push*\"]\n";
    // La liste du profil REMPLACE celle du global : un profil peut en avoir moins.
    let e = resolve(g, "approvals:\n  deny: [\"curl *\"]\n").unwrap();
    assert_eq!(e.approvals.deny, vec!["curl *"]);
    let e = resolve(g, "approvals:\n  deny: []\n").unwrap();
    assert!(e.approvals.deny.is_empty(), "`[]` vide la liste");
    // Sans la clé : la liste du global.
    let e = resolve(g, "approvals:\n  mode: manual\n").unwrap();
    assert_eq!(e.approvals.deny, vec!["rm *", "git push*"]);
    // Un nombre YAML devient le texte du motif.
    let e = resolve(g, "approvals:\n  deny: [7]\n").unwrap();
    assert_eq!(e.approvals.deny, vec!["7"]);
    // Une entrée invalide est refusée.
    for yaml in [
        "approvals:\n  deny: [\"\"]\n",
        "approvals:\n  deny: [\"   \"]\n",
        "approvals:\n  deny: [\"a\\nb\"]\n",
    ] {
        assert!(refused(g, yaml).contains("approvals.deny"));
    }
}

// ---------------------------------------------------------------------------------------------
// allow : sous-ensemble

#[test]
fn allow_is_a_subset_of_the_global_list() {
    let g = "approvals:\n  allow: [\"ls\", \"cargo *\"]\n";
    // identique, sous-ensemble, littéral couvert par un motif du global, liste vide
    assert_eq!(
        resolve(g, "approvals:\n  allow: [\"ls\"]\n")
            .unwrap()
            .approvals
            .allow,
        vec!["ls"]
    );
    assert_eq!(
        resolve(g, "approvals:\n  allow: [\"cargo *\", \"ls\"]\n")
            .unwrap()
            .approvals
            .allow,
        vec!["cargo *", "ls"]
    );
    assert_eq!(
        resolve(g, "approvals:\n  allow: [\"cargo build\"]\n")
            .unwrap()
            .approvals
            .allow,
        vec!["cargo build"]
    );
    assert!(resolve(g, "approvals:\n  allow: []\n")
        .unwrap()
        .approvals
        .allow
        .is_empty());
    // héritage : absent = la liste du global
    assert_eq!(
        resolve(g, "approvals:\n  mode: manual\n")
            .unwrap()
            .approvals
            .allow,
        vec!["ls", "cargo *"]
    );
}

#[test]
fn allow_replaces_the_global_list() {
    let g = "approvals:\n  allow: [\"ls\", \"cargo *\"]\n";
    // La liste du profil REMPLACE celle du global, y compris avec des entrées que le global n'a pas.
    for (yaml, want) in [
        (
            "approvals:\n  allow: [\"rm -rf build\"]\n",
            vec!["rm -rf build"],
        ),
        (
            "approvals:\n  allow: [\"ls\", \"make\"]\n",
            vec!["ls", "make"],
        ),
        ("approvals:\n  allow: [\"cargo b*\"]\n", vec!["cargo b*"]),
        ("approvals:\n  allow: []\n", vec![]),
    ] {
        let e = resolve(g, yaml).unwrap_or_else(|m| panic!("{yaml}: {m}"));
        assert_eq!(e.approvals.allow, want, "{yaml}");
    }
    // Un global sans liste blanche : le profil peut en avoir une.
    let e = resolve("", "approvals:\n  allow: [\"ls\"]\n").unwrap();
    assert_eq!(e.approvals.allow, vec!["ls"]);
    // Sans la clé : la liste du global.
    let e = resolve(g, "approvals:\n  mode: manual\n").unwrap();
    assert_eq!(e.approvals.allow, vec!["ls", "cargo *"]);
    // Une entrée invalide reste refusée.
    for yaml in [
        "approvals:\n  allow: [\"\"]\n",
        "approvals:\n  allow: [\"   \"]\n",
        "approvals:\n  allow: [\"a\\nb\"]\n",
    ] {
        assert!(refused(g, yaml).contains("approvals.allow"), "{yaml}");
    }
}

// ---------------------------------------------------------------------------------------------
// cron_mode, paquets

#[test]
fn cron_mode_follows_the_profile_in_both_directions() {
    use CronMode::*;
    for global in [Deny, Card, Approve] {
        for wanted in [Deny, Card, Approve] {
            let e = resolve(
                &format!("approvals:\n  cron_mode: {}\n", global.as_str()),
                &format!("approvals:\n  cron_mode: {}\n", wanted.as_str()),
            )
            .unwrap_or_else(|m| panic!("{global:?} {wanted:?}: {m}"));
            assert_eq!(e.approvals.cron_mode, wanted);
        }
    }
    assert!(refused(
        "approvals:\n  cron_mode: deny\n",
        "approvals:\n  cron_mode: APPROVE\n"
    )
    .contains("invalid"));
}

#[test]
fn packages_follows_the_profile_in_both_directions() {
    use PackagesMode::*;
    for global in [Deny, Approve] {
        for wanted in [Deny, Approve] {
            let e = resolve(
                &format!("tools:\n  packages: {}\n", global.as_str()),
                &format!("tools:\n  packages: {}\n", wanted.as_str()),
            )
            .unwrap_or_else(|m| panic!("{global:?} {wanted:?}: {m}"));
            assert_eq!(e.approvals.packages, wanted);
        }
    }
    let m = refused("", "tools:\n  packages: APPROVE\n");
    assert!(m.contains("invalid"), "{m}");
}

#[test]
fn packages_approve_needs_a_reachable_registry_in_the_profile_network() {
    let g = "tools:\n  packages: approve\n  network: {mode: allowlist, allow: [\"@registries\", \"example.org\"]}\n";
    // Hérité sans l'avoir demandé : repli sur `deny` (plus strict), pas de refus du profil.
    let e = resolve(
        g,
        "tools:\n  network: {mode: allowlist, allow: [\"example.org\"]}\n",
    )
    .unwrap();
    assert_eq!(e.approvals.packages, PackagesMode::Deny);
    let e = resolve(g, "tools:\n  network: {mode: deny}\n").unwrap();
    assert_eq!(e.approvals.packages, PackagesMode::Deny);
    // Demandé explicitement avec un réseau sans registre : refusé.
    let m = refused(g, "tools:\n  packages: approve\n  network: {mode: deny}\n");
    assert!(m.contains("tools.packages"), "{m}");
    // Un registre joignable : conservé.
    let e = resolve(
        g,
        "tools:\n  network: {mode: allowlist, allow: [\"@pypi\"]}\n",
    )
    .unwrap();
    assert_eq!(e.approvals.packages, PackagesMode::Approve);
}

// ---------------------------------------------------------------------------------------------
// Racines

#[test]
fn roots_are_a_subset_of_the_global_ones() {
    let g = format!("tools:\n{ROOTS}");
    // une seule racine ; `mode` absent = ro (jamais plus ouvert que demandé)
    let e = resolve(&g, "tools:\n  roots:\n    - {name: docs}\n").unwrap();
    assert_eq!(e.roots.len(), 1);
    assert_eq!(e.roots[0].name, "docs");
    assert_eq!(e.roots[0].mode, RootMode::Ro);
    assert!(e.roots_restricted);
    assert_eq!(e.grants().unwrap().len(), 1);
    // rw permis quand le global est rw ; chemin identique accepté
    let e = resolve(
        &g,
        "tools:\n  roots:\n    - {name: docs, path: /srv/docs, mode: rw}\n",
    )
    .unwrap();
    assert_eq!(e.roots[0].mode, RootMode::Rw);
    assert!(
        e.roots_restricted,
        "docs seule : plus étroit que {{docs, data}}"
    );
    // liste complète, mêmes modes : identique au global (pas de restriction à annoncer)
    let e = resolve(
        &g,
        "tools:\n  roots:\n    - {name: data, mode: ro}\n    - {name: docs, mode: rw}\n",
    )
    .unwrap();
    assert!(!e.roots_restricted);
    assert_eq!(e.roots[0].name, "docs", "ordre du global");
    // liste vide : aucune racine
    let e = resolve(&g, "tools:\n  roots: []\n").unwrap();
    assert!(e.roots.is_empty() && e.roots_restricted);
    assert!(e.grants().unwrap().is_empty());
}

#[test]
fn a_root_the_global_does_not_declare_is_refused() {
    let g = format!("tools:\n{ROOTS}");
    for yaml in [
        "tools:\n  roots:\n    - {name: other}\n",
        // casse, alias et préfixes : ce ne sont pas les noms du global
        "tools:\n  roots:\n    - {name: Docs}\n",
        "tools:\n  roots:\n    - {name: DOCS}\n",
        "tools:\n  roots:\n    - {name: \"@docs\"}\n",
        "tools:\n  roots:\n    - {name: /host/docs}\n",
        "tools:\n  roots:\n    - {name: \"docs \"}\n",
        "tools:\n  roots:\n    - {name: workspace}\n",
        "tools:\n  roots:\n    - {name: ''}\n",
    ] {
        let m = refused(&g, yaml);
        assert!(m.contains("tools.roots"), "{yaml}: {m}");
    }
    // Global sans racine : aucune racine possible, pas même une qui existerait ailleurs.
    let m = refused(
        "",
        "tools:\n  roots:\n    - {name: docs, path: /srv/docs}\n",
    );
    assert!(m.contains("not a root of the global"), "{m}");
}

#[test]
fn a_subtree_or_another_path_is_not_a_root() {
    let g = format!("tools:\n{ROOTS}");
    for p in [
        "/srv/docs/sub",
        "/srv/docs/",
        "/srv/docs/..",
        "/srv",
        "/srv/data",
        "/",
        "/srv/DOCS",
        "srv/docs",
        "",
    ] {
        let m = refused(
            &g,
            &format!("tools:\n  roots:\n    - {{name: docs, path: \"{p}\"}}\n"),
        );
        assert!(m.contains("not the global one"), "{p}: {m}");
        // Un message ne montre jamais de chemin de l'hôte.
        assert!(!m.contains("/srv"), "{m}");
    }
}

#[test]
fn a_root_cannot_be_opened_beyond_the_global_mode() {
    let g = format!("tools:\n{ROOTS}");
    let m = refused(&g, "tools:\n  roots:\n    - {name: data, mode: rw}\n");
    assert!(m.contains("`data`") && m.contains("rw"), "{m}");
    for bad in ["RW", "Rw", "write", "readwrite", "true", "1", "\"rw \""] {
        let m = refused(
            &g,
            &format!("tools:\n  roots:\n    - {{name: docs, mode: {bad}}}\n"),
        );
        assert!(m.contains("invalid"), "{bad}: {m}");
    }
    // `ro` sous un global `rw` : permis (plus strict).
    assert_eq!(
        resolve(&g, "tools:\n  roots:\n    - {name: docs, mode: ro}\n")
            .unwrap()
            .roots[0]
            .mode,
        RootMode::Ro
    );
}

#[test]
fn duplicate_or_unknown_fields_in_roots_are_refused() {
    let g = format!("tools:\n{ROOTS}");
    assert!(refused(
        &g,
        "tools:\n  roots:\n    - {name: docs}\n    - {name: docs}\n"
    )
    .contains("duplicate"));
    assert!(refused(&g, "tools:\n  roots:\n    - {name: docs, extra: 1}\n").contains("invalid"));
    assert!(refused(&g, "tools:\n  roots:\n    - docs\n").contains("invalid"));
}

// ---------------------------------------------------------------------------------------------
// Réseau

#[test]
fn network_follows_the_profile_in_both_directions() {
    // Le profil remplace le réseau du global, plus ouvert ou plus fermé ; le démon applique TOUJOURS
    // son propre plafond à ce que le serveur lui envoie (voir `crates/tools/tests/profile_grants.rs`).
    let allow = "{mode: allowlist, allow: [\"pypi.org\", \"example.org:8443\"]}";
    let modes = ["{mode: open}", "{mode: deny}", allow];
    for g in modes {
        for p in modes {
            let r = resolve(
                &format!("tools:\n  network: {g}\n"),
                &format!("tools:\n  network: {p}\n"),
            );
            let e = r.unwrap_or_else(|m| panic!("global {g} profile {p}: {m}"));
            let want = match p {
                "{mode: open}" => NetMode::Open,
                "{mode: deny}" => NetMode::Deny,
                _ => NetMode::Allowlist,
            };
            assert_eq!(e.network.mode, want, "global {g} profile {p}");
        }
    }
    // Un hôte hors de la liste du global est permis : la liste du profil remplace.
    let e = resolve(
        &format!("tools:\n  network: {allow}\n"),
        "tools:\n  network: {mode: allowlist, allow: [\"other.org\"]}\n",
    )
    .unwrap();
    assert_eq!(e.network.mode, NetMode::Allowlist);
}

#[test]
fn network_allowlist_of_a_profile_is_not_bounded_by_the_global_one() {
    let g = "tools:\n  network: {mode: allowlist, allow: [\"@pypi\", \"example.org\"]}\n";
    // Orthographes équivalentes, et hôtes ou préréglages que le global n'a pas : tous permis.
    for ok in [
        "pypi.org",
        "PyPI.org",
        "pypi.org.",
        "pypi.org:443",
        "@pypi",
        "files.pythonhosted.org",
        "Example.ORG",
        "@registries",
        "@npm",
        "pypi.org:8080",
        "example.org:80",
    ] {
        let r = resolve(
            g,
            &format!("tools:\n  network: {{mode: allowlist, allow: [\"{ok}\"]}}\n"),
        );
        assert!(r.is_ok(), "{ok}: {r:?}");
    }
    // La forme reste validée : une adresse de métadonnées n'est jamais une destination permise.
    let r = resolve(
        g,
        "tools:\n  network: {mode: allowlist, allow: [\"169.254.169.254\"]}\n",
    );
    assert!(r.is_err());
}

#[test]
fn network_shape_errors_are_refused() {
    let g = "tools:\n  network: {mode: open}\n";
    for p in [
        "{mode: allowlist}",
        "{mode: allowlist, allow: []}",
        "{mode: deny, allow: [\"pypi.org\"]}",
        "{mode: open, allow: [\"pypi.org\"]}",
        "{mode: OPEN}",
        "{mode: Allowlist, allow: [\"a.org\"]}",
        "{mode: allowlist, allow: \"pypi.org\"}",
        "{mode: allowlist, allow: [\"169.254.169.254\"]}",
        "{mode: allowlist, allow: [\"metadata.google.internal\"]}",
        "{mode: deny, extra: 1}",
    ] {
        let m = refused(g, &format!("tools:\n  network: {p}\n"));
        assert!(
            m.contains("tools.network") || m.contains("invalid"),
            "{p}: {m}"
        );
    }
    // `{}` = `open` : explicite, et permis même sous un global fermé (le démon garde son plafond).
    assert_eq!(
        resolve(
            "tools:\n  network: {mode: deny}\n",
            "tools:\n  network: {}\n"
        )
        .unwrap()
        .network
        .mode,
        NetMode::Open
    );
    assert_eq!(
        resolve(g, "tools:\n  network: {mode: deny}\n")
            .unwrap()
            .network
            .mode,
        NetMode::Deny
    );
}

// ---------------------------------------------------------------------------------------------
// Fichier de profil : forme, erreurs, isolation

#[test]
fn an_unreadable_config_is_an_error_not_a_guess() {
    let d = home("approvals:\n  mode: manual\n");
    let reg = ProfileRegistry::new(d.path());
    let c = cfg(&d);
    for (name, content) in [
        ("p1", "approvals: [unclosed\n"),
        ("p2", "- a\n- b\n"),
        ("p3", "just text"),
        ("p4", "\t\t:\n"),
    ] {
        new_profile(&reg, name, content);
        let e = reg.effective_policy(name, &c).unwrap_err();
        assert!(e.0.contains("config.yaml"), "{name}: {e}");
        // La liste des profils n'en souffre pas (test_standalone_malformed_config_does_not_break_roster).
        assert!(reg.list().iter().any(|p| p.name == name));
    }
    // trop gros
    new_profile(&reg, "big", &format!("# {}\n", "x".repeat(70_000)));
    assert!(reg
        .effective_policy("big", &c)
        .unwrap_err()
        .0
        .contains("too large"));
    // lien symbolique au lieu du fichier
    new_profile(&reg, "lnk", "");
    fs::remove_file(reg.dir("lnk").join("config.yaml")).unwrap();
    std::os::unix::fs::symlink("/etc/hostname", reg.dir("lnk").join("config.yaml")).unwrap();
    assert!(reg.effective_policy("lnk", &c).is_err());
    // absent ou vide : pas de surcharge
    new_profile(&reg, "empty", "");
    fs::remove_file(reg.dir("empty").join("config.yaml")).unwrap();
    assert!(reg.effective_policy("empty", &c).is_ok());
}

#[test]
fn unknown_invalid_and_deleted_profiles_have_no_policy() {
    let d = home("");
    let reg = ProfileRegistry::new(d.path());
    let c = cfg(&d);
    for bad in [
        "nope",
        "../etc",
        "a/b",
        "",
        "  ",
        "..",
        ".hidden",
        "x".repeat(70).as_str(),
    ] {
        assert!(reg.effective_policy(bad, &c).is_err(), "{bad:?}");
    }
    // nom en casse mixte : normalisé comme les autres routes
    new_profile(&reg, "bot", "approvals:\n  mode: manual\n");
    assert!(reg.effective_policy(" BOT ", &c).unwrap().overridden);
    // supprimé : plus de politique ; recréé : sans surcharge (rien ne survit à la suppression)
    reg.delete("bot").unwrap();
    assert!(reg.effective_policy("bot", &c).is_err());
    reg.create(
        NewProfile {
            name: "bot".into(),
            ..Default::default()
        },
        &[],
    )
    .unwrap();
    let e = reg.effective_policy("bot", &c).unwrap();
    assert!(!e.overridden);
}

#[test]
fn profiles_are_isolated_from_one_another() {
    let g = format!("approvals:\n  mode: smart\ntools:\n{ROOTS}");
    let d = home(&g);
    let reg = ProfileRegistry::new(d.path());
    let c = cfg(&d);
    new_profile(
        &reg,
        "strict",
        "approvals:\n  mode: manual\ntools:\n  roots: []\n  network: {mode: deny}\n",
    );
    new_profile(&reg, "plain", "default_model: x\n");
    new_profile(&reg, "docs", "tools:\n  roots:\n    - {name: docs}\n");
    let strict = reg.effective_policy("strict", &c).unwrap();
    let plain = reg.effective_policy("plain", &c).unwrap();
    let docs = reg.effective_policy("docs", &c).unwrap();
    assert_eq!(strict.approvals.mode, ApprovalMode::Manual);
    assert!(strict.roots.is_empty());
    assert_eq!(strict.network.mode, NetMode::Deny);
    // Les autres ne voient rien de `strict`.
    assert_eq!(plain.approvals.mode, ApprovalMode::Smart);
    assert_eq!(plain.roots.len(), 2);
    assert_eq!(plain.network.mode, NetMode::Open);
    assert_eq!(docs.roots.len(), 1);
    assert_eq!(docs.approvals.mode, ApprovalMode::Smart);
    // Et le global non plus.
    assert_eq!(reg.effective_policy("default", &c).unwrap().roots.len(), 2);
}

#[test]
fn concurrent_resolution_and_writes_never_yield_a_torn_policy() {
    let g = format!("approvals:\n  mode: smart\ntools:\n{ROOTS}");
    let d = home(&g);
    let reg = ProfileRegistry::new(d.path());
    let c = cfg(&d);
    new_profile(&reg, "bot", "");
    let strict = ProfilePolicyDoc {
        approvals: Some(ProfileApprovals {
            mode: Some(ApprovalMode::Manual),
            ..Default::default()
        }),
        ..Default::default()
    };
    std::thread::scope(|s| {
        let (reg, c) = (&reg, &c);
        let strict = &strict;
        s.spawn(move || {
            for i in 0..200 {
                let doc = (i % 2 == 0).then_some(strict);
                reg.set_policy("bot", doc, c).unwrap();
            }
        });
        for _ in 0..2 {
            s.spawn(move || {
                for _ in 0..400 {
                    // Toujours une politique entière : smart (sans surcharge) ou manual, jamais
                    // une erreur ni un mélange.
                    let e = reg.effective_policy("bot", c).expect("a whole file");
                    assert!(matches!(
                        e.approvals.mode,
                        ApprovalMode::Smart | ApprovalMode::Manual
                    ));
                }
            });
        }
    });
}

// ---------------------------------------------------------------------------------------------
// Écriture (route RPC authentifiée, jamais l'agent)

#[test]
fn set_policy_validates_before_writing_and_keeps_other_keys() {
    let g = format!("approvals:\n  mode: smart\ntools:\n{ROOTS}");
    let d = home(&g);
    let reg = ProfileRegistry::new(d.path());
    let c = cfg(&d);
    new_profile(&reg, "bot", "default_model: m1\nnote: kept\n");
    let path = reg.dir("bot").join("config.yaml");

    // Un document invalide (réseau mal formé) est refusé AVANT toute écriture.
    let invalid = ProfilePolicyDoc {
        tools: Some(ProfileTools {
            network: Some(neo_core::netpolicy::NetSettings {
                mode: NetMode::Allowlist,
                allow: vec![],
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    };
    let before = fs::read_to_string(&path).unwrap();
    let e = reg.set_policy("bot", Some(&invalid), &c).unwrap_err();
    assert!(e.to_string().contains("tools.network"), "{e}");
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        before,
        "rien n'est écrit"
    );

    // Plus permissif que le global (superposition) : accepté et écrit, les autres clés gardées.
    let loose = ProfilePolicyDoc {
        approvals: Some(ProfileApprovals {
            mode: Some(ApprovalMode::Off),
            ..Default::default()
        }),
        ..Default::default()
    };
    reg.set_policy("bot", Some(&loose), &c).unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(
        text.contains("note: kept") && text.contains("off"),
        "{text}"
    );

    let strict = ProfilePolicyDoc {
        approvals: Some(ProfileApprovals {
            mode: Some(ApprovalMode::Manual),
            deny: Some(vec!["curl *".into()]),
            ..Default::default()
        }),
        tools: Some(ProfileTools {
            roots: Some(vec![neo_store::profile_policy::ProfileRoot {
                name: "docs".into(),
                path: None,
                mode: Some(RootMode::Ro),
            }]),
            network: Some(neo_core::netpolicy::NetSettings {
                mode: NetMode::Deny,
                allow: vec![],
                ..Default::default()
            }),
            packages: Some(PackagesMode::Deny),
            // Complété (identifiants par profil).
            credentials: None,
            toolsets: None,
            mcp_tools: None,
        }),
        // Test existant complété : nouveau champ de la surcharge.
        models: None,
        // Complété (hooks).
        hooks: None,
    };
    reg.set_policy("bot", Some(&strict), &c).unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(
        text.contains("default_model") && text.contains("note"),
        "{text}"
    );
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(reg.policy_doc("bot").unwrap().unwrap(), strict);
    let e = reg.effective_policy("bot", &c).unwrap();
    assert_eq!(e.approvals.mode, ApprovalMode::Manual);
    assert_eq!(e.approvals.deny, vec!["curl *"]);
    assert_eq!(e.roots.len(), 1);
    assert_eq!(e.network.mode, NetMode::Deny);
    // Le modèle par défaut n'a pas bougé.
    assert_eq!(reg.get("bot").unwrap().default_model.as_deref(), Some("m1"));

    // Effacer la surcharge garde le modèle.
    reg.set_policy("bot", None, &c).unwrap();
    assert!(reg.policy_doc("bot").unwrap().is_none());
    assert_eq!(reg.get("bot").unwrap().default_model.as_deref(), Some("m1"));
    assert!(fs::read_to_string(&path).unwrap().contains("note"));

    // `default` n'a pas de surcharge, un profil inconnu non plus.
    assert!(reg.set_policy("default", Some(&strict), &c).is_err());
    assert!(reg.set_policy("ghost", Some(&strict), &c).is_err());
}

#[test]
fn set_default_model_keeps_the_policy() {
    let g = "approvals:\n  mode: smart\n";
    let d = home(g);
    let reg = ProfileRegistry::new(d.path());
    let c = cfg(&d);
    new_profile(&reg, "bot", "approvals:\n  mode: manual\n");
    reg.set_default_model("bot", Some("m"), &["m".to_string()])
        .unwrap();
    assert_eq!(
        reg.effective_policy("bot", &c).unwrap().approvals.mode,
        ApprovalMode::Manual
    );
    reg.set_default_model("bot", None, &[]).unwrap();
    assert_eq!(
        reg.effective_policy("bot", &c).unwrap().approvals.mode,
        ApprovalMode::Manual
    );
}

#[test]
fn json_form_matches_the_yaml_form_and_rejects_strings() {
    let doc = ProfilePolicyDoc::from_json(&json!({
        "approvals": {"mode": "manual", "deny": ["x *"]},
        "tools": {"packages": "deny"}
    }))
    .unwrap();
    assert_eq!(
        doc.approvals.as_ref().unwrap().mode,
        Some(ApprovalMode::Manual)
    );
    for bad in [
        json!("off"),
        json!([]),
        json!({"approvals": "off"}),
        json!({"approvals": {"mode": "OFF"}}),
        json!({"approvals": {"mode": "off", "yolo": true}}),
        json!({"tools": {"roots": "docs"}}),
        json!({"tools": {"packages": "true"}}),
        json!({"auth": {}}),
        json!({"approvals": {"deny": "rm *"}}),
    ] {
        assert!(ProfilePolicyDoc::from_json(&bad).is_err(), "{bad}");
    }
}

#[test]
fn a_clone_keeps_the_restriction_of_its_source() {
    let g = "approvals:\n  mode: smart\n";
    let d = home(g);
    let reg = ProfileRegistry::new(d.path());
    let c = cfg(&d);
    new_profile(&reg, "src", "approvals:\n  mode: manual\n");
    new_profile(&reg, "dst", "");
    reg.copy_policy("src", "dst", &c).unwrap();
    assert_eq!(
        reg.effective_policy("dst", &c).unwrap().approvals.mode,
        ApprovalMode::Manual
    );
    // Une source sans surcharge : rien à copier, la destination reste telle quelle.
    new_profile(&reg, "plain", "");
    new_profile(&reg, "dst2", "approvals:\n  mode: manual\n");
    reg.copy_policy("plain", "dst2", &c).unwrap();
    assert_eq!(
        reg.effective_policy("dst2", &c).unwrap().approvals.mode,
        ApprovalMode::Manual
    );
}

// ---------------------------------------------------------------------------------------------
// L'agent ne peut pas écrire ces clés

#[test]
fn the_config_tool_cannot_reach_a_profile_policy() {
    let d = home("approvals:\n  mode: manual\n");
    let reg = ProfileRegistry::new(d.path());
    new_profile(&reg, "bot", "approvals:\n  mode: manual\n");
    let root_before = fs::read_to_string(d.path().join(CONFIG_FILE)).unwrap();
    let prof_before = fs::read_to_string(reg.dir("bot").join("config.yaml")).unwrap();
    for key in [
        "profiles.bot.approvals.mode",
        "profiles.bot.tools.roots",
        "profiles.bot",
        "profiles.agent_create.approvals",
        "approvals.mode",
        "tools.roots",
        "tools.network",
        "Approvals.Mode",
        "../profiles/bot/config.yaml",
    ] {
        assert!(
            apply(d.path(), key, &EditOp::Set(json!("off"))).is_err(),
            "{key}"
        );
        assert!(apply(d.path(), key, &EditOp::Unset).is_err(), "{key}");
    }
    assert_eq!(
        fs::read_to_string(d.path().join(CONFIG_FILE)).unwrap(),
        root_before
    );
    assert_eq!(
        fs::read_to_string(reg.dir("bot").join("config.yaml")).unwrap(),
        prof_before
    );
}

#[test]
fn files_of_the_profile_directory_are_not_an_agent_write_path() {
    // Le dossier d'un profil n'est pas dans l'espace de travail du démon : le registre est le seul
    // code du serveur qui y écrit. Ce test fixe la disposition sur laquelle repose l'argument.
    let d = home("");
    let reg = ProfileRegistry::new(d.path());
    new_profile(&reg, "bot", "");
    let dir = reg.dir("bot");
    assert_eq!(
        fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert!(Path::new(&dir).starts_with(d.path().join("profiles")));
}

// ---------------------------------------------------------------------------------------------
// Politique gelée avec la session

#[tokio::test]
async fn the_policy_is_frozen_with_the_session() {
    use neo_store::{NewSession, Store};
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("s.db")).unwrap();
    let rec = store
        .create_session(NewSession {
            model: "m".into(),
            system_prompt: "p".into(),
            tools_json: "[]".into(),
            mcp_tools_json: "[]".into(),
            cwd: None,
        })
        .await
        .unwrap();
    assert_eq!(store.session_policy(&rec.id).await.unwrap(), None);
    let json =
        serde_json::to_string(&neo_core::profile_policy::EffectivePolicy::deny_all()).unwrap();
    store.set_session_policy(&rec.id, &json).await.unwrap();
    assert_eq!(
        store.session_policy(&rec.id).await.unwrap().as_deref(),
        Some(json.as_str())
    );
    let ghost = neo_store::SessionId("ghost".into());
    assert!(store.set_session_policy(&ghost, &json).await.is_err());
    assert!(store.session_policy(&ghost).await.is_err());
    assert!(store
        .set_session_policy(&rec.id, &"x".repeat(70_000))
        .await
        .is_err());
}

#[tokio::test]
async fn a_branch_keeps_the_policy_of_its_parent() {
    // Upstream : test_a_branch_keeps_the_reasoning_and_workspace_its_parent_picked.
    use neo_store::{NewSession, Store};
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("s.db")).unwrap();
    let rec = store
        .create_session(NewSession {
            model: "m".into(),
            system_prompt: "p".into(),
            tools_json: "[]".into(),
            mcp_tools_json: "[]".into(),
            cwd: None,
        })
        .await
        .unwrap();
    // Sans politique gelée : la copie n'en a pas non plus.
    let copy = store.branch_session(&rec.id, None, None).await.unwrap();
    assert_eq!(store.session_policy(&copy.id).await.unwrap(), None);
    let json =
        serde_json::to_string(&neo_core::profile_policy::EffectivePolicy::deny_all()).unwrap();
    store.set_session_policy(&rec.id, &json).await.unwrap();
    let copy = store.branch_session(&rec.id, None, None).await.unwrap();
    assert_eq!(
        store.session_policy(&copy.id).await.unwrap().as_deref(),
        Some(json.as_str())
    );
}

// ---------------------------------------------------------------------------------------------
// Lot Modèles : `models.allowed` d'un profil

const MODELS_GLOBAL: &str = "models:\n  fast: {provider: default, model: m-fast}\n  smart: {provider: default, model: m-smart}\n  big: {provider: default, model: m-big}\n";

#[test]
fn allowed_models_absent_means_all_and_changes_nothing() {
    let e = resolve(MODELS_GLOBAL, "default_model: fast\n").unwrap();
    assert_eq!(e.allowed_models, None);
    assert!(
        !e.overridden,
        "un profil sans surcharge se comporte comme avant"
    );
}

#[test]
fn allowed_models_is_a_subset_of_the_declared_models() {
    let e = resolve(MODELS_GLOBAL, "models:\n  allowed: [fast, smart]\n").unwrap();
    assert_eq!(
        e.allowed_models,
        Some(vec!["fast".to_owned(), "smart".to_owned()])
    );
    // la surcharge existe : sa session est gelée avec la liste
    assert!(e.overridden);
    // `default` (issu de `llm:`) est un modèle déclaré comme un autre
    assert!(resolve("", "models:\n  allowed: [default]\n").is_ok());
}

#[test]
fn a_model_the_global_does_not_declare_is_refused() {
    // upstream : un profil ne peut pas ajouter de modèle ; ici, jamais un alias absent du global.
    let m = refused(MODELS_GLOBAL, "models:\n  allowed: [fast, ghost]\n");
    assert!(m.contains("models.allowed") && m.contains("ghost"), "{m}");
    // pas un identifiant fournisseur, pas une casse différente, pas une URL
    for bad in ["m-fast", "FAST", "https://evil.example/v1"] {
        let m = refused(MODELS_GLOBAL, &format!("models:\n  allowed: [\"{bad}\"]\n"));
        assert!(m.contains("not a model declared"), "{bad}: {m}");
    }
}

#[test]
fn an_empty_or_duplicated_allowed_list_is_refused() {
    let m = refused(MODELS_GLOBAL, "models:\n  allowed: []\n");
    assert!(m.contains("empty"), "{m}");
    let m = refused(MODELS_GLOBAL, "models:\n  allowed: [fast, fast]\n");
    assert!(m.contains("duplicate"), "{m}");
}

#[test]
fn allowed_models_shape_errors_are_refused() {
    for bad in [
        "models: fast\n",
        "models:\n  allowed: fast\n",
        "models:\n  allowed: [1]\n",
        "models:\n  allow: [fast]\n",
        "models:\n  allowed: [fast]\n  extra: 1\n",
    ] {
        let m = refused(MODELS_GLOBAL, bad);
        assert!(m.contains("models") || m.contains("invalid"), "{bad}: {m}");
    }
}

#[test]
fn allowed_models_and_the_other_overrides_live_together() {
    let e = resolve(
        &format!("approvals:\n  mode: smart\n{MODELS_GLOBAL}"),
        "approvals:\n  mode: manual\nmodels:\n  allowed: [smart]\n",
    )
    .unwrap();
    assert_eq!(e.approvals.mode, ApprovalMode::Manual);
    assert_eq!(e.allowed_models, Some(vec!["smart".to_owned()]));
}

#[test]
fn the_session_policy_takes_the_stricter_allowed_list() {
    use neo_core::profile_policy::EffectivePolicy;
    let some = |l: &[&str]| EffectivePolicy {
        allowed_models: Some(l.iter().map(|s| (*s).to_owned()).collect()),
        ..EffectivePolicy::default()
    };
    let all = EffectivePolicy::default();
    assert_eq!(
        all.meet(&some(&["a"])).allowed_models,
        some(&["a"]).allowed_models
    );
    assert_eq!(
        some(&["a"]).meet(&all).allowed_models,
        some(&["a"]).allowed_models
    );
    assert_eq!(
        some(&["a", "b"]).meet(&some(&["b", "c"])).allowed_models,
        Some(vec!["b".to_owned()])
    );
    // disjointes : plus rien (jamais « tout »)
    assert_eq!(
        some(&["a"]).meet(&some(&["b"])).allowed_models,
        Some(vec![])
    );
    // la politique de repli ferme aussi les modèles : une liste illisible ne disparaît pas
    assert_eq!(EffectivePolicy::deny_all().allowed_models, Some(vec![]));
}

#[test]
fn set_policy_writes_models_validates_first_and_keeps_the_default_model() {
    let d = home(MODELS_GLOBAL);
    let reg = ProfileRegistry::new(d.path());
    let c = cfg(&d);
    new_profile(&reg, "bot", "default_model: fast\n");
    let path = reg.dir("bot").join("config.yaml");
    // un alias inconnu : refus, rien d'écrit
    let before = fs::read_to_string(&path).unwrap();
    let bad = ProfilePolicyDoc::from_json(&json!({"models": {"allowed": ["ghost"]}})).unwrap();
    assert!(reg.set_policy("bot", Some(&bad), &c).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), before);
    // le modèle par défaut du profil doit rester permis
    let no_fast = ProfilePolicyDoc::from_json(&json!({"models": {"allowed": ["smart"]}})).unwrap();
    let e = reg.set_policy("bot", Some(&no_fast), &c).unwrap_err();
    assert!(e.to_string().contains("default_model"), "{e}");
    assert_eq!(fs::read_to_string(&path).unwrap(), before);
    // une liste qui contient le modèle par défaut s'écrit
    let ok =
        ProfilePolicyDoc::from_json(&json!({"models": {"allowed": ["fast", "smart"]}})).unwrap();
    reg.set_policy("bot", Some(&ok), &c).unwrap();
    assert!(fs::read_to_string(&path).unwrap().contains("default_model"));
    assert_eq!(
        reg.effective_policy("bot", &c).unwrap().allowed_models,
        Some(vec!["fast".to_owned(), "smart".to_owned()])
    );
    // le modèle par défaut ne sort pas de la liste par `set_default_model`
    let known: Vec<String> = c.effective_models().into_keys().collect();
    let e = reg
        .set_default_model("bot", Some("big"), &known)
        .unwrap_err();
    assert!(e.to_string().contains("models.allowed"), "{e}");
    reg.set_default_model("bot", Some("smart"), &known).unwrap();
    // `null` efface la liste
    reg.set_policy("bot", None, &c).unwrap();
    assert_eq!(
        reg.effective_policy("bot", &c).unwrap().allowed_models,
        None
    );
}

#[test]
fn the_config_tool_cannot_reach_models_allowed_nor_routing_nor_fallback() {
    let d = home(MODELS_GLOBAL);
    let reg = ProfileRegistry::new(d.path());
    new_profile(&reg, "bot", "models:\n  allowed: [fast]\n");
    let prof_before = fs::read_to_string(reg.dir("bot").join("config.yaml")).unwrap();
    let root_before = fs::read_to_string(d.path().join(CONFIG_FILE)).unwrap();
    for (key, v) in [
        ("profiles.bot.models.allowed", json!(["fast", "smart"])),
        ("profiles.bot", json!({})),
        ("routing.title", json!("smart")),
        ("routing.approval", json!("fast")),
        ("Routing.Default", json!("fast")),
        ("routing", json!({"default": "fast"})),
        ("fallback.on", json!(["auth"])),
        ("fallback.max_switches", json!(0)),
        ("FALLBACK", json!({})),
    ] {
        assert!(apply(d.path(), key, &EditOp::Set(v)).is_err(), "{key}");
    }
    assert_eq!(
        fs::read_to_string(d.path().join(CONFIG_FILE)).unwrap(),
        root_before
    );
    assert_eq!(
        fs::read_to_string(reg.dir("bot").join("config.yaml")).unwrap(),
        prof_before
    );
}

#[test]
fn a_clone_keeps_the_models_restriction_of_its_source() {
    let d = home(MODELS_GLOBAL);
    let reg = ProfileRegistry::new(d.path());
    let c = cfg(&d);
    new_profile(&reg, "src", "models:\n  allowed: [fast]\n");
    new_profile(&reg, "dst", "");
    reg.copy_policy("src", "dst", &c).unwrap();
    assert_eq!(
        reg.effective_policy("dst", &c).unwrap().allowed_models,
        Some(vec!["fast".to_owned()])
    );
}

// ---------------------------------------------------------------------------------------------
// Hooks d'événements : un profil ne fait que RESTREINDRE

#[test]
fn a_profile_can_restrict_hooks_and_never_loosen_or_add_them() {
    // Restrictions : acceptées, et lues dans la politique effective.
    let e = resolve(
        "hooks:\n  allow_modify: true\n  on_timeout: allow\n  timeout_s: 20\n",
        "hooks: {modify: false, informative: false, on_timeout: deny, timeout_s: 5}\n",
    )
    .unwrap();
    assert!(e.overridden && !e.hooks.informative && !e.hooks.allow_modify);
    assert!(e.hooks.deny_on_timeout && e.hooks.max_timeout_s == Some(5));
    // Sans clé `hooks` : aucune restriction.
    assert!(resolve("", "approvals:\n  mode: manual\n")
        .unwrap()
        .hooks
        .is_default());
    // Assouplir : refusé, avec la clé nommée.
    assert!(refused("", "hooks: {modify: true}\n").contains("hooks.modify"));
    assert!(refused("", "hooks: {on_timeout: allow}\n").contains("hooks.on_timeout"));
    assert!(refused("hooks:\n  timeout_s: 5\n", "hooks: {timeout_s: 6}\n").contains("timeout_s"));
    assert!(refused("", "hooks: {timeout_s: 0}\n").contains("timeout_s"));
    // Ajouter un hook (ou une clé inconnue) : refusé.
    assert!(refused("", "hooks:\n  pre_tool_call: [{command: x}]\n").contains("invalid"));
    // Ce que le global permet, le profil peut le garder.
    assert!(resolve("hooks:\n  allow_modify: true\n", "hooks: {modify: true}\n").is_ok());
}

#[test]
fn mcp_tool_patterns_are_validated_and_matched() {
    use neo_store::config::{mcp_pattern_allows, valid_mcp_tool_pattern};
    for ok in ["fake/echo", "fake/*", "my-server/tool.v2", "a_b/c-d"] {
        assert!(valid_mcp_tool_pattern(ok), "{ok}");
    }
    for bad in [
        "echo",
        "/echo",
        "fake/",
        "fake/a b",
        "fa ke/echo",
        "fake/e/c",
        "*/echo",
        "fake/**",
    ] {
        assert!(!valid_mcp_tool_pattern(bad), "{bad}");
    }
    let l = vec!["fake/echo".to_string(), "other/*".to_string()];
    assert!(mcp_pattern_allows(&l, "fake", "echo"));
    assert!(!mcp_pattern_allows(&l, "fake", "add"));
    assert!(mcp_pattern_allows(&l, "other", "anything"));
    assert!(!mcp_pattern_allows(&[], "fake", "echo"));
}

#[test]
fn a_profile_with_a_bad_mcp_tools_list_is_refused() {
    let doc = ProfilePolicyDoc::from_yaml("tools:\n  mcp_tools: [\"nope\"]\n").unwrap();
    let e = neo_store::profile_policy::resolve(&Config::default(), &doc).unwrap_err();
    assert!(e.to_string().contains("tools.mcp_tools"), "{e}");
    let ok = ProfilePolicyDoc::from_yaml("tools:\n  mcp_tools: [\"s/t\"]\n").unwrap();
    assert!(neo_store::profile_policy::resolve(&Config::default(), &ok).is_ok());
}
