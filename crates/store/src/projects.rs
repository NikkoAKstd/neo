//! Projects (tables `projects`, `project_folders` and `project_shares`), kept per profile.
//!
//! A project belongs to one profile, its OWNER, who alone changes, shares or deletes it. It can be
//! shared with chosen profiles or with all of them ([`SHARE_ALL`]): they see it and open their own
//! sessions in its folders. Sessions and files are never shared.
//!
//! A project is a name and an ordered list of absolute host folders. The store
//! only persists; which sessions belong to which project is decided by the
//! caller from each session's `cwd` ([`folder_contains`]).

use crate::sessions::now_ms;
use crate::sql::{params, Connection, OptionalExtension};
use crate::{checkout, Result, Store, StoreError};

/// Most folders one project may hold.
pub const MAX_PROJECT_FOLDERS: usize = 32;
const MAX_NAME_BYTES: usize = 400;
const MAX_PATH_BYTES: usize = 4096;
const MAX_META_BYTES: usize = 64;
const ID_ATTEMPTS: usize = 16;
/// `project_shares.profile` for "every profile".
pub const SHARE_ALL: &str = "*";
/// Most profiles one project may be shared with by name.
pub const MAX_PROJECT_SHARES: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    /// `p_<hex>`: the prefix tells the app the project has a row here.
    pub id: String,
    pub profile: String,
    pub name: String,
    pub primary_path: Option<String>,
    pub icon: Option<String>,
    pub color: Option<String>,
    pub folders: Vec<String>,
    /// Who else sees it: profile names, or [`SHARE_ALL`] alone. Sorted.
    pub shared_with: Vec<String>,
    /// Shared workspace name (optional). When set, sessions in this project use this workspace.
    pub workspace: Option<String>,
    /// Unix time, milliseconds.
    pub created_at: i64,
    pub updated_at: i64,
}

impl Project {
    /// A project with a shared workspace and no host folder: its files live in the workspace, and its
    /// sessions belong to it because they work in that workspace (not because of their `cwd`).
    pub fn is_managed(&self) -> bool {
        self.folders.is_empty() && self.workspace.is_some()
    }

    /// Does `viewer` see this project (owner, named, or shared with everyone)?
    pub fn visible_to(&self, viewer: &str) -> bool {
        self.profile == viewer
            || self
                .shared_with
                .iter()
                .any(|p| p == SHARE_ALL || p == viewer)
    }
}

#[derive(Debug, Clone, Default)]
pub struct NewProject {
    pub name: String,
    pub folders: Vec<String>,
    /// Must be one of `folders` (else the first folder is the primary one).
    pub primary_path: Option<String>,
    pub icon: Option<String>,
    pub color: Option<String>,
}

/// Partial update; `None` leaves a field alone, an empty string clears
/// `icon` and `color`.
#[derive(Debug, Clone, Default)]
pub struct ProjectPatch {
    pub name: Option<String>,
    pub icon: Option<String>,
    pub color: Option<String>,
    pub primary_path: Option<String>,
    pub folders: Option<Vec<String>>,
    /// Shared workspace name to attach. `Some("")` clears it.
    pub workspace: Option<String>,
}

/// What the `project_share` tool needs to judge a call: who asks, and the projects that profile owns.
#[derive(Debug, Clone)]
pub struct ProjectView {
    /// Profile and `source` of the calling session; `None`: the session is unknown.
    pub session: Option<(String, String)>,
    /// Projects owned by the calling profile, oldest first.
    pub projects: Vec<Project>,
}

/// Is `cwd` the folder itself or inside it? Compares whole path segments, so
/// `/work/app2` is not inside `/work/app`.
pub fn folder_contains(folder: &str, cwd: &str) -> bool {
    let folder = folder.trim_end_matches('/');
    let cwd = cwd.trim_end_matches('/');
    if folder.is_empty() {
        // The root folder holds every absolute path.
        return cwd.starts_with('/') || cwd.is_empty();
    }
    cwd == folder || cwd.strip_prefix(folder).is_some_and(|r| r.starts_with('/'))
}

fn invalid(msg: impl Into<String>) -> StoreError {
    StoreError::InvalidContent(msg.into())
}

fn clean_name(raw: &str) -> Result<String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(invalid("project name is empty"));
    }
    if name.len() > MAX_NAME_BYTES || name.contains('\0') {
        return Err(invalid("project name is too long or contains NUL"));
    }
    Ok(name.to_string())
}

/// An absolute path, or one under the home folder (`~`, `~/…`: the app offers those and the server
/// cannot expand them, so they stay as typed), without NUL, `.` or `..` segments, trailing slash
/// removed.
fn clean_path(raw: &str) -> Result<String> {
    let p = raw.trim();
    let home = p == "~" || p.starts_with("~/");
    if !(p.starts_with('/') || home) || p.len() > MAX_PATH_BYTES || p.contains('\0') {
        return Err(invalid(
            "a project folder must be an absolute path (or start with ~/)",
        ));
    }
    if p.split('/').any(|s| s == "." || s == "..") {
        return Err(invalid("a project folder cannot contain . or .. segments"));
    }
    let collapsed: Vec<&str> = p.split('/').filter(|s| !s.is_empty()).collect();
    Ok(if home {
        collapsed.join("/")
    } else {
        format!("/{}", collapsed.join("/"))
    })
}

fn clean_folders(raw: &[String]) -> Result<Vec<String>> {
    if raw.len() > MAX_PROJECT_FOLDERS {
        return Err(invalid("too many folders"));
    }
    let mut out: Vec<String> = Vec::new();
    for r in raw {
        let p = clean_path(r)?;
        if !out.contains(&p) {
            out.push(p);
        }
    }
    Ok(out)
}

fn clean_meta(what: &str, raw: &str) -> Result<Option<String>> {
    let v = raw.trim();
    if v.len() > MAX_META_BYTES || v.contains('\0') {
        return Err(invalid(format!("{what} is too long")));
    }
    Ok(if v.is_empty() {
        None
    } else {
        Some(v.to_string())
    })
}

fn load(conn: &Connection, profile: &str, id: &str) -> Result<Project> {
    let row = conn
        .query_row(
            "SELECT id, profile, name, primary_path, icon, color, workspace, created_at, updated_at \
             FROM projects WHERE id = ?1 AND profile = ?2",
            params![id, profile],
            |r| {
                Ok(Project {
                    id: r.get(0)?,
                    profile: r.get(1)?,
                    name: r.get(2)?,
                    primary_path: r.get(3)?,
                    icon: r.get(4)?,
                    color: r.get(5)?,
                    workspace: r.get(6)?,
                    folders: Vec::new(),
                    shared_with: Vec::new(),
                    created_at: r.get(7)?,
                    updated_at: r.get(8)?,
                })
            },
        )
        .optional()?;
    let mut project = row.ok_or_else(|| StoreError::NotFound(format!("project {id}")))?;
    let mut stmt =
        conn.prepare("SELECT path FROM project_folders WHERE project_id = ?1 ORDER BY rank")?;
    project.folders = stmt
        .query_map(params![id], |r| r.get(0))?
        .collect::<crate::sql::Result<Vec<String>>>()?;
    let mut stmt =
        conn.prepare("SELECT profile FROM project_shares WHERE project_id = ?1 ORDER BY profile")?;
    project.shared_with = stmt
        .query_map(params![id], |r| r.get(0))?
        .collect::<crate::sql::Result<Vec<String>>>()?;
    Ok(project)
}

fn replace_folders(conn: &Connection, id: &str, folders: &[String]) -> Result<()> {
    conn.execute(
        "DELETE FROM project_folders WHERE project_id = ?1",
        params![id],
    )?;
    for (rank, path) in folders.iter().enumerate() {
        conn.execute(
            "INSERT INTO project_folders (project_id, rank, path) VALUES (?1, ?2, ?3)",
            params![id, rank as i64, path],
        )?;
    }
    Ok(())
}

fn primary_of(folders: &[String], wanted: Option<&str>) -> Result<Option<String>> {
    match wanted.filter(|w| !w.trim().is_empty()) {
        Some(w) => {
            let w = clean_path(w)?;
            if folders.contains(&w) {
                Ok(Some(w))
            } else {
                Err(invalid("primary_path is not one of the project's folders"))
            }
        }
        None => Ok(folders.first().cloned()),
    }
}

impl Store {
    /// Creates a project in `profile`. A name is required; folders may be empty.
    pub async fn create_project(&self, profile: &str, new: NewProject) -> Result<Project> {
        let name = clean_name(&new.name)?;
        let folders = clean_folders(&new.folders)?;
        let primary = primary_of(&folders, new.primary_path.as_deref())?;
        let icon = new
            .icon
            .as_deref()
            .map(|v| clean_meta("icon", v))
            .transpose()?
            .flatten();
        let color = new
            .color
            .as_deref()
            .map(|v| clean_meta("color", v))
            .transpose()?
            .flatten();
        let profile = profile.to_string();
        self.write(move |conn| {
            let now = now_ms();
            for _ in 0..ID_ATTEMPTS {
                let hex: String =
                    conn.query_row("SELECT lower(hex(randomblob(6)))", [], |r| r.get(0))?;
                let id = format!("p_{hex}");
                let res = conn.execute(
                    "INSERT INTO projects (id, profile, name, primary_path, icon, color, workspace, created_at, updated_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, ?7, ?7)",
                    params![id, profile, name, primary, icon, color, now],
                );
                match res {
                    Ok(_) => {
                        replace_folders(conn, &id, &folders)?;
                        return load(conn, &profile, &id);
                    }
                    Err(crate::sql::Error::SqliteFailure(e, _))
                        if e.code == crate::sql::ErrorCode::ConstraintViolation => {}
                    Err(e) => return Err(e.into()),
                }
            }
            Err(StoreError::Conflict("no free project id".into()))
        })
        .await
    }

    /// Projects of a profile, oldest first.
    pub async fn list_projects(&self, profile: &str) -> Result<Vec<Project>> {
        let profile = profile.to_string();
        self.read(move |conn| {
            let ids: Vec<String> = {
                let mut stmt = conn.prepare(
                    "SELECT id FROM projects WHERE profile = ?1 ORDER BY created_at, id",
                )?;
                let rows = stmt.query_map(params![profile], |r| r.get(0))?;
                rows.collect::<crate::sql::Result<_>>()?
            };
            ids.iter().map(|id| load(conn, &profile, id)).collect()
        })
        .await
    }

    /// The agent that owns the project `id`, whoever asks.
    pub async fn project_owner(&self, id: &str) -> Result<Option<String>> {
        let id = id.to_string();
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT profile FROM projects WHERE id = ?1",
                    params![id],
                    |r| r.get::<_, String>(0),
                )
                .optional()?)
        })
        .await
    }

    pub async fn get_project(&self, profile: &str, id: &str) -> Result<Project> {
        let (profile, id) = (profile.to_string(), id.to_string());
        self.read(move |conn| load(conn, &profile, &id)).await
    }

    /// The shared workspace of a project, whoever owns it; `None`: no such project, or it has none.
    pub async fn project_workspace(&self, id: &str) -> Result<Option<String>> {
        let id = id.to_string();
        self.read(move |conn| {
            let found: Option<Option<String>> = conn
                .query_row(
                    "SELECT workspace FROM projects WHERE id = ?1",
                    params![id],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(found.flatten())
        })
        .await
    }

    /// The calling session's profile and the projects it owns, read synchronously. ONLY for code where
    /// nothing can be awaited: the approval card of a tool is built synchronously. Everywhere else,
    /// use the async reads.
    pub fn projects_view_blocking(&self, session: &str) -> Result<ProjectView> {
        let mut guard = checkout(&self.inner);
        let conn: &mut Connection = &mut guard;
        let who = conn
            .query_row(
                "SELECT profile, source FROM sessions WHERE id = ?1",
                [session],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?;
        let projects = match &who {
            Some((profile, _)) => {
                let ids: Vec<String> = {
                    let mut stmt = conn.prepare(
                        "SELECT id FROM projects WHERE profile = ?1 ORDER BY created_at, id",
                    )?;
                    let rows = stmt.query_map(params![profile], |r| r.get(0))?;
                    rows.collect::<crate::sql::Result<_>>()?
                };
                ids.iter()
                    .map(|id| load(conn, profile, id))
                    .collect::<Result<Vec<_>>>()?
            }
            None => Vec::new(),
        };
        Ok(ProjectView {
            session: who,
            projects,
        })
    }

    /// Projects `viewer` sees, oldest first: its own, those shared with it by name and those shared
    /// with every profile.
    pub async fn list_projects_visible(&self, viewer: &str) -> Result<Vec<Project>> {
        let viewer = viewer.to_string();
        self.read(move |conn| {
            let rows: Vec<(String, String)> = {
                let mut stmt = conn.prepare(
                    "SELECT p.id, p.profile FROM projects p \
                     WHERE p.profile = ?1 OR EXISTS (SELECT 1 FROM project_shares s \
                        WHERE s.project_id = p.id AND s.profile IN (?1, ?2)) \
                     ORDER BY p.created_at, p.id",
                )?;
                let rows =
                    stmt.query_map(params![viewer, SHARE_ALL], |r| Ok((r.get(0)?, r.get(1)?)))?;
                rows.collect::<crate::sql::Result<_>>()?
            };
            rows.iter()
                .map(|(id, owner)| load(conn, owner, id))
                .collect()
        })
        .await
    }

    /// One project as `viewer` may see it (own or shared); `NotFound` otherwise, so a project of
    /// another profile that was not shared never shows that it exists.
    pub async fn get_project_visible(&self, viewer: &str, id: &str) -> Result<Project> {
        let (viewer, id) = (viewer.to_string(), id.to_string());
        self.read(move |conn| {
            let owner: Option<String> = conn
                .query_row(
                    "SELECT profile FROM projects WHERE id = ?1",
                    params![id],
                    |r| r.get(0),
                )
                .optional()?;
            let owner = owner.ok_or_else(|| StoreError::NotFound(format!("project {id}")))?;
            let project = load(conn, &owner, &id)?;
            if project.visible_to(&viewer) {
                Ok(project)
            } else {
                Err(StoreError::NotFound(format!("project {id}")))
            }
        })
        .await
    }

    /// Replaces who a project is shared with. Only its OWNER (`profile`) may: any other profile gets
    /// `NotFound`. `with` is profile names or [`SHARE_ALL`] (alone, it wins); the owner itself is
    /// dropped, duplicates collapse, and an empty list stops sharing. Names are checked for form
    /// only: whether the profile exists is the caller's to know.
    pub async fn set_project_shares(
        &self,
        profile: &str,
        id: &str,
        with: Vec<String>,
    ) -> Result<Project> {
        let mut names: Vec<String> = Vec::new();
        for raw in &with {
            let raw = raw.trim();
            if raw == SHARE_ALL {
                names = vec![SHARE_ALL.to_string()];
                break;
            }
            let canon = crate::profile::canonical_profile_name(raw)
                .map_err(|_| invalid(format!("{raw:?} is not a profile name")))?;
            if canon != profile && !names.contains(&canon) {
                names.push(canon);
            }
        }
        if names.len() > MAX_PROJECT_SHARES {
            return Err(invalid(format!(
                "a project is shared with at most {MAX_PROJECT_SHARES} profiles (or all of them)"
            )));
        }
        names.sort();
        let (profile, id) = (profile.to_string(), id.to_string());
        self.write(move |conn| {
            load(conn, &profile, &id)?; // owner only
            let tx = conn.transaction()?;
            tx.execute(
                "DELETE FROM project_shares WHERE project_id = ?1",
                params![id],
            )?;
            for n in &names {
                tx.execute(
                    "INSERT INTO project_shares (project_id, profile) VALUES (?1, ?2)",
                    params![id, n],
                )?;
            }
            tx.commit()?;
            load(conn, &profile, &id)
        })
        .await
    }

    /// Applies a patch. An empty patch is `InvalidContent`; unknown id `NotFound`.
    pub async fn update_project(
        &self,
        profile: &str,
        id: &str,
        patch: ProjectPatch,
    ) -> Result<Project> {
        if patch.name.is_none()
            && patch.icon.is_none()
            && patch.color.is_none()
            && patch.primary_path.is_none()
            && patch.folders.is_none()
            && patch.workspace.is_none()
        {
            return Err(invalid("empty project patch"));
        }
        let name = patch.name.as_deref().map(clean_name).transpose()?;
        let icon = patch
            .icon
            .as_deref()
            .map(|v| clean_meta("icon", v))
            .transpose()?;
        let color = patch
            .color
            .as_deref()
            .map(|v| clean_meta("color", v))
            .transpose()?;
        let folders = patch.folders.as_deref().map(clean_folders).transpose()?;
        let (profile, id) = (profile.to_string(), id.to_string());
        self.write(move |conn| {
            let current = load(conn, &profile, &id)?;
            let folders = folders.unwrap_or_else(|| current.folders.clone());
            // The primary folder follows the folder list unless one is named.
            let wanted = patch
                .primary_path
                .clone()
                .or_else(|| current.primary_path.clone().filter(|p| folders.contains(p)));
            let primary = primary_of(&folders, wanted.as_deref())?;
            // Workspace: if provided (even empty string), update it.
            let workspace = if patch.workspace.is_some() {
                patch.workspace.as_deref().filter(|w| !w.is_empty())
            } else {
                current.workspace.as_deref()
            };
            let tx = conn.transaction()?;
            tx.execute(
                "UPDATE projects SET name = ?3, primary_path = ?4, icon = ?5, color = ?6, workspace = ?7, \
                   updated_at = MAX(?8, updated_at + 1) WHERE id = ?1 AND profile = ?2",
                params![
                    id,
                    profile,
                    name.unwrap_or(current.name),
                    primary,
                    icon.unwrap_or(current.icon),
                    color.unwrap_or(current.color),
                    workspace,
                    now_ms()
                ],
            )?;
            replace_folders(&tx, &id, &folders)?;
            tx.commit()?;
            load(conn, &profile, &id)
        })
        .await
    }

    /// Removes the project record and its folder list; sessions and files stay.
    pub async fn delete_project(&self, profile: &str, id: &str) -> Result<()> {
        let (profile, id) = (profile.to_string(), id.to_string());
        self.write(move |conn| {
            let n = conn.execute(
                "DELETE FROM projects WHERE id = ?1 AND profile = ?2",
                params![id, profile],
            )?;
            if n == 0 {
                return Err(StoreError::NotFound(format!("project {id}")));
            }
            Ok(())
        })
        .await
    }

    /// Re-homes a session into `cwd` (`None` detaches it from any folder).
    /// Does not bump `updated_at`: moving a chat never reorders the list.
    pub async fn set_session_cwd(&self, id: &crate::SessionId, cwd: Option<&str>) -> Result<()> {
        let cwd = cwd.map(clean_path).transpose()?;
        let id = id.0.clone();
        self.write(move |conn| {
            let n = conn.execute(
                "UPDATE sessions SET cwd = ?2 WHERE id = ?1",
                params![id, cwd],
            )?;
            if n == 0 {
                return Err(StoreError::NotFound(format!("session {id}")));
            }
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn containment_is_by_whole_segment() {
        assert!(folder_contains("/work/app", "/work/app"));
        assert!(folder_contains("/work/app/", "/work/app/src"));
        assert!(!folder_contains("/work/app", "/work/app2"));
        assert!(folder_contains("/", "/anything"));
    }

    #[test]
    fn paths_are_normalised_and_checked() {
        assert_eq!(clean_path("/a//b/").unwrap(), "/a/b");
        assert!(clean_path("rel/x").is_err());
        assert!(clean_path("/a/../b").is_err());
    }
}
