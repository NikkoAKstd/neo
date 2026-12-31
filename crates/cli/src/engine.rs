//! Le moteur : l'assemblage du serveur, sans écoute réseau.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use neo_server::{connect_mcp, connect_tools, AppState, DB_FILE};
use neo_store::config::{resolve_home, Config, CONFIG_FILE};
use neo_store::{ArchivedFilter, SessionId, SessionOrder, SessionQuery, SessionRecord, Store};

use neo_tools::local::Local;

use crate::front::TerminalFront;
use crate::term::Terminal;
use crate::{cli_err, CliError, Result};

/// Attente maximale du premier échange avec les démons d'outils et MCP.
const DAEMON_WAIT: Duration = Duration::from_secs(2);
/// Sessions regardées pour retrouver un identifiant par son début.
const PREFIX_SCAN: u32 = 200;

/// Les sources qui ne sont pas des conversations : tâches planifiées, travaux du tableau, outils. Les
/// mêmes que celles que la liste de la WebUI écarte.
pub fn background_sources() -> Vec<String> {
    ["cron", "kanban", "tool", "oneshot"]
        .map(String::from)
        .to_vec()
}

/// Les outils de l'agent : fichiers, commandes, et ce qui va avec.
pub enum Tools {
    /// Le démon d'outils, s'il est activé (`tools.enabled`) ; sinon le web seul.
    Daemon,
    /// Un dossier de cette machine, ouvert dans un éditeur ou choisi par `--tools local`, sans isolement.
    Local(Arc<Local>),
    /// Rien : la conversation seule.
    Off,
}

pub struct Engine {
    pub state: AppState,
    pub home: PathBuf,
    pub config: Arc<Config>,
}

/// Le dossier de données (`NEO_HOME`, sinon `~/.neo`), comme le serveur.
pub fn home_dir() -> Result<PathBuf> {
    let home = resolve_home(|k| std::env::var(k).ok()).map_err(cli_err)?;
    let user = std::env::var_os("HOME").map(PathBuf::from);
    for step in neo_store::legacy::adopt(&home, user.as_deref()).map_err(cli_err)? {
        eprintln!("neo: renamed from hermes: {step}");
    }
    Ok(home)
}

impl Engine {
    /// Ouvre le moteur sur `home` : `config.yaml` (créé avec ses valeurs par défaut au premier
    /// lancement, comme le fait le serveur), base SQLite, démons d'outils et MCP si activés.
    /// `term` répond aux approbations et aux questions.
    pub async fn open(home: &Path, term: Arc<dyn Terminal>) -> Result<(Engine, bool)> {
        let first_launch = !home.join(CONFIG_FILE).try_exists().map_err(cli_err)?;
        let config = Engine::load_config(home)?;
        let engine = Engine::with_config(config, home, term).await?;
        Ok((engine, first_launch))
    }

    /// `config.yaml`, écrit avec ses valeurs par défaut au premier lancement.
    pub fn load_config(home: &Path) -> Result<Config> {
        let first_launch = !home.join(CONFIG_FILE).try_exists().map_err(cli_err)?;
        let config = Config::load(home).map_err(cli_err)?;
        if first_launch {
            config.save_atomic(home).map_err(cli_err)?;
        }
        Ok(config)
    }

    /// Comme [`Engine::open`] avec une configuration donnée (tests).
    pub async fn with_config(
        config: Config,
        home: &Path,
        term: Arc<dyn Terminal>,
    ) -> Result<Engine> {
        Engine::with_tools(config, home, term, Tools::Daemon).await
    }

    pub async fn with_tools(
        config: Config,
        home: &Path,
        term: Arc<dyn Terminal>,
        tools: Tools,
    ) -> Result<Engine> {
        let config = Arc::new(config);
        // SQLite in the data folder, or the PostgreSQL database of `database.url_env`.
        let store = Store::open_configured(&config, home, DB_FILE).map_err(cli_err)?;
        let (tools, local, talk_only) = match tools {
            Tools::Daemon => (connect_tools(&config, home, DAEMON_WAIT).await, None, false),
            Tools::Local(l) => (None, Some(l), false),
            Tools::Off => (None, None, true),
        };
        let shown = local.clone();
        let mcp = connect_mcp(&config, DAEMON_WAIT).await;
        let state = if talk_only {
            AppState::build_talk_only(store, config.clone(), home, mcp).await
        } else {
            AppState::build_with_local(store, config.clone(), home, tools, mcp, local).await
        };
        // The turns run here are this process's own, and those of one that died are closed now.
        if let Some(runs) = state.sessions.runs.get() {
            runs.own(&config.data_dir);
            runs.recover_gone(None).await;
        }
        let timeout = Duration::from_secs(config.tools.approval_timeout_s.clamp(
            *neo_store::config::APPROVAL_TIMEOUT_RANGE.start(),
            *neo_store::config::APPROVAL_TIMEOUT_RANGE.end(),
        ));
        state.sessions.interaction.set_front(Arc::new(
            TerminalFront::new(term, timeout).with_local(shown),
        ));
        Ok(Engine {
            state,
            home: home.to_path_buf(),
            config,
        })
    }

    pub fn store(&self) -> &Store {
        &self.state.store
    }

    /// Ferme ce qui doit l'être (serveurs MCP lancés par ce processus).
    pub async fn shutdown(&self) {
        // The spans of the last turn, before the process goes.
        if let Some(t) = self.state.sessions.tracing.get() {
            t.flush().await;
        }
        if let Some(m) = self.state.mcp_service() {
            m.shutdown().await;
        }
    }

    /// Une session par son identifiant exact, sinon par un début d'identifiant unique.
    pub async fn resolve_session(&self, spec: &str) -> Result<SessionRecord> {
        let spec = spec.trim();
        if spec.is_empty() {
            return Err(CliError("empty session id".into()));
        }
        if let Ok(rec) = self.store().get_session(&SessionId(spec.to_owned())).await {
            return Ok(rec);
        }
        let page = self
            .store()
            .session_page(SessionQuery {
                limit: PREFIX_SCAN,
                offset: 0,
                min_messages: 0,
                archived: ArchivedFilter::Include,
                order: SessionOrder::Recent,
            })
            .await
            .map_err(cli_err)?;
        let hits: Vec<_> = page
            .rows
            .iter()
            .filter(|s| s.id.0.starts_with(spec))
            .collect();
        match hits.as_slice() {
            [] => Err(CliError(format!("no session matches {spec:?}"))),
            [one] => self.store().get_session(&one.id).await.map_err(cli_err),
            many => Err(CliError(format!(
                "{} sessions start with {spec:?}; give more characters",
                many.len()
            ))),
        }
    }

    /// La session la plus récemment modifiée (hors runs planifiés), pour `--continue`.
    pub async fn latest_session(&self) -> Result<Option<SessionRecord>> {
        let page = self
            .store()
            .session_page_filtered(
                SessionQuery {
                    limit: 1,
                    offset: 0,
                    min_messages: 1,
                    archived: ArchivedFilter::Exclude,
                    order: SessionOrder::Recent,
                },
                &neo_store::SourceFilter {
                    include: Vec::new(),
                    exclude: crate::engine::background_sources(),
                    owner: None,
                },
            )
            .await
            .map_err(cli_err)?;
        match page.rows.first() {
            Some(s) => Ok(Some(
                self.store().get_session(&s.id).await.map_err(cli_err)?,
            )),
            None => Ok(None),
        }
    }

    /// Un modèle demandé (`-m`) : nom déclaré dans `config.yaml`, sinon erreur claire.
    pub fn validate_model(&self, name: &str, profile: Option<&str>) -> Result<String> {
        let resolved = self.config.resolve_model(Some(name)).map_err(|_| {
            CliError(format!(
                "unknown model {name:?} (declare it in config.yaml)"
            ))
        })?;
        let profile = profile
            .and_then(|p| self.state.sessions.choose_profile(Some(p)).ok())
            .map(|c| c.name);
        if let Some(p) = profile {
            let allowed = self.state.sessions.allowed_for_profile(&p);
            if !neo_server::aux_model::model_allowed(
                &self.config,
                allowed.as_deref(),
                &resolved.name,
            ) {
                return Err(CliError(format!(
                    "model {name:?} is not allowed for profile {p:?}"
                )));
            }
        }
        Ok(resolved.name)
    }
}
