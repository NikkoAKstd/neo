//! Mises à jour : vérification périodique de la dernière release GitHub (`update.check`), notification dans le
//! journal (`update.available`), installation quand le serveur est inactif (`update.auto_install`).
//!
//! * La vérification est une requête GET vers `api.github.com` (politique SSRF de `web_fetch`, hôte déclaré seul).
//! * L'installation lance le script embarqué de `neo update` (celui avec lequel cette version a été construite :
//!   somme de contrôle de la release, puis `SHA256SUMS`), puis demande un redémarrage propre. Elle n'a lieu que si
//!   aucun tour ne tourne, aucun client n'est connecté et que cela dure depuis `idle_min` minutes.
//! * Sans droits root (le service livré), l'installation est faite par `neo-update@.service`, s'il est activé
//!   (`install.sh --ui-update`) : ce serveur le déclenche, sans rien lui transmettre ([`RootUpdate`]).
//! * Là où ce serveur ne peut pas s'installer du tout (image Docker, sandbox, service sans droits root ni ce
//!   relais), rien n'est tenté : [`manual`] dit comment mettre à jour, et l'interface l'affiche au lieu du bouton.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use neo_store::config::parse_window;
use neo_store::config::UpdateSettings;
use neo_tools::daemon::web::fetch::{fetch_with, Policy, SystemResolver};
use neo_tools::wire::Limits;
use serde::Serialize;

use crate::app::AppState;

/// Le script d'installation de cette version (le même que `neo update`).
const GET_SCRIPT: &str = include_str!("../../../deploy/get.sh");

pub const CURRENT: &str = crate::VERSION;

/// Posé par les images Docker (Dockerfile, deploy/docker-sandbox) ; lu aussi par deploy/get.sh.
const INSTALL_KIND_FILE: &str = "/usr/local/share/neo/install-kind";

/// `NEO_INSTALL_KIND` (deploy/compose/compose.yaml : même image, autre installation), sinon le repère de l'image.
pub(crate) fn install_kind() -> Option<String> {
    std::env::var("NEO_INSTALL_KIND")
        .ok()
        .filter(|k| !k.is_empty())
        .or_else(|| std::fs::read_to_string(INSTALL_KIND_FILE).ok())
}

/// Pourquoi ce serveur ne peut pas installer une mise à jour lui-même.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Manual {
    Docker,
    DockerCompose,
    DockerSandbox,
    Homebrew,
    NoRoot,
}

impl Manual {
    /// Comment mettre à jour à la place.
    pub fn how(self) -> &'static str {
        match self {
            Self::Docker => {
                "this server runs from a Docker image: update the image and recreate the container"
            }
            Self::DockerCompose => {
                "this server was installed with docker compose: run `docker compose pull && docker compose up -d` \
                 in its folder (docs/installation/docker-compose.md)"
            }
            Self::DockerSandbox => {
                "this server runs in a Docker sandbox: recreate it on the host from the latest published kit \
                 (docs/installation/docker-sandboxes.md)"
            }
            Self::Homebrew => "neo was installed with Homebrew: run `brew upgrade neo`",
            Self::NoRoot => {
                "the server has no root access: run `neo update` from a terminal on its machine \
                 (`neo update -- --ui-update` to allow it from here)"
            }
        }
    }
}

/// `kind` : le contenu du fichier repère ; `exe` : le binaire, liens résolus ; `proc_status` : `/proc/self/status`, vide hors Linux ; `sudo` : `sudo` sans
/// mot de passe répond-il ?
fn manual_of(
    kind: Option<&str>,
    exe: &str,
    proc_status: &str,
    sudo: impl FnOnce() -> bool,
) -> Option<Manual> {
    match kind.map(str::trim) {
        Some("docker") => return Some(Manual::Docker),
        Some("docker-compose") => return Some(Manual::DockerCompose),
        Some("docker-sandbox") => return Some(Manual::DockerSandbox),
        _ => {}
    }
    // Homebrew range chaque formule sous `Cellar/<nom>/<version>/`.
    if exe.contains("/Cellar/neo/") {
        return Some(Manual::Homebrew);
    }
    let field = |name: &str| {
        proc_status
            .lines()
            .find_map(|l| l.strip_prefix(name))
            .and_then(|v| v.split_whitespace().next())
    };
    // Sous Linux, l'installation passe par install.sh : root, ou `sudo` que `NoNewPrivileges` n'interdit pas.
    match field("Uid:") {
        None | Some("0") => None,
        Some(_) if field("NoNewPrivs:") == Some("1") || !sudo() => Some(Manual::NoRoot),
        Some(_) => None,
    }
}

/// Ce qui empêche l'installation depuis ce serveur. `repo` : le dépôt suivi (`update.repo`).
pub fn manual(repo: &str) -> Option<Manual> {
    own_limit().filter(|m| *m != Manual::NoRoot || !RootUpdate::here().ready(repo))
}

/// Ce que ce processus ne peut pas faire lui-même, décidé une fois.
fn own_limit() -> Option<Manual> {
    static MANUAL: OnceLock<Option<Manual>> = OnceLock::new();
    *MANUAL.get_or_init(|| {
        let kind = install_kind();
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        let exe = std::env::current_exe()
            .and_then(std::fs::canonicalize)
            .unwrap_or_default();
        manual_of(kind.as_deref(), &exe.to_string_lossy(), &status, || {
            std::process::Command::new("sudo")
                .args(["-n", "true"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        })
    })
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct UpdateStatus {
    pub current: String,
    pub latest: Option<String>,
    pub available: bool,
    pub checked_at: Option<i64>,
    pub error: Option<String>,
    /// Version déjà annoncée dans le journal (une notification par version).
    #[serde(skip)]
    pub announced: Option<String>,
}

#[derive(Default)]
pub struct Updater {
    status: Mutex<UpdateStatus>,
}

/// `0.21.17` ou `v0.21.17` → `(0, 21, 17)`.
pub fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let mut it = v.trim().trim_start_matches('v').split('.');
    let n = |s: Option<&str>| s?.split(['-', '+']).next()?.parse::<u64>().ok();
    Some((n(it.next())?, n(it.next())?, n(it.next())?))
}

/// `1.14.0-rc.2` → `2` ; une version stable passe après toutes ses préversions.
fn rc_rank(v: &str) -> u64 {
    match v.split_once("-rc.") {
        Some((_, n)) => n.trim().parse().unwrap_or(0),
        None => u64::MAX,
    }
}

/// La version la plus récente est-elle plus neuve que `current` ?
pub fn is_newer(latest: &str, current: &str) -> bool {
    match (parse_version(latest), parse_version(current)) {
        (Some(l), Some(c)) => (l, rc_rank(latest)) > (c, rc_rank(current)),
        _ => false,
    }
}

/// `tag_name` de la réponse de `releases/latest`.
pub fn tag_of(json: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let t = v.get("tag_name")?.as_str()?;
    parse_version(t)?;
    Some(t.to_owned())
}

impl Updater {
    pub fn status(&self) -> UpdateStatus {
        let mut s = self.status.lock().unwrap().clone();
        s.current = CURRENT.to_owned();
        s
    }

    /// Interroge GitHub ; renvoie la version à annoncer si elle est nouvelle et pas encore annoncée.
    pub async fn check(&self, cfg: &UpdateSettings) -> Result<Option<String>, String> {
        let policy = Policy::strict_for_hosts(vec!["api.github.com".to_owned()]);
        let limits = Limits {
            timeout_s: 15,
            max_output: 64 * 1024,
        };
        let latest = |repo: &str| format!("https://api.github.com/repos/{repo}/releases/latest");
        let mut r = fetch_with(&latest(&cfg.repo), &limits, &policy, &SystemResolver).await;
        // Le dépôt peut encore porter son ancien nom (même repli que deploy/get.sh).
        if cfg.repo == "NikkoAKstd/neo" && !matches!(&r, Ok(o) if tag_of(&o.content).is_some()) {
            let old = latest("NikkoAKstd/hermes-rust");
            r = fetch_with(&old, &limits, &policy, &SystemResolver).await;
        }
        let now = crate::clock::now_secs_f64() as i64;
        let mut st = self.status.lock().unwrap();
        st.checked_at = Some(now);
        let tag = match r.map(|o| tag_of(&o.content)) {
            Ok(Some(t)) => t,
            Ok(None) => {
                st.error = Some("the answer of GitHub has no usable release".into());
                return Err(st.error.clone().unwrap());
            }
            Err(e) => {
                st.error = Some(format!("GitHub cannot be reached ({e})"));
                return Err(st.error.clone().unwrap());
            }
        };
        st.error = None;
        st.available = is_newer(&tag, CURRENT);
        st.latest = Some(tag.clone());
        if st.available && st.announced.as_deref() != Some(tag.as_str()) {
            st.announced = Some(tag.clone());
            return Ok(Some(tag));
        }
        Ok(None)
    }
}

/// Où en est la dernière mise à jour faite par le service root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RootRun {
    Running,
    Done,
    Failed(String),
}

/// `neo-update.socket` : s'y connecter lance `neo update` en root. Rien n'est envoyé ni reçu ; le résultat est dans un
/// fichier (deploy/neo-update.sh), car ce serveur est redémarré au milieu.
pub struct RootUpdate {
    dir: PathBuf,
}

/// Au-delà, une mise à jour « en cours » a été tuée (`RuntimeMaxSec` de l'unité, 30 min).
const ROOT_RUN_MAX: Duration = Duration::from_secs(35 * 60);

impl RootUpdate {
    pub fn here() -> RootUpdate {
        RootUpdate::at("/run/neo-update")
    }

    pub fn at(dir: impl AsRef<Path>) -> RootUpdate {
        RootUpdate {
            dir: dir.as_ref().to_owned(),
        }
    }

    /// Le service root n'installe que depuis le dépôt officiel : un autre `update.repo` reste à faire à la main.
    fn ready(&self, repo: &str) -> bool {
        repo == UpdateSettings::default().repo && self.dir.join("update.sock").exists()
    }

    fn read(&self) -> Option<(SystemTime, RootRun)> {
        let path = self.dir.join("result");
        let at = std::fs::metadata(&path).and_then(|m| m.modified()).ok()?;
        let text = std::fs::read_to_string(&path).ok()?;
        let (state, why) = text.split_once('\n').unwrap_or((&text, ""));
        let failed = |why: &str| {
            let why: String = why.trim().chars().take(300).collect();
            RootRun::Failed(match why.is_empty() {
                true => "see `journalctl -u 'neo-update@*'`".to_owned(),
                false => why,
            })
        };
        let run = match state.trim() {
            "running" if at.elapsed().is_ok_and(|d| d > ROOT_RUN_MAX) => failed(""),
            "running" => RootRun::Running,
            "0" => RootRun::Done,
            _ => failed(why),
        };
        Some((at, run))
    }

    pub fn state(&self) -> Option<RootRun> {
        self.read().map(|(_, run)| run)
    }

    /// Lance la mise à jour ; rend la main dès qu'elle a commencé.
    pub async fn start(&self) -> Result<(), String> {
        let before = self.read();
        if matches!(before, Some((_, RootRun::Running))) {
            return Ok(());
        }
        let _signal = tokio::net::UnixStream::connect(self.dir.join("update.sock"))
            .await
            .map_err(|_| "the update service cannot be reached (neo-update.socket)".to_owned())?;
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if self.read() != before {
                return Ok(());
            }
        }
        Err("the update service did not start: see `journalctl -u 'neo-update@*'`".into())
    }

    /// Attend la fin de la mise à jour en cours.
    pub async fn wait(&self) -> Result<(), String> {
        loop {
            match self.state() {
                Some(RootRun::Running) => tokio::time::sleep(Duration::from_secs(2)).await,
                Some(RootRun::Failed(why)) => return Err(why),
                Some(RootRun::Done) | None => return Ok(()),
            }
        }
    }
}

/// Ce qu'il reste à faire après [`install`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Installed {
    /// Les fichiers sont en place : ce serveur doit redémarrer.
    Restart,
    /// Le service root travaille, et redémarrera ce serveur lui-même.
    ByRoot,
}

/// Installe la dernière release : avec le script embarqué, ou par le service root s'il est activé.
pub async fn install(repo: &str) -> Result<Installed, String> {
    if let Some(m) = manual(repo) {
        return Err(m.how().into());
    }
    if own_limit() == Some(Manual::NoRoot) {
        return RootUpdate::here().start().await.map(|()| Installed::ByRoot);
    }
    let dir = std::env::temp_dir().join(format!("neo-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .map_err(|_| "cannot create a temporary folder".to_owned())?;
    }
    let path = dir.join("get.sh");
    let wrote = std::fs::write(&path, GET_SCRIPT);
    let out = match wrote {
        Ok(()) => {
            tokio::time::timeout(
                Duration::from_secs(15 * 60),
                tokio::process::Command::new("bash")
                    .arg(&path)
                    .env("NEO_CURRENT_VERSION", CURRENT)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .kill_on_drop(true)
                    .output(),
            )
            .await
        }
        Err(_) => {
            let _ = std::fs::remove_dir_all(&dir);
            return Err("cannot write the update script".into());
        }
    };
    let _ = std::fs::remove_dir_all(&dir);
    match out {
        Ok(Ok(o)) if o.status.success() => Ok(Installed::Restart),
        Ok(Ok(o)) => {
            let tail: String = String::from_utf8_lossy(&o.stderr)
                .lines()
                .last()
                .unwrap_or("")
                .chars()
                .take(200)
                .collect();
            Err(format!("the installer failed: {tail}"))
        }
        Ok(Err(_)) => Err("bash cannot be run".into()),
        Err(_) => Err("the installer timed out".into()),
    }
}

/// Whether `now` is in the hour that follows the start of the window (UTC).
fn in_window((day, start): (Option<u8>, u16), now: chrono::DateTime<chrono::Utc>) -> bool {
    use chrono::{Datelike as _, Timelike as _};
    let minute = (now.hour() * 60 + now.minute()) as u16;
    // Past midnight the window still belongs to the day it started on.
    let since = (minute + 1440 - start) % 1440;
    let weekday = now.weekday().num_days_from_monday() as u8;
    let started_on = if minute < start {
        (weekday + 6) % 7
    } else {
        weekday
    };
    since < 60 && day.is_none_or(|d| d == started_on)
}

/// Aucun tour en cours, aucun client connecté.
pub fn idle(app: &AppState) -> bool {
    app.sessions.registry.running_count() == 0 && app.connections.count() == 0
}

/// `update.failed` dans le journal et les webhooks.
async fn report_failure(app: &AppState, message: &str) {
    let data = serde_json::json!({"status": "failed", "message": message});
    let _ = app
        .store
        .feed_add("update.failed", "failed", "Automatic update failed", &data)
        .await;
    app.sessions.notify_webhook("update.failed", data, None);
}

/// `update.installed` dans le journal.
async fn report_installed(app: &AppState, restart: bool) {
    let title = if restart {
        "Update installed, restarting"
    } else {
        "Update installed"
    };
    let data = serde_json::json!({"restart": restart});
    let _ = app
        .store
        .feed_add("update.installed", "ok", title, &data)
        .await;
}

/// La boucle : vérifie toutes les `check_interval_h` heures, annonce une nouvelle version, installe si inactif.
pub fn spawn(app: AppState) {
    let cfg = app.config.update.clone();
    // Démarré par le service root, au milieu de sa mise à jour : il reste à dire comment elle finit.
    if RootUpdate::here().state() == Some(RootRun::Running) {
        let app = app.clone();
        tokio::spawn(async move {
            match RootUpdate::here().wait().await {
                Ok(()) => report_installed(&app, false).await,
                Err(m) => report_failure(&app, &m).await,
            }
        });
    }
    if !cfg.check {
        return;
    }
    tokio::spawn(async move {
        let stop = app.shutdown.clone();
        let mut wait = Duration::from_secs(600);
        let mut idle_since: Option<std::time::Instant> = None;
        loop {
            tokio::select! {
                _ = stop.cancelled() => return,
                _ = tokio::time::sleep(wait) => {}
            }
            if let Ok(Some(tag)) = app.updater.check(&cfg).await {
                let data =
                    serde_json::json!({"version": tag, "current": CURRENT, "status": "available"});
                let _ = app
                    .store
                    .feed_add(
                        "update.available",
                        "available",
                        &format!("New version: {tag}"),
                        &data,
                    )
                    .await;
                app.sessions.notify_webhook("update.available", data, None);
                // Installation automatique demandée mais impossible ici : dit une fois par version.
                if let Some(m) = manual(&cfg.repo).filter(|_| cfg.auto_install) {
                    report_failure(&app, m.how()).await;
                }
            }
            if cfg.auto_install && manual(&cfg.repo).is_none() && app.updater.status().available {
                // The maintenance window when one is set, else a quiet moment: poll every minute.
                let window = cfg.window.as_deref().and_then(parse_window);
                loop {
                    tokio::select! {
                        _ = stop.cancelled() => return,
                        _ = tokio::time::sleep(Duration::from_secs(60)) => {}
                    }
                    if let Some(w) = window {
                        if in_window(w, chrono::Utc::now()) {
                            break;
                        }
                    } else if idle(&app) {
                        let since = *idle_since.get_or_insert_with(std::time::Instant::now);
                        if since.elapsed() >= Duration::from_secs(u64::from(cfg.idle_min) * 60) {
                            break;
                        }
                    } else {
                        idle_since = None;
                    }
                }
                // In a window people may be at work: the answers in progress finish first.
                let maintenance = app.sessions.maintenance.get().cloned();
                if let Some(m) = maintenance.as_ref().filter(|_| window.is_some()) {
                    let wait = app.models.config().server.restart_wait_s;
                    m.start(Duration::from_secs(u64::from(wait)));
                    if !m.wait(&app.sessions.registry).await {
                        continue;
                    }
                }
                let resume = || {
                    if let Some(m) = &maintenance {
                        let held = m.cancel();
                        app.sessions.replay_held(held);
                    }
                };
                match install(&cfg.repo).await {
                    Ok(Installed::Restart) => {
                        report_installed(&app, true).await;
                        crate::app::request_restart(&app.shutdown);
                        return;
                    }
                    // Réussie, elle redémarre ce serveur : la suite n'est vue qu'en cas d'échec.
                    Ok(Installed::ByRoot) => {
                        if let Err(m) = RootUpdate::here().wait().await {
                            report_failure(&app, &m).await;
                        }
                        resume();
                        idle_since = None;
                    }
                    Err(m) => {
                        report_failure(&app, &m).await;
                        resume();
                        idle_since = None;
                    }
                }
            }
            wait = Duration::from_secs(u64::from(cfg.check_interval_h) * 3600);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_lasts_an_hour_from_its_start() {
        let at = |s: &str| s.parse::<chrono::DateTime<chrono::Utc>>().unwrap();
        // 2027-01-03 is a Sunday.
        let sunday = parse_window("sun 23:30").unwrap();
        assert!(in_window(sunday, at("2027-01-03T23:30:00Z")));
        assert!(in_window(sunday, at("2027-01-04T00:15:00Z")));
        assert!(!in_window(sunday, at("2027-01-04T00:30:00Z")));
        assert!(!in_window(sunday, at("2027-01-02T23:40:00Z")));
        assert!(in_window(
            parse_window("03:00").unwrap(),
            at("2027-01-06T03:59:00Z")
        ));
        assert_eq!(parse_window("3:00"), None);
        assert_eq!(parse_window("someday 03:00"), None);
    }

    #[test]
    fn versions_compare_numerically() {
        assert!(is_newer("v0.21.17", "0.21.16"));
        assert!(is_newer("v0.22.0", "0.21.99"));
        assert!(!is_newer("v0.21.16", "0.21.16"));
        assert!(!is_newer("v0.9.0", "0.21.0"));
        assert!(!is_newer("nightly", "0.21.0"));
    }

    #[test]
    fn a_release_candidate_comes_before_its_stable_version() {
        assert!(is_newer("v1.14.0", "1.14.0-rc.3"));
        assert!(is_newer("v1.14.0-rc.10", "1.14.0-rc.9"));
        assert!(!is_newer("v1.13.0", "1.14.0-rc.1"));
        assert!(!is_newer("v1.14.0-rc.1", "1.14.0"));
        assert!(!is_newer("v1.14.0-rc.1", "1.14.0-rc.1"));
    }

    /// Compilé depuis une branche : la version stable dont il part ne lui est pas proposée, la suivante si.
    #[test]
    fn a_development_build_is_offered_the_next_stable_version_only() {
        assert!(!is_newer("v1.18.0", "1.18.0-dev+4c56139"));
        assert!(!is_newer("v1.17.2", "1.18.0-dev+4c56139"));
        assert!(is_newer("v1.18.1", "1.18.0-dev+4c56139"));
        assert!(is_newer("v1.19.0", "1.18.0-dev"));
        assert!(parse_version(CURRENT).is_some());
    }

    #[test]
    fn a_server_that_cannot_install_says_why() {
        let user = "Uid:\t999\t999\t999\t999\nNoNewPrivs:\t0\n";
        let jailed = "Uid:\t999\t999\t999\t999\nNoNewPrivs:\t1\n";
        let root = "Uid:\t0\t0\t0\t0\nNoNewPrivs:\t1\n";
        assert_eq!(
            manual_of(Some("docker\n"), "", root, || true),
            Some(Manual::Docker)
        );
        assert_eq!(
            manual_of(Some("docker-compose"), "", jailed, || true),
            Some(Manual::DockerCompose)
        );
        assert_eq!(
            manual_of(Some("docker-sandbox\n"), "", jailed, || true),
            Some(Manual::DockerSandbox)
        );
        assert_eq!(manual_of(None, "", root, || false), None);
        assert_eq!(manual_of(None, "", user, || true), None);
        assert_eq!(manual_of(None, "", user, || false), Some(Manual::NoRoot));
        assert_eq!(manual_of(None, "", jailed, || true), Some(Manual::NoRoot));
        assert_eq!(
            manual_of(
                None,
                "/opt/homebrew/Cellar/neo/1.2.0/libexec/neo-server",
                "",
                || false
            ),
            Some(Manual::Homebrew)
        );
        // macOS : pas de /proc, l'installation va dans ~/.local.
        assert_eq!(manual_of(None, "", "", || false), None);
    }

    /// Un faux service root : à la connexion, il écrit ce que deploy/neo-update.sh écrirait.
    fn fake_service(dir: &Path, results: &'static [&'static str]) {
        let l = tokio::net::UnixListener::bind(dir.join("update.sock")).unwrap();
        let dir = dir.to_owned();
        tokio::spawn(async move {
            let _peer = l.accept().await.unwrap();
            for r in results {
                std::fs::write(dir.join("result.new"), r).unwrap();
                std::fs::rename(dir.join("result.new"), dir.join("result")).unwrap();
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        });
    }

    #[tokio::test]
    async fn the_root_service_is_started_and_its_failure_is_told() {
        let t = tempfile::tempdir().unwrap();
        let root = RootUpdate::at(t.path());
        assert!(!root.ready("NikkoAKstd/neo"));
        assert!(root.start().await.is_err());
        fake_service(t.path(), &["running\n", "1\nplus de place\n"]);
        assert!(root.ready("NikkoAKstd/neo"));
        // Un autre dépôt n'est pas celui que le service installe.
        assert!(!root.ready("someone/fork"));
        root.start().await.unwrap();
        assert_eq!(root.state(), Some(RootRun::Running));
        // Déjà en cours : pas de seconde demande.
        root.start().await.unwrap();
        assert_eq!(root.wait().await, Err("plus de place".into()));
    }

    #[test]
    fn a_root_run_that_never_ended_is_a_failure() {
        let t = tempfile::tempdir().unwrap();
        let root = RootUpdate::at(t.path());
        assert_eq!(root.state(), None);
        let path = t.path().join("result");
        std::fs::write(&path, "0\n\n").unwrap();
        assert_eq!(root.state(), Some(RootRun::Done));
        std::fs::write(&path, "running\n").unwrap();
        let old = SystemTime::now() - ROOT_RUN_MAX - Duration::from_secs(60);
        let f = std::fs::File::options().write(true).open(&path).unwrap();
        f.set_modified(old).unwrap();
        assert!(matches!(root.state(), Some(RootRun::Failed(_))));
    }

    #[test]
    fn the_tag_is_read_from_the_release_json() {
        assert_eq!(
            tag_of(r#"{"tag_name":"v0.21.17","x":1}"#).as_deref(),
            Some("v0.21.17")
        );
        assert_eq!(tag_of(r#"{"tag_name":"latest"}"#), None);
        assert_eq!(tag_of("not json"), None);
    }
}
