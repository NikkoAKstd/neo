//! Provisionnement SCIM 2.0 : les logins (`users`, avec `scim_id`, `external_id`, `display_name`,
//! `provisioned`) et les groupes de l'IdP (`scim_groups`, `scim_group_members`). Le protocole (JSON, filtres,
//! PATCH) est dans le serveur ; ici, seulement l'état.

use crate::sql::{params, OptionalExtension};
use ring::rand::{SecureRandom, SystemRandom};
use serde::Serialize;

use crate::sessions::now_ms;
use crate::{Result, Store, StoreError};

/// Groupes au plus (une organisation en a rarement plus ; protège la base d'un IdP emballé).
pub const MAX_SCIM_GROUPS: usize = 2_000;
/// Membres d'un groupe au plus.
pub const MAX_SCIM_MEMBERS: usize = 20_000;
const MAX_FIELD: usize = 256;

/// Un login vu par SCIM.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScimUser {
    pub id: String,
    pub login: String,
    pub external_id: Option<String>,
    pub display_name: Option<String>,
    pub active: bool,
    pub created: i64,
    pub updated: i64,
    /// `(id, displayName)` des groupes dont il est membre.
    pub groups: Vec<(String, String)>,
}

/// Un groupe de l'IdP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScimGroup {
    pub id: String,
    pub display_name: String,
    pub external_id: Option<String>,
    pub created: i64,
    pub updated: i64,
    /// `(scim_id, login)` des membres.
    pub members: Vec<(String, String)>,
}

/// Ce qu'une création ou un remplacement de login fixe.
#[derive(Debug, Clone, Default)]
pub struct ScimUserFields {
    pub external_id: Option<String>,
    pub display_name: Option<String>,
    pub active: bool,
}

/// Un identifiant SCIM : 128 bits aléatoires en hexadécimal.
pub fn new_scim_id() -> String {
    let mut b = [0u8; 16];
    SystemRandom::new()
        .fill(&mut b)
        .expect("system random source");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn valid(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_FIELD && !s.chars().any(char::is_control)
}

fn opt(s: Option<String>) -> Result<Option<String>> {
    match s {
        Some(v) if v.is_empty() => Ok(None),
        Some(v) if !valid(&v) => Err(StoreError::InvalidContent(
            "field too long or not printable".into(),
        )),
        v => Ok(v),
    }
}

fn user_groups(
    conn: &crate::sql::Connection,
    login: &str,
) -> crate::sql::Result<Vec<(String, String)>> {
    let mut stmt = conn.prepare_cached(
        "SELECT g.id, g.display_name FROM scim_group_members m JOIN scim_groups g ON g.id = m.group_id \
         WHERE m.login = ?1 ORDER BY g.display_name",
    )?;
    let rows = stmt.query_map(params![login], |r| Ok((r.get(0)?, r.get(1)?)))?;
    rows.collect()
}

const USER_COLS: &str =
    "scim_id, login, external_id, display_name, disabled, first_seen, last_seen";

fn user_row(
    conn: &crate::sql::Connection,
    r: &crate::sql::Row<'_>,
) -> crate::sql::Result<ScimUser> {
    let login: String = r.get(1)?;
    let disabled: bool = r.get(4)?;
    Ok(ScimUser {
        id: r.get(0)?,
        groups: user_groups(conn, &login)?,
        login,
        external_id: r.get(2)?,
        display_name: r.get(3)?,
        active: !disabled,
        created: r.get(5)?,
        updated: r.get(6)?,
    })
}

fn get_user(conn: &crate::sql::Connection, id: &str) -> Result<Option<ScimUser>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {USER_COLS} FROM users WHERE scim_id = ?1 AND provisioned = 1"
    ))?;
    let mut rows = stmt.query(params![id])?;
    match rows.next()? {
        Some(r) => Ok(Some(user_row(conn, &r)?)),
        None => Ok(None),
    }
}

fn group_members(
    conn: &crate::sql::Connection,
    id: &str,
) -> crate::sql::Result<Vec<(String, String)>> {
    let mut stmt = conn.prepare_cached(
        "SELECT COALESCE(u.scim_id, ''), m.login FROM scim_group_members m \
         LEFT JOIN users u ON u.login = m.login WHERE m.group_id = ?1 ORDER BY m.login",
    )?;
    let rows = stmt.query_map(params![id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    rows.collect()
}

fn get_group(conn: &crate::sql::Connection, id: &str) -> Result<Option<ScimGroup>> {
    let row = conn
        .query_row(
            "SELECT id, display_name, external_id, created, updated FROM scim_groups WHERE id = ?1",
            params![id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            },
        )
        .optional()?;
    let Some((id, display_name, external_id, created, updated)) = row else {
        return Ok(None);
    };
    let members = group_members(conn, &id)?;
    Ok(Some(ScimGroup {
        id,
        display_name,
        external_id,
        created,
        updated,
        members,
    }))
}

/// Les logins des identifiants SCIM `ids` (inconnus : erreur).
fn logins_of(conn: &crate::sql::Connection, ids: &[String]) -> Result<Vec<String>> {
    if ids.len() > MAX_SCIM_MEMBERS {
        return Err(StoreError::TooLarge {
            size: ids.len(),
            max: MAX_SCIM_MEMBERS,
        });
    }
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        let login: Option<String> = conn
            .query_row(
                "SELECT login FROM users WHERE scim_id = ?1 AND provisioned = 1",
                params![id],
                |r| r.get(0),
            )
            .optional()?;
        out.push(login.ok_or_else(|| StoreError::NotFound(format!("user {id}")))?);
    }
    Ok(out)
}

impl Store {
    /// Les logins provisionnés, filtrés au besoin par `userName` ou `externalId` (égalité, casse ignorée pour
    /// le login), à partir de `start` (0) et au plus `count`. Rend aussi le total.
    pub async fn scim_users(
        &self,
        login: Option<String>,
        external_id: Option<String>,
        start: usize,
        count: usize,
    ) -> Result<(usize, Vec<ScimUser>)> {
        self.read(move |conn| {
            let filter = "provisioned = 1 AND (?1 IS NULL OR login = ?1 COLLATE NOCASE) \
                          AND (?2 IS NULL OR external_id = ?2)";
            let total: i64 = conn.query_row(
                &format!("SELECT COUNT(*) FROM users WHERE {filter}"),
                params![login, external_id],
                |r| r.get(0),
            )?;
            let mut stmt = conn.prepare(&format!(
                "SELECT {USER_COLS} FROM users WHERE {filter} ORDER BY first_seen, login LIMIT ?3 OFFSET ?4"
            ))?;
            let mut rows = stmt.query(params![login, external_id, count as i64, start as i64])?;
            let mut out = Vec::new();
            while let Some(r) = rows.next()? {
                out.push(user_row(conn, &r)?);
            }
            Ok((total as usize, out))
        })
        .await
    }

    pub async fn scim_user(&self, id: &str) -> Result<Option<ScimUser>> {
        let id = id.to_owned();
        self.read(move |conn| get_user(conn, &id)).await
    }

    /// Provisionne `login`. Un login déjà provisionné : `Conflict`. Un login déjà connu (vu à une connexion)
    /// est adopté : il garde ses sessions.
    pub async fn scim_create_user(&self, login: &str, f: ScimUserFields) -> Result<ScimUser> {
        if !valid(login) {
            return Err(StoreError::InvalidContent("userName".into()));
        }
        let login = login.to_owned();
        let (external_id, display_name) = (opt(f.external_id)?, opt(f.display_name)?);
        self.write(move |conn| {
            let tx = conn.transaction()?;
            let already: Option<bool> = tx
                .query_row(
                    "SELECT provisioned FROM users WHERE login = ?1",
                    params![login],
                    |r| r.get(0),
                )
                .optional()?;
            if already == Some(true) {
                return Err(StoreError::Conflict(format!("user {login} already exists")));
            }
            let now = now_ms();
            let id = new_scim_id();
            tx.execute(
                "INSERT INTO users (login, groups, first_seen, last_seen, disabled, scim_id, external_id, \
                 display_name, provisioned) VALUES (?1, '[]', ?2, ?2, ?3, ?4, ?5, ?6, 1) \
                 ON CONFLICT(login) DO UPDATE SET disabled = ?3, scim_id = ?4, external_id = ?5, \
                 display_name = ?6, provisioned = 1, last_seen = ?2",
                params![login, now, !f.active, id, external_id, display_name],
            )?;
            let u = get_user(&tx, &id)?.ok_or_else(|| StoreError::NotFound(id.clone()))?;
            tx.commit()?;
            Ok(u)
        })
        .await
    }

    /// Change les attributs d'un login provisionné (`None` dans `f` efface). `NotFound` s'il ne l'est pas.
    pub async fn scim_update_user(&self, id: &str, f: ScimUserFields) -> Result<ScimUser> {
        let id = id.to_owned();
        let (external_id, display_name) = (opt(f.external_id)?, opt(f.display_name)?);
        self.write(move |conn| {
            let n = conn.execute(
                "UPDATE users SET external_id = ?2, display_name = ?3, disabled = ?4, last_seen = MAX(last_seen, ?5) \
                 WHERE scim_id = ?1 AND provisioned = 1",
                params![id, external_id, display_name, !f.active, now_ms()],
            )?;
            if n == 0 {
                return Err(StoreError::NotFound(format!("user {id}")));
            }
            get_user(conn, &id)?.ok_or_else(|| StoreError::NotFound(id.clone()))
        })
        .await
    }

    /// Déprovisionne : le login est désactivé et quitte ses groupes ; ses sessions et sa consommation restent
    /// (l'effacement est `purge_user`). Rend le login.
    pub async fn scim_delete_user(&self, id: &str) -> Result<String> {
        let id = id.to_owned();
        self.write(move |conn| {
            let tx = conn.transaction()?;
            let login: String = tx
                .query_row(
                    "SELECT login FROM users WHERE scim_id = ?1 AND provisioned = 1",
                    params![id],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or_else(|| StoreError::NotFound(format!("user {id}")))?;
            tx.execute(
                "UPDATE users SET disabled = 1, provisioned = 0, scim_id = NULL WHERE login = ?1",
                params![login],
            )?;
            tx.execute(
                "DELETE FROM scim_group_members WHERE login = ?1",
                params![login],
            )?;
            tx.commit()?;
            Ok(login)
        })
        .await
    }

    /// Les groupes, filtrés au besoin par `displayName` (casse ignorée) ou `externalId`.
    pub async fn scim_groups(
        &self,
        display_name: Option<String>,
        external_id: Option<String>,
        start: usize,
        count: usize,
    ) -> Result<(usize, Vec<ScimGroup>)> {
        self.read(move |conn| {
            let filter = "(?1 IS NULL OR display_name = ?1 COLLATE NOCASE) AND (?2 IS NULL OR external_id = ?2)";
            let total: i64 = conn.query_row(
                &format!("SELECT COUNT(*) FROM scim_groups WHERE {filter}"),
                params![display_name, external_id],
                |r| r.get(0),
            )?;
            let ids: Vec<String> = {
                let mut stmt = conn.prepare(&format!(
                    "SELECT id FROM scim_groups WHERE {filter} ORDER BY display_name LIMIT ?3 OFFSET ?4"
                ))?;
                let rows = stmt.query_map(
                    params![display_name, external_id, count as i64, start as i64],
                    |r| r.get(0),
                )?;
                rows.collect::<crate::sql::Result<_>>()?
            };
            let mut out = Vec::with_capacity(ids.len());
            for id in ids {
                if let Some(g) = get_group(conn, &id)? {
                    out.push(g);
                }
            }
            Ok((total as usize, out))
        })
        .await
    }

    pub async fn scim_group(&self, id: &str) -> Result<Option<ScimGroup>> {
        let id = id.to_owned();
        self.read(move |conn| get_group(conn, &id)).await
    }

    /// Crée un groupe avec ses membres (identifiants SCIM de logins provisionnés).
    pub async fn scim_create_group(
        &self,
        display_name: &str,
        external_id: Option<String>,
        members: Vec<String>,
    ) -> Result<ScimGroup> {
        if !valid(display_name) {
            return Err(StoreError::InvalidContent("displayName".into()));
        }
        let display_name = display_name.to_owned();
        let external_id = opt(external_id)?;
        self.write(move |conn| {
            let tx = conn.transaction()?;
            let n: i64 = tx.query_row("SELECT COUNT(*) FROM scim_groups", [], |r| r.get(0))?;
            if n as usize >= MAX_SCIM_GROUPS {
                return Err(StoreError::TooLarge {
                    size: n as usize + 1,
                    max: MAX_SCIM_GROUPS,
                });
            }
            let exists: Option<String> = tx
                .query_row(
                    "SELECT id FROM scim_groups WHERE display_name = ?1",
                    params![display_name],
                    |r| r.get(0),
                )
                .optional()?;
            if exists.is_some() {
                return Err(StoreError::Conflict(format!("group {display_name} already exists")));
            }
            let logins = logins_of(&tx, &members)?;
            let (id, now) = (new_scim_id(), now_ms());
            tx.execute(
                "INSERT INTO scim_groups (id, display_name, external_id, created, updated) VALUES (?1, ?2, ?3, ?4, ?4)",
                params![id, display_name, external_id, now],
            )?;
            for l in logins {
                tx.execute(
                    "INSERT OR IGNORE INTO scim_group_members (group_id, login) VALUES (?1, ?2)",
                    params![id, l],
                )?;
            }
            let g = get_group(&tx, &id)?.ok_or_else(|| StoreError::NotFound(id.clone()))?;
            tx.commit()?;
            Ok(g)
        })
        .await
    }

    /// Modifie un groupe : nom, `externalId` (`Some(None)` efface), membres ajoutés, retirés, ou remplacés.
    pub async fn scim_update_group(
        &self,
        id: &str,
        display_name: Option<String>,
        external_id: Option<Option<String>>,
        members: GroupMembersChange,
    ) -> Result<ScimGroup> {
        let id = id.to_owned();
        if display_name.as_deref().is_some_and(|d| !valid(d)) {
            return Err(StoreError::InvalidContent("displayName".into()));
        }
        let external_id = match external_id {
            Some(e) => Some(opt(e)?),
            None => None,
        };
        self.write(move |conn| {
            let tx = conn.transaction()?;
            if get_group(&tx, &id)?.is_none() {
                return Err(StoreError::NotFound(format!("group {id}")));
            }
            let now = now_ms();
            if let Some(d) = display_name {
                let clash: Option<String> = tx
                    .query_row(
                        "SELECT id FROM scim_groups WHERE display_name = ?1 AND id <> ?2",
                        params![d, id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if clash.is_some() {
                    return Err(StoreError::Conflict(format!("group {d} already exists")));
                }
                tx.execute(
                    "UPDATE scim_groups SET display_name = ?2 WHERE id = ?1",
                    params![id, d],
                )?;
            }
            if let Some(e) = external_id {
                tx.execute(
                    "UPDATE scim_groups SET external_id = ?2 WHERE id = ?1",
                    params![id, e],
                )?;
            }
            let add = |tx: &crate::sql::Transaction<'_>, logins: Vec<String>| -> Result<()> {
                for l in logins {
                    tx.execute(
                        "INSERT OR IGNORE INTO scim_group_members (group_id, login) VALUES (?1, ?2)",
                        params![id, l],
                    )?;
                }
                let n: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM scim_group_members WHERE group_id = ?1",
                    params![id],
                    |r| r.get(0),
                )?;
                if n as usize > MAX_SCIM_MEMBERS {
                    return Err(StoreError::TooLarge {
                        size: n as usize,
                        max: MAX_SCIM_MEMBERS,
                    });
                }
                Ok(())
            };
            match members {
                GroupMembersChange::Keep => {}
                GroupMembersChange::Replace(ids) => {
                    let logins = logins_of(&tx, &ids)?;
                    tx.execute(
                        "DELETE FROM scim_group_members WHERE group_id = ?1",
                        params![id],
                    )?;
                    add(&tx, logins)?;
                }
                GroupMembersChange::Add(ids) => {
                    let logins = logins_of(&tx, &ids)?;
                    add(&tx, logins)?;
                }
                GroupMembersChange::Remove(ids) => {
                    for sid in ids {
                        tx.execute(
                            "DELETE FROM scim_group_members WHERE group_id = ?1 AND login = \
                             (SELECT login FROM users WHERE scim_id = ?2)",
                            params![id, sid],
                        )?;
                    }
                }
                GroupMembersChange::RemoveAll => {
                    tx.execute(
                        "DELETE FROM scim_group_members WHERE group_id = ?1",
                        params![id],
                    )?;
                }
            }
            tx.execute(
                "UPDATE scim_groups SET updated = ?2 WHERE id = ?1",
                params![id, now],
            )?;
            let g = get_group(&tx, &id)?.ok_or_else(|| StoreError::NotFound(id.clone()))?;
            tx.commit()?;
            Ok(g)
        })
        .await
    }

    /// Supprime un groupe. Rend les logins qui en étaient membres.
    pub async fn scim_delete_group(&self, id: &str) -> Result<Vec<String>> {
        let id = id.to_owned();
        self.write(move |conn| {
            let tx = conn.transaction()?;
            let members = group_members(&tx, &id)?;
            let n = tx.execute("DELETE FROM scim_groups WHERE id = ?1", params![id])?;
            if n == 0 {
                return Err(StoreError::NotFound(format!("group {id}")));
            }
            tx.execute(
                "DELETE FROM scim_group_members WHERE group_id = ?1",
                params![id],
            )?;
            tx.commit()?;
            Ok(members.into_iter().map(|(_, l)| l).collect())
        })
        .await
    }

    /// Les noms des groupes SCIM d'un login, et s'il est provisionné.
    pub async fn scim_login_state(&self, login: &str) -> Result<(bool, Vec<String>)> {
        let login = login.to_owned();
        self.read(move |conn| {
            let provisioned: bool = conn
                .query_row(
                    "SELECT provisioned FROM users WHERE login = ?1",
                    params![login],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or(false);
            let groups = user_groups(conn, &login)?
                .into_iter()
                .map(|(_, n)| n)
                .collect();
            Ok((provisioned, groups))
        })
        .await
    }
}

/// Ce qu'une modification fait des membres d'un groupe (identifiants SCIM des logins).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupMembersChange {
    Keep,
    Replace(Vec<String>),
    Add(Vec<String>),
    Remove(Vec<String>),
    RemoveAll,
}
