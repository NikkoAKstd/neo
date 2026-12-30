//! The data folder and a PostgreSQL database go together: conversations and accounts are in one; the configuration,
//! the vault, the memories, the profiles and the skills in the other. Each carries the same id, so that a server
//! never works with one and an empty (a volume that is not mounted) or foreign copy of the other.

use std::io;
use std::path::Path;

use ring::rand::{SecureRandom, SystemRandom};

use crate::sql::params;
use crate::{Result, Store, StoreError};

/// The file that carries the id of the folder.
pub const FOLDER_FILE: &str = ".neo-folder";

/// The mark of `dir`, if it has one.
pub fn read(dir: &Path) -> io::Result<Option<String>> {
    match std::fs::read_to_string(dir.join(FOLDER_FILE)) {
        Ok(t) => Ok(Some(t.trim().to_owned())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn mark(dir: &Path) -> Result<String> {
    if let Some(id) = read(dir)?.filter(|id| !id.is_empty()) {
        return Ok(id);
    }
    let mut raw = [0u8; 16];
    SystemRandom::new()
        .fill(&mut raw)
        .map_err(|_| StoreError::Pool("no random source".into()))?;
    let id: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    crate::config::write_private(&dir.join(FOLDER_FILE), format!("{id}\n").as_bytes())?;
    Ok(id)
}

impl Store {
    async fn folder_id(&self) -> Result<Option<String>> {
        self.read(|c| {
            let mut st = c.prepare("SELECT id FROM data_folder LIMIT 1")?;
            let mut rows = st.query_map([], |r| r.get::<_, String>(0))?;
            Ok(rows.next().transpose()?)
        })
        .await
    }

    /// Checks that `dir` is the data folder of this PostgreSQL database. The first time (neither carries an id),
    /// binds them. Anything else is refused and nothing is written. Always right on SQLite.
    pub async fn check_folder(&self, dir: &Path) -> Result<()> {
        if !self.is_postgres() {
            return Ok(());
        }
        let refuse = |why: &str| {
            Err(StoreError::Conflict(format!(
                "{why} ({}). Is the shared data folder mounted, and the right one? Nothing was changed. If this \
                 folder and this database do go together (after a restore), run `neo db use-this-folder` once",
                dir.display()
            )))
        };
        match (self.folder_id().await?, read(dir)?) {
            (None, None) => self.use_folder(dir).await,
            (Some(db), Some(here)) if db == here => Ok(()),
            (Some(_), None) => refuse("the data folder does not carry the mark of this database"),
            (Some(_), Some(_)) => refuse("the data folder belongs to another database"),
            (None, Some(_)) => refuse("this database does not know the data folder"),
        }
    }

    /// Binds this database to `dir`, whatever either was bound to before.
    pub async fn use_folder(&self, dir: &Path) -> Result<()> {
        // The folder first: cut in between, the next start refuses instead of trusting a folder without a mark.
        let id = mark(dir)?;
        self.write(move |c| {
            let tx = c.transaction()?;
            tx.execute("DELETE FROM data_folder", params![])?;
            tx.execute("INSERT INTO data_folder (id) VALUES (?1)", params![id])?;
            tx.commit()?;
            Ok(())
        })
        .await
    }
}
