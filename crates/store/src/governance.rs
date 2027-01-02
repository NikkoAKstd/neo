//! Gouvernance : journal d'audit chaîné (`audit_log`), annuaire des logins (`users`), propriétaire des
//! sessions (`sessions.owner`), consommation par login (`user_ledger`), purge par ancienneté ou par login,
//! et copie cohérente de la base (`VACUUM INTO`).

use crate::sql::{params, OptionalExtension, TransactionBehavior};
use ring::digest::{digest, SHA256};
use serde::Serialize;

use crate::sessions::now_ms;
use crate::{Result, SessionId, Spent, Store, StoreError};

/// Empreinte de la première ligne du journal.
pub const AUDIT_GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";
/// Longueur maximale d'un champ texte du journal (au-delà : tronqué).
const MAX_FIELD: usize = 512;
const MAX_DETAIL: usize = 4096;

/// Une entrée à écrire.
#[derive(Debug, Clone, Default)]
pub struct NewAudit {
    pub actor: String,
    pub action: String,
    pub target: String,
    pub outcome: String,
    /// Objet JSON, sans secret ni contenu de message.
    pub detail: serde_json::Value,
}

/// Une entrée lue.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AuditEntry {
    pub id: i64,
    pub at: i64,
    pub actor: String,
    pub action: String,
    pub target: String,
    pub outcome: String,
    pub detail: serde_json::Value,
    pub hash: String,
}

/// Filtre de lecture.
#[derive(Debug, Clone, Default)]
pub struct AuditQuery {
    pub actor: Option<String>,
    /// Préfixe d'action (`config.` : toutes les écritures de config).
    pub action: Option<String>,
    pub since_ms: Option<i64>,
    pub before_id: Option<i64>,
    pub limit: u32,
}

/// Résultat de la vérification de la chaîne.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AuditCheck {
    pub entries: u64,
    /// Première ligne dont l'empreinte ne correspond pas (modifiée, ou chaîne coupée ailleurs qu'au début).
    pub broken_at: Option<i64>,
}

/// Un login connu du serveur.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UserRow {
    pub login: String,
    pub groups: Vec<String>,
    pub first_seen: i64,
    pub last_seen: i64,
    pub disabled: bool,
}

fn clip(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_owned();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_owned()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// L'empreinte d'une ligne : SHA-256 de l'empreinte précédente et des champs, séparés par `\u{1f}`.
fn line_hash(
    prev: &str,
    at: i64,
    actor: &str,
    action: &str,
    target: &str,
    outcome: &str,
    detail: &str,
) -> String {
    let line = format!(
        "{prev}\u{1f}{at}\u{1f}{actor}\u{1f}{action}\u{1f}{target}\u{1f}{outcome}\u{1f}{detail}"
    );
    hex(digest(&SHA256, line.as_bytes()).as_ref())
}

fn audit_from_row(r: &crate::sql::Row<'_>) -> crate::sql::Result<AuditEntry> {
    let detail: String = r.get(6)?;
    Ok(AuditEntry {
        id: r.get(0)?,
        at: r.get(1)?,
        actor: r.get(2)?,
        action: r.get(3)?,
        target: r.get(4)?,
        outcome: r.get(5)?,
        detail: serde_json::from_str(&detail).unwrap_or(serde_json::Value::Null),
        hash: r.get(7)?,
    })
}

/// A part of someone's work, handed over on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Work {
    Conversations,
    Artifacts,
}

/// See [`Store::holdings`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct Holdings {
    pub sessions: u64,
    pub artifacts: u64,
    pub scheduled_tasks: u64,
    /// Not done and not archived.
    pub kanban_tasks: u64,
    /// Links that stop when their account is closed: theirs, and those to their conversations.
    pub shared_links: u64,
    /// Keys of the OpenAI-compatible API, expired ones included until they are removed.
    pub api_keys: u64,
    /// Slack and Teams accounts linked to this login.
    pub chat_accounts: u64,
}

/// Which conversations the retention durations reach: idle since before a date, in milliseconds.
#[derive(Debug, Clone, Default)]
pub struct Expiry {
    /// `None`: those of an agent without a duration of its own are kept.
    pub before_ms: Option<i64>,
    /// Pinned ones, which are otherwise kept for ever.
    pub pinned_before_ms: Option<i64>,
    /// Agents with their own date, in place of `before_ms`.
    pub agents: std::collections::HashMap<String, i64>,
    /// Date of the conversations opened by scheduled tasks, in place of the two above.
    pub scheduled_before_ms: Option<i64>,
    /// Logins under a hold.
    pub held: Vec<String>,
}

impl Expiry {
    /// Nothing idle since after this can be reached.
    fn latest(&self) -> i64 {
        let dates = self.agents.values().copied();
        dates
            .chain(self.before_ms)
            .chain(self.pinned_before_ms)
            .chain(self.scheduled_before_ms)
            .max()
            .unwrap_or(i64::MIN)
    }

    fn reaches(
        &self,
        id: &str,
        owner: Option<&str>,
        agent: &str,
        scheduled: bool,
        pinned: bool,
        updated_ms: i64,
    ) -> bool {
        if is_held(&self.held, id, owner) {
            return false;
        }
        let own = self
            .scheduled_before_ms
            .filter(|_| scheduled)
            .or_else(|| self.agents.get(agent).copied());
        let date = match (pinned, own) {
            // A pin never shortens: it waits for the older of the two dates.
            (true, Some(own)) => self.pinned_before_ms.map(|p| p.min(own)),
            (true, None) => self.pinned_before_ms,
            (false, own) => own.or(self.before_ms),
        };
        date.is_some_and(|d| updated_ms < d)
    }
}

/// The ids `expiry` reaches, oldest first; of the login `only` when given.
fn expired(
    conn: &crate::sql::Connection,
    expiry: &Expiry,
    only: Option<&str>,
) -> crate::sql::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT id, owner, profile, pinned, updated_at, source FROM sessions \
         WHERE updated_at < ?1 AND (?2 IS NULL OR LOWER(owner) = LOWER(?2)) ORDER BY updated_at",
    )?;
    let rows = stmt
        .query_map(params![expiry.latest(), only], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, String>(5)?,
            ))
        })?
        .collect::<crate::sql::Result<Vec<_>>>()?;
    Ok(rows
        .into_iter()
        .filter(|(id, owner, agent, pinned, at, source)| {
            expiry.reaches(
                id,
                owner.as_deref(),
                agent,
                source == "cron",
                *pinned != 0,
                *at,
            )
        })
        .map(|r| r.0)
        .collect())
}

fn is_held(held: &[String], id: &str, owner: Option<&str>) -> bool {
    held.iter().any(
        |h| match h.strip_prefix(crate::deployment_config::HELD_CONVERSATION) {
            Some(held) => held == id,
            None => owner.is_some_and(|o| h.eq_ignore_ascii_case(o)),
        },
    )
}

impl Store {
    // ------------------------------------------------------------------ audit

    /// Ajoute une entrée au journal, chaînée à la précédente. Rend l'entrée écrite.
    pub async fn audit_append(&self, e: NewAudit) -> Result<AuditEntry> {
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let prev: String = tx
                .query_row("SELECT hash FROM audit_log ORDER BY id DESC LIMIT 1", [], |r| r.get(0))
                .optional()?
                .unwrap_or_else(|| AUDIT_GENESIS.to_owned());
            let at = now_ms();
            let actor = clip(&e.actor, MAX_FIELD);
            let action = clip(&e.action, MAX_FIELD);
            let target = clip(&e.target, MAX_FIELD);
            let outcome = if e.outcome.is_empty() { "ok".to_owned() } else { clip(&e.outcome, 32) };
            let mut detail = if e.detail.is_null() { "{}".to_owned() } else { e.detail.to_string() };
            if detail.len() > MAX_DETAIL {
                detail = serde_json::json!({"truncated": true}).to_string();
            }
            let hash = line_hash(&prev, at, &actor, &action, &target, &outcome, &detail);
            tx.execute(
                "INSERT INTO audit_log (at, actor, action, target, outcome, detail, prev_hash, hash) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![at, actor, action, target, outcome, detail, prev, hash],
            )?;
            let id = tx.last_insert_rowid();
            tx.commit()?;
            Ok(AuditEntry {
                id,
                at,
                actor,
                action,
                target,
                outcome,
                detail: serde_json::from_str(&detail).unwrap_or_default(),
                hash,
            })
        })
        .await
    }

    /// Les entrées, des plus récentes aux plus anciennes.
    pub async fn audit_list(&self, q: AuditQuery) -> Result<Vec<AuditEntry>> {
        self.read(move |conn| {
            let limit = q.limit.clamp(1, 1000);
            let action = q.action.map(|a| format!("{}%", a.replace(['%', '_'], "")));
            let mut stmt = conn.prepare(
                "SELECT id, at, actor, action, target, outcome, detail, hash FROM audit_log \
                 WHERE (?1 IS NULL OR actor = ?1 COLLATE NOCASE) AND (?2 IS NULL OR action LIKE ?2) \
                 AND (?3 IS NULL OR at >= ?3) AND (?4 IS NULL OR id < ?4) \
                 ORDER BY id DESC LIMIT ?5",
            )?;
            let rows = stmt
                .query_map(params![q.actor, action, q.since_ms, q.before_id, limit], audit_from_row)?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// Recalcule la chaîne. La première ligne conservée peut suivre une purge : son `prev_hash` est cru.
    pub async fn audit_verify(&self) -> Result<AuditCheck> {
        self.read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, at, actor, action, target, outcome, detail, prev_hash, hash FROM audit_log ORDER BY id",
            )?;
            let mut rows = stmt.query([])?;
            let mut expected_prev: Option<String> = None;
            let mut n = 0u64;
            while let Some(r) = rows.next()? {
                n += 1;
                let id: i64 = r.get(0)?;
                let prev: String = r.get(7)?;
                let hash: String = r.get(8)?;
                if expected_prev.as_ref().is_some_and(|e| e != &prev) {
                    return Ok(AuditCheck { entries: n, broken_at: Some(id) });
                }
                let h = line_hash(
                    &prev,
                    r.get(1)?,
                    &r.get::<_, String>(2)?,
                    &r.get::<_, String>(3)?,
                    &r.get::<_, String>(4)?,
                    &r.get::<_, String>(5)?,
                    &r.get::<_, String>(6)?,
                );
                if h != hash {
                    return Ok(AuditCheck { entries: n, broken_at: Some(id) });
                }
                expected_prev = Some(hash);
            }
            Ok(AuditCheck { entries: n, broken_at: None })
        })
        .await
    }

    /// Supprime les entrées plus anciennes que `before_ms`. Rend le nombre supprimé.
    pub async fn audit_prune(&self, before_ms: i64) -> Result<u64> {
        self.write(move |conn| {
            Ok(conn.execute("DELETE FROM audit_log WHERE at < ?1", params![before_ms])? as u64)
        })
        .await
    }

    // ------------------------------------------------------------------ users

    /// Note la visite d'un login (et ses groupes, quand le proxy les donne). Rend la ligne à jour.
    pub async fn user_seen(&self, login: &str, groups: Option<Vec<String>>) -> Result<UserRow> {
        let login = clip(login, MAX_FIELD);
        self.write(move |conn| {
            let now = now_ms();
            let g = groups.map(|g| serde_json::to_string(&g).unwrap_or_else(|_| "[]".into()));
            conn.execute(
                "INSERT INTO users (login, groups, first_seen, last_seen) VALUES (?1, COALESCE(?2, '[]'), ?3, ?3) \
                 ON CONFLICT(login) DO UPDATE SET last_seen = ?3, groups = COALESCE(?2, groups)",
                params![login, g, now],
            )?;
            user_get(conn, &login)?.ok_or_else(|| StoreError::NotFound(format!("user {login}")))
        })
        .await
    }

    pub async fn user_get(&self, login: &str) -> Result<Option<UserRow>> {
        let login = login.to_owned();
        self.read(move |conn| user_get(conn, &login)).await
    }

    pub async fn users_list(&self) -> Result<Vec<UserRow>> {
        self.read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT login, groups, first_seen, last_seen, disabled FROM users ORDER BY last_seen DESC",
            )?;
            let rows = stmt.query_map([], user_from_row)?.collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// Désactive ou réactive un login (créé s'il n'a jamais été vu : on peut bloquer d'avance).
    pub async fn user_set_disabled(&self, login: &str, disabled: bool) -> Result<()> {
        let login = clip(login, MAX_FIELD);
        self.write(move |conn| {
            let now = now_ms();
            conn.execute(
                "INSERT INTO users (login, first_seen, last_seen, disabled) VALUES (?1, ?2, ?2, ?3) \
                 ON CONFLICT(login) DO UPDATE SET disabled = ?3",
                params![login, now, disabled],
            )?;
            Ok(())
        })
        .await
    }

    // ------------------------------------------------------------------ ownership

    /// Donne `owner` à une session qui n'en a pas encore.
    pub async fn session_claim(&self, id: &SessionId, owner: &str) -> Result<()> {
        let (id, owner) = (id.0.clone(), owner.to_owned());
        self.write(move |conn| {
            conn.execute(
                "UPDATE sessions SET owner = ?2 WHERE id = ?1 AND owner IS NULL",
                params![id, owner],
            )?;
            Ok(())
        })
        .await
    }

    /// Puts a conversation opened for a task in its owner's name; `team_read`: the team may read it.
    pub async fn session_assign_task(
        &self,
        id: &SessionId,
        owner: &str,
        team_read: bool,
    ) -> Result<()> {
        let (id, owner) = (id.0.clone(), owner.to_owned());
        self.write(move |conn| {
            conn.execute(
                "UPDATE sessions SET owner = ?2, team_read = ?3 WHERE id = ?1",
                params![id, owner, i64::from(team_read)],
            )?;
            Ok(())
        })
        .await
    }

    /// Le propriétaire d'une session (`None` : sans propriétaire, ou session inconnue).
    pub async fn session_owner(&self, id: &SessionId) -> Result<Option<String>> {
        let id = id.0.clone();
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT owner FROM sessions WHERE id = ?1",
                    params![id],
                    |r| r.get::<_, Option<String>>(0),
                )
                .optional()?
                .flatten())
        })
        .await
    }

    /// The owner of a session, and whether the whole team may read it. Unknown session: no owner.
    pub async fn session_access(&self, id: &SessionId) -> Result<(Option<String>, bool)> {
        let id = id.0.clone();
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT owner, team_read FROM sessions WHERE id = ?1",
                    params![id],
                    |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, i64>(1)? != 0)),
                )
                .optional()?
                .unwrap_or_default())
        })
        .await
    }

    /// Les identifiants des sessions de `owner`.
    pub async fn sessions_owned_by(&self, owner: &str) -> Result<Vec<String>> {
        let owner = owner.to_owned();
        self.read(move |conn| {
            let mut stmt =
                conn.prepare("SELECT id FROM sessions WHERE owner = ?1 COLLATE NOCASE")?;
            let rows = stmt
                .query_map(params![owner], |r| r.get(0))?
                .collect::<crate::sql::Result<Vec<String>>>()?;
            Ok(rows)
        })
        .await
    }

    /// Transfère les sessions de `from` à `to` (départ d'un collaborateur). Rend le nombre transféré.
    /// Hands the work of `from` over to `to`: conversations, artifacts and their folders, or `only` one of the two
    /// so that different colleagues take them. The history of the artifacts keeps who wrote each version.
    /// Returns how many conversations and artifacts moved.
    pub async fn work_transfer(
        &self,
        from: &str,
        to: &str,
        only: Option<Work>,
    ) -> Result<(u64, u64)> {
        let (from, to) = (from.to_owned(), to.to_owned());
        self.write(move |conn| {
            let moved = |table: &str| {
                let sql = format!("UPDATE {table} SET owner = ?2 WHERE LOWER(owner) = LOWER(?1)");
                conn.execute(&sql, params![from, to]).map(|n| n as u64)
            };
            if only != Some(Work::Artifacts) {
                // The latest handover is the one shown.
                conn.execute(
                    "DELETE FROM session_handover WHERE session_id IN \
                     (SELECT id FROM sessions WHERE LOWER(owner) = LOWER(?1))",
                    params![from],
                )?;
                conn.execute(
                    "INSERT INTO session_handover (session_id, from_login) \
                     SELECT id, ?1 FROM sessions WHERE LOWER(owner) = LOWER(?1)",
                    params![from],
                )?;
            }
            let sessions = match only {
                Some(Work::Artifacts) => 0,
                _ => moved("sessions")?,
            };
            let mut artifacts = 0;
            if only != Some(Work::Conversations) {
                conn.execute(
                    "DELETE FROM artifact_handover WHERE artifact_id IN \
                     (SELECT id FROM artifacts WHERE LOWER(owner) = LOWER(?1))",
                    params![from],
                )?;
                conn.execute(
                    "INSERT INTO artifact_handover (artifact_id, from_login) \
                     SELECT id, ?1 FROM artifacts WHERE LOWER(owner) = LOWER(?1)",
                    params![from],
                )?;
                artifacts = moved("artifacts")?;
                moved("artifact_folders")?;
            }
            Ok((sessions, artifacts))
        })
        .await
    }

    // ------------------------------------------------------------------ per-user ledger

    pub async fn user_ledger_add(&self, login: &str, model: &str, spent: Spent) -> Result<()> {
        let (login, model) = (login.to_owned(), model.to_owned());
        self.write(move |conn| {
            conn.execute(
                "INSERT INTO user_ledger (day, login, model, input, output, cost_nusd, cached) VALUES (date('now'), ?1, ?2, ?3, ?4, ?5, ?6) \
                 ON CONFLICT(day, login, model) DO UPDATE SET input = input + ?3, output = output + ?4, \
                 cost_nusd = cost_nusd + ?5, cached = cached + ?6",
                params![
                    login,
                    model,
                    spent.input.min(i64::MAX as u64) as i64,
                    spent.output.min(i64::MAX as u64) as i64,
                    spent.cost_nusd.min(i64::MAX as u64) as i64,
                    spent.cached.min(i64::MAX as u64) as i64
                ],
            )?;
            Ok(())
        })
        .await
    }

    /// What the owner of session `id` paid with their own key (#167): kept apart so their budgets of the shared
    /// key do not count it. `model`: when it is not the session's.
    pub async fn own_key_ledger_add(
        &self,
        id: &SessionId,
        model: Option<&str>,
        spent: Spent,
    ) -> Result<()> {
        let (id, model) = (id.0.clone(), model.map(str::to_owned));
        self.write(move |conn| {
            conn.execute(
                "INSERT INTO own_key_ledger (day, login, model, input, output, cost_nusd, cached) \
                 SELECT date('now'), owner, COALESCE(?5, model), ?2, ?3, ?4, ?6 FROM sessions WHERE id = ?1 AND owner IS NOT NULL \
                 ON CONFLICT(day, login, model) DO UPDATE SET input = input + ?2, output = output + ?3, \
                 cost_nusd = cost_nusd + ?4, cached = cached + ?6",
                params![
                    id,
                    spent.input.min(i64::MAX as u64) as i64,
                    spent.output.min(i64::MAX as u64) as i64,
                    spent.cost_nusd.min(i64::MAX as u64) as i64,
                    model,
                    spent.cached.min(i64::MAX as u64) as i64
                ],
            )?;
            Ok(())
        })
        .await
    }

    /// Les jetons d'aujourd'hui (jour UTC) de `login`, par modèle.
    pub async fn user_ledger_today(&self, login: &str) -> Result<Vec<(String, Spent)>> {
        self.user_ledger_since(login, false).await
    }

    /// What `login` spent today, or since the first of the month (`month`), in UTC, per model.
    pub async fn user_ledger_since(
        &self,
        login: &str,
        month: bool,
    ) -> Result<Vec<(String, Spent)>> {
        self.ledger_since("user_ledger", login, month).await
    }

    /// The part of [`Store::user_ledger_since`] that `login`'s own keys paid.
    pub async fn own_key_ledger_since(
        &self,
        login: &str,
        month: bool,
    ) -> Result<Vec<(String, Spent)>> {
        self.ledger_since("own_key_ledger", login, month).await
    }

    async fn ledger_since(
        &self,
        table: &'static str,
        login: &str,
        month: bool,
    ) -> Result<Vec<(String, Spent)>> {
        let login = login.to_owned();
        self.read(move |conn| {
            let mut day: String = conn.query_row("SELECT date('now')", [], |r| r.get(0))?;
            if month {
                // `YYYY-MM-DD` becomes the first of its month.
                day.replace_range(8.., "01");
            }
            let mut stmt = conn.prepare(&format!(
                "SELECT model, SUM(input), SUM(output), SUM(cost_nusd), SUM(cached) FROM {table} WHERE day >= ?2 \
                 AND login = ?1 COLLATE NOCASE GROUP BY model"
            ))?;
            let rows = stmt
                .query_map(params![login, day], |r| {
                    Ok((r.get(0)?, Spent::from_row(r, 1)?))
                })?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// What each login spent from `from` to `to` (excluded), `YYYY-MM-DD`, per model.
    pub async fn user_ledger_between(
        &self,
        from: &str,
        to: &str,
    ) -> Result<Vec<(String, String, Spent)>> {
        let (from, to) = (from.to_owned(), to.to_owned());
        self.read(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT login, model, SUM(input), SUM(output), SUM(cost_nusd), SUM(cached) FROM user_ledger \
                 WHERE day >= ?1 AND day < ?2 GROUP BY login, model ORDER BY login, model",
            )?;
            let rows = stmt
                .query_map(params![from, to], |r| {
                    Ok((r.get(0)?, r.get(1)?, Spent::from_row(r, 2)?))
                })?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// Les jetons des `days` derniers jours, par login : `(login, entrée, sortie)`.
    pub async fn user_ledger_totals(&self, days: u32) -> Result<Vec<(String, u64, u64)>> {
        self.read(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT login, SUM(input), SUM(output) FROM user_ledger \
                 WHERE day >= date('now', ?1) GROUP BY login ORDER BY SUM(input) + SUM(output) DESC",
            )?;
            let since = format!("-{} days", days.saturating_sub(1));
            let rows = stmt
                .query_map(params![since], |r| {
                    Ok((r.get(0)?, r.get::<_, i64>(1)?.max(0) as u64, r.get::<_, i64>(2)?.max(0) as u64))
                })?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    // ------------------------------------------------------------------ purge, export, snapshot

    /// Supprime les sessions dont la dernière activité précède `before_ms`, les épinglées seulement avant
    /// `pinned_before_ms` (`None` : jamais) ; aucune de celles en cours (`skip`). Rend les identifiants supprimés.
    pub async fn purge_sessions_before(
        &self,
        expiry: Expiry,
        skip: Vec<String>,
    ) -> Result<Vec<String>> {
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            // Filtered before the batch is cut: held or running ones never fill it.
            let ids: Vec<String> = expired(&tx, &expiry, None)?
                .into_iter()
                .filter(|id| !skip.contains(id))
                .take(500)
                .collect();
            for id in &ids {
                tx.execute("DELETE FROM messages WHERE session_id = ?1", params![id])?;
                tx.execute(crate::subagent_tasks::DROP_HISTORY_OF_PARENT, params![id])?;
                tx.execute("DELETE FROM sessions WHERE id = ?1", params![id])?;
            }
            tx.commit()?;
            Ok(ids)
        })
        .await
    }

    /// How many conversations [`Store::purge_sessions_before`] would delete, all of them or those of `owner`.
    pub async fn count_sessions_before(&self, expiry: Expiry, owner: Option<&str>) -> Result<i64> {
        let owner = owner.map(str::to_owned);
        self.read(move |conn| Ok(expired(conn, &expiry, owner.as_deref())?.len() as i64))
            .await
    }

    /// Supprime toutes les données d'un login : ses sessions, ses artefacts, sa consommation, sa fiche. Le journal d'audit
    /// est gardé (obligation de traçabilité), le login y reste. Rend le nombre de sessions supprimées.
    pub async fn purge_user(&self, login: &str) -> Result<u64> {
        let login = login.to_owned();
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute(
                "DELETE FROM messages WHERE session_id IN (SELECT id FROM sessions WHERE owner = ?1 COLLATE NOCASE)",
                params![login],
            )?;
            tx.execute(
                "DELETE FROM subagent_history WHERE task_id IN (SELECT t.id FROM subagent_tasks t \
                 JOIN sessions s ON s.id = t.parent WHERE s.owner = ?1 COLLATE NOCASE)",
                params![login],
            )?;
            // The next pass of the index drops the vectors no other folder leads to.
            tx.execute(
                "DELETE FROM semantic_folders WHERE session IN (SELECT id FROM sessions WHERE owner = ?1 COLLATE NOCASE)",
                params![login],
            )?;
            let n = tx.execute("DELETE FROM sessions WHERE owner = ?1 COLLATE NOCASE", params![login])?;
            tx.execute(
                "DELETE FROM artifact_versions WHERE artifact_id IN (SELECT id FROM artifacts WHERE LOWER(owner) = LOWER(?1))",
                params![login],
            )?;
            tx.execute("DELETE FROM artifacts WHERE LOWER(owner) = LOWER(?1)", params![login])?;
            tx.execute("DELETE FROM artifact_folders WHERE LOWER(owner) = LOWER(?1)", params![login])?;
            tx.execute("DELETE FROM user_ledger WHERE login = ?1", params![login])?;
            tx.execute("DELETE FROM own_key_ledger WHERE login = ?1", params![login])?;
            tx.execute("DELETE FROM cron_jobs WHERE owner = ?1 COLLATE NOCASE", params![login])?;
            tx.execute("UPDATE cron_jobs SET pending_owner = NULL WHERE pending_owner = ?1 COLLATE NOCASE", params![login])?;
            // The board is the team's: the task stays, stopped, without what it produced for this person.
            tx.execute(
                "UPDATE kanban_tasks SET result = NULL, latest_summary = NULL, last_failure_error = NULL \
                 WHERE owner = ?1 COLLATE NOCASE AND results = 'owner'",
                params![login],
            )?;
            tx.execute(
                "UPDATE kanban_tasks SET status = 'blocked', block_reason = 'the data of its owner was erased' \
                 WHERE owner = ?1 COLLATE NOCASE AND status NOT IN ('done', 'archived')",
                params![login],
            )?;
            tx.execute("UPDATE kanban_tasks SET owner = NULL, results = 'team' WHERE owner = ?1 COLLATE NOCASE", params![login])?;
            tx.execute("UPDATE kanban_tasks SET pending_owner = NULL WHERE pending_owner = ?1 COLLATE NOCASE", params![login])?;
            tx.execute("DELETE FROM approval_rules WHERE owner = LOWER(?1)", params![login])?;
            tx.execute("DELETE FROM api_keys WHERE owner = LOWER(?1)", params![login])?;
            tx.execute("DELETE FROM chat_links WHERE login = LOWER(?1)", params![login])?;
            tx.execute("DELETE FROM chat_codes WHERE login = LOWER(?1)", params![login])?;
            tx.execute("DELETE FROM scim_group_members WHERE login = ?1", params![login])?;
            for sql in ERASED_ROWS.iter().chain(ANONYMIZED.iter()) {
                tx.execute(sql, params![login])?;
            }
            // Who posted in a room: the message stays for the others, without the login.
            let quoted = format!(
                "%\"{}\"%",
                login.to_lowercase().replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
            );
            tx.execute(
                "UPDATE room_events SET actor_json = '{\"kind\":\"user\",\"id\":\"erased\"}' \
                 WHERE LOWER(actor_json) LIKE ?1 ESCAPE '\\'",
                params![quoted],
            )?;
            tx.execute("DELETE FROM users WHERE login = ?1", params![login])?;
            tx.commit()?;
            Ok(n as u64)
        })
        .await
    }

    /// Who a handed-over conversation came from, if it was.
    pub async fn session_handed_from(&self, id: &str) -> Result<Option<String>> {
        let id = id.to_owned();
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT from_login FROM session_handover WHERE session_id = ?1",
                    params![id],
                    |r| r.get(0),
                )
                .optional()?)
        })
        .await
    }

    /// Whether `login` has been welcomed (#174).
    pub async fn welcome_seen(&self, login: &str) -> Result<bool> {
        let login = login.to_owned();
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT 1 FROM welcome_seen WHERE LOWER(login) = LOWER(?1)",
                    params![login],
                    |_| Ok(()),
                )
                .optional()?
                .is_some())
        })
        .await
    }

    pub async fn mark_welcome_seen(&self, login: &str) -> Result<()> {
        let login = login.to_owned();
        self.write(move |conn| {
            conn.execute(
                "INSERT INTO welcome_seen (login) VALUES (?1) ON CONFLICT (login) DO NOTHING",
                params![login],
            )?;
            Ok(())
        })
        .await
    }

    /// Who a handed-over artifact came from, if it was.
    pub async fn artifact_handed_from(&self, id: &str) -> Result<Option<String>> {
        let id = id.to_owned();
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT from_login FROM artifact_handover WHERE artifact_id = ?1",
                    params![id],
                    |r| r.get(0),
                )
                .optional()?)
        })
        .await
    }

    /// What a login has on this server, in numbers only: what an administrator weighs before they leave.
    pub async fn holdings(&self, login: &str) -> Result<Holdings> {
        let login = login.to_owned();
        self.read(move |conn| {
            let count = |sql: &str| -> Result<u64> {
                let n: i64 = conn.query_row(sql, params![login], |r| r.get(0))?;
                Ok(u64::try_from(n).unwrap_or(0))
            };
            Ok(Holdings {
                sessions: count("SELECT COUNT(*) FROM sessions WHERE LOWER(owner) = LOWER(?1)")?,
                artifacts: count("SELECT COUNT(*) FROM artifacts WHERE LOWER(owner) = LOWER(?1)")?,
                scheduled_tasks: count("SELECT COUNT(*) FROM cron_jobs WHERE LOWER(owner) = LOWER(?1)")?,
                kanban_tasks: count(
                    "SELECT COUNT(*) FROM kanban_tasks WHERE LOWER(owner) = LOWER(?1) AND status NOT IN ('done', 'archived')",
                )?,
                shared_links: count(
                    "SELECT COUNT(*) FROM session_shares WHERE LOWER(login) = LOWER(?1) \
                     OR session_id IN (SELECT id FROM sessions WHERE LOWER(owner) = LOWER(?1))",
                )?,
                api_keys: count("SELECT COUNT(*) FROM api_keys WHERE LOWER(owner) = LOWER(?1)")?,
                chat_accounts: count("SELECT COUNT(*) FROM chat_links WHERE LOWER(login) = LOWER(?1)")?,
            })
        })
        .await
    }

    /// Les sessions d'un login et leurs messages (export RGPD) : un tableau JSON.
    pub async fn export_user(&self, login: &str) -> Result<serde_json::Value> {
        let login = login.to_owned();
        self.read(move |conn| {
            let mut out = Vec::new();
            let mut stmt = conn.prepare(
                "SELECT id, title, model, created_at, updated_at FROM sessions WHERE owner = ?1 COLLATE NOCASE \
                 ORDER BY created_at",
            )?;
            let sessions = stmt
                .query_map(params![login], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, i64>(4)?,
                    ))
                })?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            let mut mstmt = conn.prepare(
                "SELECT role, content, created_at FROM messages WHERE session_id = ?1 ORDER BY rank",
            )?;
            for (id, title, model, created, updated) in sessions {
                let messages = mstmt
                    .query_map(params![id], |r| {
                        Ok(serde_json::json!({
                            "role": r.get::<_, String>(0)?,
                            "content": r.get::<_, String>(1)?,
                            "created_at": r.get::<_, i64>(2)?,
                        }))
                    })?
                    .collect::<crate::sql::Result<Vec<_>>>()?;
                out.push(serde_json::json!({
                    "id": id, "title": title, "model": model,
                    "created_at": created, "updated_at": updated, "messages": messages,
                }));
            }
            let user = user_get(conn, &login)?;
            let mut export = serde_json::json!({"login": login, "user": user, "sessions": out});
            for (key, columns, from) in EXPORTED {
                export[*key] = rows_of(conn, columns, from, &login)?;
            }
            Ok(export)
        })
        .await
    }
}

/// What goes with a person beyond their sessions and artifacts, sign-in tokens included. `?1`: their login.
const ERASED_ROWS: &[&str] = &[
    "DELETE FROM auth_tokens WHERE LOWER(login) = LOWER(?1)",
    "DELETE FROM session_shares WHERE LOWER(login) = LOWER(?1)",
    "DELETE FROM interviews WHERE LOWER(login) = LOWER(?1)",
    "DELETE FROM message_ratings WHERE LOWER(login) = LOWER(?1)",
    "DELETE FROM code_issue_watches WHERE LOWER(login) = LOWER(?1)",
    "DELETE FROM session_handover WHERE LOWER(from_login) = LOWER(?1)",
    "DELETE FROM artifact_handover WHERE LOWER(from_login) = LOWER(?1)",
    "DELETE FROM welcome_seen WHERE LOWER(login) = LOWER(?1)",
    "DELETE FROM own_key_ledger WHERE LOWER(login) = LOWER(?1)",
];

/// What stays for others and loses the login that marks it.
const ANONYMIZED: &[&str] = &[
    "UPDATE cron_jobs SET created_by = 'erased' WHERE LOWER(created_by) = LOWER(?1)",
    "UPDATE cron_hooks SET created_by = 'erased' WHERE LOWER(created_by) = LOWER(?1)",
    "UPDATE kanban_tasks SET created_by = 'erased' WHERE LOWER(created_by) = LOWER(?1)",
    "UPDATE kanban_comments SET author = 'erased' WHERE LOWER(author) = LOWER(?1)",
    "UPDATE kanban_attachments SET uploaded_by = 'erased' WHERE LOWER(uploaded_by) = LOWER(?1)",
    "UPDATE artifact_versions SET author = 'erased' WHERE LOWER(author) = LOWER(?1)",
    "UPDATE skill_lifecycle_events SET actor = 'erased' WHERE LOWER(actor) = LOWER(?1)",
];

/// The export beyond the sessions: the key, its columns, and the rest of the query. Never a secret.
const EXPORTED: &[(&str, &str, &str)] = &[
    (
        "ratings",
        "session_id,message_id,good,reason,comment,updated_at",
        "message_ratings WHERE LOWER(login) = LOWER(?1) ORDER BY updated_at",
    ),
    (
        "handed_over",
        "session_id",
        "session_handover WHERE LOWER(from_login) = LOWER(?1) ORDER BY session_id",
    ),
    ("welcomed", "login", "welcome_seen WHERE LOWER(login) = LOWER(?1)"),
    (
        "handed_over_artifacts",
        "artifact_id",
        "artifact_handover WHERE LOWER(from_login) = LOWER(?1) ORDER BY artifact_id",
    ),
    (
        "artifacts",
        "a.id,a.title,a.kind,a.created_at,a.updated_at,v.content",
        "artifacts a LEFT JOIN artifact_versions v ON v.artifact_id = a.id AND v.version = a.version \
         WHERE LOWER(a.owner) = LOWER(?1) ORDER BY a.created_at",
    ),
    (
        "usage",
        "day,model,input,output,cached,cost_nusd",
        "user_ledger WHERE login = ?1 ORDER BY day, model",
    ),
    (
        "scheduled_tasks",
        "id,name,schedule,prompt,created_at",
        "cron_jobs WHERE LOWER(owner) = LOWER(?1) ORDER BY created_at",
    ),
    (
        "tasks",
        "id,title,body,status,result,created_at",
        "kanban_tasks WHERE LOWER(owner) = LOWER(?1) ORDER BY created_at",
    ),
    (
        "shared_links",
        "id,title,messages,created_at,expires_at,views",
        "session_shares WHERE LOWER(login) = LOWER(?1) ORDER BY created_at",
    ),
    (
        "api_keys",
        "id,name,agents,created_at,expires_at,last_used_at",
        "api_keys WHERE owner = LOWER(?1) ORDER BY created_at",
    ),
    (
        "chat_accounts",
        "platform,team,account,name,created_at",
        "chat_links WHERE login = LOWER(?1) ORDER BY created_at",
    ),
    (
        "approval_rules",
        "profile,place,command,accepted,updated_at",
        "approval_rules WHERE owner = LOWER(?1) ORDER BY updated_at",
    ),
    (
        "questions_asked",
        "title,who,intro,questions,answers,created_at",
        "interviews WHERE LOWER(login) = LOWER(?1) ORDER BY created_at",
    ),
    (
        "watched_repositories",
        "repo,label,profile,created_at",
        "code_issue_watches WHERE LOWER(login) = LOWER(?1) ORDER BY created_at",
    ),
];

/// The rows of one part of an export, each an object of `columns` (`a.b` is keyed `b`), as text.
fn rows_of(
    conn: &crate::sql::Connection,
    columns: &str,
    from: &str,
    login: &str,
) -> Result<serde_json::Value> {
    let names: Vec<&str> = columns
        .split(',')
        .map(|c| c.rsplit('.').next().unwrap_or(c))
        .collect();
    let cast: Vec<String> = columns
        .split(',')
        .map(|c| format!("CAST({c} AS TEXT)"))
        .collect();
    let mut stmt = conn.prepare(&format!("SELECT {} FROM {from}", cast.join(", ")))?;
    let rows = stmt
        .query_map(params![login], |r| {
            let mut o = serde_json::Map::new();
            for (i, name) in names.iter().enumerate() {
                o.insert((*name).to_owned(), r.get::<_, Option<String>>(i)?.into());
            }
            Ok(serde_json::Value::Object(o))
        })?
        .collect::<crate::sql::Result<Vec<_>>>()?;
    Ok(rows.into())
}

fn user_from_row(r: &crate::sql::Row<'_>) -> crate::sql::Result<UserRow> {
    let groups: String = r.get(1)?;
    Ok(UserRow {
        login: r.get(0)?,
        groups: serde_json::from_str(&groups).unwrap_or_default(),
        first_seen: r.get(2)?,
        last_seen: r.get(3)?,
        disabled: r.get(4)?,
    })
}

fn user_get(conn: &crate::sql::Connection, login: &str) -> Result<Option<UserRow>> {
    Ok(conn
        .query_row(
            "SELECT login, groups, first_seen, last_seen, disabled FROM users WHERE login = ?1",
            params![login],
            user_from_row,
        )
        .optional()?)
}
