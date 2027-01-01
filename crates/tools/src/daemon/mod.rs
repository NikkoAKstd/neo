//! The tool daemon: runs the tools the server asks for, in its own process,
//! as another uid, confined to per-session workspaces.
//!
//! - [`workspace`]: session directories and the `openat2`-confined file
//!   operations (Linux only);
//! - [`files`]: the five file tools built on them;
//! - [`shell`]: `shell_exec`, confined by the [`cgroup`] sub-cgroups;
//! - [`code`]: `execute_code`, one confined `python3` per call, calling tools
//!   back through the server;
//! - [`web`]: `web_fetch`, GET-only behind an SSRF filter;
//! - [`server`]: the connection loop speaking the [`crate::wire`] protocol;
//! - [`activation`]: the listening socket passed by systemd;
//! - [`engine`]: the engine daemon (`--engine`), the external harnesses under their own uid;
//! - [`mcp`]: the MCP daemon (`--mcp`), stdio MCP servers behind a pipe of
//!   bounded JSON messages.

pub mod activation;
#[cfg(target_os = "linux")]
pub mod browser;
pub mod bytes;
pub mod cgroup;
pub mod checkpoint;
pub mod cli;
pub mod code;
pub mod compact;
#[cfg(target_os = "linux")]
pub mod confined;
#[cfg(target_os = "linux")]
pub mod desktop;
pub mod docs;
pub mod edit;
pub mod engine;
pub mod envs;
pub mod files;
pub mod library;
pub mod mcp;
mod mcp_isolation;
pub mod net;
#[cfg(target_os = "linux")]
pub mod netns;
pub mod netproxy;
pub mod ocr;
pub(crate) mod outline;
pub mod process;
pub mod server;
pub mod shell;
#[cfg(target_os = "linux")]
pub mod slots;
pub mod web;
pub mod workspace;

use std::path::PathBuf;
use std::sync::Arc;

/// Result of one tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub ok: bool,
    pub content: String,
    pub truncated: bool,
}

#[derive(Debug, Clone)]
pub struct Config {
    /// Unix socket the server connects to.
    pub socket: PathBuf,
    /// Directory holding one workspace per session.
    pub workspaces: PathBuf,
    /// Byte budget of one workspace (and, per hour, of one host root).
    pub quota_bytes: u64,
    /// Host folders served as `@name/...`. The daemon's OWN list: from `--root` arguments
    /// and the roots file, validated by `neo_core::roots`. Empty: nothing of the host.
    pub roots: Vec<neo_core::roots::RootSpec>,
    /// The daemon's own network policy for shell and script calls: a ceiling the server's
    /// `tools.network` can only tighten. Default `open` (the historical behaviour). From
    /// `--network-file` / `--network-mode` / `--network-allow` ([`net::load_network`]).
    pub network: neo_core::netpolicy::NetSettings,
    /// This daemon serves one profile only (`neo-toolrunner --profile NAME`): it refuses any
    /// workspace but `p_<NAME>`. `None`: the single daemon of all profiles.
    pub profile: Option<String>,
    /// `--allow-root` : le démon accepte de tourner sous l'uid 0. Réservé à `neo-tools-root.service`
    /// (phase de développement, `docs/fr/contributing/security/root-tools.md`) ; sans lui, root est toujours refusé.
    pub allow_root: bool,
    /// `--peer-uid N` : seul ce uid (celui du serveur) peut se connecter à la socket que le démon crée
    /// lui-même (sans unité systemd). Voir [`server::ServerCaps::peer_uid`].
    pub peer_uid: Option<u32>,
    /// `--browser PATH`: the Chromium of the `browser` tool. `None`: the system's, if any.
    pub browser: Option<PathBuf>,
}

impl Config {
    pub fn for_paths(socket: impl Into<PathBuf>, workspaces: impl Into<PathBuf>) -> Config {
        Config {
            socket: socket.into(),
            workspaces: workspaces.into(),
            quota_bytes: 200 * 1024 * 1024,
            roots: Vec::new(),
            network: neo_core::netpolicy::NetSettings::default(),
            profile: None,
            allow_root: false,
            peer_uid: None,
            browser: None,
        }
    }
}

/// Where the unit's roots file lives by default (`--roots-file` in `neo-tools.service`). Root
/// owned, not writable by anyone else: neither the server's user nor the tools' own can edit it.
pub const DEFAULT_ROOTS_FILE: &str = "/etc/neo/tools-roots";

/// The daemon's own list of host roots: the file (absent = no file, nothing) then the `--root`
/// arguments, validated TOGETHER by `neo_core::roots` (same rules as the server's
/// `tools.roots`). A file that is not owned by `trusted_uid`, or that group or others can write,
/// is refused whole: a list somebody else may edit would let them open folders.
pub fn load_roots(
    file: Option<&std::path::Path>,
    args: &[String],
    trusted_uid: u32,
) -> Result<Vec<neo_core::roots::RootSpec>, String> {
    use neo_core::roots;
    use std::os::unix::fs::MetadataExt;

    let mut all = Vec::new();
    if let Some(path) = file {
        match std::fs::symlink_metadata(path) {
            Ok(m) => {
                if !m.file_type().is_file() {
                    return Err("the roots file is not a regular file".to_string());
                }
                if m.uid() != trusted_uid || m.mode() & 0o022 != 0 {
                    return Err(
                        "the roots file must be owned by root and not writable by group or others"
                            .to_string(),
                    );
                }
                if m.len() > roots::ROOTS_FILE_MAX as u64 {
                    return Err("the roots file is too large".to_string());
                }
                let text = std::fs::read_to_string(path)
                    .map_err(|e| format!("cannot read the roots file: {}", e.kind()))?;
                all.extend(roots::parse_roots_file(&text)?);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("cannot inspect the roots file: {}", e.kind())),
        }
    }
    for a in args {
        all.push(roots::parse_root_line(a).map_err(|e| format!("--root: {e}"))?);
    }
    roots::check_roots(&all)?;
    Ok(all)
}

/// Checks the host can run the daemon safely. `Err` is fatal; the `Ok`
/// strings are warnings (features that will be unavailable).
pub fn check_preconditions(config: &Config) -> Result<Vec<String>, String> {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = config;
        Err("the tool daemon only runs on Linux".to_string())
    }
    #[cfg(target_os = "linux")]
    {
        use rustix::fs::{openat2, Mode, OFlags, ResolveFlags, CWD};
        use rustix::io::Errno;

        let mut warnings = Vec::new();
        if rustix::process::geteuid().is_root() {
            if !config.allow_root {
                return Err("the tool daemon must not run as root".to_string());
            }
            warnings.push(
                "running as ROOT (--allow-root): the commands of this daemon have full control of the host"
                    .to_string(),
            );
        }
        // openat2 (Linux 5.6) is what confines the file tools.
        match openat2(
            CWD,
            ".",
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
            ResolveFlags::BENEATH,
        ) {
            Ok(_) => {}
            Err(Errno::NOSYS) => warnings.push(
                "openat2 is blocked (ENOSYS): falling back to component-wise \
                 openat(O_NOFOLLOW) confinement"
                    .to_string(),
            ),
            Err(e) => return Err(format!("openat2 probe failed: {e}")),
        }
        if !std::path::Path::new("/sys/fs/cgroup/cgroup.controllers").exists() {
            warnings
                .push("cgroup v2 is not mounted: shell commands cannot be confined".to_string());
        }
        if code::find_python().is_none() {
            warnings.push(
                "python3 is not installed in /usr/local/bin, /usr/bin or /bin: execute_code is \
                 unavailable (every call fails with python_unavailable)"
                    .to_string(),
            );
        }
        Ok(warnings)
    }
}

/// The tools of the daemon: `shell_exec` goes to the [`shell::ShellRunner`],
/// `execute_code` to the [`code::CodeRunner`], `web_fetch` to [`web`],
/// everything else to the [`files::FileRunner`].
pub struct DaemonRunner {
    root: Arc<workspace::WorkspaceRoot>,
    workspaces: PathBuf,
    files: files::FileRunner,
    bytes: bytes::BytesRunner,
    shell: shell::ShellRunner,
    code: code::CodeRunner,
    /// Background processes (`process`, `shell_exec` with `background`).
    process: process::ProcessRunner,
    #[cfg(target_os = "linux")]
    browser: browser::BrowserRunner,
    #[cfg(target_os = "linux")]
    desktop: desktop::DesktopRunner,
    /// Every call holds it shared; a `cli_run` call holds it alone (see [`cli::Gate`]).
    gate: Arc<cli::Gate>,
}

impl DaemonRunner {
    /// Sets the daemon's own network policy, applied to `shell_exec` and `execute_code`: the
    /// stricter of it and what the server asks for.
    pub fn with_network_ceiling(
        mut self,
        ceiling: neo_core::netpolicy::NetSettings,
    ) -> DaemonRunner {
        self.shell = self.shell.with_network_ceiling(ceiling.clone());
        self.process = self.process.with_network_ceiling(ceiling.clone());
        #[cfg(target_os = "linux")]
        {
            self.browser = self.browser.with_network_ceiling(ceiling.clone());
            self.desktop = self.desktop.with_network_ceiling(ceiling.clone());
        }
        self.code = self.code.with_network_ceiling(ceiling);
        self
    }

    /// With the rtk that shortens the output of the model's commands (absent: never shortened).
    pub fn with_compactor(mut self, rtk: Option<compact::Compactor>) -> DaemonRunner {
        self.shell = self.shell.with_compactor(rtk);
        self
    }

    /// Replaces the browser of the `browser` tool (its program, or a test's).
    #[cfg(target_os = "linux")]
    pub fn with_browser(
        mut self,
        f: impl FnOnce(browser::BrowserRunner) -> browser::BrowserRunner,
    ) -> DaemonRunner {
        self.browser = f(self.browser);
        self
    }

    /// Replaces the isolated desktop (a test's).
    #[cfg(target_os = "linux")]
    pub fn with_desktop(
        mut self,
        f: impl FnOnce(desktop::DesktopRunner) -> desktop::DesktopRunner,
    ) -> DaemonRunner {
        self.desktop = f(self.desktop);
        self
    }

    /// The registry of background processes (tests and the daemon's shutdown).
    pub fn processes(&self) -> Arc<process::ProcessRegistry> {
        self.process.registry.clone()
    }

    /// Test seam only: background processes start without a cgroup (their process group is
    /// killed instead). The daemon never calls it.
    #[doc(hidden)]
    pub fn with_unconfined_processes_for_tests(mut self) -> DaemonRunner {
        let reg = process::ProcessRegistry::new(self.root.clone(), self.workspaces.clone(), None)
            .unconfined_for_tests();
        self.process = process::ProcessRunner::new(Arc::new(reg), self.root.clone());
        self
    }

    /// `cgroups: None` leaves the file tools working and makes `shell_exec`
    /// and `execute_code` refuse every call. `python3` is looked up here
    /// ([`code::find_python`]); without it `execute_code` fails with
    /// `python_unavailable`.
    pub fn new(
        root: Arc<workspace::WorkspaceRoot>,
        workspaces: PathBuf,
        cgroups: Option<cgroup::Delegation>,
    ) -> DaemonRunner {
        let caps = cgroup::CallCaps::of(cgroups.as_ref());
        let registry = Arc::new(
            process::ProcessRegistry::new(root.clone(), workspaces.clone(), cgroups.clone())
                .with_caps(caps),
        );
        DaemonRunner {
            root: root.clone(),
            workspaces: workspaces.clone(),
            files: files::FileRunner::new(root.clone()),
            bytes: bytes::BytesRunner::new(root.clone()),
            shell: shell::ShellRunner::new(root.clone(), workspaces.clone(), cgroups.clone())
                .with_caps(caps),
            process: process::ProcessRunner::new(registry, root.clone()),
            #[cfg(target_os = "linux")]
            browser: browser::BrowserRunner::new(root.clone(), cgroups.clone()),
            #[cfg(target_os = "linux")]
            desktop: desktop::DesktopRunner::new(root.clone(), cgroups.clone()),
            code: code::CodeRunner::new(root, workspaces, cgroups, code::find_python())
                .with_caps(caps),
            gate: cli::Gate::new(),
        }
    }
}

#[async_trait::async_trait]
impl server::ToolRunner for DaemonRunner {
    async fn exec(&self, call: server::ExecCall, ctx: server::CallCtx) -> Result<Output, String> {
        // Asked by the diagnostic, never by a model.
        if call.tool == crate::netprobe::CHECK {
            let said = crate::netprobe::asked(&call.args).await;
            return Ok(Output {
                ok: said.is_some(),
                content: said.unwrap_or_else(|| "invalid_args".into()),
                truncated: false,
            });
        }
        if call.tool == ocr::CHECK {
            let said = tokio::task::spawn_blocking(ocr::languages_here).await;
            let said = said.map_err(|_| "internal_error".to_string())?;
            return Ok(Output {
                ok: said.is_ok(),
                content: said.unwrap_or_else(|e| e),
                truncated: false,
            });
        }
        if call.tool == "cli_run" {
            // A background process of the same uid could read the environment of the program
            // that carries a secret: no `cli_run` while one runs.
            if self.process.registry.any_running() {
                return Ok(Output {
                    ok: false,
                    content: "cli_run is refused: background processes are running; stop them \
                              (process kill) and retry"
                        .to_string(),
                    truncated: false,
                });
            }
            // A browser and a desktop run under the same uid too.
            #[cfg(target_os = "linux")]
            for (open, what) in [
                (
                    self.browser.any_open(),
                    "a browser is open; close it (browser close)",
                ),
                (
                    self.desktop.any_open(),
                    "a desktop is open; close it (computer close)",
                ),
            ] {
                if open {
                    return Ok(Output {
                        ok: false,
                        content: format!("cli_run is refused: {what} and retry"),
                        truncated: false,
                    });
                }
            }
            // Alone: no other call of this uid may be alive while a secret is in an environment.
            let Some(_alone) = self.gate.exclusive(cli::GATE_WAIT).await else {
                return Ok(Output {
                    ok: false,
                    content: "cli_run is refused: other tool calls are still running; retry"
                        .to_string(),
                    truncated: false,
                });
            };
            return cli::exec(&self.shell, call, ctx).await;
        }
        let _shared = self.gate.shared().await;
        #[cfg(target_os = "linux")]
        if call.tool == browser::NAME {
            return self.browser.exec(call, ctx).await;
        }
        #[cfg(target_os = "linux")]
        if call.tool == desktop::NAME {
            return self.desktop.exec(call, ctx).await;
        }
        let session = call.session_id.clone();
        let mut call = call;
        // The environment of the profile's project (`envk`, chosen by the server): added to the
        // environment of a command or a script. Whatever the model wrote under that name is gone
        // already (the server replaces it); here it is taken out so no tool sees it as an argument.
        if matches!(call.tool.as_str(), "shell_exec" | "execute_code") {
            let choice = call
                .args
                .as_object_mut()
                .and_then(|m| m.remove("envk"))
                .and_then(envs::EnvChoice::parse);
            if let Some(c) = choice {
                let own = c.workspace.as_deref();
                let home = self.workspaces.join(own.unwrap_or(&session));
                match envs::prepare(&home, &c.key, shell::SHELL_PATH, self.code.python()).await {
                    Ok(plan) => call.env_secrets.extend(plan.vars),
                    Err(e) => {
                        eprintln!("neo-toolrunner: environment {} not prepared: {e}", c.key)
                    }
                }
                if own.is_some() {
                    // The folder of the session is a clone: what programs write in `~` goes to the
                    // environment, not among the files of the repository.
                    let home = home.join("home");
                    if envs::mkdir(&home).is_ok() {
                        let home = home.to_string_lossy().into_owned();
                        call.env_vars.insert("HOME".into(), home);
                    }
                }
                call.env_vars.extend(c.vars);
            }
        }
        if call.tool == "process" {
            let out = self.process.exec(call, ctx).await?;
            return Ok(process::with_notes(
                self.process.registry.drain_notes(&session),
                out,
            ));
        } else if call.tool == "shell_exec" {
            let mut call = call;
            if let Some(mode) = shell::split_background(&mut call.args) {
                // `background` (or `pty`): the process outlives the call.
                let out = match mode {
                    Ok(()) => self.process.start(call).await?,
                    Err(m) => Output {
                        ok: false,
                        content: m,
                        truncated: false,
                    },
                };
                return Ok(process::with_notes(
                    self.process.registry.drain_notes(&session),
                    out,
                ));
            }
            let out = self.shell.exec(call, ctx).await?;
            return Ok(process::with_notes(
                self.process.registry.drain_notes(&session),
                out,
            ));
        } else if call.tool == "execute_code" {
            self.code.exec(call, ctx).await
        } else if call.tool == "web_fetch" {
            web::exec(call, ctx).await
        } else if bytes::is_bytes_tool(&call.tool) {
            self.bytes.exec(call, ctx).await
        } else {
            self.files.exec(call, ctx).await
        }
    }

    async fn drop_workspace(&self, session_id: &str) -> Result<(), String> {
        // The session is over: nothing of it may keep running.
        self.process.registry.kill_session(session_id).await;
        #[cfg(target_os = "linux")]
        {
            self.browser.close_workspace(session_id);
            self.desktop.close_workspace(session_id);
        }
        self.files.drop_workspace(session_id).await
    }

    async fn connection_closed(&self, connection: u64) {
        // The client is gone: the processes it started have no owner any more.
        self.process.registry.kill_connection(connection).await;
        #[cfg(target_os = "linux")]
        {
            self.browser.close_connection(connection);
            self.desktop.close_connection(connection);
        }
    }
}

/// Runs the daemon until the process is stopped.
pub async fn run(config: Config) -> Result<(), String> {
    for w in check_preconditions(&config)? {
        eprintln!("neo-toolrunner: warning: {w}");
    }
    // Before anything else is started: the daemon moves into its supervisor
    // cgroup and reaps the calls of a previous run. Without a usable
    // delegation the file tools still work and shell_exec refuses to run.
    let cgroups = match cgroup::Delegation::setup_own() {
        Ok(d) => Some(d),
        Err(e) => {
            eprintln!("neo-toolrunner: warning: shell_exec and execute_code are disabled: {e}");
            None
        }
    };
    let (host, warnings) = workspace::HostRoots::open(
        &config.roots,
        config.quota_bytes,
        Some(config.workspaces.as_path()),
    );
    for w in warnings {
        eprintln!("neo-toolrunner: warning: {w}");
    }
    let root = workspace::WorkspaceRoot::open(&config.workspaces, config.quota_bytes)
        .map_err(|e| format!("cannot open the workspaces directory: {e}"))?
        .with_host_roots(host);
    let purged = root
        .purge_orphans()
        .map_err(|e| format!("cannot clean the workspaces directory: {e}"))?;
    if purged > 0 {
        eprintln!("neo-toolrunner: removed {purged} stray entries from the workspaces directory");
    }

    match root.adopt_old_names() {
        Ok(0) => {}
        Ok(n) => eprintln!("neo-toolrunner: {n} folders of the workspaces follow the new name"),
        Err(e) => eprintln!("neo-toolrunner: warning: old workspace folders not renamed: {e}"),
    }

    let legacy = root
        .purge_legacy_sessions(&[
            crate::client::PROFILE_WORKSPACE_PREFIX,
            crate::client::SHARED_WORKSPACE_PREFIX,
            crate::client::CODE_WORKSPACE_PREFIX,
            crate::client::ENV_WORKSPACE_PREFIX,
        ])
        .map_err(|e| format!("cannot remove the per-session workspaces: {e}"))?;
    if legacy > 0 {
        eprintln!(
            "neo-toolrunner: removed {legacy} per-session workspaces (one workspace per profile now, plus the shared ones)"
        );
    }

    // Under systemd the socket comes from `neo-tools.socket` (owned by
    // the server's user, mode 0600) and the daemon never touches its path.
    // Without one, the daemon binds `--socket` itself.
    let listener = match activation::take_listener()? {
        Some(l) => tokio::net::UnixListener::from_std(l)
            .map_err(|e| format!("cannot use the socket passed by systemd: {e}"))?,
        None => bind(&config.socket)?,
    };

    let runner = DaemonRunner::new(Arc::new(root), config.workspaces.clone(), cgroups)
        .with_network_ceiling(config.network.clone())
        .with_compactor(compact::Compactor::installed());
    #[cfg(target_os = "linux")]
    let runner = {
        browser::sweep_profiles();
        desktop::sweep_homes();
        match config.browser.clone() {
            Some(p) => runner.with_browser(|b| b.with_program(p)),
            None => runner,
        }
    };
    let runner = Arc::new(runner);
    let caps = server::ServerCaps {
        only_workspace: config
            .profile
            .as_deref()
            .map(crate::client::profile_workspace_key),
        peer_uid: config.peer_uid,
        ..server::ServerCaps::default()
    };
    server::serve(listener, runner, caps).await;
    Ok(())
}

/// Settings of the MCP daemon (`neo-toolrunner --mcp`).
#[derive(Debug, Clone)]
pub struct McpConfig {
    /// Unix socket the server connects to (when not passed by systemd).
    pub socket: PathBuf,
    /// State directory: one `servers/<name>` directory per server.
    pub state_dir: PathBuf,
    /// Servers alive at once (`--max-live`).
    pub max_live: usize,
    /// `npx`, `uvx`, ... accepted as commands (`--allow-launchers`).
    pub allow_launchers: bool,
    /// `--peer-uid N` : seul ce uid (celui du serveur) peut se connecter à la socket que le démon crée
    /// lui-même (sans unité systemd).
    pub peer_uid: Option<u32>,
}

/// Runs the MCP daemon until the process is stopped. Linux only, never as
/// root. Without a usable delegated cgroup it still answers, and refuses
/// every start (`mcp_cgroup_failed`): a server is never run unconfined.
pub async fn run_mcp(config: McpConfig) -> Result<(), String> {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = config;
        Err("the MCP daemon only runs on Linux".to_string())
    }
    #[cfg(target_os = "linux")]
    {
        if rustix::process::geteuid().is_root() {
            return Err("the MCP daemon must not run as root".to_string());
        }
        // Before any secret reaches this process.
        mcp::make_undumpable().map_err(|e| format!("cannot make the daemon non-dumpable: {e}"))?;
        if config.max_live == 0 {
            return Err("--max-live must be at least 1".to_string());
        }
        let confinement = match cgroup::Delegation::setup_own() {
            Ok(d) => mcp::Confinement::Cgroups(d),
            Err(e) => {
                eprintln!(
                    "neo-toolrunner: warning: no MCP server can start (mcp_cgroup_failed): {e}"
                );
                mcp::Confinement::None
            }
        };
        let mut opts = mcp::McpOptions::new(&config.state_dir);
        opts.max_live = config.max_live;
        opts.allow_launchers = config.allow_launchers;
        let daemon = mcp::McpDaemon::new(opts, confinement)?;
        use crate::wire::McpIsolation;
        match daemon.isolation() {
            McpIsolation::Full => {
                eprintln!("neo-toolrunner: MCP servers are isolated from each other")
            }
            McpIsolation::Partial => eprintln!(
                "neo-toolrunner: warning: MCP servers cannot read each other's files and secrets, \
                 but can send each other signals (this needs Linux 6.12)"
            ),
            McpIsolation::Shared => eprintln!(
                "neo-toolrunner: warning: MCP servers are NOT isolated from each other: this kernel \
                 has no Landlock, so one server can read the files and secrets of the others"
            ),
        }
        let listener = match activation::take_listener()? {
            Some(l) => tokio::net::UnixListener::from_std(l)
                .map_err(|e| format!("cannot use the socket passed by systemd: {e}"))?,
            None => bind(&config.socket)?,
        };
        mcp::serve_mcp_for(listener, Arc::new(daemon), config.peer_uid).await;
        Ok(())
    }
}

/// Settings of the engine daemon (`neo-toolrunner --engine`).
#[derive(Debug, Clone)]
pub struct EngineConfig {
    pub socket: PathBuf,
    /// State directory: the harnesses' `HOME` and one private workspace per session.
    pub state_dir: PathBuf,
    /// Runs alive at once (`--max-live`).
    pub max_live: usize,
    /// Extra directories searched for the harness programs (`--engine-path`).
    pub path_dirs: Vec<PathBuf>,
    /// The daemon's own folders (`--root`, `--roots-file`), read-write ones usable as working folder.
    pub roots: Vec<neo_core::roots::RootSpec>,
    pub peer_uid: Option<u32>,
}

/// Runs the engine daemon until the process is stopped. Linux only, never as root. Without a usable
/// delegated cgroup it still answers and refuses every start (`engine_cgroup_failed`).
pub async fn run_engine(config: EngineConfig) -> Result<(), String> {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = config;
        Err("the engine daemon only runs on Linux".to_string())
    }
    #[cfg(target_os = "linux")]
    {
        if rustix::process::geteuid().is_root() {
            return Err("the engine daemon must not run as root".to_string());
        }
        // Before any secret reaches this process: the harnesses run under the same uid.
        mcp::make_undumpable().map_err(|e| format!("cannot make the daemon non-dumpable: {e}"))?;
        if config.max_live == 0 {
            return Err("--max-live must be at least 1".to_string());
        }
        for d in &config.path_dirs {
            if !d.is_absolute() {
                return Err("--engine-path needs absolute directories".to_string());
            }
        }
        let confinement = match cgroup::Delegation::setup_own() {
            Ok(d) => mcp::Confinement::Cgroups(d),
            Err(e) => {
                eprintln!(
                    "neo-toolrunner: warning: no harness can start (engine_cgroup_failed): {e}"
                );
                mcp::Confinement::None
            }
        };
        let mut opts = engine::EngineOptions::new(&config.state_dir);
        opts.max_live = config.max_live;
        opts.path_dirs = config.path_dirs;
        opts.roots = config.roots;
        let daemon = engine::EngineDaemon::new(opts, confinement)?;
        let listener = match activation::take_listener()? {
            Some(l) => tokio::net::UnixListener::from_std(l)
                .map_err(|e| format!("cannot use the socket passed by systemd: {e}"))?,
            None => bind(&config.socket)?,
        };
        engine::serve_engine_for(listener, Arc::new(daemon), config.peer_uid).await;
        Ok(())
    }
}

/// Binds the daemon's own socket at `path` (no socket activation).
fn bind(path: &std::path::Path) -> Result<tokio::net::UnixListener, String> {
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};

    // A socket left by a previous run is replaced; anything else is an error.
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_socket() => {
            std::fs::remove_file(path)
                .map_err(|e| format!("cannot remove the stale socket: {e}"))?;
        }
        Ok(_) => return Err("the socket path exists and is not a socket".to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("cannot inspect the socket path: {e}")),
    }
    let listener =
        tokio::net::UnixListener::bind(path).map_err(|e| format!("cannot bind the socket: {e}"))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o660))
        .map_err(|e| format!("cannot set the socket mode: {e}"))?;
    Ok(listener)
}
