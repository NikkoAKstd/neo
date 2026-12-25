//! `tools.credentials` : déclaration, validation, résolution des secrets.

use neo_store::config::{Config, ConfigError};
use std::fs;

const GOOD: &str = r#"
tools:
  credentials:
    github:
      program: gh
      env:
        GH_TOKEN: ${GITHUB_TOKEN}
      allow:
        - [pr]
        - [issue, list]
      timeout_s: 90
"#;

fn load(yaml: &str) -> Result<Config, ConfigError> {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("config.yaml"), yaml).unwrap();
    Config::load(dir.path())
}

fn invalid(yaml: &str, needle: &str) {
    match load(yaml) {
        Err(ConfigError::Invalid(m)) => assert!(m.contains(needle), "{yaml}\n→ {m}"),
        other => panic!("{yaml}\n→ {other:?}"),
    }
}

fn entry(body: &str) -> String {
    format!("tools:\n  credentials:\n    x:\n{body}")
}

#[test]
fn default_config_has_none() {
    assert!(Config::default().tools.credentials.is_empty());
    assert!(load("").unwrap().tools.credentials.is_empty());
}

#[test]
fn a_command_loads() {
    let c = load(GOOD).unwrap();
    let g = &c.tools.credentials["github"];
    assert_eq!(g.program, "gh");
    assert_eq!(g.env["GH_TOKEN"], "${GITHUB_TOKEN}");
    assert_eq!(g.allow, [vec!["pr"], vec!["issue", "list"]]);
    assert_eq!(g.timeout_s, 90);
}

#[test]
fn timeout_defaults_to_60() {
    let c = load(&entry("      program: gh\n      allow: [[pr]]\n")).unwrap();
    assert_eq!(c.tools.credentials["x"].timeout_s, 60);
}

#[test]
fn roundtrips_through_save_with_references_not_values() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(".env"), "GITHUB_TOKEN=ghp_value123456\n").unwrap();
    let c = load(GOOD).unwrap();
    c.save_atomic(dir.path()).unwrap();
    let yaml = fs::read_to_string(dir.path().join("config.yaml")).unwrap();
    assert!(
        yaml.contains("GITHUB_TOKEN") && !yaml.contains("ghp_value123456"),
        "{yaml}"
    );
    assert_eq!(Config::load(dir.path()).unwrap(), c);
}

#[test]
fn unknown_fields_are_refused() {
    assert!(load(&entry(
        "      program: gh\n      allow: [[pr]]\n      shell: true\n"
    ))
    .is_err());
}

#[test]
fn program_rules() {
    for (prog, needle) in [
        ("bash", "cannot hold credentials"),
        ("env", "cannot hold credentials"),
        ("python3", "cannot hold credentials"),
        ("/usr/bin/gh", "plain file name"),
        ("''", "1 to 64"),
        ("'gh x'", "plain file name"),
    ] {
        invalid(
            &entry(&format!("      program: {prog}\n      allow: [[pr]]\n")),
            needle,
        );
    }
}

#[test]
fn env_rules() {
    let e = |env: &str| {
        entry(&format!(
            "      program: gh\n      allow: [[pr]]\n      env:\n{env}"
        ))
    };
    invalid(&e("        PATH: /x\n"), "reserved");
    invalid(&e("        LD_PRELOAD: /x\n"), "reserved");
    invalid(&e("        lower: x\n"), "A-Z");
    invalid(&e("        GH_TOKEN: ${unclosed\n"), "unterminated");
    invalid(&e("        GH_TOKEN: ${lower}\n"), "invalid secret name");
    // plusieurs références et du texte autour sont permis
    assert!(load(&e("        GH_TOKEN: 'Bearer ${A_B}:${C}'\n")).is_ok());
    // `$${` est un `${` littéral
    assert!(load(&e("        X: '$${NOT_A_REF}'\n")).is_ok());
}

#[test]
fn allow_rules() {
    invalid(&entry("      program: gh\n"), "allow is empty");
    invalid(
        &entry("      program: gh\n      allow: []\n"),
        "allow is empty",
    );
    invalid(
        &entry("      program: gh\n      allow: [[]]\n"),
        "prefix is empty",
    );
    let many: Vec<String> = (0..65).map(|i| format!("[w{i}]")).collect();
    invalid(
        &entry(&format!(
            "      program: gh\n      allow: [{}]\n",
            many.join(", ")
        )),
        "at most 64",
    );
}

#[test]
fn timeout_and_name_rules() {
    invalid(
        &entry("      program: gh\n      allow: [[pr]]\n      timeout_s: 0\n"),
        "timeout_s",
    );
    invalid(
        &entry("      program: gh\n      allow: [[pr]]\n      timeout_s: 301\n"),
        "timeout_s",
    );
    invalid(
        "tools:\n  credentials:\n    Bad Name:\n      program: gh\n      allow: [[pr]]\n",
        "invalid name",
    );
}

#[test]
fn entries_are_bounded() {
    let mut y = String::from("tools:\n  credentials:\n");
    for i in 0..9 {
        y.push_str(&format!(
            "    c{i}:\n      program: gh\n      allow: [[pr]]\n"
        ));
    }
    invalid(&y, "at most 8");
}

// --- résolution des secrets --------------------------------------------

#[test]
fn secrets_are_resolved_from_env_file() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(".env"), "GITHUB_TOKEN=ghp_abc\n").unwrap();
    let c = load(GOOD).unwrap();
    let env = c.cli_env(dir.path(), "github").unwrap();
    assert_eq!(env["GH_TOKEN"], "ghp_abc");
    assert_eq!(env.len(), 1);
}

#[test]
fn a_missing_secret_is_named_without_any_value() {
    let dir = tempfile::tempdir().unwrap();
    std::env::remove_var("GITHUB_TOKEN");
    let c = load(GOOD).unwrap();
    assert_eq!(
        c.cli_env(dir.path(), "github").unwrap_err(),
        "environment variable GITHUB_TOKEN is not set"
    );
}

#[test]
fn unknown_command_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let c = load(GOOD).unwrap();
    assert!(c
        .cli_env(dir.path(), "ghost")
        .unwrap_err()
        .contains("unknown command"));
}

#[test]
fn templates_mix_text_and_references() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(".env"), "U=alice\nT=tok\n").unwrap();
    let c = load(&entry(
        "      program: gh\n      allow: [[pr]]\n      env:\n        AUTH: 'u=${U};t=${T}'\n",
    ))
    .unwrap();
    assert_eq!(c.cli_env(dir.path(), "x").unwrap()["AUTH"], "u=alice;t=tok");
}

// --- mots refusés --------------------------------------------------------

#[test]
fn deny_words_load_and_default_to_none() {
    let c = load(&entry(
        "      program: gh\n      allow: [[pr]]\n      deny: [merge, --admin]\n",
    ))
    .unwrap();
    assert_eq!(c.tools.credentials["x"].deny, ["merge", "--admin"]);
    let c = load(&entry("      program: gh\n      allow: [[pr]]\n")).unwrap();
    assert!(c.tools.credentials["x"].deny.is_empty());
}

#[test]
fn deny_validation() {
    let e = |d: &str| {
        entry(&format!(
            "      program: gh\n      allow: [[pr]]\n      deny: {d}\n"
        ))
    };
    invalid(&e("['']"), "empty, too long or invalid");
    invalid(
        &e(&format!("['{}']", "x".repeat(65))),
        "empty, too long or invalid",
    );
    let many: Vec<String> = (0..33).map(|i| format!("w{i}")).collect();
    invalid(&e(&format!("[{}]", many.join(", "))), "at most 32");
}

// --- configuration d'exemple (docs/examples) -----------------------------

fn example() -> Config {
    let path = format!(
        "{}/../../docs/examples/contributor.config.yaml",
        env!("CARGO_MANIFEST_DIR")
    );
    let dir = tempfile::tempdir().unwrap();
    fs::copy(&path, dir.path().join("config.yaml")).unwrap();
    Config::load(dir.path()).unwrap_or_else(|e| panic!("{path}: {e}"))
}

#[test]
fn the_contributor_example_is_valid() {
    let c = example();
    assert_eq!(
        c.tools
            .credentials
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["git", "github"]
    );
}

#[test]
fn the_example_never_lets_the_agent_merge_or_touch_main() {
    use neo_core::cli::{args_allowed, args_denied_for};
    let c = example();
    let (gh, git) = (&c.tools.credentials["github"], &c.tools.credentials["git"]);
    let words = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
    let ok = |e: &neo_store::config::CliEntry, s: &str| {
        let a = words(s);
        args_allowed(&e.allow, &a) && args_denied_for(&e.deny, &e.deny_write, &e.read, &a).is_none()
    };
    // permis : le travail normal d'un contributeur
    for s in [
        "pr create --title x --body y",
        "pr view 7",
        "pr checks 7",
        "issue list",
        "run view 123",
    ] {
        assert!(ok(gh, s), "gh {s}");
    }
    for s in [
        "clone https://github.com/NikkoAKstd/neo",
        "fetch origin",
        "pull --ff-only",
        // `main` se lit librement : la mise à jour de la branche principale
        "fetch origin main",
        "pull --ff-only origin main",
        "clone https://github.com/NikkoAKstd/neo --branch main",
        "push origin claude/auto-improve",
    ] {
        assert!(ok(git, s), "git {s}");
    }
    // refusé : fusion, sortie du dépôt, sous-commandes non listées
    for s in [
        "pr merge 7",
        "pr create --repo other/repo",
        "pr create -R other/repo",
        "pr close 7",
        "api /repos/x/y",
        "repo delete x/y",
        "release create v1",
        "pr merge --admin 7",
    ] {
        assert!(!ok(gh, s), "gh {s}");
    }
    for s in [
        "push origin main",
        "push origin HEAD:main",
        "push origin refs/heads/main",
        "push origin +main",
        "push --force origin x",
        "push origin x --force",
        "push origin x --force-with-lease",
        "push origin --delete x",
        "push origin --mirror",
        "push origin --all",
        "push origin x --no-verify",
        "push origin x --receive-pack=evil",
        "push -u origin x", // `-u` avant `origin` : hors préfixe autorisé
        "pull origin main", // sans `--ff-only` : pas de fusion implicite
        "pull --ff-only --exec evil",
        "pull --ff-only --force",
        "fetch --upload-pack=evil origin main", // `deny` vaut aussi pour la lecture
        "fetch --prune origin main",
        "config --global x y",
        "remote add x y",
        "clone --config core.sshCommand=x https://github.com/a/b",
    ] {
        assert!(!ok(git, s), "git {s}");
    }
}

#[test]
fn read_prefixes_must_be_allowed_and_deny_write_is_bounded() {
    let load = |extra: &str| {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("config.yaml"),
            format!(
                "tools:\n  credentials:\n    g:\n      program: git\n      allow: [[fetch]]\n{extra}"
            ),
        )
        .unwrap();
        Config::load(dir.path())
    };
    assert!(load("      read: [[fetch]]\n      deny_write: [main]\n").is_ok());
    // un préfixe de lecture hors `allow` ouvrirait une sous-commande non déclarée
    assert!(load("      read: [[pull]]\n").is_err());
    assert!(load("      read: [[]]\n").is_err());
    assert!(load("      deny_write: ['']\n").is_err());
}

/// Le fragment que `install.sh` injecte dans config.yaml est la section `credentials` de l'exemple.
#[test]
fn the_deploy_fragment_is_the_example_credentials() {
    let path = format!(
        "{}/../../deploy/cli-credentials.yaml",
        env!("CARGO_MANIFEST_DIR")
    );
    let fragment = fs::read_to_string(&path).unwrap();
    assert!(fragment.contains("OWNER/REPO"));
    let mut text = String::from("tools:\n");
    for l in fragment.lines() {
        text.push_str(&if l.is_empty() || l.starts_with('#') {
            l.to_string()
        } else {
            format!("  {l}")
        });
        text.push('\n');
    }
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("config.yaml"), text).unwrap();
    let deployed = Config::load(dir.path()).unwrap().tools.credentials;
    assert_eq!(deployed, example().tools.credentials);
}
