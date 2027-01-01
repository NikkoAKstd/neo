//! The full copy of the data folder (`neo backup`, and the scheduled copy of the server): a
//! `.tar.gz` whose database is copied hot and consistently (`VACUUM INTO`, never the WAL in flight),
//! closed by a manifest and read back before it is announced. The secrets are in it only when asked.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use neo_store::config::{Config, CONFIG_FILE};
use neo_store::Store;

use super::tar::{self as archive, Contents, DatabaseCard, Entry, Manifest, Writer, ROOT};
use super::{err, fmt_ms_utc, Error, Level, Result, Say};

pub const DB_FILE: &str = "neo.db";
/// La même dans une sauvegarde d'avant le renommage : la base est renommée au premier lancement qui suit
/// (`neo_store::legacy`).
pub const OLD_DB_FILE: &str = "hermes.db";

/// Secrets : seulement avec `--with-secrets`.
pub const SECRETS: [&str; 4] = [".env", "vault.enc", "mcp-tokens", "hooks.key"];
/// Jamais sauvegardés : recréables ou propres à la machine.
/// `backups` : les copies de la base, déjà dans l'archive telle qu'elle est maintenant.
const SIGN_INS: &str = "sign-ins";
const SKIPPED: [&str; 5] = ["cache", ".neo-envs", "neo.db-wal", "backups", SIGN_INS];
/// Nos dossiers de travail (suivis du numéro du processus) : ce qu'un arrêt brutal en laisse n'est pas à sauver.
const BACKUP_TMP: &str = ".backup-tmp-";
pub const RESTORE_TMP: &str = ".restore-tmp-";
/// Ce qu'une restauration a mis de côté : `<dossier>.avant-restauration-<date>`, ou `avant-restauration-<date>`
/// dans le dossier. Pas dans la sauvegarde suivante.
pub const ASIDE: &str = ".avant-restauration-";

/// `own` : l'archive en cours d'écriture, si elle est dans le dossier de données.
fn walk<W: Write>(
    w: &mut Writer<W>,
    base: &Path,
    rel: &Path,
    with_secrets: bool,
    own: &Path,
) -> Result<()> {
    let top = rel.as_os_str().is_empty();
    let dir = base.join(rel);
    let mut names: Vec<_> = fs::read_dir(&dir)
        .and_then(Iterator::collect::<std::io::Result<Vec<_>>>)
        .map_err(|e| err(format!("{}: {e}", dir.display())))?;
    names.sort_by_key(|e| e.file_name());
    for e in names {
        let name = e.file_name().to_string_lossy().into_owned();
        if top
            && (name == DB_FILE
                || name == archive::MANIFEST
                || name.starts_with("neo.db-")
                || name.starts_with(BACKUP_TMP)
                || name.starts_with(RESTORE_TMP)
                || name.starts_with(&ASIDE[1..])
                || SKIPPED.contains(&name.as_str())
                || (!with_secrets && SECRETS.contains(&name.as_str())))
        {
            continue;
        }
        let rel_child = rel.join(&name);
        let archive_path = format!("{ROOT}/{}", rel_child.to_string_lossy());
        let ty = e.file_type().map_err(err)?;
        if ty.is_dir() {
            w.dir(&archive_path)?;
            walk(w, base, &rel_child, with_secrets, own)?;
        } else if ty.is_file() {
            if e.path().canonicalize().is_ok_and(|p| p == own) {
                continue;
            }
            w.file(&archive_path, &e.path())?;
        } else {
            w.skip(&archive_path, "a link or a special file");
        }
    }
    Ok(())
}

/// What [`create`] wrote.
pub struct Made {
    pub entries: usize,
    /// Bytes before compression.
    pub total: u64,
    pub manifest: Manifest,
    /// What is wrong with the database that was copied.
    pub unsound: Vec<String>,
}

/// Writes the archive of `home` in `target` (a new file) and reads it back.
pub async fn create(home: &Path, target: &Path, with_secrets: bool) -> Result<Made> {
    let mut manifest = Manifest {
        neo: crate::VERSION.to_owned(),
        created_at_ms: now_ms(),
        with_secrets,
        // A configuration that no longer loads is saved all the same.
        postgres: Config::load(home).is_ok_and(|c| c.database.url_env.is_some()),
        ..Manifest::default()
    };
    let tmp = Scratch::new(home, BACKUP_TMP)?;
    let snapshot = tmp.0.join(DB_FILE);
    let mut unsound = Vec::new();
    if home.join(DB_FILE).exists() {
        let store = Store::open_sqlite(&home.join(DB_FILE)).map_err(err)?;
        store.snapshot_to(&snapshot).await.map_err(err)?;
        let report = neo_store::inspect_database(&snapshot).map_err(err)?;
        manifest.database = Some(DatabaseCard {
            schema: report.schema,
            sessions: report.sessions,
            messages: report.messages,
        });
        unsound = report.problems;
        // A damaged copy is kept as it is.
        if let (true, Ok(n @ 1..)) = (unsound.is_empty(), neo_store::leave_out_index(&snapshot)) {
            manifest.skipped.push(format!(
                "{ROOT}/{DB_FILE}: the index of the search by meaning, {n} documents (neo makes it again)"
            ));
        }
    }
    let written = write_archive(home, &target, &snapshot, manifest, with_secrets);
    let (entries, total, manifest) = match written {
        Ok(v) => v,
        Err(e) => {
            // Nothing of ours is left when the file could not even be created.
            if !matches!(&e, Failed::Create(_)) {
                let _ = fs::remove_file(&target);
            }
            return Err(e.into());
        }
    };
    Ok(Made {
        entries,
        total,
        manifest,
        unsound,
    })
}

enum Failed {
    Create(Error),
    Write(Error),
}

impl From<Failed> for Error {
    fn from(f: Failed) -> Self {
        match f {
            Failed::Create(e) | Failed::Write(e) => e,
        }
    }
}

/// Writes the archive, then reads it back: an archive that is announced is one that can be read.
fn write_archive(
    home: &Path,
    target: &Path,
    snapshot: &Path,
    manifest: Manifest,
    with_secrets: bool,
) -> std::result::Result<(usize, u64, Manifest), Failed> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options
        .open(target)
        .map_err(|e| Failed::Create(err(format!("{}: {e}", target.display()))))?;
    let own = target.canonicalize().map_err(|e| Failed::Write(err(e)))?;
    let write = || -> Result<(usize, u64, Manifest)> {
        let mut w = Writer::new(GzEncoder::new(file, Compression::default()), manifest);
        w.dir(ROOT)?;
        if snapshot.exists() {
            w.file(&format!("{ROOT}/{DB_FILE}"), snapshot)?;
        }
        walk(&mut w, home, Path::new(""), with_secrets, &own)?;
        let (entries, total) = (w.entries, w.total);
        let (gz, manifest) = w.finish()?;
        let file = gz.finish().map_err(err)?;
        file.sync_all().map_err(err)?;
        archive::read(open_archive(target)?, |_| Ok(()))?;
        Ok((entries, total, manifest))
    };
    write().map_err(Failed::Write)
}

fn open_archive(path: &Path) -> Result<GzDecoder<std::io::BufReader<fs::File>>> {
    let f = fs::File::open(path).map_err(|e| err(format!("{}: {e}", path.display())))?;
    Ok(GzDecoder::new(std::io::BufReader::new(f)))
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// A folder of ours inside the data folder (same disk, so that a rename is enough), removed when it is
/// no longer needed, whatever happens.
pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new(home: &Path, prefix: &str) -> Result<Self> {
        let p = home.join(format!("{prefix}{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).map_err(|e| err(format!("{}: {e}", p.display())))?;
        private(&p);
        Ok(Self(p))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn private(_dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(_dir, fs::Permissions::from_mode(0o700));
    }
}

/// Writes what an archive holds in `dest`, an empty folder. An error leaves a folder to throw away.
pub fn unpack(archive: &Path, dest: &Path) -> Result<Contents> {
    let contents = archive::read(open_archive(archive)?, |e| match e {
        Entry::Dir(rel) => fs::create_dir_all(dest.join(rel)).map_err(err),
        Entry::File(rel, executable, from) => {
            let to = dest.join(rel);
            if let Some(parent) = to.parent() {
                fs::create_dir_all(parent).map_err(err)?;
            }
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(if executable { 0o700 } else { 0o600 });
            }
            #[cfg(not(unix))]
            let _ = executable;
            let mut f = options
                .open(&to)
                .map_err(|e| err(format!("{}: {e}", rel.display())))?;
            let written = |e| err(format!("{}: {e}", rel.display()));
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                // Not `io::copy`: an archive that cannot be read is not a disk that is full.
                match from.read(&mut buf).map_err(archive::truncated)? {
                    0 => break,
                    n => f.write_all(&buf[..n]).map_err(written)?,
                }
            }
            f.sync_all().map_err(written)
        }
    })?;
    if ![DB_FILE, OLD_DB_FILE, CONFIG_FILE]
        .iter()
        .any(|n| dest.join(n).is_file())
    {
        return Err(Error(
            "this archive holds neither neo.db nor config.yaml: it is not a neo backup".into(),
        ));
    }
    Ok(contents)
}

/// Reads a data folder just unpacked as neo will: the configuration loads, the database is sound, of a
/// version this neo can open, and has the conversations it had when it was saved. Each line is said.
pub fn judge(dir: &Path, contents: &Contents, say: &mut Say<'_>) -> Result<()> {
    match &contents.manifest {
        Some(m) => say(Level::Ok,
            &format!(
                "archive: {} files, none missing or changed; written by neo {} on {} (UTC)",
                contents.files.len(),
                m.neo,
                fmt_ms_utc(m.created_at_ms)
            ),
        ),
        None => say(Level::Warn,
            &format!(
                "archive: {} files; written before backups had a manifest: what may be missing cannot be told",
                contents.files.len()
            ),
        ),
    }
    let manifest = contents.manifest.clone().unwrap_or_default();
    if dir.join(CONFIG_FILE).is_file() {
        // The secrets may not be in the archive, and the configuration loads without them.
        Config::load(dir).map_err(|e| Error(format!("{CONFIG_FILE} of the archive: {e}")))?;
        say(Level::Ok, &format!("{CONFIG_FILE} loads and validates"));
    } else {
        say(
            Level::Warn,
            &format!("no {CONFIG_FILE}: the defaults apply"),
        );
    }
    let db = [DB_FILE, OLD_DB_FILE]
        .iter()
        .map(|n| dir.join(n))
        .find(|p| p.is_file());
    let Some(db) = db else {
        if manifest.database.is_some() {
            return Err(Error("the database of the archive is missing".into()));
        }
        say(
            Level::Warn,
            if manifest.postgres {
                "no conversation: they are in PostgreSQL, restore them with pg_restore"
            } else {
                "no database: the archive holds no conversation"
            },
        );
        return Ok(());
    };
    let r = neo_store::inspect_database(&db)
        .map_err(|e| Error(format!("the database of the archive cannot be read: {e}")))?;
    if let Some(p) = r.problems.first() {
        return Err(Error(format!(
            "the database of the archive is damaged ({p}): take another archive"
        )));
    }
    if r.schema > neo_store::latest_version() {
        return Err(Error(format!(
            "the database of the archive (version {}) is more recent than this neo (version {}): update neo first",
            r.schema,
            neo_store::latest_version()
        )));
    }
    if r.schema == 0 {
        return Err(Error(
            "the database of the archive is not a database of neo".into(),
        ));
    }
    if let Some(d) = &manifest.database {
        if (d.schema, d.sessions, d.messages) != (r.schema, r.sessions, r.messages) {
            return Err(Error(format!(
                "the database of the archive holds {} conversations and {} messages, not the {} and {} that were saved",
                r.sessions, r.messages, d.sessions, d.messages
            )));
        }
    }
    say(
        Level::Ok,
        &format!(
            "database: sound, version {}, {} conversations, {} messages",
            r.schema, r.sessions, r.messages
        ),
    );
    for o in &r.orphans {
        say(Level::Warn, &format!("database: {o}"));
    }
    if manifest.postgres {
        say(Level::Warn,
            "the conversations were in PostgreSQL: this database is an older one, restore the other with pg_restore",
        );
    }
    for s in &manifest.skipped {
        say(Level::Warn, &format!("not in the archive: {s}"));
    }
    Ok(())
}

/// The secrets an archive does not hold.
pub fn missing_secrets(dir: &Path) -> Vec<&'static str> {
    SECRETS
        .into_iter()
        .filter(|s| !dir.join(s).exists())
        .collect()
}

/// Restores into a temporary folder, upgrades the copy of the database, and throws everything away.
/// The data folder is neither read nor written.
pub async fn check(archive: &Path, say: &mut Say<'_>) -> Result<()> {
    let tmp = tempfile::tempdir().map_err(err)?;
    private(tmp.path());
    let dir = tmp.path().join("data");
    fs::create_dir_all(&dir).map_err(err)?;
    let contents = unpack(archive, &dir)?;
    judge(&dir, &contents, say)?;
    let (old, new) = (dir.join(OLD_DB_FILE), dir.join(DB_FILE));
    if !new.exists() && old.exists() {
        fs::rename(&old, &new).map_err(err)?;
    }
    if new.exists() {
        let before = neo_store::inspect_database(&new).map_err(err)?;
        let store = Store::open_sqlite(&new)
            .map_err(|e| Error(format!("the database does not open in this neo: {e}")))?;
        let problems = store.integrity_report().await.map_err(err)?;
        if let Some(p) = problems.first() {
            return Err(Error(format!("the database, once opened: {p}")));
        }
        let after = dir.join("after.db");
        store.snapshot_to(&after).await.map_err(err)?;
        let after = neo_store::inspect_database(&after).map_err(err)?;
        if after.sessions < before.sessions || after.messages < before.messages {
            return Err(Error(format!(
                "the upgrade of the database from version {} to {} loses conversations",
                before.schema, after.schema
            )));
        }
        say(
            Level::Ok,
            &if before.schema == after.schema {
                "database: opens in this neo".to_owned()
            } else {
                format!(
                    "database: opens in this neo, upgraded from version {} to {}",
                    before.schema, after.schema
                )
            },
        );
    }
    let without = missing_secrets(&dir);
    if without.is_empty() {
        say(
            Level::Ok,
            "secrets: all there (but the key of the vault, which is never)",
        );
    } else {
        say(
            Level::Warn,
            &format!("not in the archive: {}", without.join(", ")),
        );
    }
    Ok(())
}
