//! Embedded, versioned migrations (tracked with `PRAGMA user_version`).

use std::path::{Path, PathBuf};

use crate::sql::Connection;
use crate::StoreError;

/// Ordered `(version, sql)` list. A later task extends it by appending one
/// entry (versions must be strictly increasing).
pub const MIGRATIONS: &[(u32, &str)] = &[
    (1, include_str!("../migrations/0001_init.sql")),
    (2, include_str!("../migrations/0002_auth.sql")),
    (3, include_str!("../migrations/0003_session_flags.sql")),
    (4, include_str!("../migrations/0004_tool_messages.sql")),
    (5, include_str!("../migrations/0005_cron.sql")),
    (6, include_str!("../migrations/0006_extensions.sql")),
    (7, include_str!("../migrations/0007_session_profile.sql")),
    (8, include_str!("../migrations/0008_extension_profile.sql")),
    (9, include_str!("../migrations/0009_projects.sql")),
    (10, include_str!("../migrations/0010_profile_settings.sql")),
    (11, include_str!("../migrations/0011_kanban.sql")),
    (12, include_str!("../migrations/0012_kanban_dispatch.sql")),
    (13, include_str!("../migrations/0013_session_policy.sql")),
    (14, include_str!("../migrations/0014_session_usage.sql")),
    (15, include_str!("../migrations/0015_cron_agent.sql")),
    (16, include_str!("../migrations/0016_cron_profile.sql")),
    // 17 à 19 : libres. 20 et 21 : skills (usage, curation).
    (20, include_str!("../migrations/0020_skill_usage.sql")),
    (21, include_str!("../migrations/0021_skill_curation.sql")),
    // 22 à 49 : libres. 50 et suivants : mémoire, plugins, automatisation.
    (50, include_str!("../migrations/0050_subagent_tasks.sql")),
    (51, include_str!("../migrations/0051_project_shares.sql")),
    (52, include_str!("../migrations/0052_rooms.sql")),
    (53, include_str!("../migrations/0053_shared_workspaces.sql")),
    (
        54,
        include_str!("../migrations/0054_cron_origin_session.sql"),
    ),
    (55, include_str!("../migrations/0055_cron_options.sql")),
    (56, include_str!("../migrations/0056_cron_options_more.sql")),
    (57, include_str!("../migrations/0057_session_todos.sql")),
    (58, include_str!("../migrations/0058_cron_scripts.sql")),
    (59, include_str!("../migrations/0058_project_workspace.sql")),
    (60, include_str!("../migrations/0060_session_effort.sql")),
    (61, include_str!("../migrations/0061_messages_fts.sql")),
    (62, include_str!("../migrations/0062_session_fast.sql")),
    (63, include_str!("../migrations/0063_message_archive.sql")),
    (
        64,
        include_str!("../migrations/0064_session_plan_review.sql"),
    ),
    (65, include_str!("../migrations/0065_room_workspace.sql")),
    (66, include_str!("../migrations/0066_room_settings.sql")),
    (67, include_str!("../migrations/0067_room_discussion.sql")),
    (68, include_str!("../migrations/0068_room_open.sql")),
    (69, include_str!("../migrations/0069_room_kanban.sql")),
    (70, include_str!("../migrations/0070_cron_workspace.sql")),
    (71, include_str!("../migrations/0071_usage_ledger.sql")),
    (72, include_str!("../migrations/0072_feed.sql")),
    (73, include_str!("../migrations/0073_kanban_meta.sql")),
    (74, include_str!("../migrations/0074_iris.sql")),
    (75, include_str!("../migrations/0075_governance.sql")),
    (76, include_str!("../migrations/0076_scim.sql")),
    (
        77,
        include_str!("../migrations/0077_explicit_workspace_access.sql"),
    ),
    (78, include_str!("../migrations/0078_artifacts.sql")),
    (79, include_str!("../migrations/0079_ledger_cost.sql")),
    (80, include_str!("../migrations/0080_cost_session_user.sql")),
    (
        81,
        include_str!("../migrations/0081_session_model_usage.sql"),
    ),
    (82, include_str!("../migrations/0082_routing_usage.sql")),
    (83, include_str!("../migrations/0083_subagent_history.sql")),
    (84, include_str!("../migrations/0084_cron_inbox.sql")),
    (85, include_str!("../migrations/0085_artifact_folders.sql")),
    (86, include_str!("../migrations/0086_artifact_studio.sql")),
    (87, include_str!("../migrations/0087_session_fan_out.sql")),
    (88, include_str!("../migrations/0088_code_mode.sql")),
    (89, include_str!("../migrations/0089_oracle.sql")),
    (90, include_str!("../migrations/0090_code_watch.sql")),
    (91, include_str!("../migrations/0091_cron_hooks.sql")),
    (92, include_str!("../migrations/0092_code_issues.sql")),
    (93, include_str!("../migrations/0093_code_reviews.sql")),
    (94, include_str!("../migrations/0094_shares.sql")),
    (95, include_str!("../migrations/0095_usage_cached.sql")),
    (96, include_str!("../migrations/0096_ledger_cached.sql")),
    (97, include_str!("../migrations/0097_messages_pruned.sql")),
    (98, include_str!("../migrations/0098_fan_out_runs.sql")),
    (99, include_str!("../migrations/0099_approval_rules.sql")),
    (100, include_str!("../migrations/0100_live_interviews.sql")),
    (101, include_str!("../migrations/0101_agent_runs.sql")),
    (102, include_str!("../migrations/0102_trace_spans.sql")),
    (103, include_str!("../migrations/0103_skill_lifecycle.sql")),
    (104, include_str!("../migrations/0104_workflow_runs.sql")),
    (105, include_str!("../migrations/0105_api_keys.sql")),
    (106, include_str!("../migrations/0106_chat.sql")),
    (107, include_str!("../migrations/0107_semantic.sql")),
    (108, include_str!("../migrations/0108_subagent_owed.sql")),
    (109, include_str!("../migrations/0109_semantic_rules.sql")),
    (110, include_str!("../migrations/0110_trace_segments.sql")),
    (111, include_str!("../migrations/0111_data_folder.sql")),
    (112, include_str!("../migrations/0112_task_owners.sql")),
    (113, include_str!("../migrations/0113_search_fold.sql")),
    (114, include_str!("../migrations/0114_message_ratings.sql")),
    (115, include_str!("../migrations/0115_login_case.sql")),
    (116, include_str!("../migrations/0116_session_handover.sql")),
    (
        117,
        include_str!("../migrations/0117_artifact_handover.sql"),
    ),
    (118, include_str!("../migrations/0118_welcome_seen.sql")),
    (
        119,
        include_str!("../migrations/0119_cron_delivery_error.sql"),
    ),
    (120, include_str!("../migrations/0120_own_key_ledger.sql")),
];

/// The PostgreSQL schema: a baseline equal to SQLite migrations 1..=76, then one twin per later
/// SQLite migration, same number.
const PG_MIGRATIONS: &[(u32, &str)] = &[
    (76, include_str!("../migrations/postgres/0076_baseline.sql")),
    (
        77,
        include_str!("../migrations/postgres/0077_explicit_workspace_access.sql"),
    ),
    (
        78,
        include_str!("../migrations/postgres/0078_artifacts.sql"),
    ),
    (
        79,
        include_str!("../migrations/postgres/0079_ledger_cost.sql"),
    ),
    (
        80,
        include_str!("../migrations/postgres/0080_cost_session_user.sql"),
    ),
    (
        81,
        include_str!("../migrations/postgres/0081_session_model_usage.sql"),
    ),
    (
        82,
        include_str!("../migrations/postgres/0082_routing_usage.sql"),
    ),
    (
        83,
        include_str!("../migrations/postgres/0083_subagent_history.sql"),
    ),
    (
        84,
        include_str!("../migrations/postgres/0084_cron_inbox.sql"),
    ),
    (
        85,
        include_str!("../migrations/postgres/0085_artifact_folders.sql"),
    ),
    (
        86,
        include_str!("../migrations/postgres/0086_artifact_studio.sql"),
    ),
    (
        87,
        include_str!("../migrations/postgres/0087_session_fan_out.sql"),
    ),
    (
        88,
        include_str!("../migrations/postgres/0088_code_mode.sql"),
    ),
    (89, include_str!("../migrations/postgres/0089_oracle.sql")),
    (
        90,
        include_str!("../migrations/postgres/0090_code_watch.sql"),
    ),
    (
        91,
        include_str!("../migrations/postgres/0091_cron_hooks.sql"),
    ),
    (
        92,
        include_str!("../migrations/postgres/0092_code_issues.sql"),
    ),
    (
        93,
        include_str!("../migrations/postgres/0093_code_reviews.sql"),
    ),
    (94, include_str!("../migrations/postgres/0094_shares.sql")),
    (
        95,
        include_str!("../migrations/postgres/0095_usage_cached.sql"),
    ),
    (
        96,
        include_str!("../migrations/postgres/0096_ledger_cached.sql"),
    ),
    (
        97,
        include_str!("../migrations/postgres/0097_messages_pruned.sql"),
    ),
    (
        98,
        include_str!("../migrations/postgres/0098_fan_out_runs.sql"),
    ),
    (
        99,
        include_str!("../migrations/postgres/0099_approval_rules.sql"),
    ),
    (
        100,
        include_str!("../migrations/postgres/0100_live_interviews.sql"),
    ),
    (
        101,
        include_str!("../migrations/postgres/0101_agent_runs.sql"),
    ),
    (
        102,
        include_str!("../migrations/postgres/0102_trace_spans.sql"),
    ),
    (
        103,
        include_str!("../migrations/postgres/0103_skill_lifecycle.sql"),
    ),
    (
        104,
        include_str!("../migrations/postgres/0104_workflow_runs.sql"),
    ),
    (
        105,
        include_str!("../migrations/postgres/0105_api_keys.sql"),
    ),
    (106, include_str!("../migrations/postgres/0106_chat.sql")),
    (
        107,
        include_str!("../migrations/postgres/0107_semantic.sql"),
    ),
    (
        108,
        include_str!("../migrations/postgres/0108_subagent_owed.sql"),
    ),
    (
        109,
        include_str!("../migrations/postgres/0109_semantic_rules.sql"),
    ),
    (
        110,
        include_str!("../migrations/postgres/0110_trace_segments.sql"),
    ),
    (
        111,
        include_str!("../migrations/postgres/0111_data_folder.sql"),
    ),
    (
        112,
        include_str!("../migrations/postgres/0112_task_owners.sql"),
    ),
    (
        113,
        include_str!("../migrations/postgres/0113_search_fold.sql"),
    ),
    (
        114,
        include_str!("../migrations/postgres/0114_message_ratings.sql"),
    ),
    (
        115,
        include_str!("../migrations/postgres/0115_login_case.sql"),
    ),
    (
        116,
        include_str!("../migrations/postgres/0116_session_handover.sql"),
    ),
    (
        117,
        include_str!("../migrations/postgres/0117_artifact_handover.sql"),
    ),
    (
        118,
        include_str!("../migrations/postgres/0118_welcome_seen.sql"),
    ),
    (
        119,
        include_str!("../migrations/postgres/0119_cron_delivery_error.sql"),
    ),
    (
        120,
        include_str!("../migrations/postgres/0120_own_key_ledger.sql"),
    ),
];

use crate::sql::pg::SCHEMA_LOCK as PG_MIGRATION_LOCK;

/// Highest version known to this binary.
pub fn latest_version() -> u32 {
    MIGRATIONS.last().map_or(0, |(v, _)| *v)
}

/// The copies kept in [`UPGRADE_COPIES`].
const KEEP_COPIES: usize = 3;
/// Beside the database file.
const UPGRADE_COPIES: &str = "backups/upgrades";
/// Set to `1`, the database is upgraded without a copy (no room for one, or one was just made).
const SKIP_COPY: &str = "NEO_SKIP_UPGRADE_COPY";

/// Copies a database that is about to be upgraded: an older neo refuses it afterwards, and going back
/// needs the file as it was. Nothing on a new or up-to-date database. If the copy cannot be written the
/// upgrade does not happen: the previous version still opens the database.
pub(crate) fn copy_before_upgrade(conn: &Connection, path: &Path) -> Result<(), StoreError> {
    let current: u32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if current == 0 || current >= latest_version() {
        return Ok(());
    }
    if std::env::var(SKIP_COPY).is_ok_and(|v| v == "1") {
        return Ok(());
    }
    let dir = path
        .parent()
        .unwrap_or_else(|| Path::new(""))
        .join(UPGRADE_COPIES);
    let copy = || -> Result<PathBuf, StoreError> {
        crate::create_private_dir_all(&dir)?;
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let dest = dir.join(format!("{stem}-schema{current:04}-{at}.db"));
        // Another process is upgrading the same file, and copied it this very second.
        if dest.exists() {
            return Ok(dest);
        }
        // Written under another name first: a file that ends with `.db` is a whole copy. SQLite accepts
        // an existing empty file, which keeps the mode given here.
        let part = dir.join(format!(".{stem}-{}.part", std::process::id()));
        let _ = std::fs::remove_file(&part);
        crate::create_private_file(&part)?;
        let written = conn
            .execute(
                "VACUUM INTO ?1",
                crate::sql::params![part.to_string_lossy().into_owned()],
            )
            .map_err(StoreError::from)
            .and_then(|_| Ok(std::fs::rename(&part, &dest)?));
        if written.is_err() {
            let _ = std::fs::remove_file(&part);
        }
        written.map(|()| dest)
    };
    let dest = copy().map_err(|e| StoreError::UpgradeCopy {
        dir: dir.clone(),
        why: e.to_string(),
    })?;
    eprintln!(
        "neo: the database goes from version {current} to {}; the copy from before is {}",
        latest_version(),
        dest.display()
    );
    prune_copies(&dir);
    Ok(())
}

/// Keeps the [`KEEP_COPIES`] most recent copies.
fn prune_copies(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut copies: Vec<(std::time::SystemTime, PathBuf)> = entries
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x == "db"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    copies.sort();
    let extra = copies.len().saturating_sub(KEEP_COPIES);
    for (_, old) in &copies[..extra] {
        let _ = std::fs::remove_file(old);
    }
}

/// Applies every pending migration, each in its own transaction. No-op on an
/// up-to-date database; refuses a database newer than this binary.
pub fn migrate(conn: &mut Connection) -> Result<(), StoreError> {
    if let Connection::Pg(pg) = conn {
        return migrate_pg(pg);
    }
    let current: u32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    let latest = latest_version();
    if current > latest {
        return Err(StoreError::FromTheFuture {
            found: current,
            supported: latest,
        });
    }
    for (version, sql) in MIGRATIONS.iter().filter(|(v, _)| *v > current) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", *version)?;
        tx.commit()?;
    }
    repair(conn)?;
    Ok(())
}

/// The PostgreSQL migrations, all in one transaction, under an advisory lock (two servers starting
/// together on an empty database). The version is kept in `neo_schema`.
fn migrate_pg(pg: &crate::sql::pg::PgConn) -> Result<(), StoreError> {
    pg.native("BEGIN")?;
    let r = (|| -> Result<(), StoreError> {
        pg.native(&format!(
            "SELECT pg_advisory_xact_lock({PG_MIGRATION_LOCK})"
        ))?;
        // Its name before the renaming.
        let renamed = pg.native("SELECT to_regclass('neo_schema') IS NOT NULL")?;
        if renamed
            .first()
            .and_then(|r| r.value(0))
            .is_some_and(|v| v == "f" || v == "false")
        {
            pg.native("ALTER TABLE IF EXISTS hermes_schema RENAME TO neo_schema")?;
        }
        pg.native("CREATE TABLE IF NOT EXISTS neo_schema (version BIGINT NOT NULL)")?;
        let current: u32 = pg
            .native("SELECT COALESCE(MAX(version), 0) FROM neo_schema")?
            .first()
            .and_then(|r| r.value(0))
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let latest = PG_MIGRATIONS.last().map_or(0, |(v, _)| *v);
        if current > latest {
            return Err(StoreError::FromTheFuture {
                found: current,
                supported: latest,
            });
        }
        if current > 0 && current < latest {
            eprintln!(
                "neo: the PostgreSQL database goes from version {current} to {latest}; an older neo will \
                 refuse it. neo does not copy it: going back needs your own backup (pg_dump, snapshots)"
            );
        }
        for (version, sql) in PG_MIGRATIONS.iter().filter(|(v, _)| *v > current) {
            pg.native(sql)?;
            pg.native(&format!(
                "DELETE FROM neo_schema; INSERT INTO neo_schema VALUES ({version})"
            ))?;
        }
        Ok(())
    })();
    match r {
        Ok(()) => {
            pg.native("COMMIT")?;
            Ok(())
        }
        Err(e) => {
            let _ = pg.native("ROLLBACK");
            Err(e)
        }
    }
}

/// Columns that migrations add to existing tables, with the declaration they were given. A database
/// whose `user_version` is past a migration that never ran on it (versions were renumbered between
/// two builds: it jumped from before 15 to 50) is never given that migration again, so the column
/// stays missing and every query naming it fails. [`repair`] adds what is missing.
const COLUMNS: &[(&str, &str, &str)] = &[
    // 0015_cron_agent.sql
    ("cron_jobs", "created_by", "TEXT NOT NULL DEFAULT 'user'"),
    ("cron_jobs", "created_by_session", "TEXT"),
    // 0016_cron_profile.sql
    ("cron_jobs", "profile", "TEXT NOT NULL DEFAULT 'default'"),
];

/// Adds the columns of [`COLUMNS`] that a table lacks. Idempotent; a missing table is left alone.
fn repair(conn: &mut Connection) -> Result<(), StoreError> {
    for (table, column, decl) in COLUMNS {
        let mut have = Vec::new();
        {
            let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
            let names = stmt.query_map([], |r| r.get::<_, String>(1))?;
            for n in names {
                have.push(n?);
            }
        }
        if have.is_empty() || have.iter().any(|c| c == column) {
            continue;
        }
        conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {decl}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sqlite_migration_has_a_postgres_twin() {
        let baseline = PG_MIGRATIONS[0].0;
        for (v, _) in MIGRATIONS.iter().filter(|(v, _)| *v > baseline) {
            assert!(
                PG_MIGRATIONS.iter().any(|(p, _)| p == v),
                "SQLite migration {v} has no PostgreSQL twin in migrations/postgres/"
            );
        }
        assert_eq!(PG_MIGRATIONS.last().unwrap().0, latest_version());
        assert!(PG_MIGRATIONS.windows(2).all(|w| w[0].0 < w[1].0));
    }

    /// Migration 77 turns the access that sharing a project used to give (`rw` on its workspace) into
    /// ordinary invitations, so that dropping the implicit rule removes nobody's access.
    #[test]
    fn migration_77_turns_project_shares_into_invitations() {
        let mut c = Connection::open_in_memory().unwrap();
        for (version, sql) in MIGRATIONS.iter().filter(|(v, _)| *v <= 76) {
            let tx = c.transaction().unwrap();
            tx.execute_batch(sql).unwrap();
            tx.pragma_update(None, "user_version", *version).unwrap();
            tx.commit().unwrap();
        }
        let run = |sql: &str| c.execute(sql, ()).unwrap();
        run("INSERT INTO shared_workspaces (name, owner, created_at) VALUES ('proj', 'coder', 1)");
        run(
            "INSERT INTO shared_workspaces (name, owner, created_at) VALUES ('other', 'writer', 1)",
        );
        run(
            "INSERT INTO shared_members (workspace, profile, mode) VALUES ('proj', 'reader', 'ro')",
        );
        for (id, profile, ws) in [
            ("p1", "coder", "proj"),
            ("p2", "writer", "other"),
            ("p3", "coder", "proj"),
        ] {
            run(&format!(
                "INSERT INTO projects (id, profile, name, workspace, created_at, updated_at) VALUES ('{id}', '{profile}', '{id}', '{ws}', 1, 1)"
            ));
        }
        // p1: named + the invited reader (stays ro) + the owner (never a member); p3: everyone.
        run("INSERT INTO project_shares (project_id, profile) VALUES ('p1', 'ops'), ('p1', 'reader'), ('p1', 'coder')");
        run("INSERT INTO project_shares (project_id, profile) VALUES ('p3', '*')");
        // p2 belongs to 'writer', who owns 'other': its share counts too, in that workspace only.
        run("INSERT INTO project_shares (project_id, profile) VALUES ('p2', 'ops')");
        run("INSERT INTO sessions (id, model, system_prompt, tools_json, created_at, updated_at, profile) VALUES ('s1', 'm', '', '[]', 1, 1, 'lurker')");
        migrate(&mut c).unwrap();
        let mut got: Vec<(String, String, String)> = Vec::new();
        let mut stmt = c
            .prepare(
                "SELECT workspace, profile, mode FROM shared_members ORDER BY workspace, profile",
            )
            .unwrap();
        for r in stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
        {
            got.push(r.unwrap());
        }
        let row = |w: &str, p: &str, m: &str| (w.to_string(), p.to_string(), m.to_string());
        assert_eq!(
            got,
            vec![
                row("other", "ops", "rw"),
                row("proj", "lurker", "rw"),
                row("proj", "ops", "rw"),
                row("proj", "reader", "ro"),
                row("proj", "writer", "rw"),
            ]
        );
    }

    /// Migration 89: Iris becomes Oracle; the work and the notes stay, the conversation starts afresh
    /// (its frozen tools are named `iris_*`).
    #[test]
    fn migration_89_turns_iris_into_oracle() {
        let mut c = Connection::open_in_memory().unwrap();
        for (version, sql) in MIGRATIONS.iter().filter(|(v, _)| *v <= 88) {
            let tx = c.transaction().unwrap();
            tx.execute_batch(sql).unwrap();
            tx.pragma_update(None, "user_version", *version).unwrap();
            tx.commit().unwrap();
        }
        let run = |sql: &str| c.execute(sql, ()).unwrap();
        run("INSERT INTO iris_state (key, value) VALUES ('notes', '\"garde\"'), ('conversation', '{}')");
        run("INSERT INTO iris_work (session_id, title, status, created, rounds, created_at, updated_at) VALUES ('s1', 't', 'running', 1, 1, 1, 1)");
        run("INSERT INTO sessions (id, model, system_prompt, tools_json, created_at, updated_at, source) VALUES ('s1', 'm', '', '[]', 1, 1, 'iris'), ('s2', 'm', '', '[]', 1, 1, 'cron')");
        migrate(&mut c).unwrap();
        let one = |sql: &str| -> i64 { c.query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(one("SELECT COUNT(*) FROM oracle_work"), 1);
        assert_eq!(
            one("SELECT COUNT(*) FROM oracle_state WHERE key = 'notes'"),
            1
        );
        assert_eq!(
            one("SELECT COUNT(*) FROM oracle_state WHERE key = 'conversation'"),
            0
        );
        assert_eq!(
            one("SELECT COUNT(*) FROM sessions WHERE source = 'oracle'"),
            1
        );
        assert_eq!(
            one("SELECT COUNT(*) FROM sessions WHERE source = 'cron'"),
            1
        );
        assert_eq!(
            one("SELECT COUNT(*) FROM sqlite_master WHERE name LIKE 'iris%'"),
            0
        );
    }

    #[test]
    fn migration_101_adds_the_run_journal_to_a_database_with_conversations() {
        let mut lite = rusqlite::Connection::open_in_memory().unwrap();
        for (version, sql) in MIGRATIONS.iter().filter(|(v, _)| *v <= 100) {
            let tx = lite.transaction().unwrap();
            tx.execute_batch(sql).unwrap();
            tx.pragma_update(None, "user_version", *version).unwrap();
            tx.commit().unwrap();
        }
        let mut conn = Connection::from(lite);
        conn.execute_batch(
            "INSERT INTO sessions (id, model, system_prompt, tools_json, created_at, updated_at) \
             VALUES ('s', 'm', '', '[]', 1, 1)",
        )
        .unwrap();
        migrate(&mut conn).unwrap();
        conn.execute_batch(
            "INSERT INTO agent_runs (id, session_id, status, resumable, context, user_row_id, created_at, updated_at) \
             VALUES ('r', 's', 'running', 1, '{}', 1, 1, 1); \
             INSERT INTO agent_run_steps (run_id, seq, call_id, tool, replay_safe, status, created_at) \
             VALUES ('r', 1, 'c', 'shell_exec', 0, 'pending', 1); \
             PRAGMA foreign_keys = ON; DELETE FROM sessions WHERE id = 's';",
        )
        .unwrap();
        // The journal goes with its conversation.
        let left: i64 = conn
            .query_row("SELECT COUNT(*) FROM agent_run_steps", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn versions_are_strictly_increasing() {
        assert!(MIGRATIONS.windows(2).all(|w| w[0].0 < w[1].0));
    }

    #[test]
    fn a_column_a_skipped_migration_never_added_is_added_back() {
        let mut c = Connection::open_in_memory().unwrap();
        migrate(&mut c).unwrap();
        let cols = |c: &Connection| -> Vec<String> {
            c.prepare("PRAGMA table_info(cron_jobs)")
                .unwrap()
                .query_map([], |r| r.get(1))
                .unwrap()
                .map(Result::unwrap)
                .collect()
        };
        c.execute(
            "INSERT INTO cron_jobs (id, name, prompt, schedule, timezone, deliver, enabled, state, created_at, updated_at) \
             VALUES ('j', 'n', 'p', '* * * * *', 'UTC', 'local', 1, 'scheduled', 0, 0)",
            [],
        )
        .ok();
        // The database of a host where versions 15 and 16 never ran although `user_version` is 50.
        for col in ["profile", "created_by_session", "created_by"] {
            c.execute_batch(&format!("ALTER TABLE cron_jobs DROP COLUMN {col}"))
                .unwrap();
        }
        assert!(!cols(&c).contains(&"profile".to_owned()));
        migrate(&mut c).unwrap();
        for col in ["profile", "created_by", "created_by_session"] {
            assert!(cols(&c).contains(&col.to_owned()), "{col}");
        }
        // The default of an existing row, and idempotence.
        migrate(&mut c).unwrap();
        let profile: Option<String> = c
            .query_row("SELECT profile FROM cron_jobs LIMIT 1", [], |r| r.get(0))
            .ok();
        assert!(profile.is_none_or(|p| p == "default"));
    }

    #[test]
    fn migrate_is_idempotent() {
        let mut c = Connection::open_in_memory().unwrap();
        migrate(&mut c).unwrap();
        migrate(&mut c).unwrap();
        let v: u32 = c
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, latest_version());
    }
}
