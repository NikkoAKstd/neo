//! `neo` : le binaire (assemblage seulement ; la logique est dans la bibliothèque).

use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
use neo_cli::args::{message_hint, Cli};
use neo_cli::render::{stderr_sink, stdout_sink};
use neo_cli::term::StdTerminal;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> ExitCode {
    neo_store::legacy::env();
    let cli = Cli::try_parse().unwrap_or_else(|e| {
        let hint = message_hint(&e);
        let _ = e.print();
        if let Some(h) = hint {
            eprintln!("\n  {h}");
        }
        std::process::exit(e.exit_code());
    });
    let cli = match cli.normalize() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("neo: {e}");
            return ExitCode::from(2);
        }
    };
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("neo: cannot build the runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    let result = rt.block_on(neo_cli::cmd::run(
        cli,
        Arc::new(match neo_cli::engine::home_dir() {
            Ok(home) => StdTerminal::new().with_history(home.join("cli_history")),
            Err(_) => StdTerminal::new(),
        }),
        stdout_sink(),
        stderr_sink(),
    ));
    // Une lecture au clavier encore bloquée ne doit pas retenir le processus.
    rt.shutdown_timeout(Duration::from_secs(2));
    match result {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            let st = neo_cli::ui::Style::stderr();
            eprintln!("{}", st.red(&format!("neo: {e}")));
            ExitCode::FAILURE
        }
    }
}
