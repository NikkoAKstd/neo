//! Reprise des installations d'avant le changement de nom (Hermes-rust, jusqu'à 0.61) : le SEUL endroit, avec
//! `deploy/migrate-from-hermes.sh` et `deploy/get.sh`, où l'ancien nom a encore un sens. À supprimer quand plus
//! aucune installation ne vient de là.
//!
//! - [`env`] : une variable `HERMES_X` (ou `HERMES_RUST_X`) vaut pour `NEO_X` quand celle-ci n'est pas posée ;
//! - [`adopt`] : `~/.hermes-rust` devient `~/.neo` (l'ancien chemin reste, en lien), `hermes.db` devient
//!   `neo.db`, et les valeurs de `config.yaml` et des `profile.yaml` qui portaient l'ancien nom suivent.
//!
//! Rien n'est supprimé, rien n'est écrasé, et une base encore ouverte par l'ancien serveur arrête tout : la
//! renommer sous lui perdrait des écritures.

use std::fs;
use std::path::{Path, PathBuf};

use crate::config::{write_atomic_with, ConfigError, CONFIG_FILE};

const OLD_HOME: &str = ".hermes-rust";
const NEW_HOME: &str = ".neo";
const OLD_DB: &str = "hermes.db";
const NEW_DB: &str = "neo.db";
/// Le dossier d'état de hermes-agent (Nous Research) : un autre programme, jamais repris comme le nôtre.
const NOT_OURS: &str = "HERMES_HOME";

/// Les anciens noms d'une variable `NEO_X`, dans l'ordre où on les cherche.
pub fn old_env_names(new: &str) -> Vec<String> {
    match new.strip_prefix("NEO_") {
        Some(rest) => [format!("HERMES_RUST_{rest}"), format!("HERMES_{rest}")]
            .into_iter()
            .filter(|n| n != NOT_OURS)
            .collect(),
        None => Vec::new(),
    }
}

fn new_env_name(old: &str) -> Option<String> {
    if old == NOT_OURS {
        return None;
    }
    let rest = old
        .strip_prefix("HERMES_RUST_")
        .or_else(|| old.strip_prefix("HERMES_"))?;
    (!rest.is_empty()).then(|| format!("NEO_{rest}"))
}

/// Pose `NEO_X` d'après `HERMES_X` pour tout le processus. À appeler en premier dans `main`, avant tout fil
/// d'exécution. Les anciennes variables restent posées (`config.yaml` peut en nommer une).
pub fn env() {
    let old: Vec<(String, std::ffi::OsString)> = std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v)))
        .collect();
    for (k, v) in old {
        if let Some(new) = new_env_name(&k) {
            if std::env::var_os(&new).is_none() {
                std::env::set_var(new, v);
            }
        }
    }
}

fn is_real_dir(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
}

fn home_err(m: String) -> ConfigError {
    ConfigError::Home(m)
}

/// Fait d'un dossier de données d'avant un dossier de neo. `home` est le dossier résolu ; `user_home`
/// (`$HOME`) sert à trouver `~/.hermes-rust` quand `home` est l'emplacement par défaut. Rend ce qui a été
/// fait, une phrase par étape (vide : rien à reprendre). Idempotent.
pub fn adopt(home: &Path, user_home: Option<&Path>) -> Result<Vec<String>, ConfigError> {
    let mut done = Vec::new();
    if let Some(u) = user_home.filter(|u| home == u.join(NEW_HOME)) {
        let old = u.join(OLD_HOME);
        if is_real_dir(&old) && !home.join(CONFIG_FILE).exists() && !home.join(NEW_DB).exists() {
            // La base d'abord : si l'ancien serveur tourne, on s'arrête avant d'avoir rien déplacé.
            adopt_files(&old, &mut done)?;
            // Un `~/.neo` vide ne gêne pas ; un dossier qui contient autre chose n'est jamais mélangé.
            if home.exists() && fs::remove_dir(home).is_err() {
                return Err(home_err(format!(
                    "{} and {} both exist: move the old folder's content yourself, or set NEO_HOME",
                    old.display(),
                    home.display()
                )));
            }
            fs::rename(&old, home)?;
            // `data_dir` a été écrit en toutes lettres au premier lancement.
            let (from, to) = (old.display().to_string(), home.display().to_string());
            adopt_text(
                &home.join(CONFIG_FILE),
                |t| t.replace(&from, &to),
                false,
                &mut Vec::new(),
            )?;
            done.push(format!("{} is now {}", old.display(), home.display()));
            #[cfg(unix)]
            if std::os::unix::fs::symlink(home, &old).is_ok() {
                done.push(format!("{} stays as a link", old.display()));
            }
            return Ok(done);
        }
    }
    adopt_files(home, &mut done)?;
    Ok(done)
}

fn adopt_files(home: &Path, done: &mut Vec<String>) -> Result<(), ConfigError> {
    if !home.is_dir() {
        return Ok(());
    }
    // Un déploiement qui garde ses anciens montages (`/var/lib/hermes-rust`) garde aussi leurs chemins.
    if !home.starts_with("/var/lib/hermes-rust") {
        adopt_text(&home.join(CONFIG_FILE), rename_config, true, done)?;
    }
    if let Ok(rd) = fs::read_dir(home.join("profiles")) {
        for e in rd.flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                adopt_text(&e.path().join("profile.yaml"), rename_profile, false, done)?;
            }
        }
    }
    // `data_dir` peut être ailleurs que le dossier de config. Une config illisible est signalée plus loin, par
    // celui qui la charge.
    let data = crate::config::Config::load(home)
        .map(|c| c.data_dir)
        .unwrap_or_else(|_| home.to_path_buf());
    adopt_db(&data, done)
}

fn adopt_db(dir: &Path, done: &mut Vec<String>) -> Result<(), ConfigError> {
    let (old, new) = (dir.join(OLD_DB), dir.join(NEW_DB));
    if new.exists() || !fs::symlink_metadata(&old).is_ok_and(|m| m.is_file()) {
        return Ok(());
    }
    // Repasser du WAL au journal simple demande d'être seul sur la base, et la rassemble en un seul fichier.
    let alone = (|| -> rusqlite::Result<bool> {
        let c = rusqlite::Connection::open_with_flags(
            &old,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
        )?;
        c.busy_timeout(std::time::Duration::from_secs(2))?;
        let mode: String = c.query_row("PRAGMA journal_mode=DELETE", [], |r| r.get(0))?;
        Ok(mode.eq_ignore_ascii_case("delete"))
    })();
    match alone {
        Ok(true) => {}
        Ok(false) => return Err(busy(&old)),
        Err(rusqlite::Error::SqliteFailure(e, _))
            if matches!(
                e.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            ) =>
        {
            return Err(busy(&old))
        }
        Err(e) => return Err(home_err(format!("cannot read {}: {e}", old.display()))),
    }
    fs::rename(&old, &new)?;
    done.push(format!("{} is now {}", old.display(), new.display()));
    Ok(())
}

fn busy(db: &Path) -> ConfigError {
    home_err(format!(
        "{} is still used by an old hermes process: stop it, then start again",
        db.display()
    ))
}

fn adopt_text(
    path: &Path,
    f: impl Fn(&str) -> String,
    backup: bool,
    done: &mut Vec<String>,
) -> Result<(), ConfigError> {
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
        return Ok(());
    }
    let Ok(text) = fs::read_to_string(path) else {
        return Ok(());
    };
    let new = f(&text);
    if new == text {
        return Ok(());
    }
    if backup {
        let bak = PathBuf::from(format!("{}.hermes.bak", path.display()));
        if !bak.exists() {
            fs::copy(path, &bak)?;
        }
    }
    write_atomic_with(path, new.as_bytes(), || Ok(()))?;
    done.push(format!("{} follows the new name", path.display()));
    Ok(())
}

/// Les valeurs de `config.yaml` qui portaient l'ancien nom. Les NOMS de variables (`api_key_env:
/// HERMES_LLM_KEY`) restent : ils désignent une ligne du `.env`, qui n'est pas touché.
fn rename_config(text: &str) -> String {
    const PATHS: [(&str, &str); 6] = [
        ("/run/hermes-", "/run/neo-"),
        ("/var/lib/hermes-", "/var/lib/neo-"),
        // Le volume de Docker Sandboxes (la clé du coffre, par exemple).
        ("/var/lib/hermes/", "/var/lib/neo/"),
        ("/etc/hermes-rust/", "/etc/neo/"),
        ("/usr/local/share/hermes-rust/", "/usr/local/share/neo/"),
        ("NikkoAKstd/hermes-rust", "NikkoAKstd/neo"),
    ];
    let mut t = text
        .replace("/run/hermes-rust/", "/run/neo/")
        .replace("/var/lib/hermes-rust", "/var/lib/neo");
    for (a, b) in PATHS {
        t = t.replace(a, b);
    }
    // Les défauts écrits par le premier lancement, seulement quand la valeur est restée celle d'origine.
    const DEFAULTS: [(&str, &str, &str); 2] = [
        ("branch_prefix", "hermes/", "neo/"),
        ("service_name", "hermes-rust", "neo"),
    ];
    let keep_nl = t.ends_with('\n');
    let mut out: Vec<String> = t
        .lines()
        .map(|l| {
            for (key, old, new) in DEFAULTS {
                if let Some((k, v)) = l.split_once(':') {
                    if k.trim() == key && v.trim().trim_matches(['"', '\'']) == old {
                        return format!("{k}: {new}");
                    }
                }
            }
            l.to_owned()
        })
        .collect();
    if keep_nl {
        out.push(String::new());
    }
    out.join("\n")
}

fn rename_profile(text: &str) -> String {
    text.replace("hermes-bots:", "neo-bots:")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db(path: &Path) -> rusqlite::Connection {
        let c = rusqlite::Connection::open(path).unwrap();
        c.pragma_update(None, "journal_mode", "WAL").unwrap();
        c.execute_batch("CREATE TABLE IF NOT EXISTS t (x); INSERT INTO t VALUES (7);")
            .unwrap();
        c
    }

    #[test]
    fn env_names_map_both_old_prefixes_but_never_the_upstream_home() {
        assert_eq!(
            new_env_name("HERMES_RUST_HOME").as_deref(),
            Some("NEO_HOME")
        );
        assert_eq!(
            new_env_name("HERMES_VAULT_KEY").as_deref(),
            Some("NEO_VAULT_KEY")
        );
        assert_eq!(new_env_name("HERMES_HOME"), None);
        assert_eq!(new_env_name("HERMES_"), None);
        assert_eq!(new_env_name("PATH"), None);
        assert_eq!(old_env_names("NEO_HOME"), ["HERMES_RUST_HOME"]);
        assert_eq!(
            old_env_names("NEO_LLM_KEY"),
            ["HERMES_RUST_LLM_KEY", "HERMES_LLM_KEY"]
        );
        assert!(old_env_names("OPENROUTER_API_KEY").is_empty());
    }

    #[test]
    fn the_default_home_moves_with_its_data_and_leaves_a_link() {
        let u = tempfile::tempdir().unwrap();
        let old = u.path().join(OLD_HOME);
        fs::create_dir_all(old.join("profiles/bob")).unwrap();
        fs::write(
            old.join(CONFIG_FILE),
            format!(
                "data_dir: {}\ncode:\n  branch_prefix: hermes/\ntools:\n  socket: /run/hermes-rust/tools.sock\n",
                old.display()
            ),
        )
        .unwrap();
        fs::write(
            old.join("profiles/bob/profile.yaml"),
            "ui_meta:\n  hermes-bots:\n    title: B\n",
        )
        .unwrap();
        fs::write(old.join(".env"), "HERMES_LLM_KEY=k\n").unwrap();
        drop(db(&old.join(OLD_DB)));
        let home = u.path().join(NEW_HOME);
        fs::create_dir(&home).unwrap(); // an empty one does not get in the way

        let done = adopt(&home, Some(u.path())).unwrap();
        assert!(!done.is_empty());
        let cfg = fs::read_to_string(home.join(CONFIG_FILE)).unwrap();
        assert!(cfg.contains("branch_prefix: neo/"), "{cfg}");
        assert!(cfg.contains("/run/neo/tools.sock"), "{cfg}");
        assert!(
            cfg.contains(&format!("data_dir: {}\n", home.display())),
            "{cfg}"
        );
        assert!(home.join("config.yaml.hermes.bak").exists());
        assert!(fs::read_to_string(home.join("profiles/bob/profile.yaml"))
            .unwrap()
            .contains("neo-bots:"));
        assert_eq!(
            crate::config::read_env_secret(&home, "NEO_LLM_KEY").as_deref(),
            Some("k")
        );
        let c = rusqlite::Connection::open(home.join(NEW_DB)).unwrap();
        assert_eq!(
            c.query_row("SELECT x FROM t", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            7
        );
        assert!(!home.join(OLD_DB).exists());
        #[cfg(unix)]
        assert_eq!(fs::read_link(&old).unwrap(), home);
        // Idempotent.
        assert!(adopt(&home, Some(u.path())).unwrap().is_empty());
    }

    #[test]
    fn a_database_still_in_use_stops_everything() {
        let u = tempfile::tempdir().unwrap();
        let old = u.path().join(OLD_HOME);
        fs::create_dir_all(&old).unwrap();
        let running = db(&old.join(OLD_DB));
        let e = adopt(&u.path().join(NEW_HOME), Some(u.path())).unwrap_err();
        assert!(e.to_string().contains("still used"), "{e}");
        assert!(is_real_dir(&old) && old.join(OLD_DB).exists());
        drop(running);
        adopt(&u.path().join(NEW_HOME), Some(u.path())).unwrap();
    }

    #[test]
    fn two_populated_folders_are_never_mixed() {
        let u = tempfile::tempdir().unwrap();
        fs::create_dir_all(u.path().join(OLD_HOME)).unwrap();
        fs::create_dir_all(u.path().join(NEW_HOME).join("x")).unwrap();
        assert!(adopt(&u.path().join(NEW_HOME), Some(u.path())).is_err());
        // An installation already under the new name is left alone.
        fs::write(u.path().join(NEW_HOME).join(CONFIG_FILE), "{}\n").unwrap();
        assert!(adopt(&u.path().join(NEW_HOME), Some(u.path()))
            .unwrap()
            .is_empty());
        assert!(is_real_dir(&u.path().join(OLD_HOME)));
    }

    #[test]
    fn an_explicit_folder_is_adopted_in_place() {
        let d = tempfile::tempdir().unwrap();
        drop(db(&d.path().join(OLD_DB)));
        adopt(d.path(), None).unwrap();
        assert!(d.path().join(NEW_DB).exists());
        assert!(adopt(d.path(), None).unwrap().is_empty());
    }

    #[test]
    fn a_chosen_value_is_not_rewritten() {
        let t = "code:\n  branch_prefix: bots/\nllm:\n  api_key_env: HERMES_LLM_KEY\n";
        assert_eq!(rename_config(t), t);
        assert_eq!(
            rename_config("s: /run/hermes-tools/{profile}.sock\nd: /var/lib/hermes-rust"),
            "s: /run/neo-tools/{profile}.sock\nd: /var/lib/neo"
        );
    }
}
