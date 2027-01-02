//! Application state, router and server entry point.

use std::collections::BTreeMap;
use std::future::IntoFuture;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::code::forge::Forge;
use crate::code::CodeMode;
use crate::log::{Logger, RateLimitedWarn};
use crate::methods::{SHARE_PATH, SHARE_ROOT};
use crate::profile_tool::{ProfileCreateTool, ProfileUpdateTool};
use crate::project_tool::ProjectShareTool;
use axum::routing::get;
use axum::Router;
use neo_core::llm::{
    ApiFormat, FallbackEvent, FallbackObserver, LlmClient, LlmConfig, LlmProvider, ModelRoute,
    ModelRouter,
};
use neo_core::{Agent, ClarifyTool, ToolRegistry};
use neo_store::config::{read_secret, resolve_refs, Config, LEGACY_NAME};
use neo_store::profiles::ProfileRegistry;
use neo_store::Store;
use neo_tools::cli_tool::{CliAudit, CliEvent, CliProfiles, CliSecrets, CliSpec, CliTool};
use neo_tools::client::ToolClient;
use neo_tools::code::ExecuteCodeTool;
use neo_tools::daemon::checkpoint::CpLimits;
use neo_tools::daemon::files::FilePolicy;
use neo_tools::daemon::process::ProcPolicy;
use neo_tools::local::Local;
use neo_tools::mcp_client::McpDaemonClient;
use neo_tools::proxy::{proxy_tools_with_roots, ProxyTool, RootsView};
use neo_tools::web_fetch::WebFetchTool;
use neo_tools::web_search::WebSearchTool;
use tokio_util::sync::CancellationToken;

use crate::auth::{CodeStore, TokenService};
use crate::cron::CronService;
use crate::extensions::mcp::McpService;
use crate::extensions::Extensions;
use crate::methods::{
    self, ServerInteraction, SessionLayer, SessionRegistry, SupervisorLoop, TurnSupervisor,
};
use crate::stats::{self, ConnGauge, Watchdog, DEFAULT_RSS_LIMIT_BYTES};
use crate::subagents::{DelegateTaskTool, DelegationSink, ParentDelivery, SubagentRegistry};
use crate::ws::{default_dispatcher, ws_route, Dispatcher, WsConfig};
use crate::{rest, routes_auth, status};

/// Database file name inside the data directory.
pub const DB_FILE: &str = "neo.db";

/// Authentication state: pending authorizations/codes and tokens/tickets.
pub struct AuthState {
    pub codes: CodeStore,
    pub tokens: TokenService,
}

/// The models side of the configuration, replaceable while the server runs: the providers and models declared in
/// `config.yaml` as of the last (re)load, and the router the agent calls (swapped on reload). Everything else in the
/// configuration is read once at startup.
pub struct ModelsLive {
    home: PathBuf,
    cfg: std::sync::RwLock<Arc<Config>>,
    provider: Option<neo_core::llm::ReloadableProvider>,
}

impl ModelsLive {
    /// With a router the agent calls through ([`ModelsLive::provider`]).
    pub fn new(config: &Arc<Config>, home: &Path) -> ModelsLive {
        ModelsLive {
            home: home.to_path_buf(),
            cfg: std::sync::RwLock::new(config.clone()),
            provider: Some(neo_core::llm::ReloadableProvider::new(llm_client(
                config, home,
            ))),
        }
    }

    /// Without a router (a state built around a given agent): `reload` only refreshes the config.
    pub fn detached(config: &Arc<Config>) -> ModelsLive {
        ModelsLive {
            home: config.data_dir.clone(),
            cfg: std::sync::RwLock::new(config.clone()),
            provider: None,
        }
    }

    /// The handle the agent is built on.
    pub fn provider(&self) -> Option<neo_core::llm::ReloadableProvider> {
        self.provider.clone()
    }

    /// The effort levels of a declared model. A provider slow to publish them is not waited for: the
    /// screen then shows them as unknown.
    pub async fn effort_scale(&self, alias: &str) -> neo_core::llm::EffortScale {
        use neo_core::llm::{EffortScale, LlmProvider};
        let cfg = self.config();
        let engine = cfg.effective_models().remove(alias).and_then(|m| {
            let p = cfg.effective_providers().remove(&m.provider)?;
            neo_store::config::is_engine_kind(&p.kind).then_some((m, p))
        });
        let read = async {
            // A harness is not called through the router: its own CLI says what its models accept.
            if let Some((m, p)) = engine {
                if let Some(levels) = m.reasoning_levels {
                    return Some(EffortScale {
                        auto: None,
                        ..EffortScale::declared(levels)
                    });
                }
                let socket = cfg.engines.sandbox.then(|| cfg.engines.socket.clone());
                return Some(
                    crate::engines::levels::scale(
                        cfg.data_dir.clone(),
                        m.provider,
                        p,
                        m.model,
                        socket,
                    )
                    .await,
                );
            }
            match &self.provider {
                Some(p) => Some(p.effort_scale(alias).await),
                None => None,
            }
        };
        tokio::time::timeout(Duration::from_millis(2500), read)
            .await
            .ok()
            .flatten()
            .unwrap_or(EffortScale {
                levels: None,
                auto: Some("low".into()),
            })
    }

    /// The configuration as of the last reload.
    pub fn config(&self) -> Arc<Config> {
        self.cfg.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Reads `config.yaml` again; when it validates, new requests use its providers and models. A file that
    /// does not validate changes nothing and says why.
    pub fn reload(&self) -> Result<(), String> {
        let new = Arc::new(Config::load(&self.home).map_err(|e| e.to_string())?);
        if let Some(p) = &self.provider {
            p.swap(llm_client(&new, &self.home));
        }
        *self.cfg.write().unwrap_or_else(|p| p.into_inner()) = new;
        Ok(())
    }
}

/// Shared state of the HTTP application (cheap to clone).
#[derive(Clone)]
pub struct AppState {
    pub store: Store,
    pub config: Arc<Config>,
    /// Providers and models, reloadable (see [`ModelsLive`]).
    pub models: Arc<ModelsLive>,
    pub agent: Arc<Agent>,
    pub auth: Arc<AuthState>,
    /// JSON-RPC methods served over the WebSocket.
    pub dispatcher: Arc<Dispatcher>,
    /// State of the session methods (registry, turn limiter), shared with the
    /// handlers registered in `dispatcher`.
    pub sessions: Arc<SessionLayer>,
    /// Sub-agents (`delegate_task`), when tools are on.
    pub subagents: Option<Arc<SubagentRegistry>>,
    /// Owner of the running turns (shared with the session layer).
    pub supervisor: Arc<TurnSupervisor>,
    /// Scheduled jobs and their runs; its loop ([`CronService::run`]) must
    /// be driven for any run to happen (`main` does; test servers spawn it).
    pub cron: Arc<CronService>,
    /// Sauvegarde vers un dépôt Git privé (`backup`) : état de la dernière sauvegarde, une à la fois.
    pub backup: Arc<crate::backup::Backup>,
    /// Vérification des mises à jour (`update`) : la dernière version connue.
    pub updater: Arc<crate::updater::Updater>,
    /// Kanban dispatcher (see `crate::kanban`); its loop ([`crate::kanban::KanbanDispatcher::run`])
    /// must be driven for any worker to start (`main` does; test servers spawn it).
    pub kanban: Arc<crate::kanban::KanbanDispatcher>,
    /// Oracle (see `crate::oracle`); its loop ([`crate::oracle::Oracle::run`]) delivers the reports and runs the
    /// morning brief and the night pass (`main` drives it; test servers spawn it when they need it).
    pub oracle: Arc<crate::oracle::Oracle>,
    /// The programs that call the API (see `crate::openai_api`).
    pub api: Arc<crate::openai_api::ApiState>,
    /// Slack and Teams (see `crate::chat`).
    pub chat: Arc<crate::chat::ChatState>,
    /// The supervisor's loop, until whoever runs the server takes it with
    /// [`AppState::take_supervisor_loop`] and drives it.
    supervisor_loop: Arc<Mutex<Option<SupervisorLoop>>>,
    /// WebSocket limits and per-run settings.
    pub ws: WsConfig,
    /// Memory watchdog (shared with the session layer).
    pub watchdog: Watchdog,
    /// Open WebSocket connections.
    pub connections: ConnGauge,
    /// Cancelled when the server shuts down; every WebSocket connection,
    /// running turn (through a child token) and background task observes it.
    pub shutdown: CancellationToken,
    /// Database file (for the size statistics).
    pub db_path: PathBuf,
    /// Skill curator (proposals and their approval); its loop ([`crate::curator::Curator::run`])
    /// is driven by `main`, test servers spawn it when they need it.
    pub curator: Option<Arc<crate::curator::Curator>>,
    /// Periodic memory review (proposals and their approval); its loop is [`crate::memory_curator::MemoryCurator::run`].
    pub memory_curator: Option<Arc<crate::memory_curator::MemoryCurator>>,
    /// Search by meaning in the documents (`semantic`): `None` while it is off.
    pub semantic: Option<Arc<crate::semantic::Semantic>>,
    /// The secret vault, the resolution of secrets by name and the masking of the values the server
    /// knows. Never gives a value to a response, an event or a log.
    pub secrets: Arc<crate::secrets::Secrets>,
    /// Mode de déploiement, rôles effectifs, audit, métriques et tâches de fond (voir `crate::governance`).
    pub governance: Arc<crate::governance::Governance>,
}

impl AppState {
    /// Is a Kanban dispatcher starting workers?
    pub fn kanban_dispatching(&self) -> bool {
        self.kanban.active()
    }

    /// Wakes the Kanban dispatcher.
    pub fn kanban_nudge(&self) {
        self.kanban.nudge();
    }

    pub fn new(store: Store, config: Arc<Config>, agent: Arc<Agent>) -> AppState {
        AppState::with_watchdog(store, config, agent, Watchdog::new(DEFAULT_RSS_LIMIT_BYTES))
    }

    /// Like [`AppState::new`] with a given memory watchdog.
    pub fn with_watchdog(
        store: Store,
        config: Arc<Config>,
        agent: Arc<Agent>,
        watchdog: Watchdog,
    ) -> AppState {
        let home = config.data_dir.clone();
        let secrets = crate::secrets::Secrets::install(config.clone(), &home);
        let models = Arc::new(ModelsLive::detached(&config));
        // An agent built by the caller has no run journal.
        AppState::with_secrets(
            store,
            config,
            agent,
            watchdog,
            secrets,
            models,
            Journal::default(),
        )
    }

    /// Closes what would outlive an account: the links it shared, and its GitHub and GitLab sign-ins in the vault.
    /// Returns the forges whose sign-in was removed: the access has to be revoked there too.
    pub async fn close_access(&self, by: &str, login: &str) -> Result<Vec<&'static str>, String> {
        let shares = self
            .store
            .close_shares_of(login)
            .await
            .map_err(|e| e.to_string())?;
        let mut signed_out = Vec::new();
        for forge in [Forge::GitHub, Forge::GitLab] {
            if CodeMode::forget_sign_in(&self.secrets, login, forge)? {
                signed_out.push(forge.label());
            }
        }
        if let Some(m) = self.mcp_service() {
            m.forget_accounts(login).await;
        }
        if shares > 0 || !signed_out.is_empty() {
            self.governance.audit(
                by,
                "user.close_access",
                login,
                "ok",
                serde_json::json!({"shared_links": shares, "signed_out": signed_out}),
            );
        }
        Ok(signed_out)
    }

    fn with_secrets(
        store: Store,
        config: Arc<Config>,
        agent: Arc<Agent>,
        watchdog: Watchdog,
        secrets: Arc<crate::secrets::Secrets>,
        models: Arc<ModelsLive>,
        journal: Journal,
    ) -> AppState {
        let interaction = Arc::new(ServerInteraction::new(SessionRegistry::new(
            methods::REGISTRY_CAP,
        )));
        AppState::assemble(
            store,
            config,
            agent,
            watchdog,
            interaction,
            None,
            None,
            None,
            None,
            Arc::default(),
            crate::config_tool::LiveReload::new(&Config::default()),
            Arc::new(crate::roots::Roots::new(Vec::new())),
            Arc::default(),
            secrets,
            models,
            journal,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn assemble(
        store: Store,
        config: Arc<Config>,
        agent: Arc<Agent>,
        watchdog: Watchdog,
        interaction: Arc<ServerInteraction>,
        tools: Option<Arc<ToolClient>>,
        local: Option<Arc<Local>>,
        subagents: Option<Arc<SubagentRegistry>>,
        extensions: Option<Arc<Extensions>>,
        kanban_hub: Arc<crate::kanban::KanbanHub>,
        live: Arc<crate::config_tool::LiveReload>,
        roots: Arc<crate::roots::Roots>,
        link: Arc<crate::agent_tools::AgentLink>,
        secrets: Arc<crate::secrets::Secrets>,
        models: Arc<ModelsLive>,
        journal: Journal,
    ) -> AppState {
        let auth = Arc::new(AuthState {
            codes: CodeStore::new(),
            tokens: TokenService::new(store.clone()),
        });
        let shutdown = CancellationToken::new();
        let (supervisor, supervisor_loop) = TurnSupervisor::with_room(
            shutdown.clone(),
            config.tools.max_concurrent_turns + config.tools.max_waiting_turns,
        );
        // The models a session may use are read from the policies of the sessions.
        agent.bind_route_policy(Arc::new(ServerRoutes(
            interaction.policies(),
            config.clone(),
        )));
        let webhooks = crate::webhooks::Webhooks::from_config(
            &config.webhooks,
            &config.data_dir,
            Logger::stderr(),
        )
        .map(Arc::new);
        interaction.set_webhooks(webhooks.clone());
        let max_turn_s = config.tools.max_turn_s.clamp(
            *neo_store::config::MAX_TURN_S_RANGE.start(),
            *neo_store::config::MAX_TURN_S_RANGE.end(),
        );
        let code = tools.clone().filter(|_| config.code.enabled).map(|client| {
            Arc::new(crate::code::CodeMode::new(
                store.clone(),
                &config,
                secrets.clone(),
                client,
                roots.clone(),
            ))
        });
        let place = crate::system_prompt::Place::detect(
            &config.data_dir,
            local.is_some(),
            tools.is_some(),
            &config.tools,
        );
        let sessions = Arc::new(
            SessionLayer::with_interaction(
                store.clone(),
                &config,
                agent.clone(),
                interaction,
                config.tools.max_concurrent_turns,
            )
            .with_tools(tools)
            .with_local_tools(local)
            .with_place(place)
            .with_max_turn_duration(Duration::from_secs(max_turn_s))
            .with_roots(roots)
            .with_subagents(subagents.clone())
            .with_extensions(extensions.clone())
            .with_webhooks(webhooks)
            .with_push(crate::push::PushService::new(&config.data_dir))
            .with_models_live(models.clone())
            .with_registered_tools(agent.tools().names())
            .with_plan_modes(agent.plan_modes().clone())
            .with_budgets(agent.budgets().clone())
            .with_watchdog(watchdog.clone())
            .with_supervisor(supervisor.clone()),
        );
        if let Some(runs) = journal.runs {
            // The workflows tell a process that is gone from one at work the same way.
            if let Some(workflows) = sessions.workflows() {
                workflows.set_owners(runs.owners());
            }
            let _ = sessions.runs.set(runs);
        }
        if let Some(tracing) = journal.tracing {
            if let Some(sub) = &subagents {
                sub.bind_tracing(tracing.clone());
            }
            let _ = sessions.tracing.set(tracing);
        }
        if let Some(sub) = &subagents {
            let sink: Arc<dyn DelegationSink> =
                Arc::new(ParentDelivery::new(Arc::downgrade(&sessions)));
            sub.bind(Arc::downgrade(&agent), sink, shutdown.clone());
        }
        let cron = Arc::new(CronService::new(
            store.clone(),
            sessions.clone(),
            &config.cron,
            shutdown.clone(),
            config.data_dir.display().to_string(),
        ));
        let kanban = Arc::new(crate::kanban::KanbanDispatcher::new(
            store.clone(),
            sessions.clone(),
            config.clone(),
            kanban_hub,
            shutdown.clone(),
        ));
        let backup_service = Arc::new(crate::backup::Backup::new(config.data_dir.clone()));
        if config.backup.enabled && config.backup.repo.is_some() {
            let (b, cfg, stop) = (
                backup_service.clone(),
                config.backup.clone(),
                shutdown.clone(),
            );
            tokio::spawn(async move {
                // The first backup waits a few minutes (the server is busy starting), then every `interval_h`.
                let mut wait = Duration::from_secs(300);
                loop {
                    tokio::select! {
                        _ = stop.cancelled() => return,
                        _ = tokio::time::sleep(wait) => {}
                    }
                    let st = b.run(&cfg).await;
                    if st.outcome == "error" {
                        eprintln!("neo-server: backup failed: {}", st.message);
                    }
                    wait = Duration::from_secs(u64::from(cfg.interval_h) * 3600);
                }
            });
        }
        if config.backup.full.enabled {
            tokio::spawn(crate::fullbackup::watch(
                config.data_dir.clone(),
                config.backup.full.clone(),
                store.clone(),
                shutdown.clone(),
            ));
        }
        if let Some(a) = crate::automations::Automations::new(
            &config.automations,
            config.automations_per_hour,
            Arc::downgrade(&cron),
        ) {
            let _ = sessions.automations.set(a);
        }
        live.bind_kanban(&kanban);
        live.bind_cron(&cron);
        let oracle = crate::oracle::Oracle::new(store.clone(), shutdown.clone());
        oracle.bind(&sessions);
        oracle.bind_vault(&secrets.vault);
        if config.deployment.mode.is_enterprise() {
            oracle.bind_shared(&config.enterprise.admins);
        }
        let _ = sessions.oracle.set(oracle.clone());
        let _ = sessions
            .maintenance
            .set(crate::maintenance::Maintenance::new(&config.data_dir));
        if let Some(c) = link.computers() {
            let _ = sessions.computers.set(c);
        }
        link.bind(&sessions, &cron, &agent);
        if let Some(c) = code {
            let _ = sessions.code.set(c);
        }
        let _ = sessions.skill_agent.set(agent.clone());
        if let Some(ext) = &sessions.extensions {
            ext.lifecycle()
                .set_reviewer(Arc::new(crate::skill_lifecycle::ModelReviewer {
                    layer: Arc::downgrade(&sessions),
                    default_model: config.default_model.clone(),
                }));
        }
        // The background reviews. Always built (an interval of 0 only turns the AUTOMATIC trigger
        // off: a person can still ask for one with `session.learn`); each checks its own gates.
        let _ = sessions
            .skill_review
            .set(Arc::new(crate::skill_review::SkillReviewer::new(
                agent.clone(),
                Arc::downgrade(&sessions),
                config.skills.creation_nudge_interval,
            )));
        let _ = sessions
            .memory_review
            .set(Arc::new(crate::skill_review::SkillReviewer::memory(
                agent.clone(),
                Arc::downgrade(&sessions),
                config.memory.review_interval,
            )));
        let db_path = config.data_dir.join(DB_FILE);
        let chat = Arc::new(crate::chat::ChatState::new(&config));
        let governance = crate::governance::Governance::new(store.clone(), config.clone());
        let _ = sessions.governance.set(governance.clone());
        let _ = sessions.chat_out.set(crate::chat::out::Outbound {
            store: store.clone(),
            config: config.clone(),
            governance: governance.clone(),
            chat: chat.clone(),
            secrets: secrets.clone(),
        });
        let _ = sessions
            .interaction
            .policies()
            .model_keys
            .set(Arc::new(TurnKeys {
                governance: governance.clone(),
                config: config.clone(),
            }));
        if let Some(code) = sessions.code.get() {
            let _ = sessions
                .interaction
                .policies()
                .accounts
                .set(Arc::new(CodeAccounts {
                    governance: governance.clone(),
                    code: code.clone(),
                }));
        }
        if let Some(m) = extensions.as_ref().and_then(|e| e.mcp()) {
            m.set_governance(governance.clone());
        }
        if let Some(p) = sessions.push.get() {
            p.web().set_governance(governance.clone());
        }
        let curator = extensions.clone().map(|e| {
            Arc::new(crate::curator::Curator::new(
                e,
                store.clone(),
                agent.clone(),
                config.clone(),
                shutdown.clone(),
            ))
        });
        let memory_curator = extensions.map(|e| {
            Arc::new(crate::memory_curator::MemoryCurator::new(
                e,
                store.clone(),
                agent.clone(),
                config.clone(),
                shutdown.clone(),
            ))
        });
        let mut dispatcher = default_dispatcher();
        methods::register(&mut dispatcher, sessions.clone());
        AppState {
            store,
            config,
            models,
            agent,
            auth,
            dispatcher: Arc::new(dispatcher),
            sessions,
            subagents,
            supervisor,
            cron,
            backup: backup_service,
            updater: Arc::default(),
            kanban,
            oracle,
            api: Arc::default(),
            chat,
            supervisor_loop: Arc::new(Mutex::new(Some(supervisor_loop))),
            ws: WsConfig::default(),
            watchdog,
            connections: ConnGauge::default(),
            shutdown,
            db_path,
            curator,
            memory_curator,
            semantic: None,
            secrets,
            governance,
        }
    }

    /// The MCP service (server list, tests, activation, pool), when the state has extensions.
    pub fn mcp_service(&self) -> Option<Arc<McpService>> {
        self.sessions
            .extensions
            .as_ref()
            .and_then(|e| e.mcp().cloned())
    }

    /// Takes the loop that owns the running turns (once: later calls give
    /// `None`). It must be driven (`SupervisorLoop::run`) for as long as the
    /// server runs, or no turn ever starts; it ends after `shutdown` is
    /// cancelled and the turns have wound down. `main` runs it in its task
    /// set; test servers spawn it.
    pub fn take_supervisor_loop(&self) -> Option<SupervisorLoop> {
        self.supervisor_loop
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
    }

    /// Builds the state with a real agent: `LlmClient` from `config.llm`
    /// (key read through `config.llm_api_key(home)`) over the SQLite store.
    pub fn build(store: Store, config: Arc<Config>, home: &Path) -> AppState {
        AppState::build_with_watchdog(store, config, home, Watchdog::new(DEFAULT_RSS_LIMIT_BYTES))
    }

    /// Like [`AppState::build`] with a given memory watchdog. Bare state: no tools and no
    /// skills or memory (those come with [`AppState::build_with_tools`]).
    pub fn build_with_watchdog(
        store: Store,
        config: Arc<Config>,
        home: &Path,
        watchdog: Watchdog,
    ) -> AppState {
        let secrets = crate::secrets::Secrets::install(config.clone(), home);
        let models = Arc::new(ModelsLive::new(&config, home));
        let agent = Agent::new(
            models.provider().expect("a router"),
            Arc::new(store.clone()),
            ToolRegistry::new(),
        )
        .with_context(Arc::new(crate::context::ServerContext {
            store: store.clone(),
            config: config.clone(),
        }))
        .with_compaction_observer(crate::context::observer(Logger::stderr()));
        let (journal, mut agent) = Journal::attach(&store, &config, agent);
        if config.security.redact_tool_output {
            agent = agent
                .with_output_redactor(secrets.redact_fn())
                // An explicit read of a past conversation is the user's own words: the secrets the
                // server knows are masked, the shapes are left (as `session_search` always did).
                .with_known_only_redaction(
                    secrets.known_only_fn(),
                    vec!["session_search".to_owned()],
                );
        }
        AppState::with_secrets(
            store,
            config,
            Arc::new(agent),
            watchdog,
            secrets,
            models,
            journal,
        )
    }

    /// Like [`AppState::build`] with the tools offered to the model: the
    /// internal `clarify` tool and, given the daemon's client, the proxy
    /// tools (`read_file` … `web_fetch`), `execute_code` and, with a search
    /// key, `web_search`. Only `web_search` runs in the server itself; the
    /// others forward to the daemon. With `tools: None`, `web_search` and
    /// `web_fetch` (one approval per site) are still offered, both run by the server. Approvals and questions go
    /// through the session layer's cards.
    ///
    /// Skills and memory (prompt block and tools `skills_list`, `skill_view`,
    /// `memory`) are served by the server itself: offered to new sessions
    /// even with `tools: None`.
    ///
    /// The tools a session is offered are frozen when it is created (see
    /// `SessionLayer::frozen_tool_names`): `tools: None` (tools off) or a
    /// daemon that is unreachable then gives a session without tools.
    /// `config.tools` sets the approval timeout (clamped to 10..=600 s), the
    /// `always` list (exact `pattern_key`s, at most 64) and the default
    /// `shell_exec` timeout.
    pub fn build_with_tools(
        store: Store,
        config: Arc<Config>,
        home: &Path,
        tools: Option<Arc<ToolClient>>,
    ) -> AppState {
        AppState::build_with_tools_watchdog(
            store,
            config,
            home,
            tools,
            Watchdog::new(DEFAULT_RSS_LIMIT_BYTES),
        )
    }

    /// Like [`AppState::build_with_tools`] with a given memory watchdog.
    pub fn build_with_tools_watchdog(
        store: Store,
        config: Arc<Config>,
        home: &Path,
        tools: Option<Arc<ToolClient>>,
        watchdog: Watchdog,
    ) -> AppState {
        AppState::build_full(store, config, home, tools, None, None, true, watchdog)
    }

    /// Like [`AppState::build_with_tools`], with the client of the MCP daemon (stdio servers,
    /// see [`connect_mcp`]). With `mcp.enabled` the MCP pool is built (nothing starts before
    /// a call or a test) and the agent resolves the `mcp__…` tools frozen in the sessions;
    /// without a daemon client the stdio servers are unavailable, HTTP ones still work.
    ///
    /// The activation state (`extension_state`) is loaded before this returns: until then
    /// every MCP server counts as disabled, so a server disabled before a restart is never
    /// called by a session that froze its tools earlier.
    pub async fn build_with_mcp(
        store: Store,
        config: Arc<Config>,
        home: &Path,
        tools: Option<Arc<ToolClient>>,
        mcp: Option<Arc<McpDaemonClient>>,
    ) -> AppState {
        AppState::build_with_local(store, config, home, tools, mcp, None).await
    }

    /// Like [`AppState::build_with_mcp`], with the tools of a folder of this machine
    /// ([`neo_tools::local`]) when there is no tool daemon client: what `neo acp` gives an editor. They are
    /// ignored when `tools` is there, so a sandbox that is set up is never bypassed by accident.
    pub async fn build_with_local(
        store: Store,
        config: Arc<Config>,
        home: &Path,
        tools: Option<Arc<ToolClient>>,
        mcp: Option<Arc<McpDaemonClient>>,
        local: Option<Arc<Local>>,
    ) -> AppState {
        AppState::build_loaded(store, config, home, tools, mcp, local, true).await
    }

    /// The conversation alone: no files, no commands, no web (`neo acp --tools none`, `neo commit`).
    pub async fn build_talk_only(
        store: Store,
        config: Arc<Config>,
        home: &Path,
        mcp: Option<Arc<McpDaemonClient>>,
    ) -> AppState {
        AppState::build_loaded(store, config, home, None, mcp, None, false).await
    }

    async fn build_loaded(
        store: Store,
        config: Arc<Config>,
        home: &Path,
        tools: Option<Arc<ToolClient>>,
        mcp: Option<Arc<McpDaemonClient>>,
        local: Option<Arc<Local>>,
        web: bool,
    ) -> AppState {
        let dog = Watchdog::new(DEFAULT_RSS_LIMIT_BYTES);
        let state = AppState::build_full(store, config, home, tools, mcp, local, web, dog);
        if let Some(m) = state.mcp_service() {
            m.load_state().await;
        }
        state
    }

    /// `web`: without a tool daemon, the tools of the web are offered all the same, run by this process.
    #[allow(clippy::too_many_arguments)]
    fn build_full(
        store: Store,
        config: Arc<Config>,
        home: &Path,
        tools: Option<Arc<ToolClient>>,
        mcp: Option<Arc<McpDaemonClient>>,
        local: Option<Arc<Local>>,
        web: bool,
        watchdog: Watchdog,
    ) -> AppState {
        neo_core::model_catalog::use_home(home);
        let local = local.filter(|_| tools.is_none());
        let secrets = crate::secrets::Secrets::install(config.clone(), home);
        let interaction = Arc::new(ServerInteraction::new(SessionRegistry::new(
            methods::REGISTRY_CAP,
        )));
        let t = &config.tools;
        interaction.set_policy(config.approval_policy());
        interaction.set_approval_timeout(Duration::from_secs(t.approval_timeout_s.clamp(
            *neo_store::config::APPROVAL_TIMEOUT_RANGE.start(),
            *neo_store::config::APPROVAL_TIMEOUT_RANGE.end(),
        )));
        interaction.allow_always(
            t.allow
                .always
                .iter()
                .take(neo_store::config::MAX_ALWAYS_ENTRIES)
                .cloned(),
        );
        let kanban_hub = Arc::new(crate::kanban::KanbanHub::default());
        let roots = Arc::new(crate::roots::Roots::new(declared_roots(&config)));
        let roots_view: Arc<dyn RootsView> = roots.clone();
        let live = crate::config_tool::LiveReload::new(&config);
        let link = Arc::new(crate::agent_tools::AgentLink::default());
        let semantic = tools.clone().and_then(|client| {
            let (home, redact) = (home.to_path_buf(), secrets.redact_fn());
            crate::semantic::Semantic::new(config.clone(), home, store.clone(), client, redact)
        });
        let mut registry = ToolRegistry::new();
        let mut subagents = None;
        let computers = Arc::new(crate::computer::Computers::new(
            tools.clone(),
            config.clone(),
            roots_view.clone(),
        ));
        link.bind_computers(&computers);
        let place = crate::system_prompt::Place::detect(
            &config.data_dir,
            local.is_some(),
            tools.is_some(),
            &config.tools,
        );
        // Tools off (`None`): nothing of this is registered, `clarify` included.
        if let Some(client) = &tools {
            registry.register(Box::new(ClarifyTool::new(interaction.clone())));
            // Background processes and pty: the daemon gets the human's policy with
            // every call; nothing is offered while `tools.process.enabled` is false.
            let proc_policy = ProcPolicy {
                enabled: t.process.enabled,
                max_session: t.process.max_per_session,
                max_total: t.process.max_total,
                lifetime_s: t.process.max_lifetime_s,
                pty: t.process.pty,
            };
            // Guards of the text file tools and snapshots before writes.
            let file_policy = file_policy(&config);
            let site_policy = site_policy(&config);
            // Python and Node environments per profile and project (never per session).
            let env_scope: Option<Arc<dyn neo_tools::proxy::EnvScope>> =
                (t.envs || config.code.enabled).then(|| {
                    let e = crate::envs::ProjectEnvs::with_projects(
                        store.clone(),
                        t.envs,
                        Some(secrets.clone()),
                    );
                    Arc::new(e) as _
                });
            let meaning = semantic
                .clone()
                .map(|s| s as Arc<dyn neo_tools::proxy::ByMeaning>);
            for p in
                proxy_tools_with_roots(client.clone(), t.shell.timeout_s, Some(roots_view.clone()))
            {
                let p = p
                    .with_net(t.network.clone())
                    .with_proc(proc_policy.clone())
                    .with_caps(t.limits)
                    .with_files(file_policy.clone())
                    .with_site(site_policy.clone())
                    .with_meaning(meaning.clone())
                    .with_compact_output(t.shell.compact_output)
                    .with_cli_hint(
                        !t.credentials.is_empty() || any_profile_declares_credentials(&config),
                    );
                let p = match &env_scope {
                    Some(e) => p.with_env_scope(e.clone()),
                    None => p,
                };
                registry.register(Box::new(p));
            }
            if t.code_intel.enabled {
                registry.register(Box::new(ProxyTool::code_intel_tool(
                    client.clone(),
                    Some(roots_view.clone()),
                )));
            }
            if t.checkpoints.enabled {
                registry.register(Box::new(ProxyTool::checkpoint_tool(
                    client.clone(),
                    file_policy.clone(),
                    Some(roots_view.clone()),
                )));
            }
            if t.process.enabled {
                registry.register(Box::new(ProxyTool::process_tool(
                    client.clone(),
                    proc_policy.clone(),
                    Some(roots_view.clone()),
                )));
            }
            // Runs in the daemon; its script's tool calls come back to this
            // agent (one decision point, see `neo_tools::code`).
            let code_tool = ExecuteCodeTool::new(client.clone())
                .with_roots(roots_view.clone())
                .with_net(t.network.clone())
                .with_caps(t.limits)
                .with_state(t.code_state)
                .with_mcp_code(t.mcp_code_mode);
            registry.register(Box::new(match &env_scope {
                Some(e) => code_tool.with_env_scope(e.clone()),
                None => code_tool,
            }));
            // Commands that run with credentials (`cli_run`): only when some are declared.
            let specs: Vec<CliSpec> = t
                .credentials
                .iter()
                .map(|(name, e)| CliSpec {
                    name: name.clone(),
                    program: e.program.clone(),
                    allow: e.allow.clone(),
                    deny: e.deny.clone(),
                    read: e.read.clone(),
                    deny_write: e.deny_write.clone(),
                    timeout_s: e.timeout_s,
                })
                .collect();
            // A profile may declare commands of its own (`tools.credentials` of its `config.yaml`).
            // When one does at startup, the tool is built per-session (catalog of the profile
            // frozen with the session) and exists even without a global command; otherwise it is
            // exactly what it was. A first declaration written later needs a restart.
            let secrets = Arc::new(ConfigSecrets {
                config: config.clone(),
                home: home.to_path_buf(),
                policies: Some(interaction.policies()),
            });
            if any_profile_declares_credentials(&config) {
                let cli = CliTool::new_with_profiles(
                    client.clone(),
                    specs,
                    secrets,
                    Arc::new(ProfileCommands {
                        policies: interaction.policies(),
                    }),
                );
                registry.register(Box::new(
                    cli.with_caps(t.limits)
                        .with_audit(cli_audit(Logger::stderr())),
                ));
            } else if let Some(cli) = CliTool::new(client.clone(), specs, secrets) {
                registry.register(Box::new(
                    cli.with_caps(t.limits)
                        .with_audit(cli_audit(Logger::stderr())),
                ));
            }
            // Run by the server itself; offered only when some provider of `web.search` can serve
            // (a key, or the URL of a SearXNG instance): the first, then its fallbacks in order.
            register_web_search(&mut registry, &config, home);
            // Page text with a short cache, through the daemon's `web_fetch`: opt-in.
            if config.web.extract.enabled {
                registry.register(Box::new(
                    crate::agent_tools::web_extract::WebExtractTool::new(
                        client.clone(),
                        store.clone(),
                        link.clone(),
                        config.clone(),
                    ),
                ));
            }
            // A real browser, run by the daemon in its isolation: opt-in.
            if config.web.browser.enabled {
                registry.register(Box::new(crate::agent_tools::browser::BrowserTool::new(
                    client.clone(),
                    store.clone(),
                    config.clone(),
                    roots_view.clone(),
                )));
            }
            // A screen of its own, run by the daemon as the browser is, or the one the person lends: opt-in.
            if computers.has_desktop() || computers.may_share() {
                registry.register(Box::new(crate::agent_tools::computer::ComputerTool::new(
                    computers.clone(),
                    interaction.clone(),
                    store.clone(),
                    config.clone(),
                )));
            }
            // Image analysis: only when the usage `vision` names a model declared with
            // `supports_vision: true` (a profile's slot refines it at call time).
            if crate::agent_tools::vision::available(&config) {
                registry.register(Box::new(crate::agent_tools::vision::VisionTool::new(
                    crate::agent_tools::vision::Files::Daemon(client.clone()),
                    store.clone(),
                    link.clone(),
                    config.clone(),
                    roots_view.clone(),
                )));
            }
            // Image generation: only when the usage `image` names a model whose provider
            // is openai-compatible and has its key. Each image asks for approval (a cost).
            if crate::agent_tools::image_generate::available(&config, home) {
                registry.register(Box::new(
                    crate::agent_tools::image_generate::ImageGenerateTool::new(
                        client.clone(),
                        store.clone(),
                        link.clone(),
                        config.clone(),
                        home.to_path_buf(),
                        roots_view.clone(),
                    ),
                ));
            }
            // Video generation: same model as images, on the usage `video` (asynchronous API).
            if crate::agent_tools::video_generate::available(&config, home) {
                registry.register(Box::new(
                    crate::agent_tools::video_generate::VideoGenerateTool::new(
                        client.clone(),
                        store.clone(),
                        link.clone(),
                        config.clone(),
                        home.to_path_buf(),
                        roots_view.clone(),
                    ),
                ));
            }
            // Text to speech: only when the usage `speech` names a usable model. Each call asks.
            if crate::agent_tools::text_to_speech::available(&config, home) {
                registry.register(Box::new(
                    crate::agent_tools::text_to_speech::TextToSpeechTool::new(
                        client.clone(),
                        store.clone(),
                        link.clone(),
                        config.clone(),
                        home.to_path_buf(),
                        roots_view.clone(),
                    ),
                ));
            }
            // X search by xAI's API: only with the xAI key.
            if let Some(key) = config.x_search_key(home) {
                registry.register(Box::new(neo_tools::x_search::XSearchTool::new(
                    key,
                    &config.web.x_search.model,
                    config.web.x_search.timeout_s,
                )));
            }
            // Children run in this process with the tools above (bound to
            // the agent once it exists, see `assemble`).
            let worktrees: Option<Arc<dyn crate::subagents::Worktrees>> =
                config.delegation.worktrees.then(|| {
                    Arc::new(crate::subagents::worktree::GitWorktrees::new(
                        client.clone(),
                    )) as Arc<dyn crate::subagents::Worktrees>
                });
            let sub = delegation_tools(
                &mut registry,
                interaction.clone(),
                &config,
                &store,
                home,
                place.clone(),
                worktrees,
            );
            sub.bind_tools(client.clone());
            subagents = Some(sub);
            if config.code.enabled {
                registry.register(Box::new(crate::code::tool::CodeRemoteTool::new(
                    link.clone(),
                )));
                registry.register(Box::new(crate::code::tool::CodeReviewTool::new(
                    link.clone(),
                )));
                registry.register(Box::new(crate::code::tool::ReviewCommentsTool::new(
                    link.clone(),
                )));
            }
            // The board tools (workers and orchestrator): run by the server itself, but part of the
            // tools: with tools off (`None`) nothing at all is registered.
            let kanban_site = site_policy;
            for t in crate::kanban::tools::tools(
                &store,
                &kanban_hub,
                config.data_dir.clone(),
                kanban_site,
                config.kanban.attachment_max_bytes,
                &link,
            ) {
                registry.register(t);
            }
            // The agent edits its own config.yaml (card at each write, protected floor, see
            // `config_tool`): part of the tools, like the board tools.
            registry.register(crate::role_gate::gate(
                Box::new(crate::config_tool::ConfigTool::new(
                    home.to_path_buf(),
                    live.clone(),
                    Logger::stderr(),
                )),
                &store,
                &link,
            ));
            // History search, scheduled jobs and the tool catalog: served by the server itself,
            // with the tools like `config`.
            for t in crate::agent_tools::tools(&store, &link, &config, interaction.clone()) {
                registry.register(crate::role_gate::gate(t, &store, &link));
            }
        }
        // A folder of this machine, open in an editor: its files and commands, and what the server itself serves.
        if let Some(local) = &local {
            registry.register(Box::new(ClarifyTool::new(interaction.clone())));
            if config.tools.code_intel.enabled {
                let code = &config.tools.code_intel;
                local.allow_code_intel(code.language_server, code.language_server_unsandboxed);
            }
            for t in local.tools() {
                registry.register(t);
            }
            if let Some(t) = local.script_tool(config.tools.code_state, config.tools.mcp_code_mode)
            {
                registry.register(t);
            }
            // No worktrees there: they are made by the tool daemon.
            if local.delegates() {
                subagents = Some(delegation_tools(
                    &mut registry,
                    interaction.clone(),
                    &config,
                    &store,
                    home,
                    place.clone(),
                    None,
                ));
            }
            if crate::agent_tools::vision::available(&config) {
                registry.register(Box::new(crate::agent_tools::vision::VisionTool::new(
                    crate::agent_tools::vision::Files::Local(local.clone()),
                    store.clone(),
                    link.clone(),
                    config.clone(),
                    roots_view.clone(),
                )));
            }
            for t in crate::agent_tools::tools(&store, &link, &config, interaction.clone()) {
                registry.register(crate::role_gate::gate(t, &store, &link));
            }
        }
        // The web needs neither files nor commands: without a daemon, this process searches and reads by itself.
        // Pages then ask for an approval per site (threat T6).
        if tools.is_none() && web {
            register_web_search(&mut registry, &config, home);
            registry.register(Box::new(WebFetchTool::new(site_policy(&config))));
        }
        // Skills and memory do not depend on the daemon nor on `tools.enabled`.
        let mut ext = Extensions::new(store.clone(), &config, home);
        let mcp = McpService::new(store.clone(), &config, home, mcp);
        mcp.set_files(tools.clone());
        mcp.set_host(crate::extensions::mcp_host::ServerMcpHost::new(
            interaction.clone(),
            link.clone(),
            store.clone(),
            config.clone(),
            Logger::stderr(),
        ));
        let dynamic = mcp.dynamic_tools();
        ext.set_mcp(mcp);
        let extensions = Arc::new(ext);
        extensions.register_tools(&mut registry);
        // Oracle's tools (see `crate::oracle`): served by the server itself (the store and background turns, never
        // the host), offered only to Oracle's own sessions; Oracle is opt-in, so independent of the daemon.
        for t in crate::oracle::tools::tools(&link) {
            registry.register(t);
        }
        // The agent may propose a profile (card with everything shown): opt-in, independent of the daemon.
        if config.profiles.agent_create {
            registry.register(crate::role_gate::gate(
                Box::new(ProfileCreateTool::new(
                    agents_registry(&config),
                    config.effective_models().into_keys().collect(),
                )),
                &store,
                &link,
            ));
            registry.register(crate::role_gate::gate(
                Box::new(ProfileUpdateTool::new(
                    ProfileRegistry::new(config.data_dir.clone()),
                    config.effective_models().into_keys().collect(),
                )),
                &store,
                &link,
            ));
            // Same opt-in: who sees a project is as persistent as a profile.
            registry.register(crate::role_gate::gate(
                Box::new(ProjectShareTool::new(
                    store.clone(),
                    ProfileRegistry::new(config.data_dir.clone()),
                )),
                &store,
                &link,
            ));
        }
        let models = Arc::new(ModelsLive::new(&config, home));
        let mut agent = Agent::new(
            models.provider().expect("a router"),
            Arc::new(store.clone()),
            registry,
        )
        .with_context(Arc::new(crate::context::ServerContext {
            store: store.clone(),
            config: config.clone(),
        }))
        .with_compaction_observer(crate::context::observer(Logger::stderr()))
        .with_max_tool_rounds(config.tools.max_rounds)
        .with_rate_limit_retry(true)
        .with_rate_limit_bounds(
            config.fallback.rate_limit_retries,
            config.fallback.rate_limit_max_wait_secs,
        )
        .with_transient_retries(config.fallback.transient_retries)
        .with_taint(
            config.security.taint_policy(),
            config.security.taint_tools.clone(),
        );
        if config.security.redact_tool_output {
            agent = agent
                .with_output_redactor(secrets.redact_fn())
                // An explicit read of a past conversation is the user's own words: the secrets the
                // server knows are masked, the shapes are left (as `session_search` always did).
                .with_known_only_redaction(
                    secrets.known_only_fn(),
                    vec!["session_search".to_owned()],
                );
        }
        // Hooks declared by the human run in the tool daemon: nothing without it. Those a mod PROPOSED and the
        // human added (plugins/mod-hooks.json) join them here, at startup, for an active and unchanged plugin.
        let mut hooks_cfg = config.hooks.clone();
        let from_mods = crate::plugins::mod_state::merge_into(
            &mut hooks_cfg,
            &crate::plugins::mod_state::approved_for_startup(
                &config.data_dir,
                &config.plugins,
                config.mcp.allow_launchers,
            ),
        );
        if from_mods > 0 {
            Logger::stderr().info(&format!("hooks: {from_mods} added from interface mods"));
        }
        match (&tools, hooks_cfg.is_empty()) {
            (Some(client), false) => {
                let plan_modes = agent.plan_modes().clone();
                agent = agent.with_hooks(Arc::new(crate::hooks::Hooks(Arc::new(
                    crate::hooks::HookRunner::new(
                        client.clone(),
                        hooks_cfg.clone(),
                        config.tools.network.clone(),
                        secrets.redact_fn(),
                        Logger::stderr(),
                        Arc::new(crate::hooks::StoreEnv(store.clone())),
                    )
                    .with_profile_rights(roots_view.clone(), interaction.policies())
                    .with_plan_modes(plan_modes),
                ))));
                Logger::stderr().info(&format!(
                    "hooks: declared pre_tool_call={} post_tool_call={} turn_end={} session_start={} session_end={} post_compact={} pre_llm_call={} notification={} plan_approved={} (allow_modify={}, on_timeout={})",
                    hooks_cfg.pre_tool_call.len(),
                    hooks_cfg.post_tool_call.len(),
                    hooks_cfg.turn_end.len(),
                    hooks_cfg.session_start.len(),
                    hooks_cfg.session_end.len(),
                    hooks_cfg.post_compact.len(),
                    hooks_cfg.pre_llm_call.len(),
                    hooks_cfg.notification.len(),
                    hooks_cfg.plan_approved.len(),
                    hooks_cfg.allow_modify,
                    hooks_cfg.on_timeout,
                ));
            }
            (None, false) => Logger::stderr()
                .warn("hooks are declared but tools are off (tools.enabled): they do not run"),
            _ => {}
        }
        if let Some(d) = dynamic {
            agent = agent.with_dynamic_tools(d);
        }
        // `routing.plan`: a stronger model drafts the plan while the session is in plan mode.
        agent = agent.with_plan_model(config.routing.plan.clone());
        // `routing.auto`: a router model picks the model of each turn of a session (or sub-agent) that
        // chose the routing alias; nothing changes for the others.
        if config.routing.auto.is_some() {
            agent = agent.with_turn_router(Arc::new(crate::auto_router::AutoRouter::new(
                store.clone(),
                config.clone(),
            )));
        }
        // Lazy tools (`tools.lazy`): left out of the list sent to the model, see `agent_tools::tool_search`.
        agent = agent.with_lazy_tools(config.tools.lazy.clone());
        // Code Mode for MCP (`tools.mcp_code_mode`): `execute_code` scripts may call MCP tools.
        agent = agent.with_mcp_code_mode(config.tools.mcp_code_mode);
        // Recalled memory (external provider): nothing happens without one.
        // Plus le `bootstrap` des plugins actifs, qui survit à la compaction (message système de chaque tour).
        agent = agent.with_turn_context(Arc::new(crate::extensions::CombinedTurnContext(vec![
            Arc::new(crate::extensions::PluginBootstrapContext(
                extensions.clone(),
            )),
            Arc::new(crate::extensions::MemoryTurnContext(extensions.clone())),
        ])));
        // Budgets of config.yaml (`budget:`): per turn and per day, global or per profile.
        if !config.budget.limits.is_empty() || !config.budget.profiles.is_empty() {
            // One line for all of them: the CLI prints it before every command.
            let unpriced = crate::budget::ServerBudget::unpriced_models(&config);
            if !unpriced.is_empty() {
                Logger::stderr().warn(&format!(
                    "budget: no price for {}: a dollar ceiling cannot count them (set price_input/price_output)",
                    unpriced.join(", ")
                ));
            }
            agent = agent.with_budget_policy(Arc::new(crate::budget::ServerBudget::new(
                store.clone(),
                config.clone(),
            )));
        }
        let (journal, agent) = Journal::attach(&store, &config, agent);
        let agent = Arc::new(agent);
        let mut state = AppState::assemble(
            store,
            config,
            agent,
            watchdog,
            interaction,
            tools,
            local,
            subagents,
            Some(extensions),
            kanban_hub,
            live,
            roots,
            link,
            secrets,
            models,
            journal,
        );
        state.semantic = semantic;
        state
    }
}

/// What records the turns of an agent: its durable runs and its traces.
#[derive(Default)]
struct Journal {
    runs: Option<Arc<crate::runs::Runs>>,
    tracing: Option<Arc<crate::tracing::Tracing>>,
}

impl Journal {
    fn attach(store: &Store, config: &Config, agent: Agent) -> (Journal, Agent) {
        let runs = crate::runs::Runs::new(store.clone(), Logger::stderr());
        runs.in_folder(&config.data_dir);
        let export = crate::telemetry::Telemetry::start(config, config.data_dir.clone());
        let tracing = crate::tracing::Tracing::new(store.clone(), config, export, runs.owners());
        let mut agent = agent.with_run_journal(runs.clone());
        if let Some(t) = &tracing {
            agent = agent.with_trace_source(t.clone());
        }
        (
            Journal {
                runs: Some(runs),
                tracing,
            },
            agent,
        )
    }
}

/// `models.allowed` of the profile of each session, read by the agent before every model call.
struct ServerRoutes(Arc<crate::policy::SessionPolicies>, Arc<Config>);

#[async_trait::async_trait]
impl neo_core::llm::RoutePolicy for ServerRoutes {
    async fn paid_by_own_key(&self, session: &str, model: &str) -> bool {
        match self.0.model_keys.get() {
            Some(keys) => keys.paid_by_own(session, model).await,
            None => false,
        }
    }

    async fn own_keys(&self, session: &str) -> BTreeMap<String, neo_core::llm::KeyChoice> {
        match self.0.model_keys.get() {
            Some(keys) => keys.keys(session).await,
            None => BTreeMap::new(),
        }
    }

    fn allowed_models(&self, session: &str) -> Option<Vec<String>> {
        let mut list = self.0.effective(session).allowed_models.clone()?;
        // Allowing the routing alias (`routing.auto`) allows the models of its tiers: they are what
        // the turn actually runs on.
        if let Some(a) = self
            .1
            .routing
            .auto
            .as_ref()
            .filter(|a| list.contains(&a.alias))
        {
            for m in [&a.simple, &a.intermediate, &a.complex] {
                if !list.contains(m) {
                    list.push(m.clone());
                }
            }
        }
        Some(list)
    }
}

/// The client of the tool daemon, when `tools.enabled`; `None` otherwise (no
/// tools at all). It connects in the background and reconnects on its own:
/// this waits at most `wait` for the first connection, only so that the
/// startup log (and the first sessions) tell whether the daemon is there. A
/// daemon that is not reachable does not stop the server; sessions created
/// while it is down have no tools, later ones have them once it is back.
pub async fn connect_tools(
    config: &Config,
    home: &Path,
    wait: Duration,
) -> Option<Arc<ToolClient>> {
    if !config.tools.enabled {
        return None;
    }
    // Read secrets from .env for tools.secrets_passthrough
    let mut env_secrets: std::collections::BTreeMap<String, String> = config
        .tools
        .secrets_passthrough
        .iter()
        .filter_map(|key| neo_store::config::read_env_secret(home, key).map(|v| (key.clone(), v)))
        .collect();
    // Enterprise package registries: their variables reach every shell_exec / execute_code call.
    match config
        .registries
        .env(|k| neo_store::config::read_env_secret(home, k))
    {
        Ok((vars, _)) => env_secrets.extend(vars),
        Err(m) => eprintln!("neo-server: warning: {m}; tools use the default registries"),
    }
    let caps = neo_tools::client::ClientCaps::default();
    // The Helm chart says by these variables where the daemons of the other pods answer (`tools.mode`): changing the
    // mode then takes no change of the config.yaml of the volume.
    let from_chart = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    let profile_socket = from_chart("NEO_TOOLS_PROFILE_SOCKET")
        .filter(|t| t.starts_with('/') && t.matches("{profile}").count() == 1)
        .or_else(|| config.tools.profile_socket.clone());
    let client = match &profile_socket {
        // One daemon per profile, each under its own Linux user (docs/fr/contributing/notes/workspaces.md).
        Some(template) => ToolClient::connect_per_profile_with(
            &config.tools.socket,
            template,
            config.tools.provisioner_socket.clone(),
            caps.clone(),
            env_secrets.clone(),
        ),
        None => ToolClient::connect_with_secrets(
            &config.tools.socket,
            caps.clone(),
            env_secrets.clone(),
        ),
    };
    let client = match from_chart("NEO_TOOLS_AGENT_SERVICE") {
        Some(service) => client.with_agent_pods(service),
        None => client,
    };
    // PHASE DE DÉVELOPPEMENT : les profils de `tools.root_profiles` travaillent sous root (docs/fr/contributing/security/root-tools.md).
    let client = match (
        &config.tools.root_socket,
        config.tools.root_profiles.is_empty(),
    ) {
        (Some(socket), false) => {
            eprintln!(
                "neo-server: warning: tools.root_profiles {:?}: the tools of these profiles run as ROOT on the host (development mode)",
                config.tools.root_profiles
            );
            client.with_root_route(
                socket,
                config.tools.root_profiles.clone(),
                caps,
                env_secrets,
            )
        }
        _ => client,
    };
    let client = Arc::new(client);
    let deadline = tokio::time::Instant::now() + wait;
    while !client.is_available() && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    Some(client)
}

/// The client of the MCP daemon (`mcp.socket`), when `mcp.enabled`; `None` otherwise. Like
/// [`connect_tools`]: it connects in the background, this waits at most `wait` for the first
/// connection (for the startup log); an unreachable daemon only makes the stdio servers
/// unavailable until it is back.
/// The guards of the text file tools (`tools.files`) and the snapshots before writes (`tools.checkpoints`).
pub fn file_policy(config: &Config) -> FilePolicy {
    let t = &config.tools;
    FilePolicy {
        read_before_write: t.files.read_before_write,
        refuse_binary: t.files.refuse_binary,
        fuzzy_patch: t.files.fuzzy_patch,
        syntax_check: t.files.syntax_check,
        multi_patch: t.files.multi_patch,
        checkpoints: t.checkpoints.enabled.then_some(CpLimits {
            max_n: t.checkpoints.max_per_session,
            max_bytes: t.checkpoints.max_bytes,
        }),
    }
}

/// `web_search`, run by the server itself; offered only when some provider of `web.search` can serve (a key, or
/// the URL of a SearXNG instance): the first, then its fallbacks in order.
/// `delegate_task`, `explore` and, when turned on, `fan_out` and `workflow`, with the registry of the
/// children they start.
fn delegation_tools(
    registry: &mut ToolRegistry,
    interaction: Arc<ServerInteraction>,
    config: &Arc<Config>,
    store: &Store,
    home: &Path,
    place: crate::system_prompt::Place,
    worktrees: Option<Arc<dyn crate::subagents::Worktrees>>,
) -> Arc<SubagentRegistry> {
    let sub = Arc::new(
        SubagentRegistry::new(interaction, config.delegation.max_children)
            .with_llm_concurrency(config.delegation.llm_concurrency),
    );
    sub.set_explore_rounds(config.delegation.explore_rounds);
    sub.set_max_rounds(config.delegation.max_rounds);
    sub.set_child_timeout(Duration::from_secs(config.delegation.child_timeout_s));
    sub.set_fallback(config.delegation.fallback);
    sub.bind_store(store.clone());
    sub.bind_agents(home.to_path_buf());
    sub.bind_place(place);
    if let Some(w) = worktrees {
        sub.bind_worktrees(w);
    }
    registry.register(Box::new(DelegateTaskTool::new(sub.clone())));
    registry.register(Box::new(crate::subagents::explore::ExploreTool::new(
        sub.clone(),
    )));
    if config.delegation.fan_out.enabled {
        let service = Arc::new(crate::fan_out::FanOutService::new(
            sub.clone(),
            config.delegation.fan_out.clone(),
        ));
        sub.bind_fan_out(&service);
        registry.register(Box::new(crate::fan_out::FanOutTool::new(
            service,
            store.clone(),
            config.clone(),
        )));
    }
    if config.delegation.workflow.enabled {
        let service = Arc::new(crate::workflow::WorkflowService::new(
            sub.clone(),
            config.delegation.workflow.clone(),
        ));
        sub.bind_workflows(&service);
        registry.register(Box::new(crate::workflow::WorkflowTool::new(
            service,
            store.clone(),
            config.clone(),
        )));
    }
    sub
}

fn register_web_search(registry: &mut ToolRegistry, config: &Config, home: &Path) {
    let backends: Vec<_> = config
        .web_search_backends(home)
        .into_iter()
        .filter_map(|b| {
            neo_tools::web_search::backend_from_parts(
                &b.provider,
                b.key,
                b.url.as_deref(),
                b.allow_private,
            )
        })
        .collect();
    if backends.is_empty() {
        return;
    }
    registry.register(Box::new(
        WebSearchTool::with_backends(backends).with_site(site_policy(config)),
    ));
}

/// `web.policy` (validated by `Config::load`): none when both lists are empty.
fn site_policy(config: &Config) -> Option<Arc<neo_core::site_policy::SitePolicy>> {
    let policy = config.web.policy.build().ok()?;
    (!policy.is_empty()).then(|| Arc::new(policy))
}

pub async fn connect_mcp(config: &Config, wait: Duration) -> Option<Arc<McpDaemonClient>> {
    if !config.mcp.enabled {
        return None;
    }
    let client = Arc::new(McpDaemonClient::connect(&config.mcp.socket));
    client.wait_ready(wait).await;
    Some(client)
}

/// Journalise les transitions de la chaîne de secours : textes fixes et noms de
/// modèles déclarés seulement, jamais de clé, d'URL ni de corps de réponse
/// (voir `log.rs`). Au plus une ligne par seconde.
pub(crate) fn fallback_observer(log: Logger) -> FallbackObserver {
    let throttle = RateLimitedWarn::new(Duration::from_secs(1));
    Arc::new(move |e| {
        let line = match e {
            FallbackEvent::Switched { from, to, reason } => {
                format!("model {from} failed ({reason}); retrying with {to}")
            }
            FallbackEvent::Skipped { model, why } => {
                format!("fallback model {model} not tried ({why})")
            }
            FallbackEvent::Exhausted { tried, reason } => format!(
                "every model in the fallback chain failed (last: {reason}; {} tried: {})",
                tried.len(),
                tried.join(", ")
            ),
        };
        throttle.warn(&log, &line);
    })
}

/// Audit log of `cli_run`: one line per refused, run or failed call, with the configured command
/// name and the matched `allow` prefix only (words from the config, never an argument, a secret or
/// an output: see `log.rs`). Not throttled: every action on a remote service must leave a trace.
pub(crate) fn cli_audit(log: Logger) -> CliAudit {
    Arc::new(move |e| {
        let line = match e {
            CliEvent::Refused { command, reason } if command.is_empty() => {
                format!("cli_run refused ({reason})")
            }
            CliEvent::Refused { command, reason } => {
                format!("cli_run {command} refused ({reason})")
            }
            CliEvent::Done {
                command,
                prefix,
                ok: true,
            } => format!("cli_run {command} {prefix}: ok"),
            CliEvent::Done {
                command,
                prefix,
                ok: false,
            } => format!("cli_run {command} {prefix}: failed"),
            CliEvent::Failed { command, prefix } => {
                format!("cli_run {command} {prefix}: could not run")
            }
        };
        match e {
            CliEvent::Done { ok: true, .. } => log.info(&line),
            _ => log.warn(&line),
        }
    })
}

/// Secrets of the credentialed commands, read from `.env` (then the process environment) at each
/// call; nothing is kept.
struct ConfigSecrets {
    config: Arc<Config>,
    home: PathBuf,
    policies: Option<Arc<crate::policy::SessionPolicies>>,
}

/// Variables of `tools.credentials` that stand for the own sign-in of the person, and the forge of each.
const PERSONAL_SIGN_INS: [(&str, &str); 2] = [
    ("CODE_GITHUB_TOKEN", "github"),
    ("CODE_GITLAB_TOKEN", "gitlab"),
];

impl ConfigSecrets {
    /// Resolves the `${NAME}` of `declared`. The ones of [`PERSONAL_SIGN_INS`] are left as written, for
    /// [`CliSecrets::env_for`] to fill in per person: they are never read from the server's secrets.
    fn resolve(
        &self,
        declared: &BTreeMap<String, String>,
    ) -> Result<BTreeMap<String, String>, String> {
        declared
            .iter()
            .map(|(k, template)| {
                resolve_refs(template, |n| {
                    match PERSONAL_SIGN_INS.iter().any(|(v, _)| *v == n) {
                        true => Some(format!("${{{n}}}")),
                        false => read_secret(&self.home, n),
                    }
                })
                .map(|v| (k.clone(), v))
            })
            .collect()
    }

    /// Gives `git` itself the sign-in it runs with, for the address of that forge only: unlike `gh` and `glab`, it
    /// reads no token variable.
    fn git_sign_in(&self, env: &mut BTreeMap<String, String>, forge: &str, token: &str) {
        let (web, user) = match forge {
            "gitlab" => (&self.config.code.gitlab.web_url, "oauth2"),
            _ => (&self.config.code.web_url, "x-access-token"),
        };
        let web = web.trim().trim_end_matches('/');
        if web.is_empty() {
            return;
        }
        let n: usize = env
            .get("GIT_CONFIG_COUNT")
            .and_then(|c| c.parse().ok())
            .unwrap_or(0);
        let basic = base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            format!("{user}:{token}"),
        );
        env.insert(
            format!("GIT_CONFIG_KEY_{n}"),
            format!("http.{web}/.extraHeader"),
        );
        env.insert(
            format!("GIT_CONFIG_VALUE_{n}"),
            format!("Authorization: Basic {basic}"),
        );
        env.insert("GIT_CONFIG_COUNT".into(), (n + 1).to_string());
    }

    /// The program `command` runs, for `session`.
    fn program_of(&self, session: &str, command: &str) -> Option<String> {
        let own = self
            .policies
            .as_ref()
            .and_then(|p| p.get(session))
            .and_then(|p| p.credentials.clone());
        match own {
            Some(list) => list
                .iter()
                .find(|d| d.name == command)
                .map(|d| d.program.clone()),
            None => self
                .config
                .tools
                .credentials
                .get(command)
                .map(|e| e.program.clone()),
        }
    }

    /// What `command` is declared to see, for `session`: its profile's own list when it has one.
    fn declared(
        &self,
        session: Option<&str>,
        command: &str,
    ) -> Result<BTreeMap<String, String>, String> {
        let own = session
            .and_then(|s| self.policies.as_ref().and_then(|p| p.get(s)))
            .and_then(|p| p.credentials.clone());
        let found = match own {
            Some(list) => list
                .iter()
                .find(|d| d.name == command)
                .map(|d| d.env.clone()),
            None => self
                .config
                .tools
                .credentials
                .get(command)
                .map(|e| e.env.clone()),
        };
        found.ok_or_else(|| format!("unknown command {command:?}"))
    }
}

#[async_trait::async_trait]
impl CliSecrets for ConfigSecrets {
    fn personal(&self, session: &str, command: &str) -> Vec<&'static str> {
        let declared = self.declared(Some(session), command).unwrap_or_default();
        PERSONAL_SIGN_INS
            .into_iter()
            .filter(|(name, _)| {
                declared
                    .values()
                    .any(|v| v.contains(&format!("${{{name}}}")))
            })
            .map(|(_, forge)| match forge {
                "gitlab" => "GitLab",
                _ => "GitHub",
            })
            .collect()
    }

    fn env(&self, command: &str) -> Result<BTreeMap<String, String>, String> {
        let env = self.resolve(&self.declared(None, command)?)?;
        match env.values().any(|v| personal_forge(v).is_some()) {
            true => Err(
                "this command runs with a person's own sign-in: use it in a conversation".into(),
            ),
            false => Ok(env),
        }
    }

    /// The `env` declared by the session's profile for `command` when it declares its own list,
    /// else the global one. Secrets come from the same shared `.env` either way; a personal sign-in is
    /// that of the person the conversation is for, or the command does not run.
    async fn env_for(
        &self,
        session: &str,
        command: &str,
    ) -> Result<BTreeMap<String, String>, String> {
        let mut env = self.resolve(&self.declared(Some(session), command)?)?;
        // The forge whose sign-in the command runs with: its commits carry that person's name and address.
        let mut signed = None;
        let mut used = BTreeMap::new();
        for value in env.values_mut() {
            while let Some((name, forge)) = personal_forge(value) {
                let accounts = self
                    .policies
                    .as_ref()
                    .and_then(|p| p.accounts.get())
                    .ok_or("personal sign-ins are not available on this server")?;
                let token = accounts.token(session, forge).await?;
                *value = value.replace(&format!("${{{name}}}"), &token);
                used.insert(forge, token);
                signed = Some(forge);
            }
        }
        let accounts = self.policies.as_ref().and_then(|p| p.accounts.get());
        if let (Some(forge), Some(accounts)) = (signed, accounts) {
            // When the forge does not say who the person is, an empty name: Git then refuses to commit, instead of
            // signing the work with the identity of the server.
            let (name, email) = accounts.author(session, forge).await.unwrap_or_default();
            for (variable, value) in [
                ("GIT_AUTHOR_NAME", &name),
                ("GIT_AUTHOR_EMAIL", &email),
                ("GIT_COMMITTER_NAME", &name),
                ("GIT_COMMITTER_EMAIL", &email),
            ] {
                env.entry(variable.to_owned())
                    .or_insert_with(|| value.clone());
            }
        }
        if self.program_of(session, command).as_deref() == Some("git") {
            for (forge, token) in used {
                self.git_sign_in(&mut env, forge, &token);
            }
        }
        Ok(env)
    }
}

/// The first personal sign-in `value` still stands for.
fn personal_forge(value: &str) -> Option<(&'static str, &'static str)> {
    PERSONAL_SIGN_INS
        .into_iter()
        .find(|(name, _)| value.contains(&format!("${{{name}}}")))
}

/// [`crate::policy::PersonalKeys`] over the vault.
struct TurnKeys {
    governance: Arc<crate::governance::Governance>,
    config: Arc<Config>,
}

#[async_trait::async_trait]
impl crate::policy::PersonalKeys for TurnKeys {
    async fn paid_by_own(&self, session: &str, model: &str) -> bool {
        let keys = self.keys(session).await;
        let provider = self.config.effective_models().remove(model);
        provider.is_some_and(|m| {
            matches!(
                keys.get(&m.provider),
                Some(neo_core::llm::KeyChoice::Own(_))
            )
        })
    }

    async fn keys(&self, session: &str) -> BTreeMap<String, neo_core::llm::KeyChoice> {
        if crate::model_keys::providers(&self.config).is_empty() {
            return BTreeMap::new();
        }
        // Nobody's conversation, or one several people write in: no one's key.
        let Some(login) = self.governance.account_holder(session).await else {
            return BTreeMap::new();
        };
        let vault = neo_store::secrets::vault_for(&self.config.data_dir);
        crate::model_keys::choices(&self.config, vault.as_deref(), &login)
    }
}

/// [`crate::policy::PersonalAccounts`] over the sign-ins of the code mode.
struct CodeAccounts {
    governance: Arc<crate::governance::Governance>,
    code: Arc<crate::code::CodeMode>,
}

#[async_trait::async_trait]
impl crate::policy::PersonalAccounts for CodeAccounts {
    async fn token(&self, session: &str, forge: &str) -> Result<String, String> {
        // Not in a conversation several people write in (`Governance::account_holder`).
        let login = self.governance.account_holder(session).await.ok_or(
            "no personal account is used here: the conversation is nobody's, or several people write in it",
        )?;
        self.code.own_token(&login, forge).await
    }

    async fn author(&self, session: &str, forge: &str) -> Option<(String, String)> {
        let login = self.governance.account_holder(session).await?;
        self.code.own_author(&login, forge).await
    }
}

/// The commands a session's profile declares (frozen with the session).
struct ProfileCommands {
    policies: Arc<crate::policy::SessionPolicies>,
}

impl CliProfiles for ProfileCommands {
    fn commands(&self, session: &str) -> Option<Vec<CliSpec>> {
        let policy = self.policies.get(session)?;
        policy.credentials.as_ref().map(|list| {
            list.iter()
                .map(|d| CliSpec {
                    name: d.name.clone(),
                    program: d.program.clone(),
                    allow: d.allow.clone(),
                    deny: d.deny.clone(),
                    read: d.read.clone(),
                    deny_write: d.deny_write.clone(),
                    timeout_s: d.timeout_s,
                })
                .collect()
        })
    }
}

/// Whether some named profile's `config.yaml` declares at least one command (read at startup, to
/// know if `cli_run` must exist even when the global config declares none).
fn any_profile_declares_credentials(config: &Config) -> bool {
    let reg = ProfileRegistry::new(config.data_dir.clone());
    reg.list()
        .iter()
        .filter(|p| !p.is_default)
        .any(|p| match reg.policy_doc(&p.name) {
            Ok(Some(doc)) => doc
                .tools
                .and_then(|t| t.credentials)
                .is_some_and(|c| !c.is_empty()),
            _ => false,
        })
}

/// The client of one provider. Its API key is read at EACH request (through the same resolution as
/// everything else: `.env`, environment, then the vault), so a key saved from the app applies without
/// a restart and a key removed stops being used at once.
fn provider_client(
    config: &Config,
    home: &Path,
    name: &str,
    base_url: String,
    kind: &str,
) -> LlmClient {
    let format = match kind {
        neo_store::config::PROVIDER_KIND_ANTHROPIC => ApiFormat::AnthropicMessages,
        neo_store::config::PROVIDER_KIND_RESPONSES => ApiFormat::OpenAiResponses,
        _ => ApiFormat::ChatCompletions,
    };
    let live = Arc::new(config.clone());
    let token_source = config.provider_token_source(home, name);
    let (home, provider) = (home.to_path_buf(), name.to_owned());
    let entry = config.effective_providers().remove(name);
    let timeout_s = entry.as_ref().and_then(|p| p.timeout_s);
    let extras = entry.map(|p| (p.headers, p.query));
    let mut client = LlmClient::new(LlmConfig {
        base_url,
        api_key: None,
        model: config.llm.model.clone(),
        request_timeout: Duration::from_secs(u64::from(timeout_s.unwrap_or(60))),
    })
    .with_format(format);
    if kind == neo_store::config::PROVIDER_KIND_ANTHROPIC_VERTEX {
        client = client.with_anthropic_vertex();
    }
    if let Some((headers, query)) = extras.filter(|(h, q)| !h.is_empty() || !q.is_empty()) {
        let vars_home = home.clone();
        client = client.with_extras(
            headers.into_iter().collect(),
            query.into_iter().collect(),
            Arc::new(move |name| neo_store::config::read_secret(&vars_home, name)),
        );
    }
    let has_pool = live
        .effective_providers()
        .get(&provider)
        .is_some_and(|p| !p.api_key_envs.is_empty());
    let client = if has_pool {
        // Several keys: the switch to the next one when the current one is refused or hits its limit.
        client.with_key_pool(neo_core::llm::KeyPool::new(Arc::new(move || {
            live.provider_api_keys(&home, &provider)
        })))
    } else {
        client.with_key_source(Arc::new(move || live.provider_api_key(&home, &provider)))
    };
    match token_source {
        Some(ts) => client.with_token_source(ts),
        None => client,
    }
}

/// The model router of the config: one client per provider (key read through
/// `config.provider_api_key`), the named models routed to theirs; any other
/// model name (older sessions store the raw id) goes to the default provider.
fn llm_client(config: &Config, home: &Path) -> ModelRouter {
    let mut providers: BTreeMap<String, Arc<dyn LlmProvider>> = BTreeMap::new();
    for (name, p) in config
        .effective_providers()
        .into_iter()
        .filter(|(_, p)| !neo_store::config::is_engine_kind(&p.kind))
    {
        providers.insert(
            name.clone(),
            Arc::new(provider_client(config, home, &name, p.base_url, &p.kind)),
        );
    }
    let models = config
        .effective_models()
        .into_iter()
        .filter(|(name, _)| !config.is_engine_model(name))
        .map(|(name, m)| {
            (
                name,
                ModelRoute {
                    provider: m.provider,
                    model_id: m.model,
                    levels: m
                        .reasoning_levels
                        .map(|l| l.into_iter().map(|s| s.to_ascii_lowercase()).collect()),
                    fast_tier: m.fast_tier,
                    max_output_tokens: m.max_output_tokens,
                },
            )
        })
        .collect();
    let fallbacks = config
        .effective_models()
        .into_iter()
        .filter(|(_, m)| !m.fallbacks.is_empty())
        .map(|(name, m)| (name, m.fallbacks))
        .collect();
    // Validated by `Config::load`: the default provider, every model's provider and fallback exist.
    ModelRouter::new(providers, models, LEGACY_NAME)
        .and_then(|r| r.with_fallbacks(fallbacks))
        .and_then(|r| r.with_settings(config.fallback_settings()))
        .map(|r| r.with_windows(config.model_windows()))
        .map(|r| r.with_caps(config.model_caps()))
        .map(|r| r.with_observer(fallback_observer(Logger::stderr())))
        .expect("config validated: providers, fallbacks and fallback settings exist")
}

/// Current unix time in seconds.
/// Set when a client asked the server to restart (`POST /api/server/restart`): `main` then exits with
/// [`RESTART_EXIT`] after the graceful shutdown, so a supervisor that restarts on failure (the systemd
/// unit: `Restart=on-failure`) brings it back with the config re-read.
static RESTART_REQUESTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Exit status of a requested restart (`EX_TEMPFAIL`): non-zero, so `Restart=on-failure` applies.
pub const RESTART_EXIT: i32 = 75;

/// Whether a restart was requested (read by `main` once the server has stopped).
pub fn restart_requested() -> bool {
    RESTART_REQUESTED.load(std::sync::atomic::Ordering::SeqCst)
}

/// Asks for a graceful stop that ends in a restart.
pub(crate) fn request_restart(shutdown: &tokio_util::sync::CancellationToken) {
    RESTART_REQUESTED.store(true, std::sync::atomic::Ordering::SeqCst);
    shutdown.cancel();
}

pub(crate) fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Role check of the REST API (`auth.readers`, `auth.operators`): an unauthenticated request passes through
/// (its handler answers 401); an authenticated one is judged on its method and path.
async fn roles_layer(
    axum::extract::State(app): axum::extract::State<AppState>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let denied = || {
        (
            axum::http::StatusCode::FORBIDDEN,
            axum::Json(serde_json::json!({"detail": "your role does not allow this"})),
        )
            .into_response()
    };
    let Ok(id) = routes_auth::authenticate(&app, req.headers()).await else {
        return next.run(req).await;
    };
    let g = app.governance.clone();
    let role = g.role(&id.login).await;
    let method = req.method().as_str().to_owned();
    let path = req.uri().path().to_owned();
    let write = !matches!(method.as_str(), "GET" | "HEAD" | "OPTIONS");
    let mut allowed = crate::roles::rest_allowed(role, &method, &path);
    // `enterprise` mode: a session of another login is out of reach (`/api/sessions/{id}/…`). The id is
    // judged DECODED, as the handlers' `Path` extractor sees it: on the raw text, `…%31` would name an
    // unknown session (allowed) while the handler serves `…1`. A segment that does not decode is refused.
    if allowed {
        if let Some(seg) = path
            .strip_prefix("/api/sessions/")
            .and_then(|rest| rest.split('/').next())
        {
            allowed = match percent_encoding::percent_decode_str(seg).decode_utf8() {
                Ok(sid) if matches!(sid.as_ref(), "" | "import" | "search") => true,
                Ok(sid) => {
                    let ok = g.can_use_session(&id.login, role, &sid, !write).await;
                    if ok && write {
                        g.note_write(&id.login, &sid, false).await;
                    }
                    ok
                }
                // Only where isolation applies: `personal` keeps its plain 404 from the handler.
                Err(_) => !g.isolation(),
            };
        }
    }
    if !allowed {
        g.metrics
            .access_denied
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        g.audit(
            &id.login,
            &format!("rest.{method}"),
            &path,
            "denied",
            serde_json::json!({}),
        );
        return denied();
    }
    // An agent that is not open to the caller does not exist for them: named in the query or in the path.
    // Their own conversations (`/api/sessions`) stay readable.
    if !path.starts_with("/api/sessions") {
        let mut named = agents_named(&path, req.uri().query().unwrap_or_default());
        // A project is its agent's.
        let project = path
            .strip_prefix("/api/projects/")
            .and_then(|rest| rest.split('/').next())
            .filter(|_| !app.config.enterprise.agent_access.is_empty());
        if let Some(id) = project {
            let id = percent_encoding::percent_decode_str(id).decode_utf8_lossy();
            named.extend(app.store.project_owner(&id).await.ok().flatten());
        }
        for agent in named {
            if !g.may_use_agent(&id.login, &agent).await {
                g.metrics
                    .access_denied
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                return (
                    axum::http::StatusCode::NOT_FOUND,
                    axum::Json(serde_json::json!({"detail": "Profile not found"})),
                )
                    .into_response();
            }
        }
    }
    // Oracle (`enterprise.oracle_access`): its page, and its conversation by id.
    let session = path
        .strip_prefix("/api/sessions/")
        .and_then(|rest| rest.split('/').next());
    let closed = match session {
        Some(session) => g.oracle_closed(&id.login, session).await,
        None => {
            (path == "/api/oracle" || path.starts_with("/api/oracle/"))
                && !g.may_use_oracle(&id.login).await
        }
    };
    if closed {
        return (
            axum::http::StatusCode::FORBIDDEN,
            axum::Json(serde_json::json!({"detail": crate::governance::ORACLE_CLOSED})),
        )
            .into_response();
    }
    // The Kanban board (`enterprise.kanban_access`).
    if path.starts_with("/api/plugins/kanban/") && !g.may_use_kanban(&id.login).await {
        return (
            axum::http::StatusCode::FORBIDDEN,
            axum::Json(serde_json::json!({"detail": crate::governance::KANBAN_CLOSED})),
        )
            .into_response();
    }
    // Named in a JSON body (`profile`): the same answer. A larger body than this is refused.
    let mut req = req;
    let json_body = req
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("application/json"));
    if write && json_body && !app.config.enterprise.agent_access.is_empty() {
        let (parts, body) = req.into_parts();
        let Ok(bytes) = axum::body::to_bytes(body, MAX_NAMING_BODY).await else {
            return axum::http::StatusCode::PAYLOAD_TOO_LARGE.into_response();
        };
        let named = serde_json::from_slice::<serde_json::Value>(&bytes)
            .ok()
            .and_then(|v| v.get("profile")?.as_str().map(str::to_owned));
        if let Some(agent) = named {
            if !g.may_use_agent(&id.login, agent.trim()).await {
                return (
                    axum::http::StatusCode::NOT_FOUND,
                    axum::Json(serde_json::json!({"detail": "Profile not found"})),
                )
                    .into_response();
            }
        }
        req = axum::extract::Request::from_parts(parts, axum::body::Body::from(bytes));
    }
    let res = next.run(req).await;
    if write {
        let status = res.status();
        let outcome = if status.is_success() { "ok" } else { "error" };
        g.audit(
            &id.login,
            &format!("rest.{method}"),
            &path,
            outcome,
            serde_json::json!({"status": status.as_u16()}),
        );
    }
    res
}

/// The largest JSON body read to find the agent it names.
const MAX_NAMING_BODY: usize = 64 * 1024 * 1024;

/// The agents a REST request names: `?profile=` and `/api/profiles/{name}/…`, decoded.
fn agents_named(path: &str, query: &str) -> Vec<String> {
    let decode = |s: &str| {
        percent_encoding::percent_decode_str(&s.replace('+', " "))
            .decode_utf8_lossy()
            .into_owned()
    };
    let in_path = path
        .strip_prefix("/api/profiles/")
        .and_then(|rest| rest.split('/').next());
    let in_query = query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .filter(|(k, _)| decode(k) == "profile")
        .map(|(_, v)| v);
    in_path.into_iter().chain(in_query).map(decode).collect()
}

/// Counts every HTTP response by status class (`/metrics`).
async fn metrics_layer(
    axum::extract::State(app): axum::extract::State<AppState>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let res = next.run(req).await;
    app.governance.metrics.http_status(res.status().as_u16());
    res
}

pub fn router(state: AppState) -> Router {
    // One stderr line per request (method, path, query keys, status).
    rest::access_log::layer(unlogged_router(state), Logger::stderr())
}

/// [`router`] without its access log (`local_api`).
pub(crate) fn unlogged_router(state: AppState) -> Router {
    // The browser UI, when an exported build is installed (see `crate::web`).
    let web_root = crate::web::web_dir(&state.config.data_dir);
    let studio_dir = state.config.data_dir.clone();
    crate::studio::refresh_host_pages(&studio_dir);
    if let Some(dir) = &web_root {
        Logger::stderr().info(&format!("web UI served from {}", dir.display()));
    }
    Router::new()
        .route("/api/auth/providers", get(status::providers))
        .route("/api/status", get(status::status))
        .route("/api/health", get(status::health))
        .route("/api/ws", get(ws_route))
        .route("/api/system/stats", get(stats::system_stats))
        .route("/metrics", get(crate::rest::governance::metrics))
        // SCIM : l'IdP s'authentifie par son jeton, pas par l'identité du proxy (voir `rest::scim`).
        .merge(crate::rest::scim::routes())
        // Webhooks entrants : l'appelant prouve qu'il connaît le secret de l'adresse (voir `hook_auth`).
        .merge(crate::rest::hooks::public_routes())
        // API compatible OpenAI : la clé de l'appelant, qui n'ouvre que ces adresses (voir `openai_api`).
        .merge(crate::openai_api::routes())
        // Microsoft appelle cette adresse : son jeton signé, vérifié à chaque appel (voir `chat::teams`).
        .merge(crate::chat::teams::routes())
        // Liens de lecture d'une conversation : le secret du lien, pas une identité (voir `rest::shares`).
        .merge(crate::rest::shares::public_routes())
        // Les questions de l'agent à quelqu'un sans compte : de même (voir `interview`).
        .merge(crate::interview::public_routes())
        .route("/auth/native/authorize", get(routes_auth::authorize))
        .merge(routes_auth::token_routes())
        .merge(rest::routes().layer(axum::middleware::from_fn_with_state(
            state.clone(),
            roles_layer,
        )))
        .fallback(
            move |method: axum::http::Method,
                  uri: axum::http::Uri,
                  headers: axum::http::HeaderMap| {
                let web_root = web_root.clone();
                let studio_dir = studio_dir.clone();
                async move {
                    // Le Studio (draw.io installé) : statique, sans authentification (voir `crate::studio`).
                    if crate::studio::is_studio_path(uri.path()) {
                        return crate::studio::serve(studio_dir, method, uri, headers).await;
                    }
                    crate::web::serve(web_root, method, uri, headers).await
                }
            },
        )
        .method_not_allowed_fallback(rest::method_not_allowed)
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            metrics_layer,
        ))
        .with_state(state)
}

/// Serves `app` on `listener`. The peer address is injected so that the
/// identity header can be trusted from loopback peers only.
pub async fn serve(listener: tokio::net::TcpListener, app: Router) -> std::io::Result<()> {
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
}

/// Binds the listener, RE-VALIDATING that the address is loopback: a
/// `Config` built by hand can bypass the check made by `Config::load`, and
/// this server must never be reachable from outside (it sits behind
/// `tailscale serve`). A non-loopback address is `PermissionDenied`. An
/// IPv4-mapped IPv6 address (`[::ffff:127.0.0.1]`) is rejected too (std does
/// not call it loopback), consistently with the config validator. Errors
/// name the address that was attempted and keep their `ErrorKind`.
pub async fn bind_listener(addr: SocketAddr) -> std::io::Result<tokio::net::TcpListener> {
    if !addr.ip().is_loopback() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("refusing to listen on {addr}: not a loopback address"),
        ));
    }
    tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| std::io::Error::new(e.kind(), format!("cannot bind {addr}: {e}")))
}

/// Like [`serve`], with graceful shutdown: when `shutdown` is cancelled the
/// server stops accepting and drains; after `grace` it returns anyway.
pub async fn serve_until(
    listener: tokio::net::TcpListener,
    app: Router,
    shutdown: CancellationToken,
    grace: Duration,
) -> std::io::Result<()> {
    let server = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown.clone().cancelled_owned())
    .into_future();
    tokio::pin!(server);
    tokio::select! {
        r = &mut server => r,
        _ = async {
            shutdown.cancelled().await;
            tokio::time::sleep(grace).await;
        } => Ok(()),
    }
}

/// Purges expired auth tokens now, then every `period`, until `shutdown`.
pub async fn run_token_purge(auth: Arc<AuthState>, shutdown: CancellationToken, period: Duration) {
    let mut tick = tokio::time::interval(period);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => return,
            _ = tick.tick() => {
                // A storage error is retried at the next tick.
                let _ = auth.tokens.purge_expired(now_secs()).await;
            }
        }
    }
}

/// `tools.roots`, and the person's share folder when one is set up (`tools.share_socket`).
fn declared_roots(config: &Config) -> Vec<neo_core::roots::RootSpec> {
    use neo_core::roots::{RootMode, RootSpec};
    let mut roots = config.tools.roots.clone();
    if config.tools.share_socket.is_some() && !roots.iter().any(|r| r.name == SHARE_ROOT) {
        roots.push(RootSpec {
            name: SHARE_ROOT.to_owned(),
            path: SHARE_PATH.to_owned(),
            mode: RootMode::Rw,
        });
    }
    roots
}

/// The registry that creates agents. With one tool daemon per agent (`tools.profile_socket`), a new name must
/// also make a Linux user name (`neo-p-<name>`).
pub(crate) fn agents_registry(config: &Config) -> ProfileRegistry {
    let registry = ProfileRegistry::new(config.data_dir.clone());
    match config.tools.profile_socket {
        Some(_) => registry.with_max_name(neo_tools::provision::MAX_NAME),
        None => registry,
    }
}

#[cfg(test)]
mod fallback_log_tests {
    use super::*;
    use std::sync::Mutex;

    fn capture() -> (Logger, Arc<Mutex<Vec<String>>>) {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = lines.clone();
        (
            Logger::with_sink(move |l| sink.lock().unwrap().push(l.to_string())),
            lines,
        )
    }

    #[test]
    fn transitions_are_logged_with_model_names_only() {
        let (log, lines) = capture();
        let obs = fallback_observer(log);
        obs(&FallbackEvent::Switched {
            from: "fast".into(),
            to: "spare".into(),
            reason: neo_core::llm::FallbackReason::RateLimit,
        });
        let l = lines.lock().unwrap().clone();
        // Modifié volontairement : la ligne nomme la raison au lieu du seul HTTP 429.
        assert_eq!(
            l,
            ["neo-server: WARNING model fast failed (rate_limit); retrying with spare"]
        );
    }

    #[test]
    fn exhaustion_is_logged_and_bursts_are_throttled() {
        let (log, lines) = capture();
        let obs = fallback_observer(log);
        let tried = vec!["a".to_string(), "b".to_string()];
        for _ in 0..5 {
            obs(&FallbackEvent::Exhausted {
                tried: tried.clone(),
                reason: neo_core::llm::FallbackReason::ServerError,
            });
        }
        let l = lines.lock().unwrap().clone();
        assert_eq!(l.len(), 1, "{l:?}");
        assert!(l[0].contains("2 tried: a, b") && l[0].contains("server_error"));
    }
}

#[cfg(test)]
mod cli_audit_tests {
    use super::*;
    use std::sync::Mutex;

    fn capture() -> (CliAudit, Arc<Mutex<Vec<String>>>) {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = lines.clone();
        let log = Logger::with_sink(move |l| sink.lock().unwrap().push(l.to_string()));
        (cli_audit(log), lines)
    }

    #[test]
    fn every_outcome_leaves_one_fixed_line() {
        let (audit, lines) = capture();
        audit(&CliEvent::Done {
            command: "github".into(),
            prefix: "pr create".into(),
            ok: true,
        });
        audit(&CliEvent::Done {
            command: "github".into(),
            prefix: "pr".into(),
            ok: false,
        });
        audit(&CliEvent::Refused {
            command: "github".into(),
            reason: "denied",
        });
        audit(&CliEvent::Refused {
            command: String::new(),
            reason: "unknown_command",
        });
        audit(&CliEvent::Failed {
            command: "github".into(),
            prefix: "pr".into(),
        });
        assert_eq!(
            *lines.lock().unwrap(),
            [
                "neo-server: cli_run github pr create: ok",
                "neo-server: WARNING cli_run github pr: failed",
                "neo-server: WARNING cli_run github refused (denied)",
                "neo-server: WARNING cli_run refused (unknown_command)",
                "neo-server: WARNING cli_run github pr: could not run",
            ]
        );
    }

    #[test]
    fn bursts_are_not_throttled() {
        let (audit, lines) = capture();
        for _ in 0..20 {
            audit(&CliEvent::Refused {
                command: "github".into(),
                reason: "denied",
            });
        }
        assert_eq!(lines.lock().unwrap().len(), 20);
    }
}
