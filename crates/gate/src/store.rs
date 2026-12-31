//! People, passkeys, sessions and invitations, in one SQLite file that only the gate reads.
//!
//! The commands (`neo-gate link …`) open the same file while the gate runs: every rule that must hold for both
//! (a code works once, the last administrator stays) is decided inside one transaction.
//! Codes and session cookies are kept as SHA-256 only.

use crate::{b64, now, random};
use ring::digest;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::Serialize;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// A session unused for this long ends.
pub const SESSION_IDLE: i64 = 30 * 86_400;
/// And in any case after this long.
pub const SESSION_MAX: i64 = 180 * 86_400;
/// How long a code or an invitation works.
pub const CODE_LIFE: i64 = 86_400;

#[derive(Debug)]
pub enum Error {
    /// What the person can be told.
    Refused(&'static str),
    Sql(rusqlite::Error),
}
impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::Sql(e)
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Refused(m) => f.write_str(m),
            Error::Sql(e) => write!(f, "database: {e}"),
        }
    }
}
type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    /// The WebAuthn user handle: random, says nothing about the person.
    pub id: Vec<u8>,
    pub name: String,
    pub admin: bool,
}

#[derive(Debug, Clone)]
pub struct Session {
    pub hash: Vec<u8>,
    pub person: Person,
    /// When the passkey was last used for this session.
    pub proved: i64,
}

/// What a code opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Invite {
    /// The first account: whoever has the code picks the name, and is an administrator.
    First,
    New {
        name: String,
        admin: bool,
    },
    /// One more passkey for someone who lost theirs.
    Known(Person),
}

pub struct Passkey {
    pub cose: Vec<u8>,
    pub count: u32,
    pub person: Person,
}

#[derive(Serialize)]
pub struct Row {
    pub id: String,
    pub name: String,
    pub created: i64,
    pub used: i64,
    pub current: bool,
}

#[derive(Serialize)]
pub struct PersonRow {
    pub name: String,
    pub admin: bool,
    pub passkeys: i64,
    pub used: Option<i64>,
}

#[derive(Serialize)]
pub struct InviteRow {
    pub id: String,
    pub name: String,
    pub admin: bool,
    pub known: bool,
    pub expires: i64,
}

pub struct Store(Mutex<Connection>);

pub fn hash(secret: &str) -> Vec<u8> {
    digest::digest(&digest::SHA256, secret.as_bytes())
        .as_ref()
        .to_vec()
}

/// A code typed by hand: case and separators do not count.
fn code_hash(code: &str) -> Vec<u8> {
    let plain: String = code
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .collect();
    hash(&plain)
}

/// 100 bits, without letters that look alike.
fn new_code() -> String {
    const LETTERS: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let c: Vec<u8> = random::<20>()
        .iter()
        .map(|b| LETTERS[usize::from(b & 31)])
        .collect();
    c.chunks(5)
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect::<Vec<_>>()
        .join("-")
}

/// A name becomes a login (`name@neo.local`) and travels in a header.
pub fn valid_name(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
        && name.as_bytes()[0].is_ascii_alphanumeric()
}

fn person(r: &rusqlite::Row<'_>) -> rusqlite::Result<Person> {
    Ok(Person {
        id: r.get("person")?,
        name: r.get("name")?,
        admin: r.get("admin")?,
    })
}

fn others_admin(c: &Connection, id: &[u8]) -> Result<bool> {
    Ok(c.query_row(
        "SELECT EXISTS(SELECT 1 FROM people WHERE admin AND person <> ?1)",
        [id],
        |r| r.get(0),
    )?)
}

impl Store {
    pub fn open(path: &Path) -> Result<Store> {
        let c = Connection::open(path)?;
        c.busy_timeout(std::time::Duration::from_secs(5))?;
        c.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;
             CREATE TABLE IF NOT EXISTS people (
                 person BLOB PRIMARY KEY, name TEXT NOT NULL UNIQUE, admin INTEGER NOT NULL, created INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS passkeys (
                 id BLOB PRIMARY KEY, person BLOB NOT NULL REFERENCES people ON DELETE CASCADE,
                 cose BLOB NOT NULL, count INTEGER NOT NULL, label TEXT NOT NULL,
                 created INTEGER NOT NULL, used INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS sessions (
                 hash BLOB PRIMARY KEY, public TEXT NOT NULL UNIQUE,
                 person BLOB NOT NULL REFERENCES people ON DELETE CASCADE,
                 passkey BLOB NOT NULL REFERENCES passkeys ON DELETE CASCADE,
                 browser TEXT NOT NULL, created INTEGER NOT NULL, used INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS invites (
                 hash BLOB PRIMARY KEY, public TEXT NOT NULL UNIQUE, name TEXT, admin INTEGER NOT NULL,
                 person BLOB REFERENCES people ON DELETE CASCADE, expires INTEGER NOT NULL);",
        )?;
        Ok(Store(Mutex::new(c)))
    }

    fn db(&self) -> MutexGuard<'_, Connection> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn write<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let mut c = self.db();
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    }

    pub fn empty(&self) -> Result<bool> {
        Ok(self
            .db()
            .query_row("SELECT NOT EXISTS(SELECT 1 FROM people)", [], |r| r.get(0))?)
    }

    /// The code of the first account; the previous one stops working. `None` once someone has an account.
    pub fn first_code(&self) -> Result<Option<String>> {
        self.write(|c| {
            if c.query_row("SELECT EXISTS(SELECT 1 FROM people)", [], |r| r.get(0))? {
                return Ok(None);
            }
            c.execute("DELETE FROM invites", [])?;
            Ok(Some(insert_code(c, None, true, None)?))
        })
    }

    /// An invitation for someone new. The one they already had stops working.
    pub fn invite(&self, name: &str, admin: bool) -> Result<String> {
        if !valid_name(name) {
            return Err(Error::Refused("bad-name"));
        }
        self.write(|c| {
            if by_name(c, name)?.is_some() {
                return Err(Error::Refused("name-taken"));
            }
            c.execute("DELETE FROM invites WHERE name = ?1", [name])?;
            insert_code(c, Some(name), admin, None)
        })
    }

    /// A link that adds one passkey to an account whose owner lost theirs.
    pub fn link(&self, name: &str) -> Result<String> {
        self.write(|c| {
            let p = by_name(c, name)?.ok_or(Error::Refused("unknown-person"))?;
            c.execute("DELETE FROM invites WHERE person = ?1", [&p.id])?;
            insert_code(c, Some(&p.name), p.admin, Some(&p.id))
        })
    }

    pub fn read_code(&self, code: &str) -> Result<Invite> {
        read_code(&self.db(), code)
    }

    pub fn revoke_invite(&self, public: &str) -> Result<()> {
        self.write(|c| {
            c.execute("DELETE FROM invites WHERE public = ?1", [public])?;
            Ok(())
        })
    }

    /// Uses up `code` and creates the account it opens, with its first passkey (or adds one to a known account).
    pub fn join(
        &self,
        code: &str,
        handle: &[u8],
        name: &str,
        key: &crate::webauthn::NewKey,
        label: &str,
    ) -> Result<Person> {
        self.write(|c| {
            let invite = read_code(c, code)?;
            c.execute("DELETE FROM invites WHERE hash = ?1", [code_hash(code)])?;
            let who = match invite {
                Invite::Known(p) => p,
                Invite::First => Person {
                    id: handle.to_vec(),
                    name: name.to_owned(),
                    admin: true,
                },
                Invite::New { name, admin } => Person {
                    id: handle.to_vec(),
                    name,
                    admin,
                },
            };
            if !valid_name(&who.name) {
                return Err(Error::Refused("bad-name"));
            }
            // The passkey was made for this handle: another one would never be found again.
            if who.id != handle {
                return Err(Error::Refused("expired"));
            }
            c.execute(
                "INSERT INTO people VALUES (?1, ?2, ?3, ?4) ON CONFLICT(person) DO NOTHING",
                params![who.id, who.name, who.admin, now()],
            )?;
            add_passkey(c, &who.id, key, label)?;
            Ok(who)
        })
    }

    pub fn add_passkey(
        &self,
        person: &[u8],
        key: &crate::webauthn::NewKey,
        label: &str,
    ) -> Result<()> {
        self.write(|c| add_passkey(c, person, key, label))
    }

    pub fn passkey(&self, id: &[u8]) -> Result<Option<Passkey>> {
        Ok(self
            .db()
            .query_row(
                "SELECT k.cose, k.count, p.* FROM passkeys k JOIN people p USING (person) WHERE k.id = ?1",
                [id],
                |r| {
                    Ok(Passkey {
                        cose: r.get("cose")?,
                        count: r.get("count")?,
                        person: person(r)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn passkey_ids(&self, person: &[u8]) -> Result<Vec<Vec<u8>>> {
        let c = self.db();
        let mut s = c.prepare("SELECT id FROM passkeys WHERE person = ?1")?;
        let ids = s.query_map([person], |r| r.get(0))?;
        Ok(ids.collect::<rusqlite::Result<_>>()?)
    }

    /// Opens a session after a passkey answered; `count` is its new counter (none right after it was made). `replaces`: the session of the same
    /// browser, which ends.
    pub fn open_session(
        &self,
        person: &[u8],
        passkey: &[u8],
        count: Option<u32>,
        browser: &str,
        replaces: Option<&[u8]>,
    ) -> Result<String> {
        let secret = b64(&random::<32>());
        self.write(|c| {
            let t = now();
            // Of two answers with the same counter, only one passes: the same check as `signed_in`, on the kept value.
            let moved = c.execute(
                "UPDATE passkeys SET used = ?1, count = coalesce(?2, count)
                 WHERE id = ?3 AND (?2 IS NULL OR ?2 = 0 AND count = 0 OR ?2 > count)",
                params![t, count, passkey],
            )?;
            if moved == 0 {
                return Err(Error::Refused("refused"));
            }
            c.execute(
                "DELETE FROM sessions WHERE hash = ?1 OR used < ?2 OR created < ?3",
                params![replaces, t - SESSION_IDLE, t - SESSION_MAX],
            )?;
            c.execute(
                "INSERT INTO sessions VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
                params![
                    hash(&secret),
                    b64(&random::<9>()),
                    person,
                    passkey,
                    browser,
                    t
                ],
            )?;
            Ok(())
        })?;
        Ok(secret)
    }

    /// The live session of a cookie.
    pub fn session(&self, secret: &str) -> Result<Option<Session>> {
        let h = hash(secret);
        let c = self.db();
        let t = now();
        let found = c
            .query_row(
                "SELECT s.created AS proved, s.used, p.* FROM sessions s JOIN people p USING (person)
                 WHERE s.hash = ?1 AND s.used >= ?2 AND s.created >= ?3",
                params![h, t - SESSION_IDLE, t - SESSION_MAX],
                |r| Ok((person(r)?, r.get::<_, i64>("proved")?, r.get::<_, i64>("used")?)),
            )
            .optional()?;
        let Some((person, proved, used)) = found else {
            return Ok(None);
        };
        if t - used >= 60 {
            c.execute(
                "UPDATE sessions SET used = ?1 WHERE hash = ?2",
                params![t, h],
            )?;
        }
        Ok(Some(Session {
            hash: h,
            person,
            proved,
        }))
    }

    /// Is this session still open? Asked again while a long connection lasts.
    pub fn alive(&self, hash: &[u8]) -> bool {
        let t = now();
        self.db()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sessions WHERE hash = ?1 AND created >= ?2)",
                params![hash, t - SESSION_MAX],
                |r| r.get(0),
            )
            .unwrap_or(false)
    }

    pub fn close(&self, hash: &[u8]) -> Result<()> {
        self.write(|c| {
            c.execute("DELETE FROM sessions WHERE hash = ?1", [hash])?;
            Ok(())
        })
    }

    /// Closes one session of `person` (`public`), or all but `keep`.
    pub fn revoke(&self, person: &[u8], public: Option<&str>, keep: &[u8]) -> Result<()> {
        self.write(|c| {
            match public {
                Some(p) => c.execute(
                    "DELETE FROM sessions WHERE person = ?1 AND public = ?2",
                    params![person, p],
                )?,
                None => c.execute(
                    "DELETE FROM sessions WHERE person = ?1 AND hash <> ?2",
                    params![person, keep],
                )?,
            };
            Ok(())
        })
    }

    /// Removes a passkey, with the sessions it opened. The last one stays: nobody could sign in again.
    pub fn remove_passkey(&self, person: &[u8], id: &[u8]) -> Result<()> {
        self.write(|c| {
            let n: i64 = c.query_row(
                "SELECT count(*) FROM passkeys WHERE person = ?1",
                [person],
                |r| r.get(0),
            )?;
            if n < 2 {
                return Err(Error::Refused("last-passkey"));
            }
            c.execute(
                "DELETE FROM passkeys WHERE person = ?1 AND id = ?2",
                params![person, id],
            )?;
            Ok(())
        })
    }

    /// Removes someone, with their passkeys and sessions. The last administrator stays.
    pub fn remove_person(&self, name: &str) -> Result<()> {
        self.write(|c| {
            let p = by_name(c, name)?.ok_or(Error::Refused("unknown-person"))?;
            if p.admin && !others_admin(c, &p.id)? {
                return Err(Error::Refused("last-admin"));
            }
            c.execute("DELETE FROM people WHERE person = ?1", [&p.id])?;
            if p.admin {
                // They could have kept an invitation for later.
                c.execute("DELETE FROM invites", [])?;
            }
            Ok(())
        })
    }

    pub fn passkeys(&self, person: &[u8], current: &[u8]) -> Result<Vec<Row>> {
        self.rows(
            "SELECT id, label AS name, created, used, id = (SELECT passkey FROM sessions WHERE hash = ?2) AS current
             FROM passkeys WHERE person = ?1 ORDER BY created",
            person,
            current,
            |r| Ok(b64(&r.get::<_, Vec<u8>>("id")?)),
        )
    }

    pub fn sessions(&self, person: &[u8], current: &[u8]) -> Result<Vec<Row>> {
        self.rows(
            "SELECT public AS id, browser AS name, created, used, hash = ?2 AS current
             FROM sessions WHERE person = ?1 ORDER BY used DESC",
            person,
            current,
            |r| r.get("id"),
        )
    }

    fn rows(
        &self,
        sql: &str,
        person: &[u8],
        current: &[u8],
        id: fn(&rusqlite::Row<'_>) -> rusqlite::Result<String>,
    ) -> Result<Vec<Row>> {
        let c = self.db();
        let mut s = c.prepare(sql)?;
        let rows = s.query_map(params![person, current], |r| {
            Ok(Row {
                id: id(r)?,
                name: r.get("name")?,
                created: r.get("created")?,
                used: r.get("used")?,
                current: r.get::<_, Option<bool>>("current")?.unwrap_or(false),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn people(&self) -> Result<Vec<PersonRow>> {
        let c = self.db();
        let mut s = c.prepare(
            "SELECT name, admin, (SELECT count(*) FROM passkeys k WHERE k.person = p.person) AS passkeys,
                    (SELECT max(used) FROM sessions s WHERE s.person = p.person) AS used
             FROM people p ORDER BY name",
        )?;
        let rows = s.query_map([], |r| {
            Ok(PersonRow {
                name: r.get("name")?,
                admin: r.get("admin")?,
                passkeys: r.get("passkeys")?,
                used: r.get("used")?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn invites(&self) -> Result<Vec<InviteRow>> {
        let c = self.db();
        let mut s = c.prepare(
            "SELECT public, name, admin, person IS NOT NULL AS known, expires FROM invites
             WHERE name IS NOT NULL AND expires > ?1 ORDER BY name",
        )?;
        let rows = s.query_map([now()], |r| {
            Ok(InviteRow {
                id: r.get("public")?,
                name: r.get("name")?,
                admin: r.get("admin")?,
                known: r.get("known")?,
                expires: r.get("expires")?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

fn by_name(c: &Connection, name: &str) -> Result<Option<Person>> {
    Ok(
        c.query_row("SELECT * FROM people WHERE name = ?1", [name], person)
            .optional()?,
    )
}

fn insert_code(
    c: &Connection,
    name: Option<&str>,
    admin: bool,
    person: Option<&[u8]>,
) -> Result<String> {
    let code = new_code();
    c.execute(
        "INSERT INTO invites VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            code_hash(&code),
            b64(&random::<9>()),
            name,
            admin,
            person,
            now() + CODE_LIFE
        ],
    )?;
    Ok(code)
}

fn read_code(c: &Connection, code: &str) -> Result<Invite> {
    let row = c
        .query_row(
            "SELECT i.name, i.admin, p.person, p.admin AS now_admin FROM invites i LEFT JOIN people p USING (person)
             WHERE i.hash = ?1 AND i.expires > ?2",
            params![code_hash(code), now()],
            |r| {
                Ok((
                    r.get::<_, Option<String>>("name")?,
                    r.get::<_, bool>("admin")?,
                    r.get::<_, Option<Vec<u8>>>("person")?,
                    r.get::<_, Option<bool>>("now_admin")?,
                ))
            },
        )
        .optional()?;
    match row {
        None => Err(Error::Refused("bad-code")),
        Some((None, ..)) => Ok(Invite::First),
        Some((Some(name), _, Some(id), now_admin)) => Ok(Invite::Known(Person {
            id,
            name,
            admin: now_admin.unwrap_or(false),
        })),
        Some((Some(name), admin, None, _)) => Ok(Invite::New { name, admin }),
    }
}

fn add_passkey(
    c: &Connection,
    person: &[u8],
    key: &crate::webauthn::NewKey,
    label: &str,
) -> Result<()> {
    let n = c.execute(
        "INSERT INTO passkeys VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6) ON CONFLICT(id) DO NOTHING",
        params![key.id, person, key.cose, key.count, label, now()],
    )?;
    if n == 0 {
        return Err(Error::Refused("passkey-known"));
    }
    Ok(())
}
