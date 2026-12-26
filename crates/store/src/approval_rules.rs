//! What a person keeps accepting on approval cards, and the rules they made of it (table `approval_rules`). What
//! counts as "the same thing" is decided by `neo_core::approval::learn`; here it is only text.

use crate::sessions::now_ms;
use crate::sql::{params, OptionalExtension};
use crate::{Result, Store};

/// Counted commands kept per person; the oldest leave.
const MAX_COUNTED: i64 = 200;
/// Rules per person.
pub const MAX_APPROVAL_RULES: i64 = 100;
/// A command that was not accepted for that long starts again from zero.
const FORGET_MS: i64 = 30 * 24 * 3600 * 1000;

/// Whose card, in which agent, where, and which command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalHabit {
    pub owner: String,
    pub profile: String,
    pub place: String,
    pub command: String,
}

impl ApprovalHabit {
    fn owner(&self) -> String {
        self.owner.to_lowercase()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalRule {
    pub id: String,
    pub profile: String,
    pub place: String,
    pub command: String,
    /// Milliseconds.
    pub created_at: i64,
    pub used: i64,
    pub used_at: Option<i64>,
}

impl Store {
    /// Whether a rule covers this (its use is then counted), and else how many times it was accepted.
    pub async fn approval_rule_use(&self, h: &ApprovalHabit) -> Result<(bool, i64)> {
        let h = h.clone();
        self.write(move |conn| {
            let now = now_ms();
            let used = conn.execute(
                "UPDATE approval_rules SET used = used + 1, used_at = ?5 WHERE owner = ?1 AND profile = ?2 \
                 AND place = ?3 AND command = ?4 AND rule_at IS NOT NULL",
                params![h.owner(), h.profile, h.place, h.command, now],
            )?;
            if used > 0 {
                return Ok((true, 0));
            }
            let times = conn
                .query_row(
                    "SELECT accepted FROM approval_rules WHERE owner = ?1 AND profile = ?2 AND place = ?3 \
                     AND command = ?4 AND updated_at > ?5",
                    params![h.owner(), h.profile, h.place, h.command, now - FORGET_MS],
                    |r| r.get::<_, i64>(0),
                )
                .optional()?;
            Ok((false, times.unwrap_or(0)))
        })
        .await
    }

    /// Counts an answer: accepted once more, or refused (which starts again from zero).
    pub async fn approval_answered(&self, h: &ApprovalHabit, accepted: bool) -> Result<()> {
        let h = h.clone();
        self.write(move |conn| {
            let now = now_ms();
            let id: String =
                conn.query_row("SELECT lower(hex(randomblob(8)))", [], |r| r.get(0))?;
            let tx = conn.transaction()?;
            if !accepted {
                tx.execute(
                    "DELETE FROM approval_rules WHERE owner = ?1 AND profile = ?2 AND place = ?3 AND command = ?4 \
                     AND rule_at IS NULL",
                    params![h.owner(), h.profile, h.place, h.command],
                )?;
                tx.commit()?;
                return Ok(());
            }
            tx.execute(
                "INSERT INTO approval_rules (id, owner, profile, place, command, accepted, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, 1, ?6) ON CONFLICT(owner, profile, place, command) DO UPDATE SET \
                 accepted = CASE WHEN approval_rules.updated_at > ?7 THEN approval_rules.accepted + 1 ELSE 1 END, \
                 updated_at = excluded.updated_at",
                params![
                    id,
                    h.owner(),
                    h.profile,
                    h.place,
                    h.command,
                    now,
                    now - FORGET_MS
                ],
            )?;
            tx.execute(
                "DELETE FROM approval_rules WHERE owner = ?1 AND rule_at IS NULL AND id NOT IN (SELECT id FROM \
                 approval_rules WHERE owner = ?1 AND rule_at IS NULL ORDER BY updated_at DESC, id LIMIT ?2)",
                params![h.owner(), MAX_COUNTED],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Makes a rule of what was counted. `false`: it is no longer counted, or the person has too many rules.
    pub async fn approval_rule_make(&self, h: &ApprovalHabit) -> Result<bool> {
        let h = h.clone();
        self.write(move |conn| {
            let made = conn.execute(
                "UPDATE approval_rules SET rule_at = ?5 WHERE owner = ?1 AND profile = ?2 AND place = ?3 \
                 AND command = ?4 AND rule_at IS NULL AND \
                 (SELECT COUNT(*) FROM approval_rules WHERE owner = ?1 AND rule_at IS NOT NULL) < ?6",
                params![h.owner(), h.profile, h.place, h.command, now_ms(), MAX_APPROVAL_RULES],
            )?;
            Ok(made > 0)
        })
        .await
    }

    /// The rules of a person, the latest first.
    pub async fn approval_rules_of(&self, owner: &str) -> Result<Vec<ApprovalRule>> {
        let owner = owner.to_lowercase();
        self.read(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT id, profile, place, command, rule_at, used, used_at FROM approval_rules \
                 WHERE owner = ?1 AND rule_at IS NOT NULL ORDER BY rule_at DESC, id",
            )?;
            let rows = stmt
                .query_map(params![owner], |r| {
                    Ok(ApprovalRule {
                        id: r.get(0)?,
                        profile: r.get(1)?,
                        place: r.get(2)?,
                        command: r.get(3)?,
                        created_at: r.get(4)?,
                        used: r.get(5)?,
                        used_at: r.get(6)?,
                    })
                })?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// Removes a rule of `owner`: the command asks again, and is counted from zero.
    pub async fn approval_rule_delete(&self, owner: &str, id: &str) -> Result<bool> {
        let (owner, id) = (owner.to_lowercase(), id.to_owned());
        self.write(move |conn| {
            let n = conn.execute(
                "DELETE FROM approval_rules WHERE id = ?1 AND owner = ?2",
                params![id, owner],
            )?;
            Ok(n > 0)
        })
        .await
    }

    /// Forgets what was accepted for a deleted agent: another one of the same name starts from nothing.
    pub async fn forget_profile_approvals(&self, profile: &str) -> Result<()> {
        let profile = profile.to_owned();
        self.write(move |conn| {
            conn.execute(
                "DELETE FROM approval_rules WHERE profile = ?1",
                params![profile],
            )?;
            Ok(())
        })
        .await
    }
}
