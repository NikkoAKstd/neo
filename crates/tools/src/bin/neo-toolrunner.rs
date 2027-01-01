//! The tool daemon binary.
//!
//! Usage:
//!   neo-toolrunner --socket PATH --workspaces PATH [--quota-bytes N]
//!                     [--profile NAME] [--roots-file PATH] [--root NAME:ro|rw:/ABSOLUTE/PATH]...
//!                     [--network-file PATH] [--network-mode deny|allowlist|open]
//!                     [--network-allow HOST[:PORT]|@preset]... [--network-internal "NAME:PORT CIDR"]...
//!                     [--browser PATH]    (the Chromium of the `browser` tool; default: the system's)
//!                     [--peer-uid UID]    (only this uid may connect; no systemd socket unit, e.g. Kubernetes)
//!                     [--allow-root]      (neo-tools-root.service only: docs/fr/contributing/security/root-tools.md)
//!   neo-toolrunner --mcp --socket PATH --mcp-state DIR [--max-live N]
//!                     [--allow-launchers] [--peer-uid UID]
//!   neo-toolrunner --engine --socket PATH --mcp-state DIR [--max-live N] [--engine-path DIR]...
//!                     [--roots-file PATH] [--root NAME:rw:/ABSOLUTE/PATH]... [--peer-uid UID]
//!
//! `--engine` is the engine daemon (`neo-engine.service`, its own uid `neo-engine`): it runs the
//! external harnesses (Claude Code, Codex...) and refuses the tool and MCP requests. `--mcp-state` is
//! its state directory too.
//!
//! `--mcp` is the MCP daemon (`neo-mcp.service`, its own uid): it runs the
//! stdio MCP servers and refuses the tool requests; the tool daemon refuses
//! the MCP ones.
//!
//! Started by `neo-tools.socket` (systemd socket activation), the daemon
//! serves on the socket systemd passes and leaves `--socket` alone (it is
//! then the path of that socket, for the logs); otherwise it binds `--socket`.
//!
//! No secret and no API key is read from the environment or the command line.

#[cfg(unix)]
fn main() {
    use std::process::exit;

    let mut socket = None;
    let mut workspaces = None;
    let mut quota = None;
    let mut mcp = false;
    let mut engine = false;
    let mut engine_path: Vec<std::path::PathBuf> = Vec::new();
    let mut mcp_state = None;
    let mut max_live = None;
    let mut allow_launchers = false;
    let mut allow_root = false;
    let mut roots_file = None;
    let mut root_args: Vec<String> = Vec::new();
    let mut network_file = None;
    let mut network_lines: Vec<String> = Vec::new();
    let mut profile = None;
    let mut peer_uid = None;
    let mut browser = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--mcp" => {
                mcp = true;
                continue;
            }
            "--engine" => {
                engine = true;
                continue;
            }
            "--allow-launchers" => {
                allow_launchers = true;
                continue;
            }
            "--allow-root" => {
                allow_root = true;
                continue;
            }
            _ => {}
        }
        let value = args.next();
        match (a.as_str(), value) {
            ("--socket", Some(v)) => socket = Some(v),
            ("--workspaces", Some(v)) => workspaces = Some(v),
            ("--quota-bytes", Some(v)) => match v.parse::<u64>() {
                Ok(n) => quota = Some(n),
                Err(_) => usage("--quota-bytes needs a number"),
            },
            ("--mcp-state", Some(v)) => mcp_state = Some(v),
            ("--engine-path", Some(v)) => engine_path.push(v.into()),
            ("--roots-file", Some(v)) => roots_file = Some(v),
            ("--root", Some(v)) => root_args.push(v),
            ("--profile", Some(v)) => profile = Some(v),
            ("--peer-uid", Some(v)) => match v.parse::<u32>() {
                Ok(n) => peer_uid = Some(n),
                Err(_) => usage("--peer-uid needs a numeric uid"),
            },
            ("--browser", Some(v)) => browser = Some(std::path::PathBuf::from(v)),
            ("--network-file", Some(v)) => network_file = Some(v),
            ("--network-mode", Some(v)) => network_lines.push(format!("mode {v}")),
            ("--network-allow", Some(v)) => network_lines.push(format!("allow {v}")),
            ("--network-internal", Some(v)) => network_lines.push(format!("internal {v}")),
            ("--network-proxy", Some(v)) => network_lines.push(format!("proxy {v}")),
            ("--network-proxy-auth-env", Some(v)) => {
                network_lines.push(format!("proxy-auth-env {v}"))
            }
            ("--network-no-proxy", Some(v)) => network_lines.push(format!("no-proxy {v}")),
            ("--max-live", Some(v)) => match v.parse::<usize>() {
                Ok(n) if (1..=16).contains(&n) => max_live = Some(n),
                _ => usage("--max-live needs a number from 1 to 16"),
            },
            _ => usage(&format!("unexpected argument {a}")),
        }
    }
    if browser.is_some() && (engine || mcp) {
        usage("--browser is for the tool daemon only");
    }
    if engine {
        if mcp || allow_root || allow_launchers {
            usage("--engine excludes --mcp, --allow-root and --allow-launchers");
        }
        if profile.is_some()
            || workspaces.is_some()
            || quota.is_some()
            || network_file.is_some()
            || !network_lines.is_empty()
        {
            usage("--workspaces, --quota-bytes, --profile and --network-* are for the tool daemon, not --engine");
        }
        let (Some(socket), Some(state)) = (socket, mcp_state) else {
            usage("--engine needs --socket and --mcp-state")
        };
        let file = roots_file.map(std::path::PathBuf::from);
        // A list that is refused leaves the daemon with NO root: harnesses then only get their
        // private per-session workspace.
        let roots = match neo_tools::daemon::load_roots(file.as_deref(), &root_args, 0) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("neo-toolrunner: warning: no host root is served: {e}");
                Vec::new()
            }
        };
        let config = neo_tools::daemon::EngineConfig {
            socket: socket.into(),
            state_dir: state.into(),
            max_live: max_live.unwrap_or(neo_tools::daemon::engine::ENGINE_MAX_LIVE),
            path_dirs: engine_path,
            roots,
            peer_uid,
        };
        block_on(neo_tools::daemon::run_engine(config));
        return;
    }
    if !engine_path.is_empty() {
        usage("--engine-path needs --engine");
    }
    if mcp {
        if allow_root {
            usage("--allow-root is for the tool daemon only, never --mcp");
        }
        if profile.is_some()
            || workspaces.is_some()
            || quota.is_some()
            || roots_file.is_some()
            || !root_args.is_empty()
            || network_file.is_some()
            || !network_lines.is_empty()
        {
            usage("--workspaces, --quota-bytes, --roots-file, --root and --network-* are for the tool daemon, not --mcp");
        }
        let (Some(socket), Some(state)) = (socket, mcp_state) else {
            usage("--mcp needs --socket and --mcp-state")
        };
        let config = neo_tools::daemon::McpConfig {
            socket: socket.into(),
            state_dir: state.into(),
            max_live: max_live.unwrap_or(neo_tools::daemon::mcp::MCP_MAX_LIVE),
            allow_launchers,
            peer_uid,
        };
        block_on(neo_tools::daemon::run_mcp(config));
        return;
    }
    if mcp_state.is_some() || max_live.is_some() || allow_launchers {
        usage("--mcp-state, --max-live and --allow-launchers need --mcp");
    }
    let (Some(socket), Some(workspaces)) = (socket, workspaces) else {
        usage("--socket and --workspaces are required")
    };
    let mut config = neo_tools::daemon::Config::for_paths(socket, workspaces);
    config.allow_root = allow_root;
    config.peer_uid = peer_uid;
    config.browser = browser;
    if let Some(q) = quota {
        config.quota_bytes = q;
    }
    if let Some(p) = profile {
        // `p_<profile>` must be a valid workspace key: the profile id rules (neo_store).
        let ok = !p.is_empty()
            && p.len() <= 64
            && p.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
        if !ok {
            usage("--profile needs a profile id (a-z, 0-9, _ and -, at most 64)");
        }
        config.profile = Some(p);
    }
    // The daemon's own list of host folders. A list that is refused leaves the daemon with NO
    // root (the file tools and the shell keep working on the workspaces), and says so.
    let file = roots_file.map(std::path::PathBuf::from);
    match neo_tools::daemon::load_roots(file.as_deref(), &root_args, 0) {
        Ok(r) => config.roots = r,
        Err(e) => eprintln!("neo-toolrunner: warning: no host root is served: {e}"),
    }
    // The daemon's own network policy. A file or arguments that are refused leave the daemon
    // with `deny` (fail closed): no shell or script call gets any network, and it says so.
    let nfile = network_file.map(std::path::PathBuf::from);
    match neo_tools::daemon::net::load_outbound(nfile.as_deref(), &network_lines, 0) {
        Ok(Some(p)) => neo_tools::outbound::declare(p),
        Ok(None) => {}
        // Without its proxy the daemon would connect directly: it does not start.
        Err(e) => {
            eprintln!("neo-toolrunner: the company proxy is refused: {e}");
            std::process::exit(2);
        }
    }
    config.network = match neo_tools::daemon::net::load_network(nfile.as_deref(), &network_lines, 0)
    {
        Ok(n) => n,
        Err(e) => {
            eprintln!("neo-toolrunner: warning: the network policy is refused, using deny: {e}");
            neo_core::netpolicy::NetSettings {
                mode: neo_core::netpolicy::NetMode::Deny,
                allow: Vec::new(),
                ..Default::default()
            }
        }
    };
    block_on(neo_tools::daemon::run(config));

    /// Stops on `SIGTERM`. Without a handler the kernel already does it, except for the first process of a container,
    /// which would ignore the signal and make Kubernetes wait out its whole grace period.
    fn stop_on_sigterm() {
        extern "C" fn stop(_: libc::c_int) {
            // SAFETY: `_exit` is async-signal-safe.
            unsafe { libc::_exit(0) }
        }
        let handler: extern "C" fn(libc::c_int) = stop;
        // SAFETY: the handler only calls `_exit`; programs started later get the default action back at `exec`.
        unsafe { libc::signal(libc::SIGTERM, handler as libc::sighandler_t) };
    }

    fn block_on(f: impl std::future::Future<Output = Result<(), String>>) {
        stop_on_sigterm();
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(r) => r,
            Err(e) => {
                eprintln!("neo-toolrunner: cannot start the runtime: {e}");
                exit(1);
            }
        };
        if let Err(e) = runtime.block_on(f) {
            eprintln!("neo-toolrunner: {e}");
            exit(1);
        }
    }

    fn usage(msg: &str) -> ! {
        eprintln!("neo-toolrunner: {msg}");
        eprintln!(
            "usage: neo-toolrunner --socket PATH --workspaces PATH [--quota-bytes N] \
             [--roots-file PATH] [--root NAME:ro|rw:/PATH]... [--network-file PATH] \
             [--network-mode deny|allowlist|open] [--network-allow HOST[:PORT]|@preset]... [--network-internal \"NAME:PORT CIDR\"]... [--network-proxy URL] [--network-no-proxy HOST]... \
             [--browser PATH]"
        );
        eprintln!(
            "       neo-toolrunner --engine --socket PATH --mcp-state DIR [--max-live N] \
             [--engine-path DIR]... [--roots-file PATH] [--root NAME:rw:/PATH]..."
        );
        eprintln!(
            "       neo-toolrunner --mcp --socket PATH --mcp-state DIR [--max-live N] \
             [--allow-launchers]"
        );
        exit(2);
    }
}

#[cfg(not(unix))]
fn main() {
    eprintln!("neo-toolrunner only runs on Linux");
    std::process::exit(2);
}
