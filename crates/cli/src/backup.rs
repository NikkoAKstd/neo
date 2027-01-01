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
use std::path::{Path, PathBuf};

use neo_store::config::{Config, FullBackupSettings, CONFIG_FILE};
use neo_store::Store;

use crate::args::StorageArgs;
use crate::engine::home_dir;
use crate::render::{put, Sink};
use crate::{cli_err, CliError, Result};
pub(crate) use neo_server::fullbackup::Level;
pub(crate) use neo_server::fullbackup::DB_FILE;
use neo_server::fullbackup::{
    self, judge, missing_secrets, now_ms, private, unpack, Scratch, ASIDE, RESTORE_TMP,
};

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
    let made = fullbackup::create(home, &target, with_secrets).await?;
    let fullbackup::Made {
        entries,
        total,
        manifest,
        unsound,
    } = made;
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

// -------------------------------------------------------------------------------------- restore

/// `neo restore FILE --check`.
pub async fn check_archive(archive: &Path, out: Sink) -> Result<u8> {
    fullbackup::check(archive, &mut |level, text| line(&out, &level, text)).await?;
    put(
        &out,
        "restore: this archive can be restored; nothing was written in the data folder\n",
    );
    Ok(0)
}

/// The storage of the full backups: the settings, replaced by what the command line gives.
fn storage_settings(home: &Path, args: &StorageArgs) -> FullBackupSettings {
    // On a new server there is no config.yaml yet.
    let mut cfg = Config::load(home)
        .map(|c| c.backup.full)
        .unwrap_or_default();
    if args.from.is_some() {
        cfg.to = args.from.clone();
        cfg.endpoint = args.endpoint.clone();
    } else if args.endpoint.is_some() {
        cfg.endpoint = args.endpoint.clone();
    }
    if let Some(r) = &args.region {
        cfg.region = r.clone();
    }
    if args.key_env.is_some() {
        cfg.key_env = args.key_env.clone();
    }
    cfg
}

fn size_text(bytes: u64) -> String {
    if bytes < 1 << 20 {
        format!("{} KiB", bytes.div_ceil(1024))
    } else {
        format!("{} MiB", bytes >> 20)
    }
}

/// `neo backup --send`.
pub async fn send(home: &Path, args: &StorageArgs, out: Sink) -> Result<u8> {
    let cfg = storage_settings(home, args);
    let copy = fullbackup::run(home, &cfg).await?;
    put(
        &out,
        &format!(
            "backup: {} sent ({}{}{})\n",
            copy.name,
            size_text(copy.size),
            if copy.encrypted {
                ", encrypted, with secrets"
            } else {
                ", NOT encrypted, without secrets"
            },
            if copy.postgres {
                "; the conversations are in PostgreSQL and NOT in it"
            } else {
                ""
            }
        ),
    );
    Ok(0)
}

/// `neo backup --list`.
pub async fn list(home: &Path, args: &StorageArgs, out: Sink) -> Result<u8> {
    let cfg = storage_settings(home, args);
    let found = fullbackup::storage(home, &cfg)?.list().await?;
    if found.is_empty() {
        put(&out, "backup: no copy on the storage\n");
    }
    for o in found {
        put(&out, &format!("{}  {}\n", o.name, size_text(o.size)));
    }
    Ok(0)
}

/// `neo restore FILE|NAME`: takes the copy from the storage when asked, decrypts it when it is
/// encrypted, then restores or checks it like any archive.
pub async fn restore_from(
    home: &Path,
    archive: String,
    remote: bool,
    args: &StorageArgs,
    force: bool,
    check: bool,
    out: Sink,
) -> Result<u8> {
    let cfg = storage_settings(home, args);
    let key_env = cfg.key_env.as_deref().unwrap_or("NEO_BACKUP_KEY");
    let key = neo_store::config::read_secret(home, key_env);
    let tmp = tempfile::tempdir().map_err(cli_err)?;
    private(tmp.path());
    let file = if remote {
        let storage = fullbackup::storage(home, &cfg)?;
        let name = if archive == "latest" {
            storage
                .list()
                .await?
                .pop()
                .ok_or_else(|| CliError("no copy on the storage".into()))?
                .name
        } else {
            archive
        };
        put(&out, &format!("restore: taking {name} from the storage\n"));
        fullbackup::fetch(&storage, &name, key.as_deref(), tmp.path()).await?
    } else {
        fullbackup::open_copy(Path::new(&archive), key.as_deref(), tmp.path()).await?
    };
    if check {
        return check_archive(&file, out).await;
    }
    restore_in(home, file.display().to_string(), force, out).await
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
        .and_then(|c| {
            judge(&staging.0, &c, &mut |level, text| line(&out, &level, text)).map(|()| c)
        })
        .map_err(CliError::from);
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
