//! neo-server binary: wiring only (config, store, agent, listener,
//! signals). The logic lives in the library.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use neo_server::app::RESTART_EXIT;
use neo_server::log::{log_startup_warnings, Logger, RateLimitedWarn};
use neo_server::runtime::build_runtime;
use neo_server::{
    bind_listener, connect_mcp, connect_tools, router, run_token_purge, serve_until, AppState,
    DB_FILE,
};
use neo_store::config::{resolve_home, Config, CONFIG_FILE};
use neo_store::Store;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

/// Small footprint, little fragmentation: matters on a 1 GB VPS. Binary only.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// Each shutdown phase is bounded by this deadline: the HTTP drain
/// (`serve_until`), then the background tasks. Worst case after the first
/// signal: 10 s + 10 s + the 2 s runtime shutdown in `main`, about 22 s
/// (a second signal during that time exits immediately).
const SHUTDOWN_DEADLINE: Duration = Duration::from_secs(10);
/// Longest wait for the first connection to the tool daemon at startup.
const TOOLS_CONNECT_WAIT: Duration = Duration::from_secs(2);
/// Expired auth tokens are purged this often (first run at startup).
const PURGE_PERIOD: Duration = Duration::from_secs(3600);

const USAGE: &str = "\
neo-server: the Neo agent server (web page, REST and WebSocket)

Usage: neo-server [--help | --version | vault-rekey NEW_KEY_FILE]

vault-rekey writes neo's vault again under the key of the file (32 bytes in base64); then give that key to
the server (vault.key_file, NEO_VAULT_KEY or the secrets folder) and restart it.

It takes no other option: everything is set in config.yaml, in the data folder
(NEO_HOME, default ~/.neo), written on the first launch.
It listens on server.listen (default 127.0.0.1:9119) until SIGTERM or Ctrl-C.

To configure a provider and a key:  neo setup
To check an installation:           neo doctor
";

/// `vault-rekey`: the vault of this data folder, written again under the key of `file`.
fn rekey(file: Option<String>) -> ExitCode {
    let done = (|| -> Result<usize, String> {
        let file = file.ok_or("give the file that holds the new key")?;
        let key = std::fs::read_to_string(&file)
            .map_err(|e| format!("cannot read {file}: {}", e.kind()))?;
        neo_store::legacy::env();
        let home = resolve_home(|k| std::env::var(k).ok()).map_err(|e| e.to_string())?;
        let config = Config::load(&home).map_err(|e| e.to_string())?;
        neo_store::secrets_folder::register_folder(&home, &config.vault.secrets_folder);
        neo_store::secrets::Vault::from_config(&config, &home)
            .rekey(&key)
            .map_err(|e| e.to_string())
    })();
    match done {
        Ok(n) => {
            println!("neo-server: vault written again under the new key ({n} secrets). Give it to the server and restart it.");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("neo-server: vault-rekey: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `--help` and `--version` answer and leave. Any other argument is ignored, as it always was, and now said
/// so. `None`: run the server.
fn answer_args(mut args: impl Iterator<Item = String>) -> Option<ExitCode> {
    let first = args.next()?;
    match first.as_str() {
        "-h" | "--help" | "help" => print!("{USAGE}"),
        "-V" | "--version" | "version" => println!("neo-server {}", neo_server::VERSION),
        "vault-rekey" => return Some(rekey(args.next())),
        other => {
            eprintln!("neo-server: WARNING argument {other} ignored (see --help)");
            return None;
        }
    }
    Some(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    if let Some(code) = answer_args(std::env::args().skip(1)) {
        return code;
    }
    neo_store::legacy::env();
    let rt = match build_runtime() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("neo-server: cannot build the runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    let result = rt.block_on(run());
    // Do not wait for stuck blocking threads: the process must exit.
    rt.shutdown_timeout(Duration::from_secs(2));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("neo-server: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Before the server serves there is nothing to wind down: the first signal ends the process.
fn stop_during_startup() -> std::io::Result<impl std::future::Future<Output = ()>> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut term = signal(SignalKind::terminate())?;
        let mut int = signal(SignalKind::interrupt())?;
        Ok(async move {
            tokio::select! {
                _ = term.recv() => {}
                _ = int.recv() => {}
            }
            eprintln!("neo-server: stopped before serving (signal)");
            std::process::exit(0);
        })
    }
    #[cfg(not(unix))]
    {
        Ok(std::future::pending::<()>())
    }
}

/// The wait of a stop asked by the system: at most `server.stop_wait_s`.
async fn wait_for_answers(layer: std::sync::Arc<neo_server::methods::SessionLayer>, wait_s: u32) {
    let Some(m) = layer.maintenance.get() else {
        return;
    };
    if wait_s == 0 || neo_server::maintenance::busy(&layer.registry) == 0 {
        return;
    }
    eprintln!("neo-server: waiting {wait_s} s at most for the answers in progress");
    m.start(Duration::from_secs(u64::from(wait_s)));
    m.wait(&layer.registry).await;
}

/// Future that cancels `shutdown` on the first SIGTERM or SIGINT and forces an
/// immediate non-zero exit on a second one (graceful shutdown stuck).
///
/// The signal handlers are installed when this function is CALLED, which
/// `run` does right after binding the listener: a signal arriving earlier
/// (config/store loading) keeps the default disposition and terminates the
/// process, which is fine since nothing is being served yet. The future also
/// never keeps the process waiting: it is detached and dropped with the runtime.
///
/// Once installed, tokio never restores the default disposition of a signal,
/// even when the `Signal` stream is dropped. So when `shutdown` is cancelled by
/// something else (the server failed), the task must NOT return: that would
/// leave SIGTERM/SIGINT swallowed during the rest of the shutdown (up to ~22
/// s). It keeps listening instead, and the first signal then forces the exit
/// (graceful shutdown is already under way). Not covered by a test: it needs
/// the real binary, a failing server and a real signal.
fn signal_task(
    shutdown: CancellationToken,
    before_stop: impl std::future::Future<Output = ()> + Send + 'static,
) -> std::io::Result<impl std::future::Future<Output = ()>> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut term = signal(SignalKind::terminate())?;
        let mut int = signal(SignalKind::interrupt())?;
        Ok(async move {
            let first_is_a_signal = tokio::select! {
                _ = term.recv() => true,
                _ = int.recv() => true,
                _ = shutdown.cancelled() => false,
            };
            if first_is_a_signal {
                // The answers in progress first, as for a planned restart; a second signal cuts.
                tokio::select! {
                    _ = before_stop => {}
                    _ = term.recv() => {}
                    _ = int.recv() => {}
                }
                shutdown.cancel();
                eprintln!("neo-server: shutting down (signal again to force exit)");
            }
            // Shutdown has begun (by this signal or by a server failure): any
            // further signal forces the exit.
            tokio::select! {
                _ = term.recv() => {}
                _ = int.recv() => {}
            }
            eprintln!("neo-server: second signal, forcing exit");
            std::process::exit(1);
        })
    }
    #[cfg(not(unix))]
    {
        Ok(async move {
            let first_is_a_signal = tokio::select! {
                _ = tokio::signal::ctrl_c() => true,
                _ = shutdown.cancelled() => false,
            };
            if first_is_a_signal {
                tokio::select! {
                    _ = before_stop => {}
                    _ = tokio::signal::ctrl_c() => {}
                }
                shutdown.cancel();
                eprintln!("neo-server: shutting down (Ctrl-C again to force exit)");
            }
            let _ = tokio::signal::ctrl_c().await;
            eprintln!("neo-server: second signal, forcing exit");
            std::process::exit(1);
        })
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let home = resolve_home(|k| std::env::var(k).ok())?;
    for step in neo_store::legacy::adopt(
        &home,
        std::env::var_os("HOME").map(PathBuf::from).as_deref(),
    )? {
        eprintln!("neo-server: renamed from hermes: {step}");
    }
    // An I/O error (e.g. permission denied) is propagated, not read as "absent".
    let first_launch = !home.join(CONFIG_FILE).try_exists()?;
    if first_launch {
        neo_server::ha::refuse_a_folder_that_is_not_there(&home, |k| std::env::var(k).ok())?;
    }
    let config = Config::load(&home)?;
    if first_launch {
        config.save_atomic(&home)?;
        eprintln!(
            "neo-server: first launch, wrote default {} in {}",
            CONFIG_FILE,
            home.display()
        );
        eprintln!(
            "neo-server: WARNING auth.allowed_logins is empty, so every login is denied; \
             add your Tailscale login to it and restart"
        );
    }
    // The company's folder of secrets, before anything reads one. Never inside the data or home folders, which
    // the agent and the backups reach.
    let folder = config.vault.secrets_folder.trim();
    if !folder.is_empty() {
        let path = std::path::Path::new(folder);
        if [home.as_path(), config.data_dir.as_path()]
            .iter()
            .any(|d| path.starts_with(d) || d.starts_with(path))
        {
            return Err("vault.secrets_folder must not be in the data or home folder".into());
        }
        neo_store::secrets_folder::register_folder(&home, folder);
    }
    // Before anything connects outside.
    let p = &config.deployment.proxy;
    if !p.url.is_empty() {
        let credentials = match &p.credentials_env {
            Some(name) => Some(
                neo_store::config::read_secret(&home, name)
                    .ok_or_else(|| format!("deployment.proxy: the variable {name} is not set"))?,
            ),
            None => None,
        };
        neo_core::outbound::declare(
            neo_core::outbound::Outbound::new(&p.url, credentials, &p.no_proxy)
                .map_err(|e| format!("deployment.proxy: {e}"))?,
        );
    }
    let log = Logger::stderr();
    log_startup_warnings(&config, &home, &log);
    // Jusqu'à `signal_task` : un standby attend longtemps, et le premier processus d'un conteneur ignore un signal qu'il ne
    // traite pas (Kubernetes le laisserait 30 s avant de le tuer).
    let early_stop = tokio::spawn(stop_during_startup()?);
    // PostgreSQL (`database.url_env`): several servers may share the database, one at a time is
    // active (high availability); this one waits in standby until it is its turn.
    let db_url = config.database.postgres_url(&home)?;
    let leadership = match &db_url {
        Some(url) => {
            log.info("database: PostgreSQL (high availability: one active server at a time)");
            let l = neo_server::ha::wait_for_leadership(url, config.server.listen, &log).await?;
            neo_server::ha::watch_folder(home.clone(), log.clone());
            Some(l)
        }
        None => None,
    };
    // Relue ici : l'autre serveur a pu la changer pendant l'attente, et un serveur en standby n'écrit rien dans le dossier.
    let config = if leadership.is_some() {
        Config::load(&home)?
    } else {
        config
    };
    // Before anything is written in the folder: it must be the one of this database.
    let shared = match &db_url {
        Some(url) => {
            let store = Store::open_postgres(url)?;
            store.check_folder(&home).await?;
            Some(store)
        }
        None => None,
    };
    // Ancienne forme du provider par défaut (`llm:`, provider et modèle `default`) : convertie une fois en un
    // provider nommé et `default_provider`. Un échec n'arrête rien : l'ancienne forme continue de marcher.
    let config = match neo_store::default_provider::migrate(&home) {
        Ok(Some(name)) => {
            eprintln!(
                "neo-server: llm: converted to the provider {name:?} (default_provider); the previous file is in config.yaml.bak"
            );
            Config::load(&home)?
        }
        Ok(None) => config,
        Err(e) => {
            eprintln!("neo-server: WARNING could not convert llm: to default_provider ({e}); the old form keeps working");
            config
        }
    };
    let config = Arc::new(config);
    // Every failure of the database is said, including where the caller has no one to report it to.
    {
        let (log, limited) = (
            log.clone(),
            RateLimitedWarn::new(std::time::Duration::from_secs(10)),
        );
        neo_store::on_failure(move |at, e| {
            limited.warn(
                &log,
                &format!("database: {e} (at {}:{})", at.file(), at.line()),
            );
        });
    }
    let store = match shared {
        Some(store) => store,
        None => Store::open(&config.data_dir.join(DB_FILE))?,
    };
    if let Some(l) = leadership {
        neo_server::ha::watch(l, log.clone());
    }
    // Tools are off unless `tools.enabled`; an unreachable daemon is not
    // fatal (the log says which, `/api/status` keeps saying it).
    let tools = connect_tools(&config, &home, TOOLS_CONNECT_WAIT).await;
    // Subscribe BEFORE reading the state, and report the state seen when
    // waking up: a Pong arriving between the two cannot be missed, and the
    // watch keeps only the latest value (a quick up-down-up shows its last
    // state), so each line says "the state is now ...".
    let ready_rx = tools.as_ref().map(|c| c.subscribe_ready());
    match &tools {
        None => log.info("tools: disabled (tools.enabled is false)"),
        Some(c) if c.is_available() => log.info("tools: daemon reachable"),
        Some(_) => log.warn(
            "tools: daemon unreachable, sessions have no tools until it is back \
             (retrying in the background)",
        ),
    }
    if let (Some(c), Some(mut ready)) = (&tools, ready_rx) {
        // The value current at startup counts as seen only if it is what the
        // line above reported (`is_available` read after subscribing).
        let reported = c.is_available();
        let log = log.clone();
        tokio::spawn(async move {
            let mut last = reported;
            loop {
                let now = *ready.borrow_and_update();
                if now != last {
                    last = now;
                    if now {
                        log.info("tools: daemon ready");
                    } else {
                        log.warn(
                            "tools: daemon not ready (is neo-tools.service running? \
                             see `journalctl -u neo-tools`)",
                        );
                    }
                }
                if ready.changed().await.is_err() {
                    break;
                }
            }
        });
    }
    // MCP is off unless `mcp.enabled`; the daemon (stdio servers) is optional too.
    let mcp = connect_mcp(&config, TOOLS_CONNECT_WAIT).await;
    match &mcp {
        None => log.info("mcp: disabled (mcp.enabled is false)"),
        Some(c) if c.is_available() => log.info("mcp: daemon reachable"),
        Some(_) => log.warn(
            "mcp: daemon unreachable, stdio MCP servers are unavailable until it is back \
             (is neo-mcp.service running?)",
        ),
    }
    let mut state = AppState::build_with_mcp(store, config.clone(), &home, tools, mcp).await;
    let mcp_service = state.mcp_service();
    // Fail closed at startup if the OS random source is unusable.
    state.ws = neo_server::ws::WsConfig::try_new(neo_server::auth::os_random)?;
    let shutdown = state.shutdown.clone();
    // The turns a previous server was cut off in, before anything can start one (cron, Kanban, a
    // client): their missing results are written, nothing is run again.
    if let Some(runs) = state.sessions.runs.get() {
        runs.recover().await;
        // What was traced and never ended, before anything goes on with it.
        neo_server::tracing::settle(&state.store, &runs.owners(), None, true).await;
    }
    // Same for the workflows; `delegation.workflow.auto_resume` may take some up again.
    if let Some(workflows) = state.sessions.workflows() {
        workflows.recover().await;
    }
    // Which agent skills are held, before any session is served.
    if let Some(ext) = state.sessions.extensions.as_ref() {
        ext.init_lifecycle().await;
    }

    let listener = bind_listener(config.server.listen).await?;
    log.info(&format!(
        "listening on {} (home {})",
        listener.local_addr()?,
        home.display()
    ));

    // The signal task is detached: after the first signal it keeps waiting
    // for a second one, so it must not be joined with the other tasks.
    let before_stop = wait_for_answers(state.sessions.clone(), config.server.stop_wait_s);
    tokio::spawn(signal_task(shutdown.clone(), before_stop)?);
    early_stop.abort();
    // Every other background task lives in this set and ends with `shutdown`.
    let mut tasks: JoinSet<()> = JoinSet::new();
    // The turns belong to the server, not to connections: their supervisor
    // loop runs here and, on shutdown, winds the turns down (partial replies
    // persisted as interrupted) within the deadline below.
    if let Some(turns) = state.take_supervisor_loop() {
        tasks.spawn(turns.run());
        // Messages accepted while the previous run waited to restart: handled now, once.
        let layer = state.sessions.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(2)).await;
            if let Some(m) = layer.maintenance.get() {
                let held = m.take_held();
                layer.replay_held(held);
            }
        });
    }
    // Governance: database copies (`db_backup`), retention of conversations (`retention`), pruning of
    // the audit log (`audit.retention_days`).
    log.info(&format!(
        "deployment: {} mode",
        config.deployment.mode.as_str()
    ));
    {
        let registry = state.sessions.registry.clone();
        tasks.spawn(state.governance.clone().run(
            state.db_path.clone(),
            move || {
                registry
                    .running_turns()
                    .into_iter()
                    .map(|(s, _)| s.stored_id)
                    .collect()
            },
            shutdown.clone(),
        ));
    }
    // Whoever loses their access loses what works for them too.
    tasks.spawn(state.sessions.clone().watch_access(shutdown.clone()));
    // Scheduled jobs: recovery and retention always, the scheduler itself
    // only with `cron.enabled` (manual runs work either way).
    if config.cron.enabled {
        log.info(&format!(
            "cron: scheduler enabled (time zone {})",
            state.cron.timezone()
        ));
    } else {
        log.info("cron: scheduler disabled (cron.enabled is false)");
    }
    tasks.spawn(state.cron.clone().run());
    neo_server::updater::spawn(state.clone());
    // Kanban: workers for the ready tasks (recovery of interrupted ones first). Active by default,
    // bounded (`kanban.*`); `kanban.dispatch: false` leaves the boards to be moved by hand.
    tasks.spawn(state.kanban.clone().run());
    // Matrix mode: the runs a previous server left unfinished go on.
    if let Some(runs) = state.sessions.fan_out() {
        runs.resume(&state.governance, &log).await;
    }
    // The results of sub-agents a previous server could not deliver.
    if let Some(sub) = &state.subagents {
        sub.resume_reports(&state.governance, &log).await;
    }
    // Oracle: reports of the work it handed over, morning brief and night pass (nothing while it is off).
    tasks.spawn(state.oracle.clone().run());
    // Rooms that follow a Kanban board: the tasks done, blocked or given up are announced in them.
    tasks.spawn(neo_server::room_triggers::run(
        state.sessions.clone(),
        shutdown.clone(),
    ));
    // Slack and Teams (nothing while both are off).
    tasks.spawn(neo_server::chat::run(state.clone(), shutdown.clone()));
    // Answers to interviews that came in while the server stopped.
    tasks.spawn(neo_server::interview::deliver_waiting(
        state.sessions.clone(),
    ));
    // Code mode: folders of the sessions that ended.
    if let Some(code) = state.sessions.code.get() {
        let registry = state.sessions.registry.clone();
        tasks.spawn(code.clone().run(
            move || {
                registry
                    .running_turns()
                    .into_iter()
                    .map(|(s, _)| s.stored_id)
                    .collect()
            },
            shutdown.clone(),
        ));
        tasks.spawn(neo_server::code::watch::run(
            state.sessions.clone(),
            shutdown.clone(),
        ));
        tasks.spawn(neo_server::code::issues::run(
            state.sessions.clone(),
            shutdown.clone(),
        ));
    }
    // Skill curator: proposals only (see `skills.curator`); does nothing unless enabled.
    if let Some(c) = &state.curator {
        tasks.spawn(c.clone().run());
    }
    if let Some(c) = &state.memory_curator {
        tasks.spawn(c.clone().run());
    }
    match &state.semantic {
        Some(s) => drop(tasks.spawn(s.clone().run(shutdown.clone()))),
        // Turned off: nothing of the documents stays in the index.
        None => drop(state.store.semantic_clear(None).await),
    }
    tasks.spawn(run_token_purge(
        state.auth.clone(),
        shutdown.clone(),
        PURGE_PERIOD,
    ));

    let traces = state.sessions.tracing.get().cloned();
    let result = serve_until(listener, router(state), shutdown.clone(), SHUTDOWN_DEADLINE).await;

    // Reached after a signal, or if the server failed: stop everything else.
    shutdown.cancel();
    let _ = tokio::time::timeout(SHUTDOWN_DEADLINE, async {
        while tasks.join_next().await.is_some() {}
    })
    .await;
    tasks.shutdown().await;
    // How the work that was stopped ended is told by its last spans.
    if let Some(t) = traces {
        let _ = tokio::time::timeout(Duration::from_secs(2), t.flush()).await;
    }
    // Live MCP servers are closed (their processes waited for, bounded).
    if let Some(m) = mcp_service {
        m.shutdown().await;
    }
    eprintln!("neo-server: stopped");
    result?;
    if neo_server::app::restart_requested() {
        eprintln!("neo-server: restart requested, exiting with {RESTART_EXIT}");
        std::process::exit(RESTART_EXIT);
    }
    Ok(())
}
