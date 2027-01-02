//! Diagnostic du serveur (« Docteur » de Réglages › Système) : des contrôles en lecture seule, chacun avec, quand il
//! existe, un correctif SÛR d'un clic (idempotent, sans perte). Mêmes idées que `neo doctor`, sur l'état VIVANT du
//! serveur (config rechargée, démon d'outils, sauvegarde).
//!
//! Les correctifs sont une liste fermée ([`FIXES`]) : jamais une commande venue du client.

use std::path::Path;

use neo_store::config::{is_engine_kind, Config};
use serde::Serialize;

use crate::app::AppState;

#[derive(Debug, Clone, Serialize)]
pub struct Check {
    pub id: &'static str,
    /// `ok`, `warn`, `fail`.
    pub level: &'static str,
    pub text: String,
    /// Identifiant d'un correctif de [`FIXES`] et son libellé.
    pub fix: Option<(&'static str, &'static str)>,
}

/// Les correctifs qui existent.
pub const FIXES: [&str; 3] = ["create_skills_dir", "rebuild_fts", "reload_models"];

/// Whether the daemon reads scanned pages, and in which languages.
async fn scans(t: &neo_tools::client::ToolClient) -> String {
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let never = tokio_util::sync::CancellationToken::new();
    let asked = t.exec_with_cancel(
        "doctor",
        "ocr-check",
        neo_tools::daemon::ocr::CHECK,
        serde_json::json!({}),
        neo_tools::wire::Limits {
            timeout_s: 30,
            max_output: 4096,
        },
        tx,
        &never,
    );
    match asked.await {
        Ok(out) => format!("scanned PDF pages are read here ({})", out.content.trim()),
        Err(neo_tools::client::ToolError::Failed(why)) => {
            format!("scanned PDF pages are not read: {why}")
        }
        Err(e) => format!("scanned PDF pages are not read: {e}"),
    }
}

pub(crate) fn check(id: &'static str, level: &'static str, text: impl Into<String>) -> Check {
    Check {
        id,
        level,
        text: text.into(),
        fix: None,
    }
}

fn with_fix(mut c: Check, id: &'static str, label: &'static str) -> Check {
    c.fix = Some((id, label));
    c
}

/// Le chemin de `program` dans `PATH`, comme le ferait un shell.
fn on_path(program: &str) -> bool {
    if program.contains('/') {
        return Path::new(program).is_file();
    }
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join(program).is_file()))
        .unwrap_or(false)
}

/// What stands for a secret with the identity of the machine: asked for a token now, so that a
/// refusal is read here, with the name of the identity, and not at the next message.
async fn identity_checks(app: &AppState, cfg: &Config, home: &Path) -> Vec<Check> {
    let mut out = Vec::new();
    if let Ok(Some(url)) = cfg.database.postgres_url(home) {
        match neo_store::check_database_identity(&url).await {
            Some(Ok(who)) => out.push(check(
                "database_identity",
                "ok",
                format!("database: a token is given to the {who}"),
            )),
            Some(Err(e)) => out.push(check("database_identity", "fail", format!("database: {e}"))),
            None => {}
        }
    }
    let teams = &app.config.chat.teams;
    let secret = neo_store::config::read_secret(home, &teams.secret_env);
    if teams.enabled && secret.is_none() && crate::chat::teams::identity_file().is_some() {
        let bot = crate::chat::teams::Teams::new(teams, home);
        let asked = match bot.proof(None) {
            Ok(proof) => bot
                .ask_token(&proof)
                .await
                .map_err(|(why, status)| format!("{why}, HTTP {status}")),
            Err(e) => Err(e),
        };
        let app_id = &teams.app_id;
        out.push(match asked {
            Ok(_) => check(
                "teams_identity",
                "ok",
                format!("teams: Microsoft accepts the pod's identity for app {app_id}"),
            ),
            Err(why) => check(
                "teams_identity",
                "fail",
                format!("teams: Microsoft refuses the pod's identity for app {app_id} ({why})"),
            ),
        });
    }
    out
}

pub async fn run(app: &AppState) -> Vec<Check> {
    let home = app.db_path.parent().unwrap_or(Path::new(".")).to_path_buf();
    let mut out = Vec::new();
    // The file on disk against the one in force: an edit that does not load is told here, not at the next restart.
    let cfg: std::sync::Arc<Config> = app.models.config();
    match Config::load(&home) {
        Ok(_) => out.push(check("config", "ok", "config.yaml loads and validates")),
        Err(e) => out.push(check("config", "fail", format!("config.yaml: {e}"))),
    }
    match app.store.integrity_report().await {
        Ok(p) if p.is_empty() => out.push(check(
            "database",
            "ok",
            "database: integrity and full-text index",
        )),
        Ok(p) => {
            let c = check("database", "fail", format!("database: {}", p.join("; ")));
            out.push(if p.iter().all(|m| m.starts_with("the full-text index")) {
                with_fix(c, "rebuild_fts", "Reconstruire l'index")
            } else {
                c
            });
        }
        Err(e) => out.push(check("database", "fail", format!("database: {e}"))),
    }
    out.extend(identity_checks(app, &cfg, &home).await);
    let long = app.governance.metrics.recent_long_waits();
    if long >= crate::governance::LONG_WAITS_SAID {
        out.push(check(
            "waiting",
            "warn",
            format!(
                "{long} answers waited a minute or more for a slot in the last hour: raise \
                 tools.max_concurrent_turns (now {}) if the machine and the provider allow it",
                cfg.tools.max_concurrent_turns
            ),
        ));
    }
    if cfg.deployment.mode.is_enterprise() && !cfg.enterprise.agent_access.is_empty() {
        let people = app.store.users_list().await.unwrap_or_default();
        for (agent, list) in &cfg.enterprise.agent_access {
            let known = app.sessions.profiles.get(agent).is_ok();
            let used = people
                .iter()
                .filter(|u| !u.disabled)
                .any(|u| cfg.enterprise.agent_open(agent, &u.login, &u.groups));
            let unknown: Vec<&str> = list
                .iter()
                .filter_map(|w| w.strip_prefix("group:"))
                .filter(|g| {
                    !people
                        .iter()
                        .any(|u| u.groups.iter().any(|m| m.eq_ignore_ascii_case(g)))
                })
                .collect();
            if !known {
                out.push(check(
                    "access",
                    "warn",
                    format!("agent_access: no agent named {agent}"),
                ));
            } else if !used {
                out.push(check(
                    "access",
                    "warn",
                    format!("agent {agent}: nobody who signed in may use it"),
                ));
            } else if !unknown.is_empty() {
                out.push(check(
                    "access",
                    "warn",
                    format!(
                        "agent {agent}: nobody is in the group(s) {}",
                        unknown.join(", ")
                    ),
                ));
            }
        }
    }
    if cfg.deployment.mode.is_enterprise() {
        // The same two mistakes on the list of a feature (#166): it then opens it to fewer people than meant.
        let lists = cfg.enterprise.feature_lists();
        let people = match lists.is_empty() {
            true => Vec::new(),
            false => app.store.users_list().await.unwrap_or_default(),
        };
        for (setting, list) in lists {
            let unknown: Vec<&str> = list
                .iter()
                .filter_map(|w| w.strip_prefix("group:"))
                .filter(|g| {
                    !people
                        .iter()
                        .any(|u| u.groups.iter().any(|m| m.eq_ignore_ascii_case(g)))
                })
                .collect();
            let used = people.iter().filter(|u| !u.disabled).any(|u| {
                neo_store::deployment_config::EnterpriseSettings::on_list(list, &u.login, &u.groups)
            });
            let said = if !unknown.is_empty() {
                format!(
                    "{setting}: nobody is in the group(s) {}",
                    unknown.join(", ")
                )
            } else if !used && !list.is_empty() {
                format!("{setting}: nobody who signed in is on the list")
            } else {
                continue;
            };
            out.push(check("access", "warn", said));
        }
    }
    if let Some(f) = neo_store::secrets_folder::folder_for(&home) {
        let names = f.names();
        match f.down_since() {
            None => out.push(check(
                "secrets",
                "ok",
                format!("secrets folder: {} secret(s) read", names.len()),
            )),
            Some(_) => out.push(check(
                "secrets",
                "fail",
                format!(
                    "secrets folder {}: cannot be read, the values last read are used",
                    f.path().display()
                ),
            )),
        }
    }
    // Every provider a model uses: a key present, a harness command installed.
    let models = cfg.effective_models();
    let providers = cfg.effective_providers();
    for (name, p) in &providers {
        if !models.values().any(|m| m.provider == *name) {
            continue;
        }
        if is_engine_kind(&p.kind) {
            if crate::engines::install::installed(&home, &p.kind, &p.command) {
                out.push(check(
                    "provider",
                    "ok",
                    format!("{name}: command {} found", p.command),
                ));
            } else {
                out.push(check(
                    "provider",
                    "warn",
                    format!("{name}: command {} not found", p.command),
                ));
            }
        } else if p.api_key_env.is_empty() && p.oauth.is_none() {
            out.push(check("provider", "ok", format!("{name}: needs no key")));
        } else if cfg.provider_credentials_set(&home, name) {
            out.push(check("provider", "ok", format!("{name}: key present")));
        } else {
            out.push(check(
                "provider",
                "warn",
                format!("{name}: its key is not set (Settings › Configuration, or .env)"),
            ));
        }
    }
    if cfg
        .default_model
        .as_deref()
        .is_some_and(|d| !models.contains_key(d))
    {
        out.push(check(
            "default_model",
            "fail",
            "the default model is not declared",
        ));
    }
    // The file's providers and models against the ones in force: a hot reload applies an edit made by hand.
    if let Ok(disk) = Config::load(&home) {
        if disk.providers != cfg.providers || disk.models != cfg.models {
            out.push(with_fix(
                check(
                    "reload",
                    "warn",
                    "config.yaml has providers or models that are not in force yet",
                ),
                "reload_models",
                "Appliquer maintenant",
            ));
        }
    }
    if cfg.tools.enabled {
        match &app.sessions.tools {
            Some(t) if t.is_available() => {
                out.push(check("tools", "ok", "the tool daemon answers"))
            }
            _ => out.push(check(
                "tools",
                "warn",
                "tools are on but the tool daemon is not reachable (new sessions have no tools)",
            )),
        }
    } else {
        out.push(check(
            "tools",
            "warn",
            "tools are off (tools.enabled): the agent has no file or shell tools",
        ));
    }
    if let Some(c) = app.sessions.code.get() {
        if app
            .sessions
            .tools
            .as_ref()
            .is_some_and(|t| t.is_available())
        {
            out.push(match c.check().await {
                Ok(()) => check("code", "ok", "the code mode can work on a repository"),
                Err(e) => check("code", "warn", format!("code mode: {e}")),
            });
        }
    }
    if let Some(t) = app.sessions.tools.as_ref().filter(|t| t.is_available()) {
        // Optional: without it nothing is broken, and the text says what to install.
        out.push(check("scans", "ok", scans(t).await));
    }
    if cfg.web.browser.enabled && cfg.tools.enabled {
        if let Some(t) = app.sessions.tools.as_ref().filter(|t| t.is_available()) {
            out.push(match crate::agent_tools::browser::check(t).await {
                Ok(()) => check("browser", "ok", "the browser starts in its isolation"),
                Err(e) => check("browser", "warn", format!("browser: {e}")),
            });
        }
    }
    if cfg.computer.desktop.enabled && cfg.tools.enabled {
        if let Some(c) = app.sessions.computers.get().filter(|c| c.has_desktop()) {
            out.push(match c.check().await {
                Ok(n) => check(
                    "computer",
                    if n == 0 { "warn" } else { "ok" },
                    format!("the isolated desktop starts; {n} programs can be opened in it"),
                ),
                Err(e) => check("computer", "warn", format!("isolated desktop: {e}")),
            });
        }
    }
    if home.join("skills").is_dir() {
        out.push(check("skills", "ok", "skills folder present"));
    } else {
        out.push(with_fix(
            check("skills", "warn", "no skills folder yet"),
            "create_skills_dir",
            "Créer le dossier",
        ));
    }
    if cfg.backup.full.enabled {
        let state = crate::fullbackup::State::read(&cfg.data_dir);
        let now = chrono::Utc::now().timestamp_millis();
        let full = &cfg.backup.full;
        out.push(if let Some(e) = &state.error {
            check(
                "full-backup",
                "fail",
                format!("last full backup failed: {e}"),
            )
        } else if state.too_old(full, now) {
            check("full-backup", "fail", "no recent full backup")
        } else if full.key_env.is_none() {
            check(
                "full-backup",
                "warn",
                "full backups are not encrypted and do not hold the secrets (backup.full.key_env)",
            )
        } else {
            check("full-backup", "ok", "full backups are scheduled")
        });
    }
    if cfg.backup.repo.is_some() {
        if !on_path("git") {
            out.push(check(
                "backup",
                "fail",
                "backup is configured but git is not installed",
            ));
        } else if cfg
            .backup
            .token_env
            .as_deref()
            .is_some_and(|n| neo_store::config::read_env_secret(&home, n).is_none())
        {
            out.push(check(
                "backup",
                "warn",
                "backup token variable (backup.token_env) is not set",
            ));
        } else {
            let last = app.backup.status();
            if last.outcome == "error" {
                out.push(with_fix(
                    check(
                        "backup",
                        "warn",
                        format!("last backup failed: {}", last.message),
                    ),
                    "",
                    "",
                ));
            } else {
                out.push(check("backup", "ok", "backup is configured"));
            }
        }
    }
    if !cfg.registries.is_empty() {
        match cfg
            .registries
            .env(|k| neo_store::config::read_env_secret(&home, k))
        {
            Ok(_) => out.push(check(
                "registries",
                "ok",
                "package registries: credentials present",
            )),
            Err(m) => out.push(check("registries", "warn", m)),
        }
    }
    // Drop the empty fix the failed-backup line carried (its remedy is "look at the message").
    for c in &mut out {
        if c.fix.is_some_and(|f| f.0.is_empty()) {
            c.fix = None;
        }
    }
    out
}

/// Applique un correctif de [`FIXES`] ; renvoie ce qui a été fait.
pub async fn fix(app: &AppState, id: &str) -> Result<String, String> {
    let home = app.db_path.parent().unwrap_or(Path::new(".")).to_path_buf();
    match id {
        "create_skills_dir" => std::fs::create_dir_all(home.join("skills"))
            .map(|_| "skills folder created".to_owned())
            .map_err(|_| "cannot create the skills folder".to_owned()),
        "rebuild_fts" => app
            .store
            .rebuild_fts()
            .await
            .map(|_| "full-text index rebuilt".to_owned())
            .map_err(|_| "the index could not be rebuilt".to_owned()),
        "reload_models" => app
            .models
            .reload()
            .map(|_| "providers and models reloaded".to_owned()),
        _ => Err("unknown fix".into()),
    }
}
