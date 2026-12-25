//! Connexion d'un harnais à son compte (abonnement) depuis l'interface : état de la session, connexion par le
//! navigateur (SSO compris) et déconnexion, sans que le serveur ne touche au jeton : il appartient à la CLI, qui le
//! garde dans son dossier (`~/.claude`…). Seule exception, voulue : le jeton d'abonnement longue durée de Claude Code
//! (`claude setup-token`), posé dans le coffre chiffré et transmis au processus par `CLAUDE_CODE_OAUTH_TOKEN`.
//!
//! - **état** : `claude auth status --json`, `codex login status` (Kimi n'en a pas : « inconnu ») ;
//! - **connexion** : `claude auth login [--sso|--console]` imprime une adresse à ouvrir puis attend le code collé
//!   (ou le retour local) ; `codex login --device-auth` imprime une adresse et un code d'appareil, puis attend seul.
//!   Une connexion en cours par fournisseur, abandonnée au bout de 10 minutes ;
//! - jamais de sortie brute de la CLI vers l'interface : seuls l'adresse, le code d'appareil et un état.

use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use neo_store::config::{
    ProviderEntry, PROVIDER_KIND_ENGINE_CLAUDE, PROVIDER_KIND_ENGINE_CODEX,
    PROVIDER_KIND_ENGINE_OPENCODE,
};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};

use super::run::apply_env;

const STATUS_TIMEOUT: Duration = Duration::from_secs(15);
const URL_WAIT: Duration = Duration::from_secs(25);
const LOGIN_TTL: Duration = Duration::from_secs(600);

fn command(home: &Path, name: &str, p: &ProviderEntry, args: &[&str]) -> Result<Command, String> {
    let mut c = Command::new(super::install::resolve(home, &p.kind, &p.command));
    c.args(args)
        .current_dir(home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    apply_env(&mut c, home, name, p)?;
    Ok(c)
}

/// L'état de connexion d'un fournisseur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// `connected`, `disconnected` ou `unknown`.
    pub state: &'static str,
    /// Comment : `abonnement`, `jeton`, `console`… (texte court, jamais un secret).
    pub method: Option<String>,
}

/// Lit la sortie de `claude auth status --json`.
pub fn parse_claude_status(out: &str) -> Status {
    let Ok(v) = serde_json::from_str::<Value>(out.trim()) else {
        return Status {
            state: "unknown",
            method: None,
        };
    };
    if v["loggedIn"].as_bool() != Some(true) {
        return Status {
            state: "disconnected",
            method: None,
        };
    }
    let method = match v["authMethod"].as_str() {
        Some("oauth_token") => Some("jeton d'abonnement"),
        Some("claude.ai") => Some("abonnement"),
        Some("api_key") => Some("clé d'API"),
        Some(_) | None => None,
    };
    Status {
        state: "connected",
        method: method.map(str::to_owned),
    }
}

pub async fn status(home: &Path, name: &str, p: &ProviderEntry) -> Status {
    let unknown = Status {
        state: "unknown",
        method: None,
    };
    let args: &[&str] = match p.kind.as_str() {
        PROVIDER_KIND_ENGINE_CLAUDE => &["auth", "status", "--json"],
        PROVIDER_KIND_ENGINE_CODEX => &["login", "status"],
        _ => return unknown,
    };
    let Ok(mut c) = command(home, name, p, args) else {
        return unknown;
    };
    let Ok(Ok(out)) = tokio::time::timeout(STATUS_TIMEOUT, c.output()).await else {
        return unknown;
    };
    if p.kind == PROVIDER_KIND_ENGINE_CLAUDE {
        let s = parse_claude_status(&String::from_utf8_lossy(&out.stdout));
        // `claude auth status` answers with a code of 1 when logged out, with the JSON still on stdout.
        return s;
    }
    if out.status.success() {
        Status {
            state: "connected",
            method: Some("abonnement".into()),
        }
    } else {
        Status {
            state: "disconnected",
            method: None,
        }
    }
}

struct Login {
    id: u64,
    child: Child,
    stdin: Option<ChildStdin>,
    /// Les dernières lignes écrites par la CLI : de quoi dire POURQUOI un code est refusé.
    tail: Arc<Mutex<std::collections::VecDeque<String>>>,
}

const TAIL_LINES: usize = 6;

fn push_tail(tail: &Mutex<std::collections::VecDeque<String>>, line: &str) {
    let line = line.trim();
    if line.is_empty() {
        return;
    }
    if let Ok(mut t) = tail.lock() {
        if t.len() == TAIL_LINES {
            t.pop_front();
        }
        t.push_back(line.to_owned());
    }
}

/// Ce que la CLI a dit en dernier, pour un message d'erreur : sans secret, sans séquence d'échappement, borné.
fn tail_text(tail: &Mutex<std::collections::VecDeque<String>>) -> String {
    let joined = tail
        .lock()
        .map(|t| t.iter().cloned().collect::<Vec<_>>().join(" / "))
        .unwrap_or_default();
    let clean: String = joined.chars().filter(|c| !c.is_control()).collect();
    neo_core::redact::redact_patterns(&clean)
        .chars()
        .take(300)
        .collect()
}

static LOGINS: OnceLock<Mutex<HashMap<String, Login>>> = OnceLock::new();
fn logins() -> &'static Mutex<HashMap<String, Login>> {
    LOGINS.get_or_init(Default::default)
}

pub fn login_running(provider: &str) -> bool {
    logins()
        .lock()
        .map(|m| m.contains_key(provider))
        .unwrap_or(false)
}

/// Les adresses https d'une ligne de sortie (sans ponctuation finale).
pub fn find_url(line: &str) -> Option<String> {
    let at = line.find("https://")?;
    let url: String = line[at..]
        .chars()
        .take_while(|c| !c.is_whitespace() && !matches!(c, '"' | '\'' | '<' | '>' | ')'))
        .collect();
    (url.len() > 12).then_some(url)
}

/// Un code d'appareil du genre `ABCD-12345` dans une ligne.
pub fn find_device_code(line: &str) -> Option<String> {
    line.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .find_map(|w| {
            let (a, b) = w.split_once('-')?;
            let ok = |t: &str, lo: usize| {
                (lo..=8).contains(&t.len())
                    && t.chars()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            };
            (ok(a, 4) && ok(b, 4) && w.chars().any(|c| c.is_ascii_digit())).then(|| w.to_owned())
        })
}

pub struct LoginStart {
    pub url: String,
    pub device_code: Option<String>,
    /// La CLI attend un code collé (Claude Code) ; sinon elle finit seule (Codex, retour local).
    pub accepts_code: bool,
}

/// Lance la connexion. `mode` : `claudeai` (défaut), `console`, `sso` pour Claude Code.
pub async fn login_start(
    home: &Path,
    name: &str,
    p: &ProviderEntry,
    mode: &str,
) -> Result<LoginStart, String> {
    let args: Vec<&str> =
        match p.kind.as_str() {
            PROVIDER_KIND_ENGINE_CLAUDE => match mode {
                "sso" => vec!["auth", "login", "--sso"],
                "console" => vec!["auth", "login", "--console"],
                _ => vec!["auth", "login", "--claudeai"],
            },
            PROVIDER_KIND_ENGINE_CODEX => vec!["login", "--device-auth"],
            _ => return Err(
                "this harness has no sign-in from here: sign in on the host with its own command"
                    .into(),
            ),
        };
    let accepts_code = p.kind == PROVIDER_KIND_ENGINE_CLAUDE;
    let mut c = command(home, name, p, &args)?;
    c.stdin(if accepts_code {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    // The browser cannot open on a server: the CLI prints the address instead.
    c.env("BROWSER", "true");
    let mut child = c
        .spawn()
        .map_err(|_| "the harness could not be started (is it installed?)".to_owned())?;
    let stdin = child.stdin.take();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    for out in [
        child.stdout.take().map(Pipe::Out),
        child.stderr.take().map(Pipe::Err),
    ]
    .into_iter()
    .flatten()
    {
        let tx = tx.clone();
        tokio::spawn(async move {
            let mut lines = match out {
                Pipe::Out(o) => BufReader::new(o).lines(),
                Pipe::Err(e) => return drain_err(e, tx).await,
            };
            while let Ok(Some(l)) = lines.next_line().await {
                if tx.send(l).is_err() {
                    break;
                }
            }
        });
    }
    drop(tx);
    let tail: Arc<Mutex<std::collections::VecDeque<String>>> = Arc::default();
    let (mut url, mut code) = (None::<String>, None::<String>);
    let deadline = tokio::time::Instant::now() + URL_WAIT;
    while let Ok(Some(line)) = tokio::time::timeout_at(deadline, rx.recv()).await {
        push_tail(&tail, &line);
        url = url.or_else(|| find_url(&line));
        if !accepts_code {
            code = code.or_else(|| find_device_code(&line));
        }
        if url.is_some() && (accepts_code || code.is_some()) {
            break;
        }
    }
    let Some(url) = url else {
        let _ = child.kill().await;
        return Err("the harness did not give a sign-in address".into());
    };
    // Keep draining the output so the CLI never blocks on a full pipe.
    let drain_tail = tail.clone();
    tokio::spawn(async move {
        while let Some(l) = rx.recv().await {
            push_tail(&drain_tail, &l);
        }
    });
    let id = rand_id();
    if let Ok(mut m) = logins().lock() {
        m.insert(
            name.to_owned(),
            Login {
                id,
                child,
                stdin,
                tail,
            },
        );
    }
    let key = name.to_owned();
    tokio::spawn(async move {
        tokio::time::sleep(LOGIN_TTL).await;
        if let Ok(mut m) = logins().lock() {
            if m.get(&key).is_some_and(|l| l.id == id) {
                m.remove(&key);
            }
        }
    });
    Ok(LoginStart {
        url,
        device_code: code,
        accepts_code,
    })
}

enum Pipe {
    Out(tokio::process::ChildStdout),
    Err(tokio::process::ChildStderr),
}

async fn drain_err(e: tokio::process::ChildStderr, tx: tokio::sync::mpsc::UnboundedSender<String>) {
    let mut lines = BufReader::new(e).lines();
    while let Ok(Some(l)) = lines.next_line().await {
        if tx.send(l).is_err() {
            break;
        }
    }
}

fn rand_id() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
}

/// Donne à la connexion en cours le code que la page d'autorisation a affiché, et attend la fin de la CLI.
pub async fn login_code(provider: &str, code: &str) -> Result<(), String> {
    let code = code.trim();
    if code.is_empty()
        || code.len() > 2048
        || code.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err("the code looks invalid".into());
    }
    let taken = logins()
        .lock()
        .map_err(|_| "busy".to_owned())?
        .remove(provider);
    let Some(mut l) = taken else {
        return Err("no sign-in in progress: start it again".into());
    };
    let Some(mut stdin) = l.stdin.take() else {
        return Err("this sign-in does not take a code".into());
    };
    stdin
        .write_all(format!("{code}\n").as_bytes())
        .await
        .map_err(|_| "the sign-in is over: start it again".to_owned())?;
    drop(stdin);
    match tokio::time::timeout(Duration::from_secs(40), l.child.wait()).await {
        Ok(Ok(s)) if s.success() => Ok(()),
        outcome => {
            let why = match outcome {
                Ok(Ok(s)) => format!("the CLI exited with {s}"),
                Ok(Err(_)) => "the CLI could not be waited for".to_owned(),
                Err(_) => "the CLI did not finish within 40 s".to_owned(),
            };
            let _ = l.child.kill().await;
            // Let the last lines of output get here (the readers run in their own tasks).
            tokio::time::sleep(Duration::from_millis(150)).await;
            let said = tail_text(&l.tail);
            Err(if said.is_empty() {
                format!("the code was not accepted ({why})")
            } else {
                format!("the code was not accepted ({why}; the CLI said: {said})")
            })
        }
    }
}

/// Abandonne une connexion en cours.
pub fn login_cancel(provider: &str) {
    if let Ok(mut m) = logins().lock() {
        m.remove(provider);
    }
}

/// Se déconnecte (`claude auth logout`, `codex logout`) : la CLI efface son jeton.
pub async fn logout(home: &Path, name: &str, p: &ProviderEntry) -> Result<(), String> {
    let args: &[&str] = match p.kind.as_str() {
        PROVIDER_KIND_ENGINE_CLAUDE => &["auth", "logout"],
        PROVIDER_KIND_ENGINE_CODEX => &["logout"],
        _ => return Err("this harness has no sign-out from here".into()),
    };
    let mut c = command(home, name, p, args)?;
    match tokio::time::timeout(STATUS_TIMEOUT, c.output()).await {
        Ok(Ok(o)) if o.status.success() => Ok(()),
        _ => Err("the sign-out failed".into()),
    }
}

pub fn view(name: &str, p: &ProviderEntry, st: &Status, has_token: bool) -> Value {
    let can_login = p.kind != PROVIDER_KIND_ENGINE_OPENCODE;
    let verifiable = matches!(
        p.kind.as_str(),
        PROVIDER_KIND_ENGINE_CLAUDE | PROVIDER_KIND_ENGINE_CODEX
    );
    json!({
        "provider": name,
        "kind": p.kind,
        "state": st.state,
        "method": st.method,
        "can_login": can_login,
        // Without a status command (Kimi, Copilot, OpenCode) the state stays "unknown": only the sign-in itself is shown.
        "verifiable": verifiable,
        "sso": p.kind == PROVIDER_KIND_ENGINE_CLAUDE,
        "accepts_token": p.kind == PROVIDER_KIND_ENGINE_CLAUDE,
        "has_token": has_token,
        "login_running": login_running(name),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_status_is_read_from_its_json() {
        let on = r#"{"loggedIn":true,"authMethod":"oauth_token","apiProvider":"firstParty"}"#;
        assert_eq!(parse_claude_status(on).state, "connected");
        assert_eq!(
            parse_claude_status(on).method.as_deref(),
            Some("jeton d'abonnement")
        );
        assert_eq!(
            parse_claude_status(r#"{"loggedIn":false}"#).state,
            "disconnected"
        );
        assert_eq!(parse_claude_status("boom").state, "unknown");
    }

    #[test]
    fn addresses_and_device_codes_are_found_in_the_output() {
        assert_eq!(
            find_url("If the browser didn't open, visit: https://claude.ai/oauth/authorize?x=1)")
                .as_deref(),
            Some("https://claude.ai/oauth/authorize?x=1")
        );
        assert_eq!(find_url("Paste code here if prompted >"), None);
        assert_eq!(
            find_device_code("Enter this one-time code: ABCD-12345").as_deref(),
            Some("ABCD-12345")
        );
        assert_eq!(
            find_device_code("Open https://auth.openai.com/codex/device"),
            None
        );
    }
}
