//! The tool daemon with an isolated desktop that has no cgroup, for the screenshots of the documentation: the machine
//! that makes them seldom delegates one. Never a daemon to run elsewhere: nothing bounds what the programs use.
//!
//! `screen_demo SOCKET WORKSPACES HOMES APPS` (`APPS`: a folder of `.desktop` entries).

#[cfg(target_os = "linux")]
#[tokio::main]
async fn main() {
    use std::path::PathBuf;
    use std::sync::Arc;

    use neo_tools::daemon::netproxy::{SystemDialer, SystemResolver};
    use neo_tools::daemon::server::{serve, ServerCaps};
    use neo_tools::daemon::workspace::WorkspaceRoot;
    use neo_tools::daemon::DaemonRunner;

    let mut a = std::env::args_os().skip(1).map(PathBuf::from);
    let mut next = || a.next().expect("SOCKET WORKSPACES HOMES APPS");
    let (socket, ws, homes, apps) = (next(), next(), next(), next());
    let root = Arc::new(WorkspaceRoot::open(&ws, 200 << 20).expect("workspaces"));
    let runner = DaemonRunner::new(root, ws, None).with_desktop(|d| {
        d.unconfined_for_tests(
            homes,
            apps,
            Arc::new(SystemResolver),
            Arc::new(SystemDialer),
        )
    });
    let listener = tokio::net::UnixListener::bind(&socket).expect("socket");
    serve(listener, Arc::new(runner), ServerCaps::default()).await;
}

#[cfg(not(target_os = "linux"))]
fn main() {}
