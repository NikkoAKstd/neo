//! The link between the server and tool daemons in other pods (`tools.mode` of the Helm chart; `neo_tools::link`).
//!
//!   neo-link serve  --port 7443 --target /run/neo/tools.sock --tls DIR
//!   neo-link dial   --route /run/neo/tools.sock=neo-tools:7443 [--route ...] --tls DIR
//!   neo-link agents --socket PATH --templates DIR --tls DIR --max N
//!                   (POD_NAME and POD_UID in the environment; the pod's service account)
//!
//! `DIR` holds `tls.crt`, `tls.key` and `ca.crt` (the authority of the other end).

#[cfg(unix)]
#[tokio::main(flavor = "current_thread")]
async fn main() {
    use neo_tools::{agent_pods, link};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use tokio::signal::unix::{signal, SignalKind};
    use tokio_util::sync::CancellationToken;

    fn die(why: impl std::fmt::Display) -> ! {
        eprintln!("neo-link: {why}");
        std::process::exit(2);
    }
    let mut args = std::env::args().skip(1);
    let role = args.next().unwrap_or_default();
    let mut options: Vec<(String, String)> = Vec::new();
    while let Some(name) = args.next() {
        let value = args
            .next()
            .unwrap_or_else(|| die(format!("{name} needs a value")));
        options.push((name, value));
    }
    let known: &[&str] = match role.as_str() {
        "serve" => &["--port", "--target", "--tls"],
        "dial" => &["--route", "--tls"],
        "agents" => &["--socket", "--templates", "--tls", "--max"],
        _ => die("usage: neo-link serve|dial|agents ..."),
    };
    if let Some((name, _)) = options.iter().find(|(n, _)| !known.contains(&n.as_str())) {
        die(format!("unexpected option {name}"));
    }
    let get = |name: &str| -> &str {
        options
            .iter()
            .find(|(n, _)| n == name)
            .map_or_else(|| die(format!("{name} is required")), |(_, v)| v.as_str())
    };
    let tls = Path::new(get("--tls"));
    let bind = |path: &Path| {
        link::bind(path).unwrap_or_else(|e| die(format!("cannot open {}: {e}", path.display())))
    };

    let stop = CancellationToken::new();
    let mut term = signal(SignalKind::terminate()).unwrap_or_else(|e| die(e));
    let stopped = stop.clone();
    tokio::spawn(async move {
        term.recv().await;
        stopped.cancel();
    });

    match role.as_str() {
        "serve" => {
            let config = link::server_config(tls).unwrap_or_else(|e| die(e));
            let port: u16 = get("--port")
                .parse()
                .unwrap_or_else(|_| die("--port: a number"));
            // Both families, or IPv4 alone on a node without IPv6.
            let listener = match tokio::net::TcpListener::bind(("::", port)).await {
                Ok(l) => l,
                Err(_) => tokio::net::TcpListener::bind(("0.0.0.0", port))
                    .await
                    .unwrap_or_else(|e| die(format!("cannot listen: {e}"))),
            };
            tokio::select! {
                () = link::serve(listener, get("--target").into(), config) => {}
                () = stop.cancelled() => {}
            }
        }
        "dial" => {
            let config = link::client_config(tls).unwrap_or_else(|e| die(e));
            for (_, route) in options.iter().filter(|(n, _)| n == "--route") {
                let (socket, address) = route
                    .split_once('=')
                    .unwrap_or_else(|| die("--route is SOCKET=HOST:PORT"));
                tokio::spawn(link::forward(
                    bind(Path::new(socket)),
                    address.to_owned(),
                    config.clone(),
                ));
            }
            stop.cancelled().await;
        }
        _ => {
            let var = |name: &str| {
                std::env::var(name).unwrap_or_else(|_| die(format!("{name} is not set")))
            };
            let host = var("KUBERNETES_SERVICE_HOST");
            let host = if host.contains(':') {
                format!("[{host}]")
            } else {
                host
            };
            let base = format!("https://{host}:{}", var("KUBERNETES_SERVICE_PORT"));
            let cluster = agent_pods::Cluster::new(
                &base,
                Path::new("/var/run/secrets/kubernetes.io/serviceaccount"),
            )
            .unwrap_or_else(|e| die(e));
            let socket = PathBuf::from(get("--socket"));
            let settings = agent_pods::Settings {
                sockets: socket.parent().map(Path::to_path_buf).unwrap_or_default(),
                templates: get("--templates").into(),
                owner: agent_pods::Owner {
                    name: var("POD_NAME"),
                    uid: var("POD_UID"),
                },
                max: get("--max")
                    .parse()
                    .unwrap_or_else(|_| die("--max: a number")),
                wait: agent_pods::PLACE_TIMEOUT,
                start_timeout: agent_pods::START_TIMEOUT,
                port: agent_pods::PORT,
            };
            let config = link::client_config(tls).unwrap_or_else(|e| die(e));
            let service = Arc::new(agent_pods::Service::new(cluster, settings, config));
            match service.sweep().await {
                Ok(0) => {}
                Ok(n) => eprintln!("neo-link: removed {n} pods of a previous run"),
                // Said, not fatal: a pod creation will tell the same reason to whoever asks.
                Err(e) => eprintln!("neo-link: warning: {e}"),
            }
            service.serve(bind(&socket), stop).await;
        }
    }
}

#[cfg(not(unix))]
fn main() {
    eprintln!("neo-link: Unix only");
    std::process::exit(2);
}
