//! Aides communes des tests : fixtures écrites à la main, reprenant la forme des cas upstream.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

/// Écrit `<root>/<segments…>/plugin.yaml` (JSON, qui est du YAML valide) avec un manifest minimal
/// complété par `extra`, et un `__init__.py` vide : renvoie le dossier du plugin.
pub fn write_plugin(root: &Path, segments: &[&str], extra: Value) -> PathBuf {
    let mut dir = root.to_path_buf();
    for s in segments {
        dir.push(s);
    }
    fs::create_dir_all(&dir).unwrap();
    let name = segments.last().unwrap();
    let mut manifest: Map<String, Value> = json!({
        "name": name,
        "version": "0.1.0",
        "description": format!("test {}", segments.join("/")),
    })
    .as_object()
    .unwrap()
    .clone();
    if let Value::Object(extra) = extra {
        manifest.extend(extra);
    }
    fs::write(
        dir.join("plugin.yaml"),
        serde_json::to_string(&Value::Object(manifest)).unwrap(),
    )
    .unwrap();
    fs::write(dir.join("__init__.py"), "def register(ctx):\n    pass\n").unwrap();
    dir
}

pub fn write_json(path: &Path, value: &Value) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, serde_json::to_string(value).unwrap()).unwrap();
}

use neo_plugins::{DiscoveryRoots, PluginManifest};

/// `<tmp>/home` (données), `<tmp>/home/plugins` (utilisateur), `<tmp>/bundled` (fournis).
pub struct World {
    pub _tmp: tempfile::TempDir,
    pub home: PathBuf,
    pub bundled: PathBuf,
}

pub fn world() -> World {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let home = base.join("home");
    let bundled = base.join("bundled");
    fs::create_dir_all(home.join("plugins")).unwrap();
    fs::create_dir_all(&bundled).unwrap();
    World {
        _tmp: tmp,
        home,
        bundled,
    }
}

impl World {
    pub fn user(&self) -> PathBuf {
        self.home.join("plugins")
    }
    pub fn roots(&self) -> DiscoveryRoots {
        DiscoveryRoots {
            bundled: Some(self.bundled.clone()),
            user: self.user(),
            project: None,
        }
    }
    pub fn config(&self, yaml: &str) {
        fs::write(self.home.join("config.yaml"), yaml).unwrap();
    }
    pub fn config_doc(&self) -> Value {
        let t = fs::read_to_string(self.home.join("config.yaml")).unwrap_or_default();
        serde_saphyr::from_str::<Value>(&t).unwrap_or(Value::Null)
    }
    pub fn entries(&self) -> Vec<PluginManifest> {
        let mut diag = neo_plugins::Diagnostics::default();
        neo_plugins::discover_all_plugins(&self.roots(), &mut diag)
    }
}

pub fn names(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

pub mod git {
    //! Dépôts Git locaux hermétiques (config globale et système vides, identité fixe).
    use std::path::Path;
    use std::process::Command;

    fn run(dir: &Path, args: &[&str]) -> String {
        let o = Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "protocol.file.allow=always",
            ])
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .expect("git est requis");
        assert!(
            o.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    }

    pub fn init_repo(dir: &Path) {
        run(dir, &["init", "-q", "-b", "main"]);
    }

    /// Ajoute tout, commite, rend le SHA complet.
    pub fn commit_all(dir: &Path, msg: &str) -> String {
        run(dir, &["add", "-A", "-f"]);
        run(dir, &["commit", "-q", "--allow-empty", "-m", msg]);
        run(dir, &["rev-parse", "HEAD"])
    }

    pub fn git(dir: &Path, args: &[&str]) -> String {
        run(dir, args)
    }
}
