//! Journal d'usage des skills, propositions du curateur et journal de ses cycles
//! (tables `skill_usage`, `skill_proposals`, `curator_runs`, migrations 20 et 21).
//!
//! Rien de ceci ne contient de contenu de skill hors du `diff`/`payload` d'une proposition
//! (montrés à l'humain qui approuve) ; le journal d'usage ne garde que des noms et des dates.

use std::collections::BTreeMap;

use crate::sql::{params, OptionalExtension};

use crate::sessions::now_ms;
use crate::{Result, Store, StoreError};

/// Lignes d'usage conservées (les plus anciennes sont élaguées).
pub const MAX_USAGE_ROWS: usize = 50_000;
/// Propositions conservées, toutes statuts confondus.
pub const MAX_PROPOSALS_KEPT: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SkillUsageTotals {
    /// Chargements par le modèle (`skill_view`).
    pub loaded: u32,
    /// Invocations par commande slash.
    pub used: u32,
    pub success: u32,
    pub failure: u32,
    /// Dernière utilisation (ms depuis l'epoch), 0 si jamais.
    pub last_at: i64,
}

impl SkillUsageTotals {
    /// Le compteur lu par l'app (`usage`).
    pub fn usage(&self) -> u32 {
        self.loaded + self.used
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewSkillProposal {
    pub id: String,
    pub cycle_id: String,
    /// `patch`, `consolidate` ou `archive`.
    pub kind: String,
    pub skill: String,
    pub other_skills: Vec<String>,
    pub title: String,
    pub rationale: String,
    pub base_hash: String,
    pub payload: String,
    pub diff: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillProposal {
    pub id: String,
    pub created_at: i64,
    pub cycle_id: String,
    pub kind: String,
    pub skill: String,
    pub other_skills: Vec<String>,
    pub title: String,
    pub rationale: String,
    pub base_hash: String,
    pub payload: String,
    pub diff: String,
    pub status: String,
    pub decided_at: Option<i64>,
    pub backup_id: Option<String>,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CuratorRun {
    pub id: String,
    pub started_at: i64,
    pub finished_at: Option<i64>,
    pub status: String,
    pub reviewed: u32,
    pub proposed: u32,
    pub error: String,
}

const PROPOSAL_COLS: &str =
    "id, created_at, cycle_id, kind, skill, other_skills, title, rationale, \
     base_hash, payload, diff, status, decided_at, backup_id, note";

fn proposal_row(r: &crate::sql::Row<'_>) -> crate::sql::Result<SkillProposal> {
    let others: String = r.get(5)?;
    Ok(SkillProposal {
        id: r.get(0)?,
        created_at: r.get(1)?,
        cycle_id: r.get(2)?,
        kind: r.get(3)?,
        skill: r.get(4)?,
        other_skills: serde_json::from_str(&others).unwrap_or_default(),
        title: r.get(6)?,
        rationale: r.get(7)?,
        base_hash: r.get(8)?,
        payload: r.get(9)?,
        diff: r.get(10)?,
        status: r.get(11)?,
        decided_at: r.get(12)?,
        backup_id: r.get(13)?,
        note: r.get(14)?,
    })
}

impl Store {
    /// Note le chargement d'un skill (`kind` : `loaded` ou `used`), résultat `pending`.
    pub async fn skill_usage_record(
        &self,
        skill: &str,
        profile: &str,
        session_id: &str,
        kind: &str,
    ) -> Result<()> {
        if !matches!(kind, "loaded" | "used") {
            return Err(StoreError::Conflict("unknown usage kind".into()));
        }
        let (skill, profile, session_id, kind) = (
            skill.to_owned(),
            profile.to_owned(),
            session_id.to_owned(),
            kind.to_owned(),
        );
        self.write(move |conn| {
            conn.execute(
                "INSERT INTO skill_usage (skill, profile, session_id, kind, at) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![skill, profile, session_id, kind, now_ms()],
            )?;
            // Élagage : au plus MAX_USAGE_ROWS lignes.
            conn.execute(
                "DELETE FROM skill_usage WHERE id <= \
                 (SELECT id FROM skill_usage ORDER BY id DESC LIMIT 1 OFFSET ?1)",
                [MAX_USAGE_ROWS as i64],
            )?;
            Ok(())
        })
        .await
    }

    /// Fin d'un tour : les chargements `pending` de la session reçoivent le résultat. Rend le
    /// nombre de lignes touchées.
    pub async fn skill_usage_resolve(&self, session_id: &str, success: bool) -> Result<usize> {
        let session_id = session_id.to_owned();
        let outcome = if success { "success" } else { "failure" };
        self.write(move |conn| {
            Ok(conn.execute(
                "UPDATE skill_usage SET outcome = ?2 WHERE session_id = ?1 AND outcome = 'pending'",
                params![session_id, outcome],
            )?)
        })
        .await
    }

    /// Compteurs par skill. `profile` : un profil seulement ; `None` : tous.
    pub async fn skill_usage_totals(
        &self,
        profile: Option<&str>,
    ) -> Result<BTreeMap<String, SkillUsageTotals>> {
        let profile = profile.map(str::to_owned);
        self.read(move |conn| {
            let mut st = conn.prepare(
                "SELECT skill, \
                   SUM(CASE WHEN kind = 'loaded' THEN 1 ELSE 0 END), SUM(CASE WHEN kind = 'used' THEN 1 ELSE 0 END), \
                   SUM(CASE WHEN outcome = 'success' THEN 1 ELSE 0 END), \
                   SUM(CASE WHEN outcome = 'failure' THEN 1 ELSE 0 END), MAX(at) \
                 FROM skill_usage WHERE (?1 IS NULL OR profile = ?1) GROUP BY skill",
            )?;
            let rows = st.query_map([profile], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    SkillUsageTotals {
                        loaded: r.get::<_, i64>(1)? as u32,
                        used: r.get::<_, i64>(2)? as u32,
                        success: r.get::<_, i64>(3)? as u32,
                        failure: r.get::<_, i64>(4)? as u32,
                        last_at: r.get(5)?,
                    },
                ))
            })?;
            Ok(rows.collect::<crate::sql::Result<_>>()?)
        })
        .await
    }

    /// Échecs enregistrés depuis `since_ms`.
    pub async fn skill_usage_failures_since(&self, since_ms: i64) -> Result<u32> {
        self.read(move |conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM skill_usage WHERE outcome = 'failure' AND at >= ?1",
                [since_ms],
                |r| r.get::<_, i64>(0),
            )? as u32)
        })
        .await
    }

    /// Oublie le journal d'un skill (il a été supprimé).
    pub async fn skill_usage_forget(&self, skill: &str) -> Result<()> {
        let skill = skill.to_owned();
        self.write(move |conn| {
            conn.execute("DELETE FROM skill_usage WHERE skill = ?1", [skill])?;
            Ok(())
        })
        .await
    }

    // ------------------------------------------------------------------ propositions

    /// Enregistre une proposition `pending`. Refuse (`Conflict`) si le plafond est atteint par des
    /// propositions encore en attente ; sinon élague les plus anciennes traitées.
    pub async fn proposal_insert(&self, p: NewSkillProposal) -> Result<()> {
        self.write(move |conn| {
            let tx = conn.transaction()?;
            let pending: i64 = tx.query_row(
                "SELECT COUNT(*) FROM skill_proposals WHERE status = 'pending'",
                [],
                |r| r.get(0),
            )?;
            if pending as usize >= MAX_PROPOSALS_KEPT {
                return Err(StoreError::Conflict("too many pending proposals".into()));
            }
            tx.execute(
                "INSERT INTO skill_proposals (id, created_at, cycle_id, kind, skill, other_skills, \
                 title, rationale, base_hash, payload, diff) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    p.id,
                    now_ms(),
                    p.cycle_id,
                    p.kind,
                    p.skill,
                    serde_json::to_string(&p.other_skills).unwrap_or_else(|_| "[]".into()),
                    p.title,
                    p.rationale,
                    p.base_hash,
                    p.payload,
                    p.diff
                ],
            )?;
            tx.execute(
                "DELETE FROM skill_proposals WHERE status != 'pending' AND id NOT IN \
                 (SELECT id FROM skill_proposals ORDER BY created_at DESC LIMIT ?1)",
                [MAX_PROPOSALS_KEPT as i64],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
    }

    pub async fn proposal_get(&self, id: &str) -> Result<Option<SkillProposal>> {
        let id = id.to_owned();
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    &format!("SELECT {PROPOSAL_COLS} FROM skill_proposals WHERE id = ?1"),
                    [id],
                    proposal_row,
                )
                .optional()?)
        })
        .await
    }

    /// Les plus récentes d'abord ; `status` filtre.
    pub async fn proposals_list(
        &self,
        status: Option<&str>,
        limit: usize,
    ) -> Result<Vec<SkillProposal>> {
        let status = status.map(str::to_owned);
        let limit = limit.clamp(1, MAX_PROPOSALS_KEPT) as i64;
        self.read(move |conn| {
            let mut st = conn.prepare(&format!(
                "SELECT {PROPOSAL_COLS} FROM skill_proposals \
                 WHERE (?1 IS NULL OR status = ?1) ORDER BY created_at DESC, id LIMIT ?2"
            ))?;
            let rows = st.query_map(params![status, limit], proposal_row)?;
            Ok(rows.collect::<crate::sql::Result<_>>()?)
        })
        .await
    }

    /// Décision sur une proposition **encore en attente** : `false` si elle ne l'était plus
    /// (deux approbations concurrentes : une seule gagne).
    pub async fn proposal_decide(
        &self,
        id: &str,
        status: &str,
        backup_id: Option<&str>,
        note: &str,
    ) -> Result<bool> {
        if !matches!(status, "applied" | "rejected" | "expired" | "failed") {
            return Err(StoreError::Conflict("unknown proposal status".into()));
        }
        let (id, status, backup, note) = (
            id.to_owned(),
            status.to_owned(),
            backup_id.map(str::to_owned),
            note.chars().take(500).collect::<String>(),
        );
        self.write(move |conn| {
            Ok(conn.execute(
                "UPDATE skill_proposals SET status = ?2, decided_at = ?3, backup_id = ?4, note = ?5 \
                 WHERE id = ?1 AND status = 'pending'",
                params![id, status, now_ms(), backup, note],
            )? == 1)
        })
        .await
    }

    /// Les propositions en attente créées avant `before_ms` expirent. Rend leur nombre.
    pub async fn proposals_expire(&self, before_ms: i64) -> Result<usize> {
        self.write(move |conn| {
            Ok(conn.execute(
                "UPDATE skill_proposals SET status = 'expired', decided_at = ?2 \
                 WHERE status = 'pending' AND created_at < ?1",
                params![before_ms, now_ms()],
            )?)
        })
        .await
    }

    /// `true` si une proposition en attente vise déjà ce skill (pas de doublon).
    pub async fn proposal_pending_for(&self, skill: &str) -> Result<bool> {
        let skill = skill.to_owned();
        self.read(move |conn| {
            Ok(conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM skill_proposals WHERE status = 'pending' AND skill = ?1)",
                [skill],
                |r| r.get(0),
            )?)
        })
        .await
    }

    // ------------------------------------------------------------------ cycles

    pub async fn curator_run_start(&self, id: &str) -> Result<()> {
        let id = id.to_owned();
        self.write(move |conn| {
            conn.execute(
                "INSERT INTO curator_runs (id, started_at, status) VALUES (?1, ?2, 'running')",
                params![id, now_ms()],
            )?;
            // Garde les 50 derniers.
            conn.execute(
                "DELETE FROM curator_runs WHERE id NOT IN \
                 (SELECT id FROM curator_runs ORDER BY started_at DESC LIMIT 50)",
                [],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn curator_run_finish(
        &self,
        id: &str,
        status: &str,
        reviewed: u32,
        proposed: u32,
        error: &str,
    ) -> Result<()> {
        let (id, status, error) = (
            id.to_owned(),
            status.to_owned(),
            error.chars().take(300).collect::<String>(),
        );
        self.write(move |conn| {
            conn.execute(
                "UPDATE curator_runs SET finished_at = ?2, status = ?3, reviewed = ?4, \
                 proposed = ?5, error = ?6 WHERE id = ?1",
                params![id, now_ms(), status, reviewed, proposed, error],
            )?;
            Ok(())
        })
        .await
    }

    /// Le dernier cycle (démarré le plus récemment), quel que soit son état.
    pub async fn curator_last_run(&self) -> Result<Option<CuratorRun>> {
        self.read(|conn| {
            Ok(conn
                .query_row(
                    "SELECT id, started_at, finished_at, status, reviewed, proposed, error \
                     FROM curator_runs ORDER BY started_at DESC, rowid DESC LIMIT 1",
                    [],
                    |r| {
                        Ok(CuratorRun {
                            id: r.get(0)?,
                            started_at: r.get(1)?,
                            finished_at: r.get(2)?,
                            status: r.get(3)?,
                            reviewed: r.get::<_, i64>(4)? as u32,
                            proposed: r.get::<_, i64>(5)? as u32,
                            error: r.get(6)?,
                        })
                    },
                )
                .optional()?)
        })
        .await
    }

    /// Les cycles `running` laissés par un arrêt brutal passent en `failed`.
    pub async fn curator_runs_recover(&self) -> Result<usize> {
        self.write(|conn| {
            Ok(conn.execute(
                "UPDATE curator_runs SET status = 'failed', finished_at = ?1, \
                 error = 'interrupted by a restart' WHERE status = 'running'",
                [now_ms()],
            )?)
        })
        .await
    }
}
