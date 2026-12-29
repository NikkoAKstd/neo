//! Maintenance de la base : copie cohérente à chaud (`neo backup`) et contrôle d'intégrité
//! (`neo doctor`).

use std::path::Path;
use std::time::Duration;

use crate::sql::params;

use crate::{Result, Store, StoreError};

impl Store {
    /// Écrit une copie cohérente de la base dans `dest` (un fichier qui n'existe pas encore), sans
    /// arrêter le serveur : `VACUUM INTO` lit un instantané, WAL compris.
    pub async fn snapshot_to(&self, dest: &Path) -> Result<()> {
        if self.is_postgres() {
            return Err(StoreError::InvalidContent(
                "the database is PostgreSQL: back it up with pg_dump or the provider's snapshots"
                    .into(),
            ));
        }
        if dest.exists() {
            return Err(StoreError::InvalidContent(
                "the snapshot file already exists".into(),
            ));
        }
        let dest = dest
            .to_str()
            .ok_or_else(|| StoreError::InvalidContent("the snapshot path is not UTF-8".into()))?
            .to_owned();
        self.read(move |conn| {
            conn.execute("VACUUM INTO ?1", params![dest])?;
            Ok(())
        })
        .await
    }

    /// La taille de la base PostgreSQL (`pg_database_size`) ; `None` sous SQLite (la taille est
    /// celle du fichier, lue par l'appelant).
    pub async fn database_bytes(&self) -> Result<Option<u64>> {
        self.read(|conn| {
            if !conn.is_postgres() {
                return Ok(None);
            }
            let n: i64 =
                conn.query_row("SELECT pg_database_size(current_database())", [], |r| {
                    r.get(0)
                })?;
            Ok(u64::try_from(n).ok())
        })
        .await
    }

    /// Reconstruit l'index plein texte des messages depuis la table (correctif de `integrity_report`).
    pub async fn rebuild_fts(&self) -> Result<()> {
        self.write(|conn| {
            if conn.is_postgres() {
                // PostgreSQL: the trigram index follows the table by itself; rebuilding it is a REINDEX.
                conn.execute_batch("REINDEX INDEX idx_messages_content_trgm")?;
                return Ok(());
            }
            conn.execute(
                "INSERT INTO messages_fts (messages_fts) VALUES ('rebuild')",
                [],
            )?;
            Ok(())
        })
        .await
    }

    /// Ce que `PRAGMA quick_check` trouve (vide : la base est saine), et si l'index plein texte des
    /// messages suit la table (même nombre de lignes).
    ///
    /// Sur une connexion neuve : FTS5 garde en mémoire la forme de l'index après une recherche, et
    /// `quick_check` ne la relit pas. Une connexion du pool annoncerait donc une corruption dès
    /// qu'une autre a écrit entre-temps. Une seule transaction : un message ajouté pendant le
    /// contrôle ne fait pas diverger les deux comptes.
    pub async fn integrity_report(&self) -> Result<Vec<String>> {
        self.read(|conn| {
            let mut problems: Vec<String> = Vec::new();
            // PostgreSQL checks its pages itself (checksums, amcheck): nothing to report here.
            let Some(path) = conn.sqlite().and_then(|c| c.path()) else {
                return Ok(problems);
            };
            let mut fresh = rusqlite::Connection::open(path)?;
            fresh.busy_timeout(Duration::from_secs(5))?;
            let conn = fresh.transaction()?;
            let mut stmt = conn.prepare("PRAGMA quick_check(20)")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            for r in rows {
                let line = r?;
                if line != "ok" {
                    problems.push(format!("quick_check: {line}"));
                }
            }
            let messages: i64 =
                conn.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))?;
            let indexed: i64 =
                conn.query_row("SELECT COUNT(*) FROM messages_fts_docsize", [], |r| {
                    r.get(0)
                })?;
            if messages != indexed {
                problems.push(format!(
                    "the full-text index holds {indexed} rows for {messages} messages"
                ));
            }
            Ok(problems)
        })
        .await
    }
}
