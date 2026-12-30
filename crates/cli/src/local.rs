//! The tools of a folder of this machine, without the tool daemon: what `neo --tools local` gives the terminal
//! and `neo acp` an editor. Nothing isolates them (see [`neo_tools::local`]), so they are only there when the
//! person asks for them, and the terminal says so before the first message.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use neo_core::approval::ApprovalMode;
use neo_store::config::Config;
use neo_tools::local::{disk::Disk, proc, Host, Local, Scripts};

use crate::chat::Chat;
use crate::{CliError, Result};

/// The variables that hold the keys of the models: neither the commands nor the scripts get them.
fn keys(config: &Config) -> Vec<String> {
    let providers = config
        .providers
        .values()
        .flat_map(|p| p.api_key_envs.iter().chain([&p.api_key_env]));
    providers
        .chain([&config.llm.api_key_env])
        .filter(|k| !k.is_empty())
        .cloned()
        .collect()
}

pub fn disk(config: &Config) -> Disk {
    Disk {
        hidden: keys(config),
        confine: None,
    }
}

/// Files and commands through `host`, sub-agents, and `execute_code` when this machine has a `python3`.
pub fn tools(config: &Config, host: Arc<dyn Host>) -> Arc<Local> {
    let policy = neo_server::app::file_policy(config);
    let local = Local::new(host, config.tools.shell.timeout_s, policy);
    local.allow_delegation();
    if let Some(scripts) = Scripts::find(keys(config)) {
        local.allow_scripts(scripts);
    }
    stop_with_us();
    local
}

/// Those of the terminal, on the disk.
pub fn terminal(config: &Config) -> Arc<Local> {
    tools(config, Arc::new(disk(config)))
}

/// A closed terminal or a `kill` ends this process at once: what its calls had started goes first.
fn stop_with_us() {
    use tokio::signal::unix::{signal, SignalKind};
    for (kind, number) in [
        (SignalKind::hangup(), libc::SIGHUP),
        (SignalKind::terminate(), libc::SIGTERM),
    ] {
        // `nohup neo …`: a closed terminal is not to end it.
        if ignored(number) {
            continue;
        }
        let Ok(mut received) = signal(kind) else {
            continue;
        };
        tokio::spawn(async move {
            if received.recv().await.is_some() {
                proc::stop_all();
                std::process::exit(128 + number);
            }
        });
    }
}

fn ignored(signal: i32) -> bool {
    // SAFETY: only reads how the signal is handled, into a structure of this frame.
    unsafe {
        let mut now: libc::sigaction = std::mem::zeroed();
        libc::sigaction(signal, std::ptr::null(), &mut now) == 0
            && now.sa_sigaction == libc::SIG_IGN
    }
}

pub fn no_sandbox() -> CliError {
    CliError("no sandbox is set up here (tools.enabled in config.yaml)".into())
}

/// The folder to work in: `--cwd`, else the current one.
pub fn folder(asked: Option<&str>) -> Result<PathBuf> {
    let given = Path::new(asked.unwrap_or("."));
    let folder = given
        .canonicalize()
        .ok()
        .filter(|f| f.is_dir())
        .ok_or_else(|| CliError(format!("--cwd: {} is not a folder", given.display())))?;
    if folder.parent().is_none() {
        return Err(CliError(
            "--tools local works in a folder, not on the whole disk: start neo from a project, or give --cwd"
                .into(),
        ));
    }
    Ok(folder)
}

fn home() -> Option<PathBuf> {
    PathBuf::from(std::env::var_os("HOME")?).canonicalize().ok()
}

/// `~/project` rather than the whole path.
fn short(folder: &Path) -> String {
    let rest = home().and_then(|h| Some(folder.strip_prefix(h).ok()?.to_owned()));
    match rest {
        Some(r) if r.as_os_str().is_empty() => "~".into(),
        Some(r) => format!("~/{}", r.display()),
        None => folder.display().to_string(),
    }
}

/// Says where the tools of this conversation work, and that nothing isolates them.
pub fn warn(chat: &Chat) {
    let Some(folder) = &chat.opts.folder else {
        return;
    };
    let st = chat.style();
    let layer = &chat.engine.state.sessions;
    let id = &chat.session.id.0;
    let say = |text: &str| chat.emit(crate::ui::warn(st, text).trim_end());
    say(&format!(
        "tools on this machine, in {}: nothing is isolated, commands run as you",
        st.bold(&short(folder))
    ));
    let asks = !layer.registry.yolo(id) && layer.policy_of(id).approvals.mode != ApprovalMode::Off;
    say(if asks {
        "neo asks before each change and each command"
    } else {
        "and changes and commands are not asked first"
    });
    if home().is_some_and(|h| h.starts_with(folder)) {
        say("this folder holds all of your files: a project folder is safer");
    }
    let names: Vec<String> = serde_json::from_str(&chat.session.tools_json).unwrap_or_default();
    if !names.iter().any(|n| n == "shell_exec") {
        say("this conversation began without them and does without: /new starts one that has them");
    } else if chat
        .session
        .cwd
        .as_deref()
        .is_some_and(|c| Path::new(c) != folder)
    {
        say("this conversation began in another folder");
    }
}
