//! `neo backup`, `neo restore` et `neo doctor`.
//!
//! **backup** : une archive `.tar.gz` du dossier de données. La base est copiée à chaud et de façon
//! cohérente (`VACUUM INTO`, jamais le fichier WAL en vol). Les SECRETS (`.env`, `vault.enc`,
//! `mcp-tokens/`) n'y sont qu'avec `--with-secrets` : une sauvegarde qui traîne ne doit pas valoir
//! un coffre. La clé du coffre vit hors du dossier de données et n'y est jamais. Le contenu des
//! espaces de travail de l'agent (`/var/lib/neo-tools`) et du démon MCP n'est pas dans le dossier
//! de données : à sauvegarder à part.
//!
//! L'archive finit par un manifeste (`archive.rs`) : version, date, taille et empreinte de chaque fichier,
//! nombre de conversations. Elle est relue avant d'être annoncée.
//!
//! **restore** : décompresse et juge l'archive dans un dossier à part, puis lui fait prendre la place du
//! dossier de données, qui doit être vide ; avec `--force`, ce qui s'y trouve est mis de côté sous
//! `<dossier>.avant-restauration-<date>`. Un échec, à n'importe quel moment, laisse les données telles
//! qu'elles étaient. `--check` fait la même chose dans un dossier temporaire, et rien d'autre.
//!
//! **doctor** : des contrôles lecture seule (dossier, `config.yaml`, base et son index, clé du
//! fournisseur par défaut, dossiers de skills) ; code de sortie 1 s'il y a un échec.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use neo_store::config::{Config, CONFIG_FILE};
use neo_store::Store;

use crate::archive::{self, Contents, DatabaseCard, Entry, Manifest, Writer, ROOT};
use crate::engine::home_dir;
use crate::render::{put, Sink};
use crate::{cli_err, CliError, Result};

pub(crate) const DB_FILE: &str = "neo.db";
/// La même dans une sauvegarde d'avant le renommage : la base est renommée au premier lancement qui suit
/// (`neo_store::legacy`).
const OLD_DB_FILE: &str = "hermes.db";

/// Secrets : seulement avec `--with-secrets`.
const SECRETS: [&str; 4] = [".env", "vault.enc", "mcp-tokens", "hooks.key"];
/// Jamais sauvegardés : recréables ou propres à la machine.
/// `backups` : les copies de la base, déjà dans l'archive telle qu'elle est maintenant.
const SKIPPED: [&str; 5] = [
    "cache",
    ".neo-envs",
    "neo.db-wal",
    "backups",
    crate::remote::SIGN_INS,
];
/// Nos dossiers de travail (suivis du numéro du processus) : ce qu'un arrêt brutal en laisse n'est pas à sauver.
const BACKUP_TMP: &str = ".backup-tmp-";
const RESTORE_TMP: &str = ".restore-tmp-";
/// Ce qu'une restauration a mis de côté : `<dossier>.avant-restauration-<date>`, ou `avant-restauration-<date>`
/// dans le dossier. Pas dans la sauvegarde suivante.
const ASIDE: &str = ".avant-restauration-";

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
        .map_err(|e| cli_err(format!("{}: {e}", dir.display())))?;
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
        let ty = e.file_type().map_err(cli_err)?;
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

/// `neo backup [--output FILE] [--with-secrets]`
pub async fn backup(output: Option<String>, with_secrets: bool, out: Sink) -> Result<u8> {
    backup_in(&home_dir()?, output, with_secrets, out).await
}

/// [`backup`] on an explicit data folder.
pub async fn backup_in(
    home: &Path,
    output: Option<String>,
    with_secrets: bool,
    out: Sink,
) -> Result<u8> {
    if !home.join(CONFIG_FILE).exists() && !home.join(DB_FILE).exists() {
        return Err(CliError(format!(
            "nothing to back up in {}: no {CONFIG_FILE} and no {DB_FILE}",
            home.display()
        )));
    }
    let target: PathBuf = match output {
        Some(o) => PathBuf::from(o),
        None => PathBuf::from(format!(
            "neo-backup-{}.tar.gz",
            crate::util::fmt_ms_utc(now_ms()).replace([' ', ':'], "-")
        )),
    };
    if target.exists() {
        return Err(CliError(format!(
            "{} already exists: backups never overwrite",
            target.display()
        )));
    }
    let mut manifest = Manifest {
        neo: neo_server::VERSION.to_owned(),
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
        let store = Store::open_sqlite(&home.join(DB_FILE)).map_err(cli_err)?;
        store.snapshot_to(&snapshot).await.map_err(cli_err)?;
        let report = neo_store::inspect_database(&snapshot).map_err(cli_err)?;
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
    put(
        &out,
        &format!(
            "backup: {} ({entries} entries, {} MiB before compression{}); read back and verified\n",
            target.display(),
            total / (1024 * 1024),
            if with_secrets {
                ", WITH secrets: keep it private"
            } else {
                ", without secrets (.env, vault.enc, mcp-tokens, hooks.key): use --with-secrets to include them"
            }
        ),
    );
    for s in &manifest.skipped {
        put(&out, &format!("backup: skipped {s}\n"));
    }
    if manifest.postgres {
        put(
            &out,
            "backup: the conversations are in PostgreSQL (database.url_env): they are NOT in this archive; save them with pg_dump\n",
        );
    }
    for p in &unsound {
        put(&out, &format!("backup: the database is damaged: {p}\n"));
    }
    if !unsound.is_empty() {
        put(
            &out,
            "backup: `neo restore` will refuse this archive; keep it with the previous one, and see `neo doctor`\n",
        );
    }
    Ok(u8::from(!unsound.is_empty()))
}

enum Failed {
    Create(CliError),
    Write(CliError),
}

impl From<Failed> for CliError {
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
        .map_err(|e| Failed::Create(cli_err(format!("{}: {e}", target.display()))))?;
    let own = target
        .canonicalize()
        .map_err(|e| Failed::Write(cli_err(e)))?;
    let write = || -> Result<(usize, u64, Manifest)> {
        let mut w = Writer::new(GzEncoder::new(file, Compression::default()), manifest);
        w.dir(ROOT)?;
        if snapshot.exists() {
            w.file(&format!("{ROOT}/{DB_FILE}"), snapshot)?;
        }
        walk(&mut w, home, Path::new(""), with_secrets, &own)?;
        let (entries, total) = (w.entries, w.total);
        let (gz, manifest) = w.finish()?;
        let file = gz.finish().map_err(cli_err)?;
        file.sync_all().map_err(cli_err)?;
        archive::read(open_archive(target)?, |_| Ok(()))?;
        Ok((entries, total, manifest))
    };
    write().map_err(Failed::Write)
}

fn open_archive(path: &Path) -> Result<GzDecoder<std::io::BufReader<fs::File>>> {
    let f = fs::File::open(path).map_err(|e| cli_err(format!("{}: {e}", path.display())))?;
    Ok(GzDecoder::new(std::io::BufReader::new(f)))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// A folder of ours inside the data folder (same disk, so that a rename is enough), removed when it is
/// no longer needed, whatever happens.
struct Scratch(PathBuf);

impl Scratch {
    fn new(home: &Path, prefix: &str) -> Result<Self> {
        let p = home.join(format!("{prefix}{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).map_err(|e| cli_err(format!("{}: {e}", p.display())))?;
        private(&p);
        Ok(Self(p))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn private(_dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(_dir, fs::Permissions::from_mode(0o700));
    }
}

// -------------------------------------------------------------------------------------- restore

/// `neo restore FILE [--force] [--check]`
pub async fn restore(archive: String, force: bool, check: bool, out: Sink) -> Result<u8> {
    if check {
        return check_archive(Path::new(&archive), out).await;
    }
    restore_in(&home_dir()?, archive, force, out).await
}

/// Writes what an archive holds in `dest`, an empty folder. An error leaves a folder to throw away.
fn unpack(archive: &Path, dest: &Path) -> Result<Contents> {
    let contents = archive::read(open_archive(archive)?, |e| match e {
        Entry::Dir(rel) => fs::create_dir_all(dest.join(rel)).map_err(cli_err),
        Entry::File(rel, executable, from) => {
            let to = dest.join(rel);
            if let Some(parent) = to.parent() {
                fs::create_dir_all(parent).map_err(cli_err)?;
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
                .map_err(|e| cli_err(format!("{}: {e}", rel.display())))?;
            let written = |e| cli_err(format!("{}: {e}", rel.display()));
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
        return Err(CliError(
            "this archive holds neither neo.db nor config.yaml: it is not a neo backup".into(),
        ));
    }
    Ok(contents)
}

/// Reads a data folder just unpacked as neo will: the configuration loads, the database is sound, of a
/// version this neo can open, and has the conversations it had when it was saved. Each line is said.
fn judge(dir: &Path, contents: &Contents, out: &Sink) -> Result<()> {
    match &contents.manifest {
        Some(m) => line(
            out,
            &Level::Ok,
            &format!(
                "archive: {} files, none missing or changed; written by neo {} on {} (UTC)",
                contents.files.len(),
                m.neo,
                crate::util::fmt_ms_utc(m.created_at_ms)
            ),
        ),
        None => line(
            out,
            &Level::Warn,
            &format!(
                "archive: {} files; written before backups had a manifest: what may be missing cannot be told",
                contents.files.len()
            ),
        ),
    }
    let manifest = contents.manifest.clone().unwrap_or_default();
    if dir.join(CONFIG_FILE).is_file() {
        // The secrets may not be in the archive, and the configuration loads without them.
        Config::load(dir).map_err(|e| CliError(format!("{CONFIG_FILE} of the archive: {e}")))?;
        line(
            out,
            &Level::Ok,
            &format!("{CONFIG_FILE} loads and validates"),
        );
    } else {
        line(
            out,
            &Level::Warn,
            &format!("no {CONFIG_FILE}: the defaults apply"),
        );
    }
    let db = [DB_FILE, OLD_DB_FILE]
        .iter()
        .map(|n| dir.join(n))
        .find(|p| p.is_file());
    let Some(db) = db else {
        if manifest.database.is_some() {
            return Err(CliError("the database of the archive is missing".into()));
        }
        line(
            out,
            &Level::Warn,
            if manifest.postgres {
                "no conversation: they are in PostgreSQL, restore them with pg_restore"
            } else {
                "no database: the archive holds no conversation"
            },
        );
        return Ok(());
    };
    let r = neo_store::inspect_database(&db)
        .map_err(|e| CliError(format!("the database of the archive cannot be read: {e}")))?;
    if let Some(p) = r.problems.first() {
        return Err(CliError(format!(
            "the database of the archive is damaged ({p}): take another archive"
        )));
    }
    if r.schema > neo_store::latest_version() {
        return Err(CliError(format!(
            "the database of the archive (version {}) is more recent than this neo (version {}): update neo first",
            r.schema,
            neo_store::latest_version()
        )));
    }
    if r.schema == 0 {
        return Err(CliError(
            "the database of the archive is not a database of neo".into(),
        ));
    }
    if let Some(d) = &manifest.database {
        if (d.schema, d.sessions, d.messages) != (r.schema, r.sessions, r.messages) {
            return Err(CliError(format!(
                "the database of the archive holds {} conversations and {} messages, not the {} and {} that were saved",
                r.sessions, r.messages, d.sessions, d.messages
            )));
        }
    }
    line(
        out,
        &Level::Ok,
        &format!(
            "database: sound, version {}, {} conversations, {} messages",
            r.schema, r.sessions, r.messages
        ),
    );
    for o in &r.orphans {
        line(out, &Level::Warn, &format!("database: {o}"));
    }
    if manifest.postgres {
        line(
            out,
            &Level::Warn,
            "the conversations were in PostgreSQL: this database is an older one, restore the other with pg_restore",
        );
    }
    for s in &manifest.skipped {
        line(out, &Level::Warn, &format!("not in the archive: {s}"));
    }
    Ok(())
}

/// The secrets an archive does not hold.
fn missing_secrets(dir: &Path) -> Vec<&'static str> {
    SECRETS
        .into_iter()
        .filter(|s| !dir.join(s).exists())
        .collect()
}

/// `neo restore FILE --check`: restores into a temporary folder, upgrades the copy of the database, and
/// throws everything away. The data folder is neither read nor written.
pub async fn check_archive(archive: &Path, out: Sink) -> Result<u8> {
    let tmp = tempfile::tempdir().map_err(cli_err)?;
    private(tmp.path());
    let dir = tmp.path().join("data");
    fs::create_dir_all(&dir).map_err(cli_err)?;
    let contents = unpack(archive, &dir)?;
    judge(&dir, &contents, &out)?;
    let (old, new) = (dir.join(OLD_DB_FILE), dir.join(DB_FILE));
    if !new.exists() && old.exists() {
        fs::rename(&old, &new).map_err(cli_err)?;
    }
    if new.exists() {
        let before = neo_store::inspect_database(&new).map_err(cli_err)?;
        let store = Store::open_sqlite(&new)
            .map_err(|e| CliError(format!("the database does not open in this neo: {e}")))?;
        let problems = store.integrity_report().await.map_err(cli_err)?;
        if let Some(p) = problems.first() {
            return Err(CliError(format!("the database, once opened: {p}")));
        }
        let after = dir.join("after.db");
        store.snapshot_to(&after).await.map_err(cli_err)?;
        let after = neo_store::inspect_database(&after).map_err(cli_err)?;
        if after.sessions < before.sessions || after.messages < before.messages {
            return Err(CliError(format!(
                "the upgrade of the database from version {} to {} loses conversations",
                before.schema, after.schema
            )));
        }
        line(
            &out,
            &Level::Ok,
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
        line(
            &out,
            &Level::Ok,
            "secrets: all there (but the key of the vault, which is never)",
        );
    } else {
        line(
            &out,
            &Level::Warn,
            &format!("not in the archive: {}", without.join(", ")),
        );
    }
    put(
        &out,
        "restore: this archive can be restored; nothing was written in the data folder\n",
    );
    Ok(0)
}

/// Moves made one after the other, undone in the reverse order unless they are kept.
#[derive(Default)]
struct Moves {
    done: Vec<(PathBuf, PathBuf)>,
    keep: bool,
}

impl Moves {
    fn go(&mut self, from: &Path, to: &Path) -> Result<()> {
        fs::rename(from, to)
            .map_err(|e| cli_err(format!("{} to {}: {e}", from.display(), to.display())))?;
        self.done.push((from.to_owned(), to.to_owned()));
        Ok(())
    }
}

impl Drop for Moves {
    fn drop(&mut self) {
        if !self.keep {
            for (from, to) in self.done.iter().rev() {
                if let Err(e) = fs::rename(to, from) {
                    eprintln!(
                        "neo: {} could not be put back as {}: {e}",
                        to.display(),
                        from.display()
                    );
                }
            }
        }
    }
}

/// Where what is in the data folder goes: beside it, or inside when it is a volume of its own or when its
/// parent is not ours to write.
fn aside_for(home: &Path) -> Result<PathBuf> {
    let stamp = now_ms() / 1000;
    let beside = PathBuf::from(format!("{}{ASIDE}{stamp}", home.display()));
    if fs::create_dir(&beside).is_ok() {
        private(&beside);
        // On another disk a rename is refused: found out now, with an empty folder.
        let (from, to) = (
            home.join(format!("{RESTORE_TMP}probe")),
            beside.join("probe"),
        );
        let same_disk = fs::create_dir(&from).is_ok() && fs::rename(&from, &to).is_ok();
        let _ = fs::remove_dir(&from);
        let _ = fs::remove_dir(&to);
        if same_disk {
            return Ok(beside);
        }
        let _ = fs::remove_dir(&beside);
    }
    let inside = home.join(format!("{}{stamp}", &ASIDE[1..]));
    fs::create_dir(&inside).map_err(|e| cli_err(format!("{}: {e}", inside.display())))?;
    private(&inside);
    Ok(inside)
}

/// [`restore`] on an explicit data folder. The archive is first unpacked and judged beside the live data;
/// only then do the two change places, and any failure puts everything back.
pub async fn restore_in(home: &Path, archive: String, force: bool, out: Sink) -> Result<u8> {
    let names = |dir: &Path| -> Vec<std::ffi::OsString> {
        let mut v: Vec<_> = dir
            .read_dir()
            .map(|d| d.flatten().map(|e| e.file_name()).collect())
            .unwrap_or_default();
        v.sort();
        v
    };
    let occupied = names(home)
        .iter()
        .any(|n| !n.to_string_lossy().starts_with('.'));
    if occupied && !force {
        return Err(CliError(format!(
            "{} is not empty: restore refuses to mix. Use --force to put what is there aside first",
            home.display()
        )));
    }
    if neo_store::database_in_use(&home.join(DB_FILE)) {
        return Err(CliError(format!(
            "{} is in use: stop neo first",
            home.join(DB_FILE).display()
        )));
    }
    let existed = home.is_dir();
    let staging = Scratch::new(home, RESTORE_TMP)?;
    let refused = |e: CliError| {
        CliError(format!(
            "{}\nrestore: nothing was changed in {}",
            e.0,
            home.display()
        ))
    };
    let judged = unpack(Path::new(&archive), &staging.0)
        .and_then(|c| judge(&staging.0, &c, &out).map(|()| c));
    let contents = match judged {
        Ok(c) => c,
        Err(e) => {
            drop(staging);
            if !existed {
                let _ = fs::remove_dir(home);
            }
            return Err(refused(e));
        }
    };

    let restored = names(&staging.0);
    let aside_names: Vec<_> = names(home)
        .into_iter()
        .filter(|n| {
            let s = n.to_string_lossy();
            // Everything makes way when the folder was in use; otherwise only what would be overwritten.
            !s.starts_with(RESTORE_TMP)
                && !s.starts_with(&ASIDE[1..])
                && (occupied || restored.contains(n))
        })
        .collect();
    let mut aside = None;
    let mut moves = Moves::default();
    let mut swap = || -> Result<()> {
        if !aside_names.is_empty() {
            let dir = aside.insert(aside_for(home)?);
            for n in &aside_names {
                moves.go(&home.join(n), &dir.join(n))?;
            }
        }
        for n in &restored {
            moves.go(&staging.0.join(n), &home.join(n))?;
        }
        Ok(())
    };
    if let Err(e) = swap() {
        drop(moves);
        if let Some(dir) = aside {
            let _ = fs::remove_dir(dir);
        }
        return Err(refused(e));
    }
    moves.keep = true;
    drop(moves);
    if let Some(dir) = &aside {
        put(
            &out,
            &format!(
                "restore: what was in {} is now {}\n",
                home.display(),
                dir.display()
            ),
        );
    }
    put(
        &out,
        &format!(
            "restore: {} entries written in {}\n",
            contents.entries,
            home.display()
        ),
    );
    for s in missing_secrets(home) {
        match aside.as_ref().map(|d| d.join(s)).filter(|p| p.exists()) {
            Some(p) => put(
                &out,
                &format!(
                    "restore: {s} is not in the archive; to take back the previous one: cp -a {} {}\n",
                    p.display(),
                    home.display()
                ),
            ),
            None if s == ".env" => put(
                &out,
                "restore: .env is not in the archive: the keys have to be given again (neo setup)\n",
            ),
            None => {}
        }
    }
    put(
        &out,
        "restore: check ownership (the service user must own the folder), then restart the services\n",
    );
    Ok(0)
}

// ---------------------------------------------------------------------------------------- import

/// Les conversations du `state.db` d'un hermes-agent, remises dans le profil `profile` (défaut : le
/// profil racine) : le titre, le dossier, les dates et les messages actifs ; le modèle, le prompt
/// système et les outils sont ceux du profil d'ici. Un identifiant déjà là est sauté.
pub async fn import_sessions(
    source: &str,
    profile: Option<&str>,
    dry_run: bool,
    term: std::sync::Arc<dyn crate::term::Terminal>,
    out: Sink,
) -> Result<u8> {
    let db = Path::new(source).join("state.db");
    if !db.is_file() {
        put(
            &out,
            &format!("import: no state.db in {source}: no session to take\n"),
        );
        return Ok(0);
    }
    let (sessions, bad_ids) = neo_store::read_upstream_sessions(&db).map_err(cli_err)?;
    let (mut done, mut present) = (0usize, 0usize);
    if dry_run {
        put(
            &out,
            &format!(
                "import: {} session(s) of state.db would be read ({bad_ids} with an id this server refuses)\n",
                sessions.len()
            ),
        );
        return Ok(0);
    }
    let (engine, _) = crate::engine::Engine::open(&home_dir()?, term).await?;
    for s in sessions {
        let n = s.messages.len();
        match engine
            .state
            .sessions
            .import_session(
                None,
                profile,
                &s.id,
                s.title,
                s.created_at,
                s.cwd,
                s.messages,
            )
            .await
        {
            Ok(Some(_)) => {
                done += 1;
                put(
                    &out,
                    &format!("import: session {} taken ({n} messages)\n", s.id),
                );
            }
            Ok(None) => present += 1,
            Err(e) => {
                engine.shutdown().await;
                return Err(CliError(format!("session {}: {}", s.id, e.message)));
            }
        }
    }
    engine.shutdown().await;
    put(
        &out,
        &format!(
            "import: {done} session(s) taken, {present} already here, {bad_ids} skipped (id refused)\n"
        ),
    );
    Ok(0)
}

/// `neo import-home PATH [--dry-run]` : reprend d'un dossier hermes-agent (`~/.hermes`) ce qui est
/// de la donnée de même forme : les **skills** (chacun jugé par le même scan que ceux qu'on installe ;
/// un `dangerous` n'est pas repris, un nom déjà là n'est pas écrasé) et la **mémoire** (`memories/
/// MEMORY.md` et `USER.md`, seulement si ici elle est vide). Les conversations suivent avec `--sessions` (`import_sessions`) ;
/// ni jobs cron, ni secrets, ni `config.yaml` : leur forme diffère, ils se refont à la main.
pub async fn import_home(source: String, dry_run: bool, out: Sink) -> Result<u8> {
    import_home_in(&home_dir()?, &source, dry_run, out).await
}

/// [`import_home`] on an explicit data folder.
pub async fn import_home_in(home: &Path, source: &str, dry_run: bool, out: Sink) -> Result<u8> {
    use neo_extensions::skills::fsutil::{read_skill_dir, write_skill_dir};
    use neo_extensions::skills::guard::{scan_skill, Verdict};
    let src = PathBuf::from(source);
    if !src.is_dir() {
        return Err(CliError(format!("{source} is not a folder")));
    }
    let (mut done, mut kept, mut refused) = (0usize, 0usize, 0usize);
    let skills_src = src.join("skills");
    let skills_dst = home.join("skills");
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    if skills_src.is_dir() {
        let mut stack = vec![(skills_src.clone(), String::new(), 0usize)];
        while let Some((dir, rel, depth)) = stack.pop() {
            let Ok(rd) = fs::read_dir(&dir) else { continue };
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let Ok(ty) = e.file_type() else { continue };
                if !ty.is_dir() || name.starts_with('.') {
                    continue;
                }
                let child = if rel.is_empty() {
                    name.clone()
                } else {
                    format!("{rel}/{name}")
                };
                if e.path().join("SKILL.md").is_file() {
                    found.push((child, e.path()));
                } else if depth < 1 {
                    stack.push((e.path(), child, depth + 1));
                }
            }
        }
    }
    found.sort();
    for (rel, path) in found {
        let name = rel.rsplit('/').next().unwrap_or(&rel).to_owned();
        if skills_dst.join(&rel).exists() {
            kept += 1;
            put(&out, &format!("import: skill {rel}: already here, kept\n"));
            continue;
        }
        let files = match read_skill_dir(&path) {
            Ok(f) => f,
            Err(why) => {
                refused += 1;
                put(&out, &format!("import: skill {rel}: not taken ({why})\n"));
                continue;
            }
        };
        let report = scan_skill(&name, &files);
        if report.verdict == Verdict::Dangerous {
            refused += 1;
            put(
                &out,
                &format!("import: skill {rel}: not taken (scan: dangerous)\n"),
            );
            continue;
        }
        if !dry_run {
            if let Err(why) = write_skill_dir(&skills_dst, &rel, &files, false) {
                refused += 1;
                put(&out, &format!("import: skill {rel}: not taken ({why})\n"));
                continue;
            }
        }
        done += 1;
        put(
            &out,
            &format!(
                "import: skill {rel}: {} (scan: {})\n",
                if dry_run { "would be taken" } else { "taken" },
                report.verdict.as_str()
            ),
        );
    }
    for file in ["MEMORY.md", "USER.md"] {
        let from = src.join("memories").join(file);
        let to = home.join("memories").join(file);
        let Ok(text) = fs::read_to_string(&from) else {
            continue;
        };
        if text.trim().is_empty() || fs::metadata(&from).is_ok_and(|m| m.len() > 1024 * 1024) {
            continue;
        }
        if to.exists() && fs::metadata(&to).is_ok_and(|m| m.len() > 0) {
            kept += 1;
            put(
                &out,
                &format!("import: memory {file}: this server already has one, kept\n"),
            );
            continue;
        }
        if !dry_run {
            fs::create_dir_all(home.join("memories")).map_err(cli_err)?;
            fs::write(&to, text).map_err(cli_err)?;
        }
        done += 1;
        put(
            &out,
            &format!(
                "import: memory {file}: {}\n",
                if dry_run { "would be taken" } else { "taken" }
            ),
        );
    }
    put(
        &out,
        &format!(
            "import: {done} taken, {kept} kept, {refused} not taken{}\n\
             import: cron jobs, secrets and config.yaml are not imported: their form differs (conversations: --sessions)\n",
            if dry_run { " (dry run: nothing written)" } else { "" }
        ),
    );
    Ok(0)
}

// --------------------------------------------------------------------------------------- doctor

pub(crate) enum Level {
    Ok,
    Warn,
    Fail,
}

pub(crate) fn line(out: &Sink, level: &Level, text: &str) {
    let tag = match level {
        Level::Ok => "ok  ",
        Level::Warn => "warn",
        Level::Fail => "FAIL",
    };
    put(out, &format!("[{tag}] {text}\n"));
}

/// `neo doctor`
/// `neo db copy-to-postgres` : la base SQLite du dossier de données copiée dans la base
/// PostgreSQL de `database.url_env`, qui doit être vide (voir `docs/high-availability.md`).
pub async fn copy_to_postgres(out: Sink) -> Result<u8> {
    copy_to_postgres_in(&home_dir()?, out).await
}

/// [`copy_to_postgres`] on an explicit data folder.
pub async fn copy_to_postgres_in(home: &Path, out: Sink) -> Result<u8> {
    let config = Config::load(home).map_err(cli_err)?;
    let Some(url) = config.database.postgres_url(home).map_err(cli_err)? else {
        return Err(CliError(
            "database.url_env is not set in config.yaml: name the variable that holds the \
             PostgreSQL URL first"
                .into(),
        ));
    };
    let db = home.join(DB_FILE);
    if !db.is_file() {
        return Err(CliError(format!("{} does not exist", db.display())));
    }
    let src = Store::open_sqlite(&db).map_err(cli_err)?;
    let dst = Store::open_postgres(&url).map_err(cli_err)?;
    let report = src.copy_into_postgres(&dst).await.map_err(cli_err)?;
    dst.use_folder(home).await.map_err(cli_err)?;
    let mut total = 0u64;
    for (table, rows) in &report.tables {
        if *rows > 0 {
            put(&out, &format!("{table:<32} {rows:>10}\n"));
        }
        total += rows;
    }
    put(
        &out,
        &format!(
            "copied {total} rows in {} tables; {} is untouched\n",
            report.tables.len(),
            db.display()
        ),
    );
    Ok(0)
}

/// `neo db use-this-folder`: the PostgreSQL database and this data folder go together.
pub async fn use_this_folder(out: Sink) -> Result<u8> {
    let home = home_dir()?;
    // Without its configuration, this is more likely a volume that is not mounted.
    if !home.join(CONFIG_FILE).is_file() {
        return Err(CliError(format!(
            "{} has no {CONFIG_FILE}: is the data folder mounted?",
            home.display()
        )));
    }
    let config = Config::load(&home).map_err(cli_err)?;
    let Some(url) = config.database.postgres_url(&home).map_err(cli_err)? else {
        return Err(CliError(
            "the database is SQLite, inside the data folder: there is nothing to bind".into(),
        ));
    };
    let store = Store::open_postgres(&url).map_err(cli_err)?;
    store.use_folder(&home).await.map_err(cli_err)?;
    put(
        &out,
        &format!("the PostgreSQL database now goes with {}\n", home.display()),
    );
    Ok(0)
}

/// `neo doctor` on a data folder.
pub async fn doctor_in(home: &Path, out: Sink) -> Result<u8> {
    let home = home.to_path_buf();
    let mut failed = false;
    if home.is_dir() {
        line(&out, &Level::Ok, &format!("data folder {}", home.display()));
    } else {
        line(
            &out,
            &Level::Fail,
            &format!("data folder {} does not exist", home.display()),
        );
        return Ok(1);
    }
    let cfg = match Config::load(&home) {
        Ok(c) => {
            line(
                &out,
                &Level::Ok,
                &format!("{CONFIG_FILE} loads and validates"),
            );
            Some(c)
        }
        Err(e) => {
            failed = true;
            line(&out, &Level::Fail, &format!("{CONFIG_FILE}: {e}"));
            None
        }
    };
    let opened = match &cfg {
        Some(c) => Store::open_configured(c, &home, DB_FILE),
        None => Store::open(&home.join(DB_FILE)),
    };
    match opened {
        Ok(store) => match store.integrity_report().await {
            Ok(p) if p.is_empty() => {
                line(&out, &Level::Ok, "database: integrity and full-text index")
            }
            Ok(p) => {
                failed = true;
                for m in p {
                    line(&out, &Level::Fail, &format!("database: {m}"));
                }
            }
            Err(e) => {
                failed = true;
                line(&out, &Level::Fail, &format!("database: {e}"));
            }
        },
        Err(e) => {
            failed = true;
            line(&out, &Level::Fail, &format!("database: {e}"));
        }
    }
    if let Some(c) = &cfg {
        let models = c.effective_models();
        match c.default_model.as_deref().and_then(|m| models.get(m)) {
            Some(m) => {
                let providers = c.effective_providers();
                match providers.get(&m.provider) {
                    Some(p) if p.api_key_env.is_empty() && p.oauth.is_none() => {
                        line(&out, &Level::Ok, "default model: provider needs no key")
                    }
                    Some(_) if c.provider_credentials_set(&home, &m.provider) => {
                        line(&out, &Level::Ok, "default model: provider key present")
                    }
                    Some(_) => line(
                        &out,
                        &Level::Warn,
                        "default model: its provider key is not set (.env or environment)",
                    ),
                    None => {
                        failed = true;
                        line(
                            &out,
                            &Level::Fail,
                            "default model: its provider is not declared",
                        );
                    }
                }
            }
            None => line(&out, &Level::Warn, "no default model is set (neo setup)"),
        }
        if c.tools.enabled {
            line(
                &out,
                &Level::Ok,
                "tools are on (the tool daemon is checked when a session starts)",
            );
        } else {
            line(
                &out,
                &Level::Warn,
                "tools are off (tools.enabled): the agent has no file or shell tools",
            );
        }
    }
    let skills = home.join("skills");
    if skills.is_dir() {
        line(&out, &Level::Ok, "skills folder present");
    } else {
        line(&out, &Level::Warn, "no skills folder yet");
    }
    Ok(u8::from(failed))
}

/// `neo feed post`: adds a free line to the feed of the data folder (the server shows it at its next poll).
pub async fn feed(action: crate::args::FeedAction, out: Sink) -> Result<u8> {
    feed_in(&home_dir()?, action, out).await
}

/// [`feed`] on an explicit data folder.
pub async fn feed_in(home: &Path, action: crate::args::FeedAction, out: Sink) -> Result<u8> {
    let crate::args::FeedAction::Post {
        title,
        status,
        link,
    } = action;
    if title.trim().is_empty() {
        return Err(CliError("the title is empty".into()));
    }
    if let Some(l) = link.as_deref() {
        if !l.starts_with("https://") && !l.starts_with("http://") {
            return Err(CliError("the link must be an http(s) URL".into()));
        }
    }
    let store = Store::open(&home.join(DB_FILE)).map_err(cli_err)?;
    let id = store
        .feed_add(
            "custom",
            status.as_deref().unwrap_or(""),
            title.trim(),
            &serde_json::json!({"link": link.unwrap_or_default()}),
        )
        .await
        .map_err(cli_err)?;
    put(&out, &format!("feed entry #{id} added\n"));
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_that_stop_half_way_are_undone() {
        let d = tempfile::tempdir().unwrap();
        let at = |n: &str| d.path().join(n);
        fs::write(at("a"), "live").unwrap();
        fs::write(at("new-a"), "restored").unwrap();
        {
            let mut m = Moves::default();
            m.go(&at("a"), &at("aside-a")).unwrap();
            m.go(&at("new-a"), &at("a")).unwrap();
            assert!(m.go(&at("missing"), &at("b")).is_err());
        }
        assert_eq!(fs::read_to_string(at("a")).unwrap(), "live");
        assert_eq!(fs::read_to_string(at("new-a")).unwrap(), "restored");
        assert!(!at("aside-a").exists());
    }
}
