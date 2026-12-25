//! Python and Node environments per PROFILE and PROJECT (never per session).
//!
//! A project (or, outside any, the profile's "home") has one environment that every session of
//! that profile working in it shares and that outlives the sessions:
//!
//! ```text
//! <profile home>/.neo-envs/<key>/venv         python3 -m venv (created on first use)
//!                              /node             npm prefix (`NPM_CONFIG_PREFIX`)
//!                              /pip-cache /npm-cache
//! ```
//!
//! A code session is different: its folder is a disposable clone, so its environment has a workspace of
//! its own (`e_<id>`), which also holds the `HOME` of its commands and outlives the session.
//!
//! `<key>` is `home` or `proj-<id>`, chosen by the SERVER from the session's folder and profile (the
//! model cannot name it: the argument is replaced on every call). The home is the daemon's own
//! per-profile (or shared-workspace) folder, so two profiles never share an environment and the
//! environment never leaves the workspace quota or the daemon's sandbox.
//!
//! What a command sees: `PATH` starts with the venv's and the node prefix's `bin`, `VIRTUAL_ENV`
//! points at the venv, `PIP_REQUIRE_VIRTUALENV=1` (a stray `pip install` cannot land in the system
//! Python), `NPM_CONFIG_PREFIX` and the cache folders are inside the environment. `execute_code`
//! runs the venv's Python, so what was installed there can be imported. Whether packages may be
//! INSTALLED at all stays `tools.packages` (a card each time, or `deny`): this only gives the
//! installs a durable, per-project place.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Pseudo variable carrying the venv's interpreter to `execute_code` (never put in an environment).
pub const PYTHON_VAR: &str = "NEO_ENV_PYTHON";
const VENV_TIMEOUT: Duration = Duration::from_secs(90);

/// What the server chose for a call: `"home"`, `"proj-<id>"`, or, for a code session,
/// `{"key", "workspace": "e_<id>", "vars": {..}}` (an environment with a workspace of its own).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvChoice {
    pub key: String,
    pub workspace: Option<String>,
    #[serde(default)]
    pub vars: BTreeMap<String, String>,
}

impl EnvChoice {
    pub fn key(key: impl Into<String>) -> EnvChoice {
        EnvChoice {
            key: key.into(),
            workspace: None,
            vars: BTreeMap::new(),
        }
    }

    /// As sent on the wire: a plain key stays the string older daemons read.
    pub fn to_value(&self) -> Value {
        if self.workspace.is_none() && self.vars.is_empty() {
            return Value::String(self.key.clone());
        }
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    /// `None`: nothing usable.
    pub fn parse(v: Value) -> Option<EnvChoice> {
        let c = match v {
            Value::String(k) => EnvChoice::key(k),
            other => serde_json::from_value(other).ok()?,
        };
        let own = c
            .workspace
            .as_deref()
            .is_none_or(|w| w.starts_with(crate::client::ENV_WORKSPACE_PREFIX) && valid_key(w));
        (own && valid_key(&c.key)).then_some(c)
    }
}

pub struct EnvPlan {
    /// Variables to add to the environment of the call (`PATH` included, built on `base_path`).
    pub vars: Vec<(String, String)>,
}

/// Names of the variables an environment sets: how a background process picks them (and only them)
/// out of the call's extra environment, which also carries secrets for foreground calls.
pub fn is_env_var(name: &str) -> bool {
    // Enterprise package registries (`registries:` of the server config), passed with the call's secrets.
    name.starts_with("npm_config_//")
        || matches!(
            name,
            "NPM_CONFIG_REGISTRY"
                | "PIP_INDEX_URL"
                | "UV_INDEX_URL"
                | "UV_DEFAULT_INDEX"
                | "GOPROXY"
                | "NODE_EXTRA_CA_CERTS"
                | "PIP_CERT"
                | "SSL_CERT_FILE"
                | "REQUESTS_CA_BUNDLE"
        )
        || matches!(
            name,
            "PATH"
                | "NEO_ENV_DIR"
                | "NPM_CONFIG_PREFIX"
                | "npm_config_cache"
                | "PIP_CACHE_DIR"
                | "PIP_DISABLE_PIP_VERSION_CHECK"
                | "VIRTUAL_ENV"
                | "PIP_REQUIRE_VIRTUALENV"
        )
}

/// `home` or `proj-<id>`: lowercase letters, digits, `-` and `_`, at most 64.
pub fn valid_key(k: &str) -> bool {
    !k.is_empty()
        && k.len() <= 64
        && k.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_'))
}

fn lock() -> &'static tokio::sync::Mutex<()> {
    static L: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    L.get_or_init(|| tokio::sync::Mutex::new(()))
}

pub(super) fn mkdir(p: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(p)
}

/// Creates (once) and describes the environment `key` of the workspace `home`. A venv that cannot
/// be created (no `venv` module, no space) is left out and the call goes on without it.
pub async fn prepare(
    home: &Path,
    key: &str,
    base_path: &str,
    python: Option<&Path>,
) -> Result<EnvPlan, String> {
    if !valid_key(key) {
        return Err("invalid environment key".into());
    }
    let root: PathBuf = home.join(".neo-envs").join(key);
    for d in ["node/bin", "pip-cache", "npm-cache"] {
        mkdir(&root.join(d)).map_err(|e| format!("cannot create the environment: {e}"))?;
    }
    let venv = root.join("venv");
    let venv_python = venv.join("bin/python");
    if !venv_python.exists() {
        if let Some(py) = python {
            // One creation at a time: two first calls must not both write the same folder.
            let _g = lock().lock().await;
            if !venv_python.exists() {
                let _ = std::fs::remove_dir_all(&venv);
                let mut cmd = tokio::process::Command::new(py);
                cmd.arg("-I")
                    .arg("-m")
                    .arg("venv")
                    .arg(&venv)
                    .env_clear()
                    .env("PATH", base_path)
                    .env("HOME", home)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .kill_on_drop(true);
                let ok = match cmd.spawn() {
                    Ok(mut c) => matches!(
                        tokio::time::timeout(VENV_TIMEOUT, c.wait()).await,
                        Ok(Ok(s)) if s.success()
                    ),
                    Err(_) => false,
                };
                if !ok {
                    let _ = std::fs::remove_dir_all(&venv);
                }
            }
        }
    }
    let has_venv = venv_python.exists();
    let s = |p: &Path| p.to_string_lossy().into_owned();
    let mut path = String::new();
    if has_venv {
        path.push_str(&format!("{}:", s(&venv.join("bin"))));
    }
    path.push_str(&format!("{}:{base_path}", s(&root.join("node/bin"))));
    let mut vars = vec![
        ("PATH".to_owned(), path),
        ("NEO_ENV_DIR".to_owned(), s(&root)),
        ("NPM_CONFIG_PREFIX".to_owned(), s(&root.join("node"))),
        ("npm_config_cache".to_owned(), s(&root.join("npm-cache"))),
        ("PIP_CACHE_DIR".to_owned(), s(&root.join("pip-cache"))),
        ("PIP_DISABLE_PIP_VERSION_CHECK".to_owned(), "1".to_owned()),
    ];
    if has_venv {
        vars.push(("VIRTUAL_ENV".to_owned(), s(&venv)));
        vars.push(("PIP_REQUIRE_VIRTUALENV".to_owned(), "1".to_owned()));
        vars.push((PYTHON_VAR.to_owned(), s(&venv_python)));
    }
    Ok(EnvPlan { vars })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_plain() {
        for ok in ["home", "proj-ab12", "a_b-c"] {
            assert!(valid_key(ok), "{ok}");
        }
        for bad in ["", "../x", "A", "a/b", "a b", &"x".repeat(65)] {
            assert!(!valid_key(bad), "{bad:?}");
        }
    }

    #[tokio::test]
    async fn the_environment_is_created_once_and_describes_its_paths() {
        let home = tempfile::tempdir().unwrap();
        let py = super::super::code::find_python();
        let a = prepare(home.path(), "proj-1", "/usr/bin:/bin", py.as_deref())
            .await
            .unwrap();
        let get =
            |p: &EnvPlan, k: &str| p.vars.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        let root = home.path().join(".neo-envs/proj-1");
        assert!(root.join("node/bin").is_dir() && root.join("npm-cache").is_dir());
        assert_eq!(
            get(&a, "NPM_CONFIG_PREFIX").unwrap(),
            root.join("node").to_string_lossy()
        );
        let path = get(&a, "PATH").unwrap();
        assert!(path.contains("/node/bin:/usr/bin:/bin"), "{path}");
        if py.is_some() && root.join("venv/bin/python").exists() {
            assert!(
                path.starts_with(&format!("{}/venv/bin:", root.display())),
                "{path}"
            );
            assert_eq!(
                get(&a, "VIRTUAL_ENV").unwrap(),
                root.join("venv").to_string_lossy()
            );
            assert_eq!(get(&a, "PIP_REQUIRE_VIRTUALENV").unwrap(), "1");
            // A second call reuses it (no new creation, same answer).
            let mtime = std::fs::metadata(root.join("venv/pyvenv.cfg"))
                .unwrap()
                .modified()
                .unwrap();
            let b = prepare(home.path(), "proj-1", "/usr/bin:/bin", py.as_deref())
                .await
                .unwrap();
            assert_eq!(a.vars, b.vars);
            assert_eq!(
                std::fs::metadata(root.join("venv/pyvenv.cfg"))
                    .unwrap()
                    .modified()
                    .unwrap(),
                mtime
            );
        }
        // Another project (or profile home) has its own.
        let c = prepare(home.path(), "home", "/usr/bin:/bin", None)
            .await
            .unwrap();
        assert_ne!(get(&a, "NEO_ENV_DIR"), get(&c, "NEO_ENV_DIR"));
        assert!(get(&c, "VIRTUAL_ENV").is_none(), "no python given: no venv");
        assert!(prepare(home.path(), "../x", "/bin", None).await.is_err());
    }

    #[test]
    fn a_choice_crosses_the_wire_and_names_only_an_environment_folder() {
        let plain = EnvChoice::key("home");
        assert_eq!(plain.to_value(), Value::String("home".into()));
        assert_eq!(EnvChoice::parse(plain.to_value()), Some(plain));
        let code = EnvChoice {
            key: "code".into(),
            workspace: Some("e_0a1b2c".into()),
            vars: BTreeMap::from([("NODE_ENV".into(), "test".into())]),
        };
        assert_eq!(EnvChoice::parse(code.to_value()), Some(code));
        for bad in ["p_default", "c_1", "e_../x", "e_a/b", ""] {
            let v = serde_json::json!({"key": "code", "workspace": bad, "vars": {}});
            assert_eq!(EnvChoice::parse(v), None, "{bad}");
        }
    }
}
