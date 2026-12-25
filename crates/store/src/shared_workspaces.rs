//! Shared workspaces (tables `shared_workspaces`, `shared_members`, `session_workspace`).
//!
//! A shared workspace has ONE owner profile. Its files live in the owner's tool daemon; the server
//! routes the calls of the members there and applies the member's mode. Only the owner invites,
//! excludes and deletes. `rw` members can run commands (as the owner's Linux user: inviting
//! someone `rw` is a trust decision); `ro` members only read files. See `docs/fr/contributing/notes/workspaces.md`.

use crate::sessions::now_ms;
use crate::sql::{params, Connection, OptionalExtension};
use crate::{Result, Store, StoreError};

/// Most members one shared workspace may have.
pub const MAX_MEMBERS: usize = 64;
/// Most shared workspaces one profile may own.
pub const MAX_OWNED: usize = 64;
const NAME_MAX: usize = 32;

/// What a room applies to its members' hidden sessions before each of their turns.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoomSettings {
    /// Reasoning effort (`minimal` … `ultra`); `None`: the member's default.
    pub effort: Option<String>,
    /// Fast mode.
    pub fast: bool,
    /// Approval mode (`manual`, `smart`, `off`); `None`: the member's policy.
    pub approval: Option<String>,
    /// Rounds of a discussion; `None`: the server's `rooms.max_rounds`.
    pub rounds: Option<usize>,
    /// Member turns of a discussion; `None`: the server's `rooms.max_member_messages`.
    pub member_messages: Option<usize>,
    /// Open channel: no cap on rounds or member turns (a discussion still ends when nobody is cited).
    pub open: bool,
    /// A discussion stops after this many seconds; `None`: no time limit.
    pub duration_s: Option<u64>,
    /// The Kanban board whose completed / blocked / abandoned tasks are announced in the room.
    pub kanban_board: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mode {
    Ro,
    Rw,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Ro => "ro",
            Mode::Rw => "rw",
        }
    }
    pub fn parse(s: &str) -> Option<Mode> {
        match s {
            "ro" => Some(Mode::Ro),
            "rw" => Some(Mode::Rw),
            _ => None,
        }
    }
}

/// What a profile is to a shared workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Owner,
    Member(Mode),
}

impl Role {
    /// Owners and `rw` members write; `ro` members only read.
    pub fn can_write(self) -> bool {
        !matches!(self, Role::Member(Mode::Ro))
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Owner => "owner",
            Role::Member(m) => m.as_str(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shared {
    pub name: String,
    pub owner: String,
    /// Members other than the owner, sorted by profile.
    pub members: Vec<(String, Mode)>,
    pub created_at: i64,
}

impl Shared {
    pub fn role_of(&self, profile: &str) -> Option<Role> {
        if self.owner == profile {
            return Some(Role::Owner);
        }
        self.members
            .iter()
            .find(|(p, _)| p == profile)
            .map(|(_, m)| Role::Member(*m))
    }
}

/// `[a-z0-9][a-z0-9_-]{0,31}`.
pub fn validate_name(name: &str) -> Result<()> {
    let b = name.as_bytes();
    let ok = !b.is_empty()
        && b.len() <= NAME_MAX
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_' || *c == b'-');
    if ok {
        Ok(())
    } else {
        Err(StoreError::InvalidContent(
            "a shared workspace name is a-z, 0-9, _ and -, at most 32 characters".into(),
        ))
    }
}

fn load(conn: &Connection, name: &str) -> Result<Option<Shared>> {
    let head: Option<(String, i64)> = conn
        .query_row(
            "SELECT owner, created_at FROM shared_workspaces WHERE name = ?1",
            [name],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((owner, created_at)) = head else {
        return Ok(None);
    };
    let mut st = conn.prepare(
        "SELECT profile, mode FROM shared_members WHERE workspace = ?1 ORDER BY profile",
    )?;
    let rows = st.query_map([name], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut members = Vec::new();
    for row in rows {
        let (p, m) = row?;
        let mode = Mode::parse(&m).ok_or_else(|| StoreError::Corrupt(format!("mode {m}")))?;
        members.push((p, mode));
    }
    Ok(Some(Shared {
        name: name.to_string(),
        owner,
        members,
        created_at,
    }))
}

fn must(conn: &Connection, name: &str) -> Result<Shared> {
    load(conn, name)?.ok_or_else(|| StoreError::NotFound(format!("shared workspace {name}")))
}

fn must_own(conn: &Connection, actor: &str, name: &str) -> Result<Shared> {
    let s = must(conn, name)?;
    if s.owner != actor {
        return Err(StoreError::Conflict(
            "only the owner of a shared workspace may do this".into(),
        ));
    }
    Ok(s)
}

/// What becomes of the projects attached to a workspace that is going away. A *managed* project (no host
/// folder: the workspace is all it is) goes with it; any other goes back to its own folder. There is no
/// foreign key on `projects.workspace`, so nothing else would clear the name.
fn detach_projects(conn: &Connection, workspace: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM projects WHERE workspace = ?1 \
         AND NOT EXISTS (SELECT 1 FROM project_folders f WHERE f.project_id = projects.id)",
        [workspace],
    )?;
    conn.execute(
        "UPDATE projects SET workspace = NULL WHERE workspace = ?1",
        [workspace],
    )?;
    Ok(())
}

impl Store {
    /// Creates a shared workspace owned by `owner`. The name is unique across profiles.
    pub async fn create_shared(&self, owner: &str, name: &str) -> Result<Shared> {
        validate_name(name)?;
        let (owner, name) = (owner.to_string(), name.to_string());
        self.write(move |conn| {
            let owned: i64 = conn.query_row(
                "SELECT count(*) FROM shared_workspaces WHERE owner = ?1",
                [&owner],
                |r| r.get(0),
            )?;
            if owned as usize >= MAX_OWNED {
                return Err(StoreError::Conflict(format!(
                    "a profile owns at most {MAX_OWNED} shared workspaces"
                )));
            }
            let res = conn.execute(
                "INSERT INTO shared_workspaces (name, owner, created_at) VALUES (?1, ?2, ?3)",
                params![name, owner, now_ms()],
            );
            match res {
                Ok(_) => must(conn, &name),
                Err(crate::sql::Error::SqliteFailure(e, _))
                    if e.code == crate::sql::ErrorCode::ConstraintViolation =>
                {
                    Err(StoreError::Conflict(format!(
                        "a shared workspace named {name} already exists"
                    )))
                }
                Err(e) => Err(e.into()),
            }
        })
        .await
    }

    /// What `profile` is to `shared`: the owner, or the member's own mode; nothing otherwise.
    ///
    /// Access is always explicit (an invitation). It used to also come, implicitly, from sharing a
    /// project attached to the workspace; migration 77 turned those grants into invitations, and
    /// sharing a project now only lets the profile see the project, never its files.
    pub async fn shared_role(&self, shared: &Shared, profile: &str) -> Result<Option<Role>> {
        Ok(shared.role_of(profile))
    }

    /// Links a room to the shared workspace it was created from (`None`: unlinks).
    pub async fn set_room_workspace(&self, room_id: &str, name: Option<&str>) -> Result<()> {
        let (room, name) = (room_id.to_string(), name.map(str::to_string));
        self.write(move |conn| {
            match name {
                Some(n) => {
                    must(conn, &n)?;
                    conn.execute(
                        "INSERT INTO room_workspace (room_id, workspace) VALUES (?1, ?2) \
                         ON CONFLICT(room_id) DO UPDATE SET workspace = excluded.workspace",
                        params![room, n],
                    )?;
                }
                None => {
                    conn.execute("DELETE FROM room_workspace WHERE room_id = ?1", [&room])?;
                }
            }
            Ok(())
        })
        .await
    }

    /// The settings a room applies to its members' sessions (all unset when none were chosen).
    pub async fn room_settings(&self, room_id: &str) -> Result<RoomSettings> {
        let room = room_id.to_string();
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT effort, fast, approval, rounds, member_messages, open, duration_s, kanban_board FROM room_settings WHERE room_id = ?1",
                    [&room],
                    |r| {
                        Ok(RoomSettings {
                            effort: r.get(0)?,
                            fast: r.get::<_, i64>(1)? != 0,
                            approval: r.get(2)?,
                            rounds: r.get::<_, Option<i64>>(3)?.map(|n| n as usize),
                            member_messages: r.get::<_, Option<i64>>(4)?.map(|n| n as usize),
                            open: r.get::<_, i64>(5)? != 0,
                            duration_s: r.get::<_, Option<i64>>(6)?.map(|n| n as u64),
                            kanban_board: r.get(7)?,
                        })
                    },
                )
                .optional()?
                .unwrap_or_default())
        })
        .await
    }

    /// Replaces the settings of a room (the caller validates the values).
    pub async fn set_room_settings(&self, room_id: &str, s: RoomSettings) -> Result<()> {
        let room = room_id.to_string();
        self.write(move |conn| {
            if s == RoomSettings::default() {
                conn.execute("DELETE FROM room_settings WHERE room_id = ?1", [&room])?;
            } else {
                conn.execute(
                    "INSERT INTO room_settings (room_id, effort, fast, approval, rounds, member_messages, open, duration_s, kanban_board) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) \
                     ON CONFLICT(room_id) DO UPDATE SET effort = excluded.effort, \
                       fast = excluded.fast, approval = excluded.approval, \
                       rounds = excluded.rounds, member_messages = excluded.member_messages, \
                       open = excluded.open, duration_s = excluded.duration_s, \
                       kanban_board = excluded.kanban_board",
                    params![
                        room,
                        s.effort,
                        i64::from(s.fast),
                        s.approval,
                        s.rounds.map(|n| n as i64),
                        s.member_messages.map(|n| n as i64),
                        i64::from(s.open),
                        s.duration_s.map(|n| n as i64),
                        s.kanban_board
                    ],
                )?;
            }
            Ok(())
        })
        .await
    }

    /// Where the Kanban watcher stands for a room: the id of the last event of its board already handled.
    pub async fn set_room_kanban_cursor(&self, room_id: &str, cursor: i64) -> Result<()> {
        let room = room_id.to_string();
        self.write(move |conn| {
            conn.execute(
                "UPDATE room_settings SET kanban_cursor = ?2 WHERE room_id = ?1",
                params![room, cursor],
            )?;
            Ok(())
        })
        .await
    }

    /// The rooms that follow a Kanban board: `(room, board, last event handled)`.
    pub async fn room_kanban_links(&self) -> Result<Vec<(String, String, i64)>> {
        self.read(move |conn| {
            let mut st = conn.prepare(
                "SELECT room_id, kanban_board, kanban_cursor FROM room_settings WHERE kanban_board IS NOT NULL",
            )?;
            let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            Ok(rows.collect::<crate::sql::Result<_>>()?)
        })
        .await
    }

    /// The shared workspace a room was created from.
    pub async fn room_workspace(&self, room_id: &str) -> Result<Option<String>> {
        let room = room_id.to_string();
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT workspace FROM room_workspace WHERE room_id = ?1",
                    [&room],
                    |r| r.get(0),
                )
                .optional()?)
        })
        .await
    }

    /// The rooms linked to the shared workspace `name`.
    pub async fn rooms_of_workspace(&self, name: &str) -> Result<Vec<String>> {
        let name = name.to_string();
        self.read(move |conn| {
            let mut st =
                conn.prepare("SELECT room_id FROM room_workspace WHERE workspace = ?1 ORDER BY 1")?;
            let rows = st.query_map([&name], |r| r.get::<_, String>(0))?;
            Ok(rows.collect::<crate::sql::Result<_>>()?)
        })
        .await
    }

    /// Every room -> workspace link (rooms are few: at most 256 active).
    pub async fn room_workspaces(&self) -> Result<std::collections::HashMap<String, String>> {
        self.read(move |conn| {
            let mut st = conn.prepare("SELECT room_id, workspace FROM room_workspace")?;
            let rows =
                st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            Ok(rows.collect::<crate::sql::Result<_>>()?)
        })
        .await
    }

    pub async fn get_shared(&self, name: &str) -> Result<Option<Shared>> {
        let name = name.to_string();
        self.read(move |conn| load(conn, &name)).await
    }

    /// The shared workspaces a profile owns or belongs to, by name.
    pub async fn list_shared_for(&self, profile: &str) -> Result<Vec<Shared>> {
        let profile = profile.to_string();
        self.read(move |conn| {
            let mut st = conn.prepare(
                "SELECT name FROM shared_workspaces WHERE owner = ?1 \
                 UNION SELECT workspace FROM shared_members WHERE profile = ?1 ORDER BY 1",
            )?;
            let names: Vec<String> = st
                .query_map([&profile], |r| r.get(0))?
                .collect::<std::result::Result<_, _>>()?;
            let mut out = Vec::new();
            for n in names {
                if let Some(s) = load(conn, &n)? {
                    out.push(s);
                }
            }
            Ok(out)
        })
        .await
    }

    /// Adds `profile` (or changes its mode). Only the owner (`actor`); the owner is not a member.
    pub async fn invite_shared(
        &self,
        actor: &str,
        name: &str,
        profile: &str,
        mode: Mode,
    ) -> Result<Shared> {
        let (actor, name, profile) = (actor.to_string(), name.to_string(), profile.to_string());
        self.write(move |conn| {
            let s = must_own(conn, &actor, &name)?;
            if profile == s.owner {
                return Err(StoreError::InvalidContent(
                    "the owner is already in the workspace".into(),
                ));
            }
            let known = s.members.iter().any(|(p, _)| *p == profile);
            if !known && s.members.len() >= MAX_MEMBERS {
                return Err(StoreError::Conflict(format!(
                    "a shared workspace has at most {MAX_MEMBERS} members"
                )));
            }
            conn.execute(
                "INSERT INTO shared_members (workspace, profile, mode) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(workspace, profile) DO UPDATE SET mode = excluded.mode",
                params![name, profile, mode.as_str()],
            )?;
            must(conn, &name)
        })
        .await
    }

    /// Excludes `profile`, and the sessions of it that were working in the workspace go back to
    /// their own. Only the owner.
    pub async fn kick_shared(&self, actor: &str, name: &str, profile: &str) -> Result<Shared> {
        let (actor, name, profile) = (actor.to_string(), name.to_string(), profile.to_string());
        self.write(move |conn| {
            must_own(conn, &actor, &name)?;
            let n = conn.execute(
                "DELETE FROM shared_members WHERE workspace = ?1 AND profile = ?2",
                params![name, profile],
            )?;
            if n == 0 {
                return Err(StoreError::NotFound(format!("member {profile}")));
            }
            conn.execute(
                "DELETE FROM session_workspace WHERE workspace = ?1 AND session_id IN \
                 (SELECT id FROM sessions WHERE profile = ?2)",
                params![name, profile],
            )?;
            must(conn, &name)
        })
        .await
    }

    /// A member leaves by itself.
    pub async fn leave_shared(&self, name: &str, profile: &str) -> Result<()> {
        let (name, profile) = (name.to_string(), profile.to_string());
        self.write(move |conn| {
            let n = conn.execute(
                "DELETE FROM shared_members WHERE workspace = ?1 AND profile = ?2",
                params![name, profile],
            )?;
            if n == 0 {
                return Err(StoreError::NotFound(format!("member {profile}")));
            }
            conn.execute(
                "DELETE FROM session_workspace WHERE workspace = ?1 AND session_id IN \
                 (SELECT id FROM sessions WHERE profile = ?2)",
                params![name, profile],
            )?;
            Ok(())
        })
        .await
    }

    /// Deletes the workspace (members and session choices with it). Only the owner. The files are
    /// removed by the caller, on the owner's daemon.
    pub async fn delete_shared(&self, actor: &str, name: &str) -> Result<()> {
        let (actor, name) = (actor.to_string(), name.to_string());
        self.write(move |conn| {
            must_own(conn, &actor, &name)?;
            conn.execute("DELETE FROM shared_workspaces WHERE name = ?1", [&name])?;
            conn.execute("DELETE FROM room_workspace WHERE workspace = ?1", [&name])?;
            detach_projects(conn, &name)?;
            Ok(())
        })
        .await
    }

    /// A profile was deleted: its shared workspaces are deleted (returned, to remove their files)
    /// and it leaves the ones it was a member of.
    pub async fn forget_profile_shared(&self, profile: &str) -> Result<Vec<String>> {
        let profile = profile.to_string();
        self.write(move |conn| {
            let mut st = conn.prepare("SELECT name FROM shared_workspaces WHERE owner = ?1")?;
            let owned: Vec<String> = st
                .query_map([&profile], |r| r.get(0))?
                .collect::<std::result::Result<_, _>>()?;
            drop(st);
            for w in &owned {
                detach_projects(conn, w)?;
                conn.execute("DELETE FROM room_workspace WHERE workspace = ?1", [w])?;
            }
            conn.execute("DELETE FROM shared_workspaces WHERE owner = ?1", [&profile])?;
            conn.execute("DELETE FROM shared_members WHERE profile = ?1", [&profile])?;
            Ok(owned)
        })
        .await
    }

    /// Makes a session work in the shared workspace `name` (`None`: back to its own). The caller
    /// checks that the session's profile may.
    pub async fn set_session_workspace(&self, session_id: &str, name: Option<&str>) -> Result<()> {
        let (sid, name) = (session_id.to_string(), name.map(str::to_string));
        self.write(move |conn| {
            match name {
                Some(n) => {
                    must(conn, &n)?;
                    conn.execute(
                        "INSERT INTO session_workspace (session_id, workspace) VALUES (?1, ?2) \
                         ON CONFLICT(session_id) DO UPDATE SET workspace = excluded.workspace",
                        params![sid, n],
                    )?;
                }
                None => {
                    conn.execute(
                        "DELETE FROM session_workspace WHERE session_id = ?1",
                        [&sid],
                    )?;
                }
            }
            Ok(())
        })
        .await
    }

    /// The shared workspace each session of `profile` works in (sessions on their own space are absent).
    pub async fn session_workspaces_of(
        &self,
        profile: &str,
    ) -> Result<std::collections::HashMap<String, String>> {
        let profile = profile.to_string();
        self.read(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT w.session_id, w.workspace FROM session_workspace w \
                 JOIN sessions s ON s.id = w.session_id WHERE s.profile = ?1",
            )?;
            let rows = stmt.query_map([&profile], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<crate::sql::Result<_>>()?)
        })
        .await
    }

    pub async fn session_workspace(&self, session_id: &str) -> Result<Option<String>> {
        let sid = session_id.to_string();
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT workspace FROM session_workspace WHERE session_id = ?1",
                    [&sid],
                    |r| r.get(0),
                )
                .optional()?)
        })
        .await
    }
}
