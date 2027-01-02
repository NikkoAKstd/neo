//! `POST /api/agent-import/preview` (#175, administrator): what an agent archive holds and what it would change here.
//! **Nothing is written**: the archive is read in memory and dropped.
//!
//! An archive is refused whole when it holds anything `GET /api/profiles/{name}/export` would not have written: another
//! path, a link, a file too large, a text that looks like a secret, or a format newer than this server knows. The
//! needs are read again from the files: what the archive says of itself is not trusted.

use neo_extensions::skills::diff::unified_diff;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Component, Path};

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use neo_store::config::{Config, Role};
use neo_store::profile::DEFAULT_PROFILE;
use neo_store::profiles::{NewProfile, ProfileRegistry};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::agent_export::{
    collect, yaml_of, Needs, FILES, FOLDERS, FORMAT, MAX_FILE, MAX_FILES, MAX_TOTAL,
};
use super::RestError;
use crate::app::AppState;
use crate::routes_auth::authenticate;

const MANIFEST: &str = "neo-agent.json";
/// The files, their headers and the padding of a tar.
pub(super) const MAX_BODY: usize = MAX_TOTAL + MAX_FILES * 1024;

/// The path of an entry as an export writes it, or `None`.
fn allowed(path: &Path) -> Option<String> {
    let mut parts = Vec::new();
    for part in path.components() {
        match part {
            Component::Normal(p) => parts.push(p.to_str().filter(|p| !p.starts_with('.'))?),
            _ => return None,
        }
    }
    let ok = match parts.as_slice() {
        [one] => FILES.contains(one) || *one == "config.yaml" || *one == MANIFEST,
        [first, ..] => FOLDERS.contains(first),
        [] => false,
    };
    ok.then(|| parts.join("/"))
}

/// The files of an archive by their path, or why it is refused.
fn read(bytes: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let bad = || "this is not an agent archive".to_owned();
    let mut out = BTreeMap::new();
    let mut total = 0;
    let mut archive = tar::Archive::new(bytes);
    for entry in archive.entries().map_err(|_| bad())? {
        let mut entry = entry.map_err(|_| bad())?;
        let path = entry.path().map_err(|_| bad())?.into_owned();
        let shown = path.display().to_string();
        if !entry.header().entry_type().is_file() {
            return Err(format!("{shown} is not a plain file"));
        }
        let name = allowed(&path).ok_or_else(|| format!("{shown} is not part of an agent"))?;
        if entry.size() > MAX_FILE {
            return Err(format!("{name} is too large"));
        }
        let mut data = Vec::new();
        entry.read_to_end(&mut data).map_err(|_| bad())?;
        total += data.len();
        // The manifest names the secrets an agent reads: an export does not check it either.
        if name != MANIFEST && std::str::from_utf8(&data).is_ok_and(crate::backup::looks_secret) {
            return Err(format!("{name} holds what looks like a secret"));
        }
        if out.insert(name.clone(), data).is_some() {
            return Err(format!("{name} is there twice"));
        }
        if out.len() > MAX_FILES || total > MAX_TOTAL {
            return Err("this archive is too large".into());
        }
    }
    Ok(out)
}

/// The name the archive gives its agent, once its format is one this server reads.
fn named(files: &BTreeMap<String, Vec<u8>>) -> Result<String, String> {
    let manifest: Value = files
        .get(MANIFEST)
        .and_then(|b| serde_json::from_slice(b).ok())
        .ok_or("this is not an agent archive")?;
    match manifest["format"].as_u64() {
        Some(f) if f >= 1 && f <= u64::from(FORMAT) => {}
        Some(_) => return Err("this file was made by a newer neo: update this server".into()),
        None => return Err("this is not an agent archive".into()),
    }
    manifest["name"]
        .as_str()
        .and_then(|n| neo_store::profile::canonical_profile_name(n).ok())
        .ok_or_else(|| "the name of the agent is not valid".to_owned())
}

/// What this server has, by name.
struct Here<'a> {
    model: &'a dyn Fn(&str) -> bool,
    mcp_server: &'a dyn Fn(&str) -> bool,
}

/// What the agent asks for that this server does not have: models it names, folders it opens and MCP servers (their
/// definition, if the agent has its own, is in the rights, which an import does not write). Whether a secret is set
/// cannot be told from here.
fn missing(needs: &Needs, here: &Here) -> Value {
    let models: Vec<&String> = needs.models.iter().filter(|m| !(here.model)(m)).collect();
    let mcp_servers: Vec<&String> = needs
        .mcp_servers
        .iter()
        .filter(|s| !(here.mcp_server)(s))
        .collect();
    let folders: Vec<&String> = needs
        .folders
        .iter()
        .filter(|f| !Path::new(f).is_dir())
        .collect();
    json!({"models": models, "folders": folders, "mcp_servers": mcp_servers})
}

/// What `files` would change in `current` (the agent of that name here, if there is one), and what they need.
fn compare(
    name: &str,
    mut files: BTreeMap<String, Vec<u8>>,
    current: Option<BTreeMap<String, Vec<u8>>>,
    here: &Here,
) -> Value {
    let needs = Needs::of(&files);
    files.remove(MANIFEST);
    let exists = current.is_some();
    let current = current.unwrap_or_default();
    let mut changes: BTreeMap<&str, &str> = files
        .iter()
        .map(|(path, data)| {
            let what = match current.get(path) {
                None => "new",
                Some(old) if old == data => "same",
                Some(_) => "changed",
            };
            (path.as_str(), what)
        })
        .collect();
    for path in current.keys().filter(|p| !files.contains_key(*p)) {
        changes.insert(path, "only_here");
    }
    let text = |data: &Vec<u8>| String::from_utf8_lossy(data).into_owned();
    let changes: Vec<Value> = changes
        .iter()
        .map(|(path, what)| {
            let mut entry = json!({"path": path, "status": what});
            // The lines that an import would change.
            if let (Some(old), Some(new)) = (current.get(*path), files.get(*path)) {
                if old != new {
                    entry["diff"] = json!(unified_diff(path, &text(old), &text(new)));
                }
            }
            entry
        })
        .collect();
    let missing = missing(&needs, here);
    json!({"name": name, "exists": exists, "files": changes, "needs": needs, "missing": missing})
}

/// What the archive holds and would change among `profiles`, with the models `known` there.
fn examine(bytes: &[u8], profiles: &ProfileRegistry, here: &Here) -> Result<Value, String> {
    let files = read(bytes)?;
    let name = named(&files)?;
    let current = if profiles.exists(&name) {
        Some(collect(&profiles.dir(&name), name == DEFAULT_PROFILE)?)
    } else {
        None
    };
    Ok(compare(&name, files, current, here))
}

/// The files of `dir` that an archive would not take: everything an export does not write, dot files apart.
fn strays(dir: &Path) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        let known = match name.as_str() {
            MANIFEST | "config.yaml" => kind.is_file(),
            n => (FILES.contains(&n) && kind.is_file()) || (FOLDERS.contains(&n) && kind.is_dir()),
        };
        if !name.starts_with('.') && !known {
            out.push(name);
        }
    }
    out.sort();
    Ok(out)
}

/// An agent kept as a folder (#185), checked without a server: the layout of an unpacked export, no secret, YAML
/// that can be read. Returns its files and what it asks of a server.
pub fn check_folder(dir: &Path) -> Result<Value, String> {
    let strays = strays(dir)?;
    if !strays.is_empty() {
        return Err(format!("not part of an agent: {}", strays.join(", ")));
    }
    let mut files = collect(dir, false)?;
    if files.is_empty() {
        return Err(format!("{}: no agent file here", dir.display()));
    }
    for (path, bytes) in &files {
        if let Some(text) = std::str::from_utf8(bytes)
            .ok()
            .and_then(|t| yaml_of(path, t))
        {
            serde_saphyr::from_str::<Value>(text).map_err(|e| format!("{path}: {e}"))?;
        }
    }
    if let Ok(manifest) = std::fs::read(dir.join(MANIFEST)) {
        files.insert(MANIFEST.into(), manifest);
        named(&files)?;
    }
    let needs = Needs::of(&files);
    files.remove(MANIFEST);
    Ok(json!({"files": files.keys().collect::<Vec<_>>(), "needs": needs}))
}

/// [`examine`] on this server's data folder, for the command line. Nothing is written.
pub fn examine_here(config: &Config, bytes: &[u8]) -> Result<Value, String> {
    let models = config.effective_models();
    let here = Here {
        model: &|m: &str| models.contains_key(m),
        mcp_server: &|s: &str| config.mcp.enabled && config.mcp_servers.contains_key(s),
    };
    examine(bytes, &crate::app::agents_registry(config), &here)
}

/// Writes a NEW agent from the archive, on this server's data folder: persona, description, test cases and
/// sub-agents. Rights (`config.yaml`), skills and assets are left out. An agent of that name is never touched.
/// With `update`, an agent of that name gets those files in place of its own; what the archive does not hold stays.
/// `models` replaces a model the files name by one of this server (old name, new name).
pub fn import_here(
    config: &Config,
    bytes: &[u8],
    update: bool,
    models: &BTreeMap<String, String>,
) -> Result<Value, String> {
    let mut missing = examine_here(config, bytes)?["missing"].clone();
    let known = config.effective_models();
    if let Some(m) = models.values().find(|m| !known.contains_key(*m)) {
        return Err(format!(
            "this server has no model `{m}`: nothing was written"
        ));
    }
    let registry = crate::app::agents_registry(config);
    let mut done = import_into(&registry, bytes, update, models)?;
    if let Some(list) = missing["models"].as_array_mut() {
        list.retain(|m| !m.as_str().is_some_and(|m| models.contains_key(m)));
    }
    done["missing"] = missing;
    Ok(done)
}

fn import_into(
    profiles: &ProfileRegistry,
    bytes: &[u8],
    update: bool,
    models: &BTreeMap<String, String>,
) -> Result<Value, String> {
    let mut files = read(bytes)?;
    remap(&mut files, models)?;
    let name = named(&files)?;
    if profiles.exists(&name) {
        if !update || name == DEFAULT_PROFILE {
            return Err(format!(
                "there is already an agent `{name}` here: nothing was written"
            ));
        }
        return replace_in(profiles, &name, &files);
    }
    let new = NewProfile {
        name: name.clone(),
        ..NewProfile::default()
    };
    profiles.create(new, &[]).map_err(|e| e.to_string())?;
    match write_into(profiles, &name, &files) {
        Ok((written, left)) => Ok(json!({"name": name, "written": written, "left": left})),
        Err(why) => {
            // All or nothing.
            let _ = profiles.delete(&name);
            Err(why)
        }
    }
}

/// Writes `new` where a file names the model `old` (`model:` and `default_model:`). The rights are not written, so not
/// touched. An error when a name could not be replaced: nothing is written then.
fn remap(
    files: &mut BTreeMap<String, Vec<u8>>,
    models: &BTreeMap<String, String>,
) -> Result<(), String> {
    for (path, bytes) in files.iter_mut() {
        if path == "config.yaml" || path == MANIFEST || models.is_empty() {
            continue;
        }
        let Ok(text) = std::str::from_utf8(bytes) else {
            continue;
        };
        let Some(yaml) = yaml_of(path, text) else {
            continue;
        };
        let new: String = yaml
            .split_inclusive('\n')
            .map(|line| replaced_line(line, models))
            .collect();
        let text = text.replacen(yaml, &new, 1);
        let mut one = BTreeMap::new();
        one.insert(path.clone(), text.clone().into_bytes());
        let left = Needs::of(&one).models;
        if let Some(old) = models.keys().find(|o| left.contains(*o)) {
            return Err(format!(
                "{path}: the model `{old}` could not be replaced: write it as `model: {old}` on its own line"
            ));
        }
        *bytes = text.into_bytes();
    }
    Ok(())
}

/// `line` with its model replaced, when it is a `model:` or `default_model:` line of one.
fn replaced_line(line: &str, models: &BTreeMap<String, String>) -> String {
    let body = line.trim_end_matches(['\n', '\r']);
    let Some((key, value)) = body.split_once(':') else {
        return line.to_owned();
    };
    let name = key.trim_start().trim_start_matches("- ").trim_start();
    if !matches!(name, "model" | "default_model") {
        return line.to_owned();
    }
    let value = value.split(" #").next().unwrap_or_default().trim();
    let value = value.trim_matches(['"', '\'']);
    match models.get(value) {
        // A JSON string is a YAML one: no name can change the meaning of the line.
        Some(new) => format!("{key}: {}{}", json!(new), &line[body.len()..]),
        None => line.to_owned(),
    }
}

/// In the folder of the agent: the files the last update replaced.
const KEPT: &str = "before-import";

/// Writes the files of the archive over those of an existing agent, all or none.
fn replace_in(
    profiles: &ProfileRegistry,
    name: &str,
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<Value, String> {
    let dir = profiles.dir(name);
    let before: Vec<(&String, Option<Vec<u8>>)> = files
        .keys()
        .filter(|p| *p != MANIFEST)
        .map(|p| (p, std::fs::read(dir.join(p)).ok()))
        .collect();
    match write_into(profiles, name, files) {
        Ok((written, left)) => {
            // What was changed here is not lost: a copy of each file the import replaced with another text.
            let mut replaced = Vec::new();
            for (path, old) in &before {
                let Some(old) = old else { continue };
                if std::fs::read(dir.join(path)).ok().as_ref() == Some(old) {
                    continue;
                }
                let kept = dir.join(KEPT).join(path);
                kept.parent()
                    .map_or(Ok(()), std::fs::create_dir_all)
                    .and_then(|()| std::fs::write(&kept, old))
                    .map_err(|e| {
                        format!("{path} was replaced, and its copy could not be kept: {e}")
                    })?;
                replaced.push(path.as_str());
            }
            Ok(json!({
                "name": name, "updated": true, "written": written, "left": left,
                "replaced": replaced,
            }))
        }
        Err(why) => {
            for (path, old) in before {
                let path = dir.join(path);
                match old {
                    Some(data) => {
                        let _ = std::fs::write(path, data);
                    }
                    None => {
                        let _ = std::fs::remove_file(path);
                    }
                }
            }
            Err(why)
        }
    }
}

type Written = (Vec<String>, Vec<String>);

fn write_into(
    profiles: &ProfileRegistry,
    name: &str,
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<Written, String> {
    let dir = profiles.dir(name);
    let (mut written, mut left) = (Vec::new(), Vec::new());
    for (path, data) in files.iter().filter(|(p, _)| *p != MANIFEST) {
        let sub = path
            .strip_prefix("agents/")
            .and_then(|f| f.strip_suffix(".md"))
            .filter(|f| !f.contains('/'));
        let text = || std::str::from_utf8(data).map_err(|_| format!("{path} is not a text"));
        if path == "SOUL.md" {
            profiles
                .set_soul(name, text()?)
                .map_err(|e| e.to_string())?;
        } else if path == "profile.yaml" || path == "tests.yaml" {
            std::fs::write(dir.join(path), text()?).map_err(|e| format!("{path}: {e}"))?;
        } else if let Some(agent) = sub {
            crate::subagents::agents::save(&dir, agent, text()?)
                .map_err(|e| format!("{path}: {e}"))?;
        } else {
            left.push(path.clone());
            continue;
        }
        written.push(path.clone());
    }
    Ok((written, left))
}

pub(super) async fn preview(
    State(app): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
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
    let profiles = app.sessions.profiles.clone();
    let models = app.sessions.mcfg().effective_models();
    let available: Vec<String> = models.keys().cloned().collect();
    let config = app.sessions.mcfg();
    let servers: BTreeSet<String> = match config.mcp.enabled {
        true => config.mcp_servers.keys().cloned().collect(),
        false => BTreeSet::new(),
    };
    let done = tokio::task::spawn_blocking(move || {
        let here = Here {
            model: &|m: &str| models.contains_key(m),
            mcp_server: &|s: &str| servers.contains(s),
        };
        examine(&body, &profiles, &here)
    })
    .await;
    match done {
        Ok(Ok(mut v)) => {
            v["available_models"] = json!(available);
            Json(v).into_response()
        }
        Ok(Err(why)) => RestError::Detail(StatusCode::BAD_REQUEST, why).into_response(),
        Err(_) => RestError::internal().into_response(),
    }
}

#[derive(serde::Deserialize)]
pub(super) struct CreateParams {
    #[serde(default)]
    update: bool,
    /// A JSON object, old model name to the one of this server.
    #[serde(default)]
    models: String,
}

/// `POST /api/agent-import[?update=true]`: writes the agent of the archive. Administrators only.
pub(super) async fn create(
    State(app): State<AppState>,
    headers: HeaderMap,
    Query(p): Query<CreateParams>,
    body: Bytes,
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
    let models: BTreeMap<String, String> = match p.models.is_empty() {
        true => BTreeMap::new(),
        false => match serde_json::from_str(&p.models) {
            Ok(m) => m,
            Err(_) => {
                return RestError::Detail(StatusCode::BAD_REQUEST, "invalid `models`".into())
                    .into_response()
            }
        },
    };
    let known = app.sessions.mcfg().effective_models();
    if let Some(m) = models.values().find(|m| !known.contains_key(*m)) {
        let why = format!("this server has no model `{m}`: nothing was written");
        return RestError::Detail(StatusCode::BAD_REQUEST, why).into_response();
    }
    let profiles = app.sessions.profiles.clone();
    let sha256 = Sha256::digest(&body)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let done =
        tokio::task::spawn_blocking(move || import_into(&profiles, &body, p.update, &models)).await;
    match done {
        Ok(Ok(v)) => {
            let agent = v["name"].as_str().unwrap_or_default();
            app.governance.audit(
                &login,
                "agent.import",
                agent,
                "ok",
                json!({"sha256": sha256, "updated": v["updated"] == true}),
            );
            Json(v).into_response()
        }
        Ok(Err(why)) => RestError::Detail(StatusCode::BAD_REQUEST, why).into_response(),
        Err(_) => RestError::internal().into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::agent_export::export;
    use super::*;

    fn tar_of(path: &str, data: &[u8], kind: tar::EntryType) -> Vec<u8> {
        let mut tar = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(kind);
        header.set_size(data.len() as u64);
        // The name is written as given: the builder would refuse a step up.
        header.as_mut_bytes()[..path.len()].copy_from_slice(path.as_bytes());
        header.set_cksum();
        tar.append(&header, data).unwrap();
        tar.into_inner().unwrap()
    }

    #[test]
    fn an_export_is_read_back_and_compared() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("SOUL.md"), "one\n").unwrap();
        std::fs::write(tmp.path().join("config.yaml"), "default_model: big\n").unwrap();
        let files = read(&export(tmp.path(), "lawyer").unwrap()).unwrap();
        assert_eq!(named(&files).unwrap(), "lawyer");
        let mut current = files.clone();
        current.remove(MANIFEST);
        current.insert("SOUL.md".into(), b"two\n".to_vec());
        current.insert("profile.yaml".into(), b"x\n".to_vec());
        let v = compare(
            "lawyer",
            files,
            Some(current),
            &Here {
                model: &|_| false,
                mcp_server: &|_| false,
            },
        );
        let diff = v["files"][0]["diff"].as_str().unwrap();
        assert!(diff.contains("-two") && diff.contains("+one"), "{diff}");
        let statuses: Vec<(&str, &str)> = v["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| (f["path"].as_str().unwrap(), f["status"].as_str().unwrap()))
            .collect();
        assert_eq!(
            statuses,
            [
                ("SOUL.md", "changed"),
                ("config.yaml", "same"),
                ("profile.yaml", "only_here"),
            ]
        );
        assert_eq!(v["needs"]["models"], json!(["big"]));
        assert_eq!(v["missing"]["models"], json!(["big"]));
    }

    #[test]
    fn what_an_export_never_writes_is_refused() {
        use tar::EntryType;
        for path in [
            "../x",
            "/etc/passwd",
            ".env",
            "memories/USER.md",
            "skills/../.env",
        ] {
            let why = read(&tar_of(path, b"x", EntryType::Regular)).unwrap_err();
            assert!(why.contains("not part of an agent"), "{path}: {why}");
        }
        let link = read(&tar_of("SOUL.md", b"", EntryType::Symlink)).unwrap_err();
        assert!(link.contains("not a plain file"), "{link}");
        let token = format!("token: ghp_{}\n", "a1B2".repeat(9));
        let why = read(&tar_of("SOUL.md", token.as_bytes(), EntryType::Regular)).unwrap_err();
        assert!(why.contains("secret"), "{why}");
        let newer = read(&tar_of(
            MANIFEST,
            br#"{"format": 99, "name": "a"}"#,
            EntryType::Regular,
        ));
        assert!(named(&newer.unwrap()).unwrap_err().contains("newer"));
    }

    #[test]
    fn an_import_writes_a_new_agent_and_leaves_its_rights_out() {
        let from = tempfile::tempdir().unwrap();
        std::fs::write(from.path().join("SOUL.md"), "one\n").unwrap();
        std::fs::write(from.path().join("config.yaml"), "default_model: big\n").unwrap();
        let bytes = export(from.path(), "lawyer").unwrap();
        let here = tempfile::tempdir().unwrap();
        let config = Config::load(here.path()).unwrap();
        let v = import_here(&config, &bytes, false, &BTreeMap::new()).unwrap();
        assert_eq!(v["written"], json!(["SOUL.md"]));
        assert_eq!(v["left"], json!(["config.yaml"]));
        assert_eq!(v["missing"]["models"], json!(["big"]));
        let registry = crate::app::agents_registry(&config);
        assert_eq!(registry.soul("lawyer").unwrap(), "one");
        assert!(import_here(&config, &bytes, false, &BTreeMap::new())
            .unwrap_err()
            .contains("already an agent"));
    }

    #[test]
    fn an_agent_of_that_name_is_only_replaced_when_asked() {
        let home = tempfile::tempdir().unwrap();
        let profiles = ProfileRegistry::new(home.path());
        let new = NewProfile {
            name: "lawyer".into(),
            ..NewProfile::default()
        };
        profiles.create(new, &[]).unwrap();
        profiles.set_soul("lawyer", "New soul.").unwrap();
        let name = "lawyer".to_owned();
        let bytes = export(&profiles.dir(&name), &name).unwrap();
        profiles.set_soul(&name, "Changed here.").unwrap();
        std::fs::write(profiles.dir(&name).join("tests.yaml"), "cases: []").unwrap();

        assert!(import_into(&profiles, &bytes, false, &BTreeMap::new()).is_err());
        let done = import_into(&profiles, &bytes, true, &BTreeMap::new()).unwrap();
        assert_eq!(done["updated"], true);
        let dir = profiles.dir(&name);
        let soul = std::fs::read_to_string(dir.join("SOUL.md")).unwrap();
        assert!(soul.contains("New soul."), "{soul}");
        // The text changed here is kept, and named.
        assert_eq!(done["replaced"], serde_json::json!(["SOUL.md"]));
        let kept = std::fs::read_to_string(dir.join("before-import/SOUL.md")).unwrap();
        assert!(kept.contains("Changed here."), "{kept}");
        // What the archive does not hold stays.
        assert!(dir.join("tests.yaml").exists());
    }

    #[test]
    fn a_folder_is_checked_without_a_server() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::write(dir.join("SOUL.md"), "You help.\n").unwrap();
        std::fs::write(dir.join(".gitignore"), "*\n").unwrap();
        std::fs::write(dir.join("config.yaml"), "model: big\n").unwrap();
        let v = check_folder(dir).unwrap();
        assert_eq!(v["needs"]["models"][0], "big", "{v}");
        std::fs::write(dir.join("config.yaml"), "a: [\n").unwrap();
        assert!(check_folder(dir).unwrap_err().starts_with("config.yaml"));
        std::fs::write(dir.join("config.yaml"), "a: 1\n").unwrap();
        std::fs::write(dir.join("notes.txt"), "x").unwrap();
        assert!(check_folder(dir).unwrap_err().contains("notes.txt"));
    }

    #[test]
    fn a_model_the_server_lacks_is_replaced_in_the_files_that_are_written() {
        let models: BTreeMap<String, String> = [("big".to_owned(), "small".to_owned())].into();
        let mut files: BTreeMap<String, Vec<u8>> = [
            ("profile.yaml", "model: big\ndescription: big\n"),
            (
                "agents/a.md",
                "---\nname: a\nmodel: 'big' # the old one\n---\nmodel: big\n",
            ),
            ("config.yaml", "default_model: big\n"),
        ]
        .into_iter()
        .map(|(p, t)| (p.to_owned(), t.as_bytes().to_vec()))
        .collect();
        remap(&mut files, &models).unwrap();
        let text = |p: &str| String::from_utf8(files[p].clone()).unwrap();
        assert_eq!(text("profile.yaml"), "model: \"small\"\ndescription: big\n");
        // The body of a sub-agent is words, not settings.
        assert_eq!(
            text("agents/a.md"),
            "---\nname: a\nmodel: \"small\"\n---\nmodel: big\n"
        );
        assert_eq!(text("config.yaml"), "default_model: big\n");
        files.insert("profile.yaml".into(), b"x: {model: big}\n".to_vec());
        assert!(remap(&mut files, &models).is_err());
    }
}
