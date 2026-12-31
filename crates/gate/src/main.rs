use neo_gate::app::{code_link, router, site, Config, DOMAIN};
use neo_gate::store::{Error, Store};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "neo-gate: the sign-in page of the docker compose install

  neo-gate serve          the page, and the way to the server (what the container runs)
  neo-gate code           a new code for the first account
  neo-gate people         who has an account
  neo-gate link NAME      a link that adds a passkey to this account, when the others are lost
  neo-gate remove NAME    remove this account, its passkeys and its sessions

Environment: NEO_GATE_ORIGIN (https://your.domain), NEO_GATE_DATA (/var/lib/neo-gate),
NEO_GATE_LISTEN (0.0.0.0:8080), NEO_GATE_UPSTREAM (127.0.0.1:9119)";

fn var(name: &str, default: &str) -> String {
    std::env::var(name)
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.to_owned())
}

fn address(name: &str, default: &str) -> Result<SocketAddr, String> {
    let v = var(name, default);
    v.parse()
        .map_err(|_| format!("{name}={v}: expected ADDRESS:PORT"))
}

fn say(e: &Error) -> String {
    match e {
        Error::Refused("unknown-person") => "nobody has this name (neo-gate people)".into(),
        Error::Refused("last-admin") => {
            "this is the last administrator: invite another one first".into()
        }
        e => e.to_string(),
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if args == ["--version"] {
        println!("neo-gate {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if !matches!(
        args[..],
        ["serve" | "code" | "people"] | ["link" | "remove", _]
    ) {
        return Err(USAGE.into());
    }
    let origin = var("NEO_GATE_ORIGIN", "");
    let site = site(&origin)?;
    let file = PathBuf::from(var("NEO_GATE_DATA", "/var/lib/neo-gate")).join("gate.db");
    let store = Store::open(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let code = |store: &Store| -> Result<Option<String>, String> {
        Ok(store
            .first_code()
            .map_err(|e| say(&e))?
            .map(|c| code_link(&site, &c)))
    };
    match args[..] {
        ["serve"] => {
            if let Some(link) = code(&store)? {
                println!("neo-gate: create the first account, an administrator, at this address. It works once, for 24 hours:\n\n    {link}\n");
            }
            serve(
                &Config {
                    origin,
                    upstream: address("NEO_GATE_UPSTREAM", "127.0.0.1:9119")?,
                },
                address("NEO_GATE_LISTEN", "0.0.0.0:8080")?,
                store,
            )
        }
        ["code"] => match code(&store)? {
            Some(link) => {
                println!("{link}");
                Ok(())
            }
            None => Err("the first account exists: an administrator invites the others from the page, or: neo-gate link NAME".into()),
        },
        ["people"] => {
            for p in store.people().map_err(|e| say(&e))? {
                let role = if p.admin { "administrator" } else { "member" };
                println!("{}\t{role}\t{} passkey(s)\t{}@{DOMAIN}", p.name, p.passkeys, p.name);
            }
            Ok(())
        }
        ["link", name] => {
            let c = store.link(name).map_err(|e| say(&e))?;
            println!("{}", code_link(&site, &c));
            Ok(())
        }
        ["remove", name] => {
            store.remove_person(name).map_err(|e| say(&e))?;
            println!("{name} removed");
            Ok(())
        }
        _ => Err(USAGE.into()),
    }
}

#[tokio::main]
async fn serve(config: &Config, listen: SocketAddr, store: Store) -> Result<(), String> {
    let app = router(config, store)?;
    let listener = tokio::net::TcpListener::bind(listen)
        .await
        .map_err(|e| format!("{listen}: {e}"))?;
    println!("neo-gate: {} ({listen})", config.origin);
    let stop = async {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("signal handler");
        tokio::select! { _ = term.recv() => {}, _ = tokio::signal::ctrl_c() => {} }
    };
    // Not a graceful stop: open WebSockets would hold it, and browsers reconnect on their own.
    tokio::select! {
        r = axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()) => r.map_err(|e| e.to_string()),
        () = stop => Ok(()),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
