//! `neo backup`, `neo restore` et `neo doctor`.
//!
//! **backup** : une archive `.tar.gz` du dossier de données. La base est copiée à chaud et de façon
//! cohérente (`VACUUM INTO`, jamais le fichier WAL en vol). Les SECRETS (`.env`, `vault.enc`,
//! `mcp-tokens/`) n'y sont qu'avec `--with-secrets` : une sauvegarde qui traîne ne doit pas valoir
//! un coffre. La clé du coffre vit hors du dossier de données et n'y est jamais. Le contenu des
//! espaces de travail de l'agent (`/var/lib/neo-tools`) et du démon MCP n'est pas dans le dossier
//! de données : à sauvegarder à part.
//!
//! **restore** : décompresse dans le dossier de données, qui doit être vide de base ; avec
//! `--force`, ce qui s'y trouve est mis de côté sous `<dossier>.avant-restauration-<date>`. Chaque
//! entrée est jugée : chemin relatif sans `..`, ni lien ni fichier spécial, taille bornée.
//!
//! **doctor** : des contrôles lecture seule (dossier, `config.yaml`, base et son index, clé du
//! fournisseur par défaut, dossiers de skills) ; code de sortie 1 s'il y a un échec.

use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use neo_store::config::{Config, CONFIG_FILE};
use neo_store::Store;

use crate::engine::home_dir;
use crate::render::{put, Sink};
use crate::{cli_err, CliError, Result};

/// Plafond de l'archive (octets, avant compression) et d'un fichier.
const MAX_TOTAL: u64 = 8 * 1024 * 1024 * 1024;
const MAX_FILE: u64 = 2 * 1024 * 1024 * 1024;
/// Entrées au plus d'une archive.
const MAX_ENTRIES: usize = 200_000;
/// Dossier racine de l'archive.
const ROOT: &str = "neo-backup";
const DB_FILE: &str = "neo.db";
/// Les mêmes dans une sauvegarde d'avant le renommage : la base est renommée au premier lancement qui suit
/// (`neo_store::legacy`).
const OLD_ROOT: &str = "hermes-backup";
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

// ------------------------------------------------------------------------------------------ tar

fn put_octal(buf: &mut [u8], v: u64) {
    let s = format!("{:0width$o}\0", v, width = buf.len() - 1);
    buf.copy_from_slice(s.as_bytes());
}

/// Découpe un chemin en (préfixe, nom) du format ustar (100 + 155 octets) ; `None` s'il est trop long.
fn split_name(path: &str) -> Option<(String, String)> {
    if path.len() <= 100 {
        return Some((String::new(), path.to_owned()));
    }
    let mut at = path.len().min(156);
    while at > 0 {
        if path.as_bytes()[at - 1] == b'/' {
            let (p, n) = (&path[..at - 1], &path[at..]);
            if p.len() <= 155 && !n.is_empty() && n.len() <= 100 {
                return Some((p.to_owned(), n.to_owned()));
            }
        }
        at -= 1;
    }
    None
}

fn header(path: &str, size: u64, mode: u32, mtime: u64, dir: bool) -> Option<[u8; 512]> {
    let (prefix, name) = split_name(path)?;
    let mut h = [0u8; 512];
    h[..name.len()].copy_from_slice(name.as_bytes());
    put_octal(&mut h[100..108], u64::from(mode & 0o7777));
    put_octal(&mut h[108..116], 0);
    put_octal(&mut h[116..124], 0);
    put_octal(&mut h[124..136], size);
    put_octal(&mut h[136..148], mtime);
    h[148..156].copy_from_slice(b"        ");
    h[156] = if dir { b'5' } else { b'0' };
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    h[345..345 + prefix.len()].copy_from_slice(prefix.as_bytes());
    let sum: u32 = h.iter().map(|b| u32::from(*b)).sum();
    let s = format!("{sum:06o}\0 ");
    h[148..156].copy_from_slice(s.as_bytes());
    Some(h)
}

struct Writer<W: Write> {
    out: W,
    total: u64,
    entries: usize,
    skipped: Vec<String>,
}

impl<W: Write> Writer<W> {
    fn dir(&mut self, path: &str) -> Result<()> {
        let p = format!("{path}/");
        if let Some(h) = header(&p, 0, 0o755, 0, true) {
            self.out.write_all(&h).map_err(cli_err)?;
            self.entries += 1;
        }
        Ok(())
    }

    fn file(&mut self, path: &str, src: &Path) -> Result<()> {
        let meta = fs::symlink_metadata(src).map_err(cli_err)?;
        if !meta.file_type().is_file() {
            return Ok(());
        }
        let size = meta.len();
        if size > MAX_FILE || self.total + size > MAX_TOTAL || self.entries >= MAX_ENTRIES {
            self.skipped
                .push(format!("{path} (too large for the archive)"));
            return Ok(());
        }
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());
        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            meta.permissions().mode()
        };
        #[cfg(not(unix))]
        let mode = 0o644;
        let Some(h) = header(path, size, mode & 0o755 | 0o600, mtime, false) else {
            self.skipped.push(format!("{path} (name too long)"));
            return Ok(());
        };
        let mut f = fs::File::open(src).map_err(cli_err)?;
        self.out.write_all(&h).map_err(cli_err)?;
        let copied = std::io::copy(&mut (&mut f).take(size), &mut self.out).map_err(cli_err)?;
        if copied != size {
            return Err(CliError(format!("{path} changed while it was read")));
        }
        let pad = (512 - (size % 512) as usize) % 512;
        self.out.write_all(&vec![0u8; pad]).map_err(cli_err)?;
        self.total += size;
        self.entries += 1;
        Ok(())
    }

    fn finish(mut self) -> Result<(u64, usize, Vec<String>)> {
        self.out.write_all(&[0u8; 1024]).map_err(cli_err)?;
        self.out.flush().map_err(cli_err)?;
        Ok((self.total, self.entries, self.skipped))
    }
}

fn walk<W: Write>(
    w: &mut Writer<W>,
    base: &Path,
    rel: &Path,
    with_secrets: bool,
    top: bool,
) -> Result<()> {
    let dir = base.join(rel);
    let mut names: Vec<_> = fs::read_dir(&dir)
        .map_err(cli_err)?
        .filter_map(|e| e.ok())
        .collect();
    names.sort_by_key(|e| e.file_name());
    for e in names {
        let name = e.file_name().to_string_lossy().into_owned();
        if top
            && (name == DB_FILE
                || name.starts_with("neo.db-")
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
            walk(w, base, &rel_child, with_secrets, false)?;
        } else if ty.is_file() {
            w.file(&archive_path, &e.path())?;
        }
        // Links and special files are never archived.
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
    let tmp = tempfile_dir(home)?;
    let snapshot = tmp.join(DB_FILE);
    if home.join(DB_FILE).exists() {
        let store = Store::open(&home.join(DB_FILE)).map_err(cli_err)?;
        store.snapshot_to(&snapshot).await.map_err(cli_err)?;
    }
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target)
        .map_err(cli_err)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&target, fs::Permissions::from_mode(0o600));
    }
    let gz = GzEncoder::new(file, Compression::default());
    let mut w = Writer {
        out: gz,
        total: 0,
        entries: 0,
        skipped: Vec::new(),
    };
    w.dir(ROOT)?;
    if snapshot.exists() {
        w.file(&format!("{ROOT}/{DB_FILE}"), &snapshot)?;
    }
    let r = walk(&mut w, home, Path::new(""), with_secrets, true);
    let result = r.and_then(|()| w.finish());
    let _ = fs::remove_dir_all(&tmp);
    let (total, entries, skipped) = match result {
        Ok(v) => v,
        Err(e) => {
            let _ = fs::remove_file(&target);
            return Err(e);
        }
    };
    put(
        &out,
        &format!(
            "backup: {} ({entries} entries, {} MiB before compression{})\n",
            target.display(),
            total / (1024 * 1024),
            if with_secrets {
                ", WITH secrets: keep it private"
            } else {
                ", without secrets (.env, vault.enc, mcp-tokens, hooks.key): use --with-secrets to include them"
            }
        ),
    );
    for s in skipped {
        put(&out, &format!("backup: skipped {s}\n"));
    }
    Ok(0)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn tempfile_dir(home: &Path) -> Result<PathBuf> {
    let p = home.join(format!(".backup-tmp-{}", std::process::id()));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).map_err(cli_err)?;
    Ok(p)
}

// -------------------------------------------------------------------------------------- restore

fn field_str(b: &[u8]) -> String {
    let end = b.iter().position(|c| *c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

fn field_octal(b: &[u8]) -> Option<u64> {
    let s = field_str(b);
    u64::from_str_radix(s.trim(), 8).ok()
}

/// Un chemin d'archive jugé sûr, sans le dossier racine : relatif, sans `..`, `.` ni antislash.
fn safe_rel(name: &str) -> Option<PathBuf> {
    if name.contains('\\') || name.contains('\0') {
        return None;
    }
    let p = Path::new(name);
    let mut comps = p.components();
    match comps.next() {
        Some(Component::Normal(c)) if c == ROOT || c == OLD_ROOT => {}
        _ => return None,
    }
    let mut out = PathBuf::new();
    for c in comps {
        match c {
            Component::Normal(n) => out.push(n),
            _ => return None,
        }
    }
    Some(out)
}

/// `neo restore FILE [--force]`
pub async fn restore(archive: String, force: bool, out: Sink) -> Result<u8> {
    restore_in(&home_dir()?, archive, force, out).await
}

/// [`restore`] on an explicit data folder.
pub async fn restore_in(home: &Path, archive: String, force: bool, out: Sink) -> Result<u8> {
    let home = home.to_path_buf();
    let occupied = home
        .read_dir()
        .map(|mut d| d.any(|e| e.is_ok_and(|e| !e.file_name().to_string_lossy().starts_with('.'))))
        .unwrap_or(false);
    if occupied && !force {
        return Err(CliError(format!(
            "{} is not empty: restore refuses to mix. Use --force to put what is there aside first",
            home.display()
        )));
    }
    let input = fs::File::open(&archive).map_err(cli_err)?;
    // First pass: judge every entry before writing anything.
    let entries = read_entries(GzDecoder::new(input), |_, _, _| Ok(()))?;
    if !entries
        .iter()
        .any(|e| e == DB_FILE || e == OLD_DB_FILE || e == "config.yaml")
    {
        return Err(CliError(
            "this archive holds neither neo.db nor config.yaml: it is not a neo backup".into(),
        ));
    }
    if occupied {
        let aside = PathBuf::from(format!(
            "{}.avant-restauration-{}",
            home.display(),
            now_ms() / 1000
        ));
        fs::rename(&home, &aside).map_err(cli_err)?;
        put(
            &out,
            &format!(
                "restore: what was in {} is now {}\n",
                home.display(),
                aside.display()
            ),
        );
    }
    fs::create_dir_all(&home).map_err(cli_err)?;
    let input = fs::File::open(&archive).map_err(cli_err)?;
    let base = home.clone();
    let n = read_entries(GzDecoder::new(input), move |rel, dir, data| {
        let dest = base.join(rel);
        if dir {
            fs::create_dir_all(&dest).map_err(cli_err)?;
            return Ok(());
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(cli_err)?;
        }
        fs::write(&dest, data).map_err(cli_err)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&dest, fs::Permissions::from_mode(0o600));
        }
        Ok(())
    })?
    .len();
    put(
        &out,
        &format!("restore: {n} entries written in {}\n", home.display()),
    );
    put(
        &out,
        "restore: check ownership (the service user must own the folder), then restart the services\n",
    );
    Ok(0)
}

/// Reads a tar stream; judges each entry; calls `sink(relative path, is_dir, bytes)`. Returns the
/// relative paths seen.
fn read_entries<R: Read>(
    mut r: R,
    mut sink: impl FnMut(&Path, bool, &[u8]) -> Result<()>,
) -> Result<Vec<String>> {
    let mut seen = Vec::new();
    let mut total = 0u64;
    loop {
        let mut h = [0u8; 512];
        if r.read_exact(&mut h).is_err() {
            break;
        }
        if h.iter().all(|b| *b == 0) {
            break;
        }
        let name = {
            let n = field_str(&h[..100]);
            let p = field_str(&h[345..500]);
            if p.is_empty() {
                n
            } else {
                format!("{p}/{n}")
            }
        };
        let kind = h[156];
        let size = field_octal(&h[124..136]).ok_or_else(|| CliError("a damaged header".into()))?;
        if seen.len() >= MAX_ENTRIES || size > MAX_FILE || total + size > MAX_TOTAL {
            return Err(CliError("the archive is larger than the limits".into()));
        }
        let name_trim = name.trim_end_matches('/');
        let is_dir = kind == b'5';
        if !matches!(kind, b'0' | 0 | b'5') {
            return Err(CliError(format!(
                "entry `{}` is not a regular file or folder (links and special files are refused)",
                name_trim.chars().take(80).collect::<String>()
            )));
        }
        let Some(rel) = safe_rel(name_trim) else {
            return Err(CliError(format!(
                "entry `{}` leaves the backup folder: refused",
                name_trim.chars().take(80).collect::<String>()
            )));
        };
        let mut data = vec![0u8; size as usize];
        r.read_exact(&mut data).map_err(cli_err)?;
        let pad = (512 - (size % 512) as usize) % 512;
        let mut skip = vec![0u8; pad];
        r.read_exact(&mut skip).map_err(cli_err)?;
        total += size;
        if !rel.as_os_str().is_empty() {
            sink(&rel, is_dir, &data)?;
            seen.push(rel.to_string_lossy().into_owned());
        }
    }
    Ok(seen)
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
    fn names_split_for_ustar_and_unsafe_ones_are_refused() {
        assert_eq!(split_name("a/b"), Some((String::new(), "a/b".into())));
        let long = format!("{}/{}", "d".repeat(120), "f".repeat(20));
        let (p, n) = split_name(&long).unwrap();
        assert_eq!((p.len(), n.len()), (120, 20));
        assert!(split_name(&"x".repeat(300)).is_none());
        assert_eq!(
            safe_rel("hermes-backup/skills/a.md"),
            Some(PathBuf::from("skills/a.md"))
        );
        assert_eq!(
            safe_rel("neo-backup/skills/a.md"),
            Some(PathBuf::from("skills/a.md"))
        );
        for bad in [
            "/etc/passwd",
            "neo-backup/../x",
            "other/x",
            "neo-backup/a\\b",
            "../x",
        ] {
            assert!(safe_rel(bad).is_none(), "{bad}");
        }
    }
}
