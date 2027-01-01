//! One scheduled copy: make the archive, encrypt it, send it, take one back from time to time,
//! drop the ones past their retention; and remember what happened, for the screens and the alerts.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Datelike, NaiveDateTime, Utc};
use neo_store::config::{Config, FullBackupSettings};
use serde::{Deserialize, Serialize};

use super::storage::{Object, Storage};
use super::{create, crypto, err, Error, Level, Result, Scratch};

const STATE: &str = "full-backup.json";
const SEND_TMP: &str = ".backup-tmp-send-";
/// After a failure, the next attempt.
const RETRY_MS: i64 = 3_600_000;

/// The last copy that reached the storage.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GoodCopy {
    pub name: String,
    pub at_ms: i64,
    pub size: u64,
    pub encrypted: bool,
    pub with_secrets: bool,
    /// The conversations are in PostgreSQL, not in the copy: restore it at `at_ms`.
    pub postgres: bool,
    /// What the archive left out.
    pub skipped: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub last_good: Option<GoodCopy>,
    pub last_attempt_ms: i64,
    /// Why the last attempt failed.
    pub error: Option<String>,
    /// The last time a copy was taken back and passed the check.
    pub verified_ms: Option<i64>,
    pub copies: u64,
    pub failures: u64,
    /// The administrators were told that the copies are too old.
    pub told: bool,
}

impl State {
    pub fn read(home: &Path) -> State {
        std::fs::read(home.join(STATE))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn write(&self, home: &Path) -> Result<()> {
        let tmp = home.join(format!("{STATE}.tmp"));
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).map_err(err)?).map_err(err)?;
        std::fs::rename(&tmp, home.join(STATE)).map_err(err)
    }

    /// No good copy for three periods.
    pub fn too_old(&self, cfg: &FullBackupSettings, now_ms: i64) -> bool {
        let limit = i64::from(cfg.interval_h) * 3 * 3_600_000;
        match &self.last_good {
            Some(g) => now_ms - g.at_ms > limit,
            None => self.failures > 0,
        }
    }

    pub fn due(&self, cfg: &FullBackupSettings, now_ms: i64) -> bool {
        if self.error.is_some() && now_ms - self.last_attempt_ms < RETRY_MS {
            return false;
        }
        let period = i64::from(cfg.interval_h) * 3_600_000;
        self.last_good
            .as_ref()
            .is_none_or(|g| now_ms - g.at_ms >= period)
    }
}

/// The key of `backup.full.key_env`, which must then be there.
pub fn key(home: &Path, cfg: &FullBackupSettings) -> Result<Option<String>> {
    match &cfg.key_env {
        None => Ok(None),
        Some(name) => neo_store::config::read_secret(home, name)
            .map(Some)
            .ok_or_else(|| Error(format!("{name} (backup.full.key_env) is not set"))),
    }
}

pub fn storage(home: &Path, cfg: &FullBackupSettings) -> Result<Storage> {
    Storage::open(cfg, &|n| neo_store::config::read_secret(home, n))
}

/// Bytes of the files under `dir`.
fn size_of(dir: &Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    rd.flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => size_of(&e.path()),
            Ok(m) if m.is_file() => m.len(),
            _ => 0,
        })
        .sum()
}

#[cfg(unix)]
fn free_bytes(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut s = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `path` ends with a zero and `s` is written whole when the call returns 0.
    let s = unsafe {
        if libc::statvfs(path.as_ptr(), s.as_mut_ptr()) != 0 {
            return None;
        }
        s.assume_init()
    };
    #[allow(clippy::unnecessary_cast)]
    Some((s.f_bavail as u64).saturating_mul(s.f_frsize as u64))
}

#[cfg(not(unix))]
fn free_bytes(_dir: &Path) -> Option<u64> {
    None
}

/// The archive and its encrypted form are both written beside the data first.
fn check_space(home: &Path) -> Result<()> {
    let needed = size_of(home).saturating_mul(2);
    match free_bytes(home) {
        Some(free) if free < needed => Err(Error(format!(
            "not enough room for the copy: about {} MiB needed, {} MiB free",
            needed >> 20,
            free >> 20
        ))),
        _ => Ok(()),
    }
}

/// The name of the copy made at `at`.
fn name_of(at_ms: i64, encrypted: bool) -> String {
    let stamp = DateTime::from_timestamp_millis(at_ms)
        .unwrap_or_default()
        .format("%Y%m%dT%H%M%SZ");
    format!("neo-{stamp}.tar.gz{}", if encrypted { ".enc" } else { "" })
}

fn time_of(name: &str) -> Option<DateTime<Utc>> {
    let stamp = name.strip_prefix("neo-")?.get(..16)?;
    NaiveDateTime::parse_from_str(stamp, "%Y%m%dT%H%M%SZ")
        .ok()
        .map(|t| t.and_utc())
}

/// The period a copy belongs to: its day, its week or its month.
type Period = fn(DateTime<Utc>) -> (i32, u32);

/// The copies past their retention. The newest and `keep` are never among them.
pub fn expired(copies: &[Object], cfg: &FullBackupSettings, keep: Option<&str>) -> Vec<String> {
    let mut newest_first: Vec<&str> = copies.iter().map(|o| o.name.as_str()).collect();
    newest_first.sort_unstable_by(|a, b| b.cmp(a));
    let mut kept: BTreeSet<&str> = newest_first.first().into_iter().copied().collect();
    kept.extend(newest_first.iter().copied().filter(|n| Some(*n) == keep));
    let periods: [(u32, Period); 3] = [
        (cfg.keep_days, |t| (t.year(), t.ordinal())),
        (cfg.keep_weeks, |t| {
            (t.iso_week().year(), t.iso_week().week())
        }),
        (cfg.keep_months, |t| (t.year(), t.month())),
    ];
    for (count, period) in periods {
        let mut seen = BTreeSet::new();
        for name in &newest_first {
            let Some(t) = time_of(name) else { continue };
            if seen.len() < count as usize && seen.insert(period(t)) {
                kept.insert(name);
            }
        }
    }
    newest_first
        .iter()
        .filter(|n| !kept.contains(*n))
        .map(|n| (*n).to_owned())
        .collect()
}

/// Takes `name` back from the storage into `dir` and decrypts it. Returns the archive.
pub async fn fetch(
    storage: &Storage,
    name: &str,
    key: Option<&str>,
    dir: &Path,
) -> Result<PathBuf> {
    let got = dir.join(name);
    storage.get(name, &got).await?;
    open_copy(&got, key, dir).await
}

/// The clear archive of `file`, decrypted into `dir` when it is encrypted.
pub async fn open_copy(file: &Path, key: Option<&str>, dir: &Path) -> Result<PathBuf> {
    let mut head = [0u8; 8];
    {
        use std::io::Read as _;
        let mut f =
            std::fs::File::open(file).map_err(|e| Error(format!("{}: {e}", file.display())))?;
        if f.read_exact(&mut head).is_err() || &head != crypto::MAGIC {
            return Ok(file.to_owned());
        }
    }
    let key = key
        .ok_or_else(|| Error("this copy is encrypted: its key is needed".into()))?
        .to_owned();
    let (from, to) = (file.to_owned(), dir.join("clear.tar.gz"));
    let out = to.clone();
    tokio::task::spawn_blocking(move || {
        let input = std::fs::File::open(&from).map_err(err)?;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let output = options.open(&out).map_err(err)?;
        crypto::decrypt(&key, std::io::BufReader::new(input), output)
    })
    .await
    .map_err(err)??;
    Ok(to)
}

/// The archive of `home` in `dir`, encrypted when there is a key, under the name it will have.
async fn prepare(
    home: &Path,
    key: Option<String>,
    at_ms: i64,
    dir: &Path,
) -> Result<(PathBuf, GoodCopy)> {
    let name = name_of(at_ms, key.is_some());
    let (home, dir) = (home.to_owned(), dir.to_owned());
    let runtime = tokio::runtime::Handle::current();
    // Reading, compressing and encrypting take a while: not on the threads of the conversations.
    tokio::task::spawn_blocking(move || {
        let archive = dir.join("archive.tar.gz");
        let made = runtime.block_on(create(&home, &archive, key.is_some()))?;
        if let Some(p) = made.unsound.first() {
            return Err(Error(format!(
                "the database is damaged ({p}): the copy is not sent, the previous ones stay"
            )));
        }
        let file = dir.join(&name);
        match &key {
            Some(key) => {
                let input = std::fs::File::open(&archive).map_err(err)?;
                let mut options = std::fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.mode(0o600);
                }
                let output = options.open(&file).map_err(err)?;
                crypto::encrypt(key, std::io::BufReader::new(input), output)?;
                std::fs::remove_file(&archive).map_err(err)?;
            }
            None => std::fs::rename(&archive, &file).map_err(err)?,
        }
        let copy = GoodCopy {
            name,
            at_ms,
            size: std::fs::metadata(&file).map_err(err)?.len(),
            encrypted: key.is_some(),
            with_secrets: made.manifest.with_secrets,
            postgres: made.manifest.postgres,
            skipped: made.manifest.skipped,
        };
        Ok((file, copy))
    })
    .await
    .map_err(err)?
}

async fn attempt(home: &Path, cfg: &FullBackupSettings, state: &mut State) -> Result<GoodCopy> {
    let key = key(home, cfg)?;
    let storage = storage(home, cfg)?;
    check_space(home)?;
    let scratch = Scratch::new(home, SEND_TMP)?;
    let at_ms = state.last_attempt_ms;
    let (file, copy) = prepare(home, key.clone(), at_ms, &scratch.0).await?;
    storage.put(&copy.name, &file).await?;
    let found = storage.list().await?;
    if !found
        .iter()
        .any(|o| o.name == copy.name && o.size == copy.size)
    {
        return Err(Error(format!(
            "{} was sent but is not on the storage with its size",
            copy.name
        )));
    }
    let every = u64::from(cfg.verify_every);
    if every > 0 && (state.verified_ms.is_none() || state.copies.is_multiple_of(every)) {
        std::fs::remove_file(&file).map_err(err)?;
        let clear = fetch(&storage, &copy.name, key.as_deref(), &scratch.0).await?;
        let mut worst = None;
        super::check(&clear, &mut |level, text| {
            if level == Level::Fail {
                worst = Some(text.to_owned());
            }
        })
        .await?;
        if let Some(w) = worst {
            return Err(Error(format!("the copy taken back does not pass: {w}")));
        }
        state.verified_ms = Some(at_ms);
    }
    // The new copy is good: only now the old ones go.
    if cfg.delete {
        for name in expired(&found, cfg, Some(&copy.name)) {
            storage.delete(&name).await?;
        }
    }
    Ok(copy)
}

/// One copy now, and its outcome kept in the data folder.
pub async fn run(home: &Path, cfg: &FullBackupSettings) -> Result<GoodCopy> {
    static BUSY: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _one = BUSY
        .try_lock()
        .map_err(|_| Error("a copy is already running".into()))?;
    let mut state = State::read(home);
    state.last_attempt_ms = Utc::now().timestamp_millis();
    state.copies += 1;
    let outcome = attempt(home, cfg, &mut state).await;
    match &outcome {
        Ok(copy) => {
            state.error = None;
            state.told = false;
            state.last_good = Some(copy.clone());
        }
        Err(e) => {
            state.failures += 1;
            state.error = Some(e.0.clone());
        }
    }
    state.write(home)?;
    outcome
}

/// Makes the copies when they are due, and tells the administrators (notification feed) when one
/// fails or when the last good one is too old. Only the active server runs this.
pub async fn watch(
    home: PathBuf,
    cfg: FullBackupSettings,
    store: neo_store::Store,
    stop: tokio_util::sync::CancellationToken,
) {
    // The server is busy when it starts.
    let mut wait = std::time::Duration::from_secs(300);
    loop {
        tokio::select! {
            _ = stop.cancelled() => return,
            _ = tokio::time::sleep(wait) => {}
        }
        wait = std::time::Duration::from_secs(300);
        let before = State::read(&home);
        if before.due(&cfg, Utc::now().timestamp_millis()) {
            if let Err(e) = run(&home, &cfg).await {
                eprintln!("neo-server: full backup failed: {e}");
                // Once for a run of failures.
                if before.error.is_none() {
                    let detail = serde_json::json!({"error": e.0});
                    let _ = store
                        .feed_add("backup.failed", "", "Full backup failed", &detail)
                        .await;
                }
            }
        }
        let mut state = State::read(&home);
        if !state.told && state.too_old(&cfg, Utc::now().timestamp_millis()) {
            let detail = serde_json::json!({
                "last_good_ms": state.last_good.as_ref().map(|g| g.at_ms),
            });
            let _ = store
                .feed_add("backup.stale", "", "No recent full backup", &detail)
                .await;
            state.told = true;
            let _ = state.write(&home);
        }
    }
}

/// The copies on the storage, the newest last.
pub async fn copies(config: &Config, home: &Path) -> Result<Vec<Object>> {
    storage(home, &config.backup.full)?.list().await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(name: &str) -> Object {
        Object {
            name: name.into(),
            size: 1,
        }
    }

    #[test]
    fn the_retention_keeps_days_weeks_months_and_the_last_good_one() {
        let cfg = FullBackupSettings {
            keep_days: 2,
            keep_weeks: 0,
            keep_months: 2,
            ..FullBackupSettings::default()
        };
        let copies: Vec<Object> = [
            "20261101T020000Z",
            "20261215T020000Z",
            "20261230T020000Z",
            "20261231T020000Z",
            "20270101T020000Z",
        ]
        .iter()
        .map(|t| obj(&format!("neo-{t}.tar.gz.enc")))
        .collect();
        let gone = expired(&copies, &cfg, None);
        assert_eq!(
            gone,
            [
                "neo-20261230T020000Z.tar.gz.enc",
                "neo-20261215T020000Z.tar.gz.enc",
                "neo-20261101T020000Z.tar.gz.enc"
            ]
        );
        let none = FullBackupSettings {
            keep_days: 0,
            keep_weeks: 0,
            keep_months: 0,
            ..cfg
        };
        let gone = expired(&copies, &none, Some("neo-20261101T020000Z.tar.gz.enc"));
        assert_eq!(gone.len(), 3, "the newest and the last good one stay");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_copy_goes_to_a_folder_is_taken_back_and_checked() {
        let home = tempfile::tempdir().unwrap();
        let away = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join("config.yaml"), "{}\n").unwrap();
        std::fs::write(
            home.path().join(".env"),
            "BKEY=0123456789abcdef0123456789abcdef\n",
        )
        .unwrap();
        let mut cfg = FullBackupSettings {
            enabled: true,
            to: Some(away.path().display().to_string()),
            key_env: Some("BKEY".into()),
            ..FullBackupSettings::default()
        };
        let copy = run(home.path(), &cfg).await.unwrap();
        assert!(copy.encrypted && copy.with_secrets, "{copy:?}");
        let state = State::read(home.path());
        assert!(state.verified_ms.is_some() && state.error.is_none());
        assert!(!state.due(&cfg, copy.at_ms + 1000));
        assert!(state.due(&cfg, copy.at_ms + 25 * 3_600_000));
        let raw = std::fs::read(away.path().join(&copy.name)).unwrap();
        assert!(raw.starts_with(crypto::MAGIC));

        // A failure is kept, the last good copy stays.
        cfg.key_env = Some("MISSING".into());
        assert!(run(home.path(), &cfg).await.is_err());
        let state = State::read(home.path());
        assert!(state
            .error
            .as_deref()
            .is_some_and(|e| e.contains("MISSING")));
        assert_eq!(state.last_good, Some(copy.clone()));
        assert!(state.too_old(&cfg, copy.at_ms + 73 * 3_600_000));
    }
}
