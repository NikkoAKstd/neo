//! Mises à jour : vérification périodique de la dernière release GitHub (`update.check`), notification dans le
//! journal (`update.available`), installation quand le serveur est inactif (`update.auto_install`).
//!
//! * La vérification est une requête GET vers `api.github.com` (politique SSRF de `web_fetch`, hôte déclaré seul).
//! * L'installation lance le script embarqué de `neo update` (celui avec lequel cette version a été construite :
//!   somme de contrôle de la release, puis `SHA256SUMS`), puis demande un redémarrage propre. Elle n'a lieu que si
//!   aucun tour ne tourne, aucun client n'est connecté et que cela dure depuis `idle_min` minutes.
//! * Là où ce serveur ne peut pas s'installer lui-même (image Docker, sandbox, service sans droits root), rien n'est
//!   tenté : [`manual`] dit comment mettre à jour, et l'interface l'affiche au lieu du bouton.

use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use neo_store::config::UpdateSettings;
use neo_tools::daemon::web::fetch::{fetch_with, Policy, SystemResolver};
use neo_tools::wire::Limits;
use serde::Serialize;

use crate::app::AppState;

/// Le script d'installation de cette version (le même que `neo update`).
const GET_SCRIPT: &str = include_str!("../../../deploy/get.sh");

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// Posé par les images Docker (Dockerfile, deploy/docker-sandbox) ; lu aussi par deploy/get.sh.
const INSTALL_KIND_FILE: &str = "/usr/local/share/neo/install-kind";

/// Pourquoi ce serveur ne peut pas installer une mise à jour lui-même.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Manual {
    Docker,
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
            Self::DockerSandbox => {
                "this server runs in a Docker sandbox: rebuild the kit on the host and recreate the sandbox \
                 (docs/installation/docker-sandboxes.md)"
            }
            Self::Homebrew => "neo was installed with Homebrew: run `brew upgrade neo`",
            Self::NoRoot => {
                "the server has no root access: run `neo update` from a terminal on its machine"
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

/// Ce qui empêche l'installation depuis ce serveur, décidé une fois par processus.
pub fn manual() -> Option<Manual> {
    static MANUAL: OnceLock<Option<Manual>> = OnceLock::new();
    *MANUAL.get_or_init(|| {
        let kind = std::fs::read_to_string(INSTALL_KIND_FILE).ok();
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

/// Installe la dernière release avec le script embarqué ; `Ok` : à redémarrer.
pub async fn install() -> Result<(), String> {
    if let Some(m) = manual() {
        return Err(m.how().into());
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
        Ok(Ok(o)) if o.status.success() => Ok(()),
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

/// Aucun tour en cours, aucun client connecté.
pub fn idle(app: &AppState) -> bool {
    app.sessions.registry.running_count() == 0 && app.connections.count() == 0
}

/// `update.failed` dans le journal et les webhooks.
async fn report_failure(app: &AppState, message: &str) {
    let data = serde_json::json!({"status": "failed", "message": message});
    let _ = app
        .store
        .feed_add(
            "update.failed",
            "failed",
            "Mise à jour automatique en échec",
            &data,
        )
        .await;
    app.sessions.notify_webhook("update.failed", data, None);
}

/// La boucle : vérifie toutes les `check_interval_h` heures, annonce une nouvelle version, installe si inactif.
pub fn spawn(app: AppState) {
    let cfg = app.config.update.clone();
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
                        &format!("Nouvelle version : {tag}"),
                        &data,
                    )
                    .await;
                app.sessions.notify_webhook("update.available", data, None);
                // Installation automatique demandée mais impossible ici : dit une fois par version.
                if let Some(m) = manual().filter(|_| cfg.auto_install) {
                    report_failure(&app, m.how()).await;
                }
            }
            if cfg.auto_install && manual().is_none() && app.updater.status().available {
                // Wait for a quiet moment: poll every minute until idle for `idle_min`.
                loop {
                    tokio::select! {
                        _ = stop.cancelled() => return,
                        _ = tokio::time::sleep(Duration::from_secs(60)) => {}
                    }
                    if idle(&app) {
                        let since = *idle_since.get_or_insert_with(std::time::Instant::now);
                        if since.elapsed() >= Duration::from_secs(u64::from(cfg.idle_min) * 60) {
                            break;
                        }
                    } else {
                        idle_since = None;
                    }
                }
                match install().await {
                    Ok(()) => {
                        let _ = app
                            .store
                            .feed_add(
                                "update.installed",
                                "ok",
                                "Mise à jour installée, redémarrage",
                                &serde_json::json!({}),
                            )
                            .await;
                        crate::app::request_restart(&app.shutdown);
                        return;
                    }
                    Err(m) => {
                        report_failure(&app, &m).await;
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
