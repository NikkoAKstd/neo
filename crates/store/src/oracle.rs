//! Oracle (tables `oracle_state` et `oracle_work`) : l'état de l'assistant qui pilote Neo et le tableau du
//! travail qu'il confie à des sessions. La logique (qui lance quoi, quand un rapport revient) est dans
//! `neo-server` (`crate::oracle`) ; ici, seulement la persistance.

use crate::sql::{params, OptionalExtension, Row};
use serde::Serialize;
use serde_json::Value;

use crate::sessions::now_ms;
use crate::{Result, Store, StoreError};

/// `sessions.source` des conversations d'Oracle (cachées des listes).
pub const ORACLE_SOURCE: &str = "oracle";
/// Plus long rapport conservé sur une ligne du tableau (caractères).
pub const MAX_ORACLE_REPORT: usize = 60_000;
/// Plus long titre d'un travail (caractères).
const MAX_TITLE: usize = 200;
/// Plus gros document d'état (octets).
const MAX_STATE_BYTES: usize = 128 * 1024;
/// Statuts admis d'un travail.
const STATUSES: [&str; 6] = [
    "running",
    "waiting",
    "answered",
    "failed",
    "taken_over",
    "done",
];

/// Une ligne du tableau du travail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OracleWork {
    pub id: i64,
    pub session_id: String,
    pub title: String,
    pub project: Option<String>,
    /// `running`, `waiting` (une carte attend une décision), `answered`, `failed`, `taken_over`
    /// (la personne a repris la session), `done`.
    pub status: String,
    /// La session a été ouverte par Oracle (et non reprise).
    pub created: bool,
    /// Tours confiés à cette session pour ce travail.
    pub rounds: i64,
    /// Dernière réponse de la session (tronquée).
    pub report: Option<String>,
    /// Millisecondes Unix.
    pub created_at: i64,
    pub updated_at: i64,
    pub closed_at: Option<i64>,
}

/// Un travail à inscrire.
#[derive(Debug, Clone, Default)]
pub struct NewOracleWork {
    pub session_id: String,
    pub title: String,
    pub project: Option<String>,
    pub created: bool,
}

/// Une session récente, telle qu'Oracle la voit pour décider où envoyer du travail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OracleSessionRow {
    pub id: String,
    pub title: Option<String>,
    pub cwd: Option<String>,
    pub source: String,
    /// Millisecondes Unix.
    pub updated_at: i64,
}

fn cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn work_row(r: &Row<'_>) -> crate::sql::Result<OracleWork> {
    Ok(OracleWork {
        id: r.get(0)?,
        session_id: r.get(1)?,
        title: r.get(2)?,
        project: r.get(3)?,
        status: r.get(4)?,
        created: r.get::<_, i64>(5)? != 0,
        rounds: r.get(6)?,
        report: r.get(7)?,
        created_at: r.get(8)?,
        updated_at: r.get(9)?,
        closed_at: r.get(10)?,
    })
}

const WORK_COLS: &str =
    "id, session_id, title, project, status, created, rounds, report, created_at, \
     updated_at, closed_at";

impl Store {
    /// Le document d'état `key` (`None` : jamais écrit).
    pub async fn oracle_state(&self, key: &str) -> Result<Option<Value>> {
        let key = key.to_owned();
        self.read(move |conn| {
            let v: Option<String> = conn
                .query_row(
                    "SELECT value FROM oracle_state WHERE key = ?1",
                    params![key],
                    |r| r.get(0),
                )
                .optional()?;
            match v {
                None => Ok(None),
                Some(s) => serde_json::from_str(&s)
                    .map(Some)
                    .map_err(|_| StoreError::Corrupt("oracle state".into())),
            }
        })
        .await
    }

    /// Remplace le document d'état `key` (`Null` : l'efface).
    pub async fn set_oracle_state(&self, key: &str, value: Value) -> Result<()> {
        let key = key.to_owned();
        let doc = value.to_string();
        if doc.len() > MAX_STATE_BYTES {
            return Err(StoreError::TooLarge {
                size: doc.len(),
                max: MAX_STATE_BYTES,
            });
        }
        self.write(move |conn| {
            if value.is_null() {
                conn.execute("DELETE FROM oracle_state WHERE key = ?1", params![key])?;
            } else {
                conn.execute(
                    "INSERT INTO oracle_state (key, value) VALUES (?1, ?2) \
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    params![key, doc],
                )?;
            }
            Ok(())
        })
        .await
    }

    /// Marque une session comme conversation d'Oracle : `source = 'oracle'`, cachée des listes.
    pub async fn mark_oracle_session(&self, session: &str) -> Result<()> {
        let session = session.to_owned();
        self.write(move |conn| {
            let n = conn.execute(
                "UPDATE sessions SET source = ?2, hidden = 1 WHERE id = ?1",
                params![session, ORACLE_SOURCE],
            )?;
            if n == 0 {
                return Err(StoreError::NotFound("session".into()));
            }
            Ok(())
        })
        .await
    }

    /// Inscrit un travail (statut `running`, un tour).
    pub async fn oracle_work_add(&self, new: NewOracleWork) -> Result<OracleWork> {
        let title = cut(new.title.trim(), MAX_TITLE);
        if title.is_empty() {
            return Err(StoreError::InvalidContent("a work needs a title".into()));
        }
        let project = new
            .project
            .map(|p| cut(p.trim(), MAX_TITLE))
            .filter(|p| !p.is_empty());
        self.write(move |conn| {
            let now = now_ms();
            conn.execute(
                "INSERT INTO oracle_work (session_id, title, project, status, created, rounds, created_at, updated_at) \
                 VALUES (?1, ?2, ?3, 'running', ?4, 1, ?5, ?5)",
                params![new.session_id, title, project, i64::from(new.created), now],
            )?;
            let id = conn.last_insert_rowid();
            Ok(conn.query_row(
                &format!("SELECT {WORK_COLS} FROM oracle_work WHERE id = ?1"),
                params![id],
                work_row,
            )?)
        })
        .await
    }

    /// Un travail par son identifiant.
    pub async fn oracle_work_get(&self, id: i64) -> Result<OracleWork> {
        self.read(move |conn| {
            conn.query_row(
                &format!("SELECT {WORK_COLS} FROM oracle_work WHERE id = ?1"),
                params![id],
                work_row,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound("work".into()))
        })
        .await
    }

    /// Le travail ouvert (non clos) qui tient la session, s'il y en a un.
    pub async fn oracle_work_of_session(&self, session: &str) -> Result<Option<OracleWork>> {
        let session = session.to_owned();
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    &format!(
                        "SELECT {WORK_COLS} FROM oracle_work WHERE session_id = ?1 AND closed_at IS NULL \
                         ORDER BY id DESC LIMIT 1"
                    ),
                    params![session],
                    work_row,
                )
                .optional()?)
        })
        .await
    }

    /// Le tableau : les travaux ouverts, puis (avec `closed`) les clos, du plus récent au plus ancien.
    pub async fn oracle_work_list(&self, closed: bool, limit: u32) -> Result<Vec<OracleWork>> {
        let limit = i64::from(limit.clamp(1, 500));
        self.read(move |conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT {WORK_COLS} FROM oracle_work WHERE (?1 = 1 OR closed_at IS NULL) \
                 ORDER BY (closed_at IS NOT NULL), updated_at DESC, id DESC LIMIT ?2"
            ))?;
            let rows = stmt
                .query_map(params![i64::from(closed), limit], work_row)?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// Change le statut d'un travail ouvert (et son rapport quand `report` est donné). `None` : le travail
    /// est clos ou n'existe pas (rien n'est écrit).
    pub async fn oracle_work_set_status(
        &self,
        id: i64,
        status: &str,
        report: Option<String>,
    ) -> Result<Option<OracleWork>> {
        if !STATUSES.contains(&status) || status == "done" {
            return Err(StoreError::InvalidContent("unknown work status".into()));
        }
        let status = status.to_owned();
        let report = report.map(|r| cut(&r, MAX_ORACLE_REPORT));
        self.write(move |conn| {
            let n = conn.execute(
                "UPDATE oracle_work SET status = ?2, report = COALESCE(?3, report), updated_at = ?4 \
                 WHERE id = ?1 AND closed_at IS NULL",
                params![id, status, report, now_ms()],
            )?;
            if n == 0 {
                return Ok(None);
            }
            Ok(Some(conn.query_row(
                &format!("SELECT {WORK_COLS} FROM oracle_work WHERE id = ?1"),
                params![id],
                work_row,
            )?))
        })
        .await
    }

    /// Un nouveau tour confié pour un travail ouvert : `running`, un tour de plus. `None` : clos ou inconnu.
    pub async fn oracle_work_next_round(&self, id: i64) -> Result<Option<OracleWork>> {
        self.write(move |conn| {
            let n = conn.execute(
                "UPDATE oracle_work SET status = 'running', rounds = rounds + 1, updated_at = ?2 \
                 WHERE id = ?1 AND closed_at IS NULL",
                params![id, now_ms()],
            )?;
            if n == 0 {
                return Ok(None);
            }
            Ok(Some(conn.query_row(
                &format!("SELECT {WORK_COLS} FROM oracle_work WHERE id = ?1"),
                params![id],
                work_row,
            )?))
        })
        .await
    }

    /// Clôt un travail (`done`). Déjà clos : rendu tel quel.
    pub async fn oracle_work_close(&self, id: i64) -> Result<OracleWork> {
        self.write(move |conn| {
            let now = now_ms();
            conn.execute(
                "UPDATE oracle_work SET status = 'done', closed_at = ?2, updated_at = ?2 \
                 WHERE id = ?1 AND closed_at IS NULL",
                params![id, now],
            )?;
            conn.query_row(
                &format!("SELECT {WORK_COLS} FROM oracle_work WHERE id = ?1"),
                params![id],
                work_row,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound("work".into()))
        })
        .await
    }

    /// Les sessions visibles du profil actives depuis `since_ms` (ni cachées, ni archivées, ni runs
    /// planifiés, ni conversations d'Oracle), de la plus récente à la plus ancienne.
    pub async fn oracle_recent_sessions(
        &self,
        profile: &str,
        since_ms: i64,
        limit: u32,
    ) -> Result<Vec<OracleSessionRow>> {
        let profile = profile.to_owned();
        let limit = i64::from(limit.clamp(1, 200));
        self.read(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT id, title, cwd, source, updated_at FROM sessions \
                 WHERE profile = ?1 AND hidden = 0 AND archived = 0 AND updated_at >= ?2 \
                   AND source NOT IN ('cron', 'oracle') \
                 ORDER BY updated_at DESC LIMIT ?3",
            )?;
            let rows = stmt
                .query_map(params![profile, since_ms, limit], |r| {
                    Ok(OracleSessionRow {
                        id: r.get(0)?,
                        title: r.get(1)?,
                        cwd: r.get(2)?,
                        source: r.get(3)?,
                        updated_at: r.get(4)?,
                    })
                })?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// Dernier message `user` VISIBLE d'une session (ms), pour savoir si la personne y a écrit.
    pub async fn last_visible_user_message_at(&self, session: &str) -> Result<Option<i64>> {
        let session = session.to_owned();
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT MAX(created_at) FROM messages WHERE session_id = ?1 AND role = 'user' \
                     AND (display_kind IS NULL OR display_kind <> 'hidden')",
                    params![session],
                    |r| r.get::<_, Option<i64>>(0),
                )
                .optional()?
                .flatten())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NewSession;

    async fn store() -> Store {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        std::mem::forget(dir);
        Store::open(&path).unwrap()
    }

    #[tokio::test]
    async fn state_round_trips_and_null_clears() {
        let s = store().await;
        assert_eq!(s.oracle_state("settings").await.unwrap(), None);
        s.set_oracle_state("settings", serde_json::json!({"enabled": true}))
            .await
            .unwrap();
        assert_eq!(
            s.oracle_state("settings").await.unwrap(),
            Some(serde_json::json!({"enabled": true}))
        );
        s.set_oracle_state("settings", Value::Null).await.unwrap();
        assert_eq!(s.oracle_state("settings").await.unwrap(), None);
    }

    #[tokio::test]
    async fn work_lifecycle() {
        let s = store().await;
        let w = s
            .oracle_work_add(NewOracleWork {
                session_id: "s1".into(),
                title: "  Article du blog ".into(),
                project: Some("blog".into()),
                created: true,
            })
            .await
            .unwrap();
        assert_eq!(w.title, "Article du blog");
        assert_eq!((w.status.as_str(), w.rounds), ("running", 1));
        assert_eq!(
            s.oracle_work_of_session("s1").await.unwrap().unwrap().id,
            w.id
        );

        let a = s
            .oracle_work_set_status(w.id, "answered", Some("fini".into()))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(a.report.as_deref(), Some("fini"));
        assert!(s.oracle_work_set_status(w.id, "nope", None).await.is_err());

        let n = s.oracle_work_next_round(w.id).await.unwrap().unwrap();
        assert_eq!((n.status.as_str(), n.rounds), ("running", 2));
        // The report is kept when no new one is given.
        assert_eq!(n.report.as_deref(), Some("fini"));

        let c = s.oracle_work_close(w.id).await.unwrap();
        assert_eq!(c.status, "done");
        assert!(c.closed_at.is_some());
        assert!(s.oracle_work_of_session("s1").await.unwrap().is_none());
        assert!(s.oracle_work_next_round(w.id).await.unwrap().is_none());
        assert!(s
            .oracle_work_set_status(w.id, "failed", None)
            .await
            .unwrap()
            .is_none());
        assert!(s.oracle_work_list(false, 50).await.unwrap().is_empty());
        assert_eq!(s.oracle_work_list(true, 50).await.unwrap().len(), 1);
        assert!(matches!(
            s.oracle_work_close(999).await,
            Err(StoreError::NotFound(_))
        ));
    }

    #[tokio::test]
    async fn oracle_sessions_are_hidden_from_recent() {
        let s = store().await;
        let mk = || NewSession {
            model: "m".into(),
            system_prompt: String::new(),
            tools_json: "[]".into(),
            mcp_tools_json: "[]".into(),
            cwd: None,
        };
        let a = s.create_session_in_profile(mk(), "default").await.unwrap();
        let b = s.create_session_in_profile(mk(), "default").await.unwrap();
        s.mark_oracle_session(&b.id.0).await.unwrap();
        let rows = s.oracle_recent_sessions("default", 0, 50).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, a.id.0);
        let rec = s.get_session(&b.id).await.unwrap();
        assert!(rec.hidden);
        assert!(s.mark_oracle_session("ghost").await.is_err());
    }
}
