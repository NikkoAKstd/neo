//! `GET /api/profiles/{name}/export` (#175, administrator): one archive with what makes the agent, without its
//! memory, its conversations or its secrets.
//!
//! The archive holds readable text files and a `neo-agent.json` that names the format. Two exports of an agent that
//! did not change are identical: the files are sorted, and the archive holds no date and no owner. A text that looks
//! like a secret stops the export and says where it is.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use axum::extract::rejection::PathRejection;
use axum::extract::{Path as Segment, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use neo_store::config::Role;
use neo_store::profile::DEFAULT_PROFILE;
use serde_json::{json, Value};

use super::RestError;
use crate::app::AppState;
use crate::routes_auth::authenticate;

/// The version of the layout of the archive.
pub(super) const FORMAT: u32 = 1;
pub(super) const MAX_FILE: u64 = 2 * 1024 * 1024;
pub(super) const MAX_FILES: usize = 4000;
pub(super) const MAX_TOTAL: usize = 32 * 1024 * 1024;
/// What may leave with an agent, beside `agents/` and `skills/`. Never the memory, the database or a `.env`.
pub(super) const FILES: [&str; 3] = ["SOUL.md", "profile.yaml", "tests.yaml"];
pub(super) const FOLDERS: [&str; 3] = ["agents", "skills", "assets"];

/// The files of the agent under `dir`, by their path in the archive. The `config.yaml` of the `default` agent is the
/// one of the server: it stays.
pub(super) fn collect(dir: &Path, is_default: bool) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let mut out = BTreeMap::new();
    let mut total = 0;
    let mut wanted: Vec<String> = FILES.iter().map(|f| (*f).to_owned()).collect();
    if !is_default {
        wanted.push("config.yaml".into());
    }
    wanted.extend(FOLDERS.iter().map(|f| (*f).to_owned()));
    while let Some(rel) = wanted.pop() {
        let path = dir.join(&rel);
        // A link is not followed: it could lead out of the agent.
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            for e in std::fs::read_dir(&path).map_err(|_| format!("cannot read {rel}"))? {
                let name = e.map_err(|_| format!("cannot read {rel}"))?.file_name();
                let Some(name) = name.to_str().filter(|n| !n.starts_with('.')) else {
                    continue;
                };
                wanted.push(format!("{rel}/{name}"));
            }
        } else if meta.is_file() {
            if meta.len() > MAX_FILE {
                return Err(format!("{rel} is too large to export"));
            }
            let bytes = std::fs::read(&path).map_err(|_| format!("cannot read {rel}"))?;
            if let Some(n) = std::str::from_utf8(&bytes)
                .ok()
                .and_then(crate::backup::secret_line)
            {
                return Err(format!(
                    "{rel}, line {n}, holds what looks like a secret: remove it, then export again"
                ));
            }
            total += bytes.len();
            out.insert(rel, bytes);
            if out.len() > MAX_FILES || total > MAX_TOTAL {
                return Err("this agent is too large to export".into());
            }
        }
    }
    Ok(out)
}

fn archive(files: &BTreeMap<String, Vec<u8>>) -> std::io::Result<Vec<u8>> {
    let mut tar = tar::Builder::new(Vec::new());
    for (path, bytes) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        header.set_mtime(0);
        header.set_uid(0);
        header.set_gid(0);
        tar.append_data(&mut header, path, bytes.as_slice())?;
    }
    tar.into_inner()
}

/// The YAML of a file of an agent: a YAML file, or the header of a sub-agent.
pub(super) fn yaml_of<'a>(path: &str, text: &'a str) -> Option<&'a str> {
    match path.rsplit_once('.') {
        Some((_, "yaml" | "yml")) => Some(text),
        Some((_, "md")) if path.starts_with("agents/") => {
            let header = text.strip_prefix("---").and_then(|t| t.split_once("\n---"));
            Some(header.map_or("", |h| h.0))
        }
        _ => None,
    }
}

/// What a server must have for this agent to work, read from its YAML files: names only, never a value.
#[derive(Default, serde::Serialize)]
pub(super) struct Needs {
    pub(super) models: BTreeSet<String>,
    pub(super) mcp_servers: BTreeSet<String>,
    /// Names of the variables or secrets it reads: `…_env: NAME` and `${NAME}`.
    secrets: BTreeSet<String>,
    /// Host folders its rights open.
    pub(super) folders: BTreeSet<String>,
}

impl Needs {
    pub(super) fn of(files: &BTreeMap<String, Vec<u8>>) -> Needs {
        let mut needs = Needs::default();
        for (path, bytes) in files {
            let Ok(text) = std::str::from_utf8(bytes) else {
                continue;
            };
            let Some(yaml) = yaml_of(path, text) else {
                continue;
            };
            if let Ok(value) = serde_saphyr::from_str::<Value>(yaml) {
                needs.read("", &value);
            }
        }
        needs
    }

    fn read(&mut self, key: &str, value: &Value) {
        match value {
            Value::Object(map) => {
                if key == "mcp_servers" {
                    self.mcp_servers.extend(map.keys().cloned());
                }
                for (k, v) in map {
                    self.read(k, v);
                }
            }
            Value::Array(list) => {
                for v in list {
                    match v.as_str() {
                        Some(path) if key == "roots" => {
                            self.folders.insert(path.to_owned());
                        }
                        _ => self.read(key, v),
                    }
                }
            }
            Value::String(s) if !s.is_empty() => {
                if matches!(key, "model" | "default_model") && s != "inherit" {
                    self.models.insert(s.clone());
                }
                if key == "path" && s.starts_with('/') {
                    self.folders.insert(s.clone());
                }
                if key.ends_with("_env") && is_name(s) {
                    self.secrets.insert(s.clone());
                }
                let named = s.split("${").skip(1).filter_map(|t| t.split_once('}'));
                self.secrets
                    .extend(named.map(|n| n.0).filter(|n| is_name(n)).map(str::to_owned));
            }
            _ => {}
        }
    }
}

/// The name of a variable, not a value that happens to sit under such a key.
fn is_name(s: &str) -> bool {
    s.len() <= 64
        && s.starts_with(|c: char| c.is_ascii_uppercase())
        && s.chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

/// The archive of the agent `name` whose folder is `dir`.
/// The archive of the agent `name` of this server's data folder, for the command line, and its name.
pub fn export_here(
    config: &neo_store::config::Config,
    name: &str,
) -> Result<(String, Vec<u8>), String> {
    let registry = crate::app::agents_registry(config);
    let name = neo_store::profile::canonical_profile_name(name)
        .ok()
        .filter(|n| registry.exists(n))
        .ok_or_else(|| format!("no agent named `{name}`"))?;
    let bytes = export(&registry.dir(&name), &name)?;
    Ok((name, bytes))
}

pub fn export(dir: &Path, name: &str) -> Result<Vec<u8>, String> {
    let mut files = collect(dir, name == DEFAULT_PROFILE)?;
    let needs = Needs::of(&files);
    let manifest =
        json!({"format": FORMAT, "name": name, "neo": env!("CARGO_PKG_VERSION"), "needs": needs});
    files.insert(
        "neo-agent.json".into(),
        format!("{manifest:#}\n").into_bytes(),
    );
    archive(&files).map_err(|_| "cannot write the archive".into())
}

pub(super) async fn get(
    State(app): State<AppState>,
    headers: HeaderMap,
    name: Result<Segment<String>, PathRejection>,
) -> Response {
    let login = match authenticate(&app, &headers).await {
        Ok(id) => id.login,
        Err(e) => return e.into_response(),
    };
    if app.governance.role(&login).await != Role::Admin {
        return RestError::Detail(
            StatusCode::FORBIDDEN,
            "your role does not allow this".into(),
        )
        .into_response();
    }
    let name = name.map(|Segment(s)| s).unwrap_or_default();
    let Some(name) = neo_store::profile::canonical_profile_name(&name)
        .ok()
        .filter(|n| app.sessions.profiles.exists(n))
    else {
        return RestError::not_found("Profile does not exist.").into_response();
    };
    let dir = app.sessions.profiles.dir(&name);
    let (agent, file) = (name.clone(), format!("{name}.neo-agent.tar"));
    match tokio::task::spawn_blocking(move || export(&dir, &agent)).await {
        Ok(Ok(bytes)) => {
            app.governance
                .audit(&login, "agent.export", &name, "ok", json!({}));
            (
                [
                    (header::CONTENT_TYPE, "application/x-tar".to_owned()),
                    (
                        header::CONTENT_DISPOSITION,
                        format!("attachment; filename=\"{file}\""),
                    ),
                ],
                bytes,
            )
                .into_response()
        }
        Ok(Err(why)) => RestError::Detail(StatusCode::CONFLICT, why).into_response(),
        Err(_) => RestError::internal().into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_needs_name_what_another_server_must_have() {
        let yaml = "default_model: big\nmcp_servers:\n  crm:\n    url: https://crm.example.com/${CRM_HOST}\n    bearer_env: CRM_TOKEN\ntools:\n  roots: [/srv/leases]\n";
        let sub = "---\nname: clerk\nmodel: small\n---\nmodel: not-read\n";
        let files = BTreeMap::from([
            ("config.yaml".to_owned(), yaml.as_bytes().to_vec()),
            ("agents/clerk.md".to_owned(), sub.as_bytes().to_vec()),
        ]);
        let needs = serde_json::to_value(Needs::of(&files)).unwrap();
        assert_eq!(
            needs,
            serde_json::json!({
                "models": ["big", "small"],
                "mcp_servers": ["crm"],
                "secrets": ["CRM_HOST", "CRM_TOKEN"],
                "folders": ["/srv/leases"],
            })
        );
    }

    #[test]
    fn the_archive_holds_the_agent_and_never_its_memory_or_a_secret() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::write(dir.join("SOUL.md"), "You help with leases.\n").unwrap();
        std::fs::write(dir.join("config.yaml"), "model: {}\n").unwrap();
        std::fs::write(dir.join(".env"), "KEY=1\n").unwrap();
        std::fs::create_dir_all(dir.join("memories")).unwrap();
        std::fs::write(dir.join("memories/USER.md"), "private").unwrap();
        std::fs::create_dir_all(dir.join("skills/lease")).unwrap();
        std::fs::write(dir.join("skills/lease/SKILL.md"), "# Lease\n").unwrap();

        let names = |bytes: &[u8]| -> Vec<String> {
            tar::Archive::new(bytes)
                .entries()
                .unwrap()
                .map(|e| e.unwrap().path().unwrap().display().to_string())
                .collect()
        };
        let first = export(dir, "lawyer").unwrap();
        assert_eq!(
            names(&first),
            [
                "SOUL.md",
                "config.yaml",
                "neo-agent.json",
                "skills/lease/SKILL.md"
            ]
        );
        // Nothing changed: the same bytes.
        assert_eq!(export(dir, "lawyer").unwrap(), first);
        // The configuration of the default agent is the server's.
        assert!(!names(&export(dir, "default").unwrap()).contains(&"config.yaml".to_owned()));

        let token = format!("token: ghp_{}\n", "a1B2".repeat(9));
        std::fs::write(dir.join("skills/lease/SKILL.md"), token).unwrap();
        let why = export(dir, "lawyer").unwrap_err();
        assert!(why.contains("skills/lease/SKILL.md, line "), "{why}");
    }
}
