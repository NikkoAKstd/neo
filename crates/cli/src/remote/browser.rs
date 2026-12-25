//! The sign-in of a server behind a company's single sign-on: the browser goes through the sign-in page,
//! then brings a code back to this machine (RFC 8252). What is kept is an access token, never the means to
//! renew it: it lasts 12 hours, so someone who left the company does not stay signed in here.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use reqwest::Url;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

use crate::term::{Input, Terminal};
use crate::{cli_err, CliError, Result};

/// How long the person has to sign in.
const PATIENCE: Duration = Duration::from_secs(300);
const REQUEST_MAX: usize = 16 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// What the answer `back` to our request `state` says: the code, or why there is none.
pub fn code_in(back: &Url, state: &str, host: &str) -> Result<String> {
    let said: HashMap<_, _> = back.query_pairs().into_owned().collect();
    if said.get("state").map(String::as_str) != Some(state) {
        return Err(CliError("the sign-in answer is not for us".into()));
    }
    match said.get("error").map(String::as_str) {
        Some("access_denied") => Err(CliError(format!(
            "{host} knows you, but your login is not in its `auth.allowed_logins`"
        ))),
        Some(other) => Err(CliError(format!(
            "sign-in refused: {}",
            crate::util::truncate(other, 100)
        ))),
        None => Ok(said.get("code").cloned().unwrap_or_default()),
    }
}

/// The door the browser comes back to.
pub struct Door {
    listener: TcpListener,
    pub redirect: String,
}

impl Door {
    pub async fn open() -> Result<Door> {
        let listener = TcpListener::bind("127.0.0.1:0").await.map_err(cli_err)?;
        let port = listener.local_addr().map_err(cli_err)?.port();
        Ok(Door {
            listener,
            redirect: format!("http://127.0.0.1:{port}/callback"),
        })
    }

    /// Sends the person to `page` and waits for the code.
    pub async fn code(
        self,
        page: &Url,
        state: &str,
        host: &str,
        term: &dyn Terminal,
    ) -> Result<String> {
        if !term.browse(page.as_str()) {
            return self.pasted(page, state, host, term).await;
        }
        term.say(&format!(
            "{host} asks you to sign in: go on in your browser. If it did not open:\n  {page}\n"
        ));
        let (tx, mut answers) = mpsc::unbounded_channel();
        let serve = async {
            while let Ok((stream, _)) = self.listener.accept().await {
                // A browser opens connections it does not use: none may hold the others.
                let (tx, state, host) = (tx.clone(), state.to_owned(), host.to_owned());
                tokio::spawn(async move {
                    let _ =
                        tokio::time::timeout(REQUEST_TIMEOUT, answer(stream, &state, &host, tx))
                            .await;
                });
            }
        };
        tokio::select! {
            () = serve => Err(CliError("this machine stopped listening for the browser".into())),
            got = answers.recv() => got.unwrap_or_else(|| Err(CliError("no answer from the browser".into()))),
            () = tokio::time::sleep(PATIENCE) => Err(CliError(format!(
                "nobody signed in to {host} within {} minutes", PATIENCE.as_secs() / 60
            ))),
            _ = tokio::signal::ctrl_c() => Err(CliError("sign-in given up".into())),
        }
    }

    /// No browser on this machine (SSH): the person opens the page elsewhere, where the way back leads
    /// nowhere, and copies its address.
    async fn pasted(
        &self,
        page: &Url,
        state: &str,
        host: &str,
        term: &dyn Terminal,
    ) -> Result<String> {
        term.say(&format!(
            "{host} asks you to sign in. Open this address in a browser, on any machine:\n  {page}\n\
             It ends on a page that does not load ({}…): copy the address of that page here.\n",
            self.redirect
        ));
        let Input::Line(typed) = term.read_line("Address: ", false).await else {
            return Err(CliError("sign-in given up".into()));
        };
        match Url::parse(typed.trim()) {
            Ok(back) if typed.trim().starts_with(&self.redirect) => code_in(&back, state, host),
            _ => Err(CliError(format!(
                "this is not the address asked for: it starts with {}",
                self.redirect
            ))),
        }
    }
}

/// One request of the browser. Only the answer that carries our `state` ends the wait: any page can make the
/// browser knock here.
async fn answer(
    mut stream: TcpStream,
    state: &str,
    host: &str,
    tx: mpsc::UnboundedSender<Result<String>>,
) -> std::io::Result<()> {
    let mut head = Vec::new();
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let mut buf = [0; 2048];
        let n = stream.read(&mut buf).await?;
        if n == 0 || head.len() + n > REQUEST_MAX {
            return Ok(());
        }
        head.extend_from_slice(&buf[..n]);
    }
    let head = String::from_utf8_lossy(&head);
    let target = head
        .strip_prefix("GET ")
        .and_then(|r| r.split(' ').next())
        .filter(|t| t.starts_with("/callback?"));
    let back = target.and_then(|t| Url::parse(&format!("http://127.0.0.1{t}")).ok());
    let ours = back.filter(|u| u.query_pairs().any(|(k, v)| k == "state" && v == state));
    let Some(back) = ours else {
        return page(&mut stream, "404 Not Found", "Nothing here.").await;
    };
    let got = code_in(&back, state, host);
    let text = match &got {
        Ok(_) => format!("{host} let you in. Go back to your terminal, this page can be closed."),
        Err(_) => format!("{host} did not let you in. Your terminal says why."),
    };
    let sent = page(&mut stream, "200 OK", &text).await;
    let _ = tx.send(got);
    sent
}

/// `text`: ours, and the name of a host; nothing to escape.
async fn page(stream: &mut TcpStream, status: &str, text: &str) -> std::io::Result<()> {
    let body = format!(
        "<!doctype html><meta charset=utf-8><title>neo</title>\
         <body style=\"font:16px system-ui;margin:20vh auto;max-width:28em;padding:0 1em\"><p>{text}"
    );
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n\
         Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body.as_bytes()).await?;
    stream.shutdown().await
}

/// A sign-in kept in the data folder, one file by server.
#[derive(Serialize, Deserialize)]
pub struct Kept {
    server: String,
    pub access_token: String,
    pub expires_at: i64,
}

/// The folder of the data folder that holds them; `neo backup` leaves it out.
pub const FOLDER: &str = "sign-ins";

fn file(home: &Path, base: &Url) -> PathBuf {
    let name: String = format!(
        "{}-{}",
        base.host_str().unwrap_or_default(),
        base.port_or_known_default().unwrap_or_default()
    )
    .chars()
    .map(|c| match c {
        'a'..='z' | '0'..='9' | '.' | '-' => c,
        _ => '_',
    })
    .collect();
    home.join(FOLDER).join(format!("{name}.json"))
}

pub fn kept(home: &Path, base: &Url) -> Option<Kept> {
    let k: Kept = serde_json::from_slice(&std::fs::read(file(home, base)).ok()?).ok()?;
    (k.server == base.as_str()).then_some(k)
}

pub fn keep(home: &Path, base: &Url, access_token: &str, expires_at: i64) -> std::io::Result<()> {
    let path = file(home, base);
    std::fs::create_dir_all(home.join(FOLDER))?;
    let kept = Kept {
        server: base.as_str().to_owned(),
        access_token: access_token.to_owned(),
        expires_at,
    };
    let text = serde_json::to_string(&kept)?;
    neo_store::config::write_private(&path, text.as_bytes())
}

/// `false`: there was none.
pub fn forget(home: &Path, base: &Url) -> std::io::Result<bool> {
    match std::fs::remove_file(file(home, base)) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}
