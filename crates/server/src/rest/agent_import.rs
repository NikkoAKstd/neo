//! `POST /api/import/preview` et `POST /api/import/apply` : reprendre d'un autre agent (hermes-agent ou une
//! sauvegarde de cette appli) son âme (`SOUL.md`), sa mémoire (`MEMORY.md`, `USER.md`) et ses skills, depuis un zip
//! de son dossier (`?profile=` : le profil qui reçoit, `default` par défaut). Le corps est le zip lui-même.
//!
//! **Non destructif** : l'aperçu ne change rien ; l'application n'écrit que ce qui n'existe pas encore (un fichier ou
//! une mémoire déjà là est gardé tel quel et signalé). Un fichier dont le texte ressemble à un secret est retenu (son
//! chemin seul est signalé). Chemins relatifs sans `..`, extensions de texte, tailles et nombres bornés (pas de zip
//! bomb : chaque entrée est lue avec une limite). Les conversations passent par `POST /api/sessions/import`.

use std::io::Read;
use std::path::{Path, PathBuf};

use axum::body::{to_bytes, Body};
use axum::extract::State;
use axum::http::{HeaderMap, Request, Uri};
use axum::response::{IntoResponse, Response};
use neo_extensions::memory::MemoryTarget;
use serde::Serialize;
use serde_json::{json, Value};

use super::settings::done;
use super::{Params, RestError};
use crate::app::AppState;
use crate::routes_auth::authenticate;

const MAX_ZIP: usize = 32 * 1024 * 1024;
const MAX_ENTRIES: usize = 4000;
const MAX_FILE: u64 = 512 * 1024;
const TEXT_EXT: [&str; 8] = ["md", "txt", "json", "yaml", "yml", "toml", "py", "sh"];

#[derive(Debug, Clone, Serialize)]
pub struct Item {
    /// Chemin dans le zip.
    pub path: String,
    /// `soul`, `memory`, `user`, `skill`.
    pub kind: &'static str,
    /// Où ça irait (relatif au dossier de données).
    pub target: String,
    pub size: usize,
    /// `new` (sera écrit), `exists` (gardé tel quel), `secret` (retenu), `invalid` (ignoré).
    pub status: &'static str,
    #[serde(skip)]
    pub text: String,
    #[serde(skip)]
    skill_rel: Option<PathBuf>,
}

fn safe_parts(name: &str) -> Option<Vec<String>> {
    if name.contains('\\') || name.starts_with('/') {
        return None;
    }
    let parts: Vec<String> = name
        .split('/')
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .collect();
    (!parts.is_empty()
        && parts
            .iter()
            .all(|p| p != ".." && p != "." && !p.contains('\0')))
    .then_some(parts)
}

/// Le genre d'un chemin du zip, et pour un skill le chemin relatif sous `skills/`.
fn classify(parts: &[String]) -> Option<(&'static str, Option<PathBuf>)> {
    let last = parts.last()?.as_str();
    let n = parts.len();
    if last == "SOUL.md" && n <= 3 {
        return Some(("soul", None));
    }
    if n >= 2 && parts[n - 2] == "memories" {
        match last {
            "MEMORY.md" => return Some(("memory", None)),
            "USER.md" => return Some(("user", None)),
            _ => {}
        }
    }
    let at = parts.iter().position(|p| p == "skills")?;
    let rest = &parts[at + 1..];
    let ext = Path::new(last).extension()?.to_str()?.to_ascii_lowercase();
    (rest.len() >= 2
        && TEXT_EXT.contains(&ext.as_str())
        && rest.iter().all(|p| !p.starts_with('.')))
    .then(|| ("skill", Some(rest.iter().collect())))
}

/// Les éléments du zip, jugés ; `existing` dit si la cible existe déjà.
pub fn plan(
    zip_bytes: &[u8],
    home: &Path,
    profile: &str,
    registry: &neo_store::profiles::ProfileRegistry,
    memory: Option<&neo_extensions::memory::MemoryStore>,
) -> Result<Vec<Item>, String> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(zip_bytes))
        .map_err(|_| "not a valid zip file".to_owned())?;
    if z.len() > MAX_ENTRIES {
        return Err(format!("the zip holds more than {MAX_ENTRIES} entries"));
    }
    let mut items = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for i in 0..z.len() {
        let Ok(mut f) = z.by_index(i) else { continue };
        if f.is_dir() || f.is_symlink() {
            continue;
        }
        let name = f.name().map(|n| n.to_string()).unwrap_or_default();
        let Some(parts) = safe_parts(&name) else {
            continue;
        };
        let Some((kind, skill_rel)) = classify(&parts) else {
            continue;
        };
        let mut buf = Vec::new();
        let _ = (&mut f).take(MAX_FILE + 1).read_to_end(&mut buf);
        let mut item = Item {
            path: name,
            kind,
            target: String::new(),
            size: buf.len(),
            status: "new",
            text: String::new(),
            skill_rel: skill_rel.clone(),
        };
        let Ok(text) = String::from_utf8(buf) else {
            item.status = "invalid";
            items.push(item);
            continue;
        };
        if item.size as u64 > MAX_FILE {
            item.status = "invalid";
            items.push(item);
            continue;
        }
        let (target, exists) = match kind {
            "soul" => {
                let p = registry.dir(profile).join(neo_store::profiles::SOUL_FILE);
                (
                    p.strip_prefix(home)
                        .unwrap_or(&p)
                        .to_string_lossy()
                        .into_owned(),
                    p.exists(),
                )
            }
            "skill" => {
                let p = home.join("skills").join(skill_rel.as_ref().unwrap());
                (
                    format!("skills/{}", skill_rel.as_ref().unwrap().display()),
                    p.exists(),
                )
            }
            _ => {
                let t = if kind == "memory" {
                    MemoryTarget::Memory
                } else {
                    MemoryTarget::User
                };
                let has = memory
                    .and_then(|m| m.read_text(t).ok())
                    .is_some_and(|c| !c.trim().is_empty());
                (
                    format!("profiles/{profile}/memories/{}", t.file_name()),
                    has,
                )
            }
        };
        item.target = target;
        if !seen.insert(item.target.clone()) {
            continue; // the same destination twice in the zip: the first one wins
        }
        item.status = if crate::backup::looks_secret(&text) {
            "secret"
        } else if exists {
            "exists"
        } else {
            "new"
        };
        item.text = text;
        items.push(item);
    }
    Ok(items)
}

fn counts(items: &[Item]) -> Value {
    let n = |s: &str| items.iter().filter(|i| i.status == s).count();
    json!({"new": n("new"), "exists": n("exists"), "secret": n("secret"), "invalid": n("invalid")})
}

async fn read_zip(req: Request<Body>) -> Result<Vec<u8>, RestError> {
    to_bytes(req.into_body(), MAX_ZIP)
        .await
        .map(|b| b.to_vec())
        .map_err(|_| RestError::bad_request("the zip is too large (32 MiB at most)"))
}

fn profile_of(app: &AppState, uri: &Uri) -> Result<String, RestError> {
    let p = Params::parse(uri.query())?;
    let name = p
        .get("profile")
        .filter(|n| !n.is_empty())
        .unwrap_or("default");
    let name = neo_store::profile::canonical_profile_name(name)
        .map_err(|_| RestError::bad_request("invalid profile"))?;
    if !app.sessions.profiles.exists(&name) {
        return Err(RestError::bad_request("unknown profile"));
    }
    Ok(name)
}

fn home(app: &AppState) -> PathBuf {
    app.db_path.parent().unwrap_or(Path::new(".")).to_path_buf()
}

fn memory_of(
    app: &AppState,
    login: &str,
    profile: &str,
) -> Option<std::sync::Arc<neo_extensions::memory::MemoryStore>> {
    app.sessions
        .extensions
        .as_ref()?
        .memory_of(profile, Some(login))
}

pub(super) async fn preview(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    req: Request<Body>,
) -> Response {
    let login = match authenticate(&app, &headers).await {
        Ok(id) => id.login,
        Err(e) => return e.into_response(),
    };
    done(
        async {
            let profile = profile_of(&app, &uri)?;
            let bytes = read_zip(req).await?;
            let (home, reg, mem) = (
                home(&app),
                app.sessions.profiles.clone(),
                memory_of(&app, &login, &profile),
            );
            let items = tokio::task::spawn_blocking(move || {
                plan(&bytes, &home, &profile, &reg, mem.as_deref())
            })
            .await
            .map_err(|_| RestError::internal())?
            .map_err(|m| RestError::bad_request(&m))?;
            Ok(json!({"items": items, "counts": counts(&items)}))
        }
        .await,
    )
}

pub(super) async fn apply(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    req: Request<Body>,
) -> Response {
    let login = match authenticate(&app, &headers).await {
        Ok(id) => id.login,
        Err(e) => return e.into_response(),
    };
    done(async {
        let profile = profile_of(&app, &uri)?;
        let bytes = read_zip(req).await?;
        let (home, reg, mem) = (home(&app), app.sessions.profiles.clone(), memory_of(&app, &login, &profile));
        let (h2, p2) = (home.clone(), profile.clone());
        let items = tokio::task::spawn_blocking(move || plan(&bytes, &h2, &p2, &reg, mem.as_deref()))
            .await
            .map_err(|_| RestError::internal())?
            .map_err(|m| RestError::bad_request(&m))?;
        let reg = app.sessions.profiles.clone();
        let mem = memory_of(&app, &login, &profile);
        let mut written = 0usize;
        let mut failed = Vec::new();
        for it in items.iter().filter(|i| i.status == "new") {
            let ok = match it.kind {
                "soul" => write_new(&reg.dir(&profile).join(neo_store::profiles::SOUL_FILE), &it.text),
                "skill" => write_new(&home.join("skills").join(it.skill_rel.as_ref().unwrap()), &it.text),
                k => {
                    let t = if k == "memory" { MemoryTarget::Memory } else { MemoryTarget::User };
                    mem.as_ref().is_some_and(|m| m.replace_all(t, &it.text).is_ok())
                }
            };
            if ok {
                written += 1;
            } else {
                failed.push(it.path.clone());
            }
        }
        Ok(json!({"ok": true, "written": written, "failed": failed, "items": items, "counts": counts(&items)}))
    }
    .await)
}

/// Écrit `text` dans un fichier qui n'existe pas (jamais d'écrasement).
fn write_new(path: &Path, text: &str) -> bool {
    use std::io::Write;
    if let Some(d) = path.parent() {
        if std::fs::create_dir_all(d).is_err() {
            return false;
        }
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Vec<String> {
        safe_parts(s).unwrap()
    }

    #[test]
    fn paths_are_classified_and_unsafe_ones_refused() {
        assert_eq!(classify(&p(".neo/SOUL.md")).unwrap().0, "soul");
        assert_eq!(classify(&p(".neo/memories/MEMORY.md")).unwrap().0, "memory");
        assert_eq!(
            classify(&p("profiles/a/memories/USER.md")).unwrap().0,
            "user"
        );
        let (k, rel) = classify(&p(".neo/skills/devops/deploy/SKILL.md")).unwrap();
        assert_eq!(
            (k, rel.unwrap()),
            ("skill", PathBuf::from("devops/deploy/SKILL.md"))
        );
        assert!(classify(&p(".neo/skills/x.png")).is_none());
        assert!(classify(&p(".neo/.env")).is_none());
        assert!(classify(&p("a/b/c/d/SOUL.md")).is_none());
        for bad in ["../x", "/etc/passwd", "a\\b", "a/../b"] {
            assert!(safe_parts(bad).is_none(), "{bad}");
        }
    }
}
