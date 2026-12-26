//! Reads a mailbox (IMAP4rev1, RFC 3501), and can do nothing else: the folder is opened with `EXAMINE`, which the
//! server itself keeps read-only, and messages are fetched with `BODY.PEEK`, which does not mark them as read.
//! No command that writes, moves, deletes or sends exists here ([`super::drafts`] adds one: a draft, when the person
//! asked for it).
//!
//! What the server answers comes from outside: lines, literals and the whole exchange are bounded.

use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio_rustls::rustls;

/// The only port spoken to by default: TLS from the first byte.
pub const PORT: u16 = 993;
const TIMEOUT: Duration = Duration::from_secs(25);
const MAX_LINE: usize = 64 * 1024;
/// All that one exchange may bring.
const MAX_TOTAL: usize = 12 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct Account {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
}

/// A message as the server gives it: its flags, and the first bytes of its source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fetched {
    pub uid: u32,
    pub seen: bool,
    pub source: Vec<u8>,
}

/// What to bring back.
#[derive(Debug, Clone)]
pub enum Want {
    /// The most recent messages received since a day (`25-Dec-2026`), `bytes` of each.
    Since {
        day: String,
        unread: bool,
        most: usize,
        bytes: usize,
    },
    One {
        uid: u32,
        bytes: usize,
    },
}

fn tls() -> Result<tokio_rustls::TlsConnector, String> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    // The authorities of the machine too: a mail server inside a company often has its own.
    for cert in rustls_native_certs::load_native_certs().certs {
        let _ = roots.add(cert);
    }
    #[expect(
        deprecated,
        reason = "ring like the rest of neo; it only lacks post-quantum key exchange"
    )]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| "TLS is not available".to_owned())?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(tokio_rustls::TlsConnector::from(Arc::new(cfg)))
}

/// Connects, reads, and leaves.
pub async fn read(account: &Account, want: &Want) -> Result<Vec<Fetched>, String> {
    within(async { session(open(account).await?, account, want).await }).await
}

/// An exchange, cut when it lasts.
pub(super) async fn within<T>(
    all: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, String> {
    tokio::time::timeout(TIMEOUT, all)
        .await
        .map_err(|_| "the mail server takes too long to answer".to_owned())?
}

pub(super) async fn open(
    account: &Account,
) -> Result<tokio_rustls::client::TlsStream<TcpStream>, String> {
    let host = account.host.as_str();
    let name = rustls::pki_types::ServerName::try_from(host.to_owned())
        .map_err(|_| format!("{host:?} is not a host name"))?;
    let tcp = TcpStream::connect((host, account.port))
        .await
        .map_err(|_| format!("cannot reach {host}:{}", account.port))?;
    tls()?.connect(name, tcp).await.map_err(|e| {
        format!(
            "{host}:{} did not open a secure connection: {e}",
            account.port
        )
    })
}

/// A piece of an answer: a line without its literals, and the literals in order.
pub(super) struct Answer {
    line: Vec<u8>,
    pub(super) literals: Vec<Vec<u8>>,
}

impl Answer {
    pub(super) fn text(&self) -> String {
        String::from_utf8_lossy(&self.line).into_owned()
    }
}

pub(super) struct Wire<S> {
    io: BufReader<S>,
    left: usize,
    tag: u32,
}

const GONE: &str = "the mail server closed the connection";

impl<S: AsyncRead + AsyncWrite + Unpin> Wire<S> {
    fn spend(&mut self, n: usize) -> Result<(), String> {
        self.left = self
            .left
            .checked_sub(n)
            .ok_or("the mail server sent too much")?;
        Ok(())
    }

    /// One answer; each literal leaves the mark `{}` in the line.
    async fn answer(&mut self) -> Result<Answer, String> {
        let mut out = Answer {
            line: Vec::new(),
            literals: Vec::new(),
        };
        loop {
            let mut part = Vec::new();
            let max = MAX_LINE.saturating_sub(out.line.len()) as u64;
            let n = (&mut self.io)
                .take(max)
                .read_until(b'\n', &mut part)
                .await
                .map_err(|_| GONE.to_owned())?;
            self.spend(n)?;
            if part.pop() != Some(b'\n') {
                return Err(if n as u64 == max {
                    "the mail server sent a line that is too long".into()
                } else {
                    GONE.into()
                });
            }
            if part.last() == Some(&b'\r') {
                part.pop();
            }
            let size = literal_size(&part);
            if let Some((at, len)) = size {
                self.spend(len)?;
                part.truncate(at);
                out.line.extend_from_slice(&part);
                out.line.extend_from_slice(b"{}");
                let mut bytes = vec![0; len];
                self.io
                    .read_exact(&mut bytes)
                    .await
                    .map_err(|_| GONE.to_owned())?;
                out.literals.push(bytes);
            } else {
                out.line.extend_from_slice(&part);
                return Ok(out);
            }
        }
    }

    pub(super) fn next_tag(&mut self) -> String {
        self.tag += 1;
        format!("n{}", self.tag)
    }

    pub(super) async fn leave(&mut self) {
        let _ = self.run("LOGOUT").await;
    }

    pub(super) async fn send(&mut self, bytes: &[u8]) -> Result<(), String> {
        let io = self.io.get_mut();
        io.write_all(bytes).await.map_err(|_| GONE.to_owned())?;
        io.flush().await.map_err(|_| GONE.to_owned())
    }

    /// Sends a command and gives its untagged answers; `Err(words)`: the server's refusal.
    pub(super) async fn run(&mut self, command: &str) -> Result<Vec<Answer>, String> {
        let tag = self.next_tag();
        self.send(format!("{tag} {command}\r\n").as_bytes()).await?;
        self.until(&tag).await
    }

    pub(super) async fn until(&mut self, tag: &str) -> Result<Vec<Answer>, String> {
        let mut out = Vec::new();
        loop {
            let a = self.answer().await?;
            let line = a.text();
            match line.strip_prefix(tag).and_then(|r| r.strip_prefix(' ')) {
                Some(end) if starts(end, "OK") => return Ok(out),
                Some(end) => return Err(said(end)),
                None => out.push(a),
            }
        }
    }

    /// `LOGIN` with both words as literals: any character can be in them.
    async fn login(&mut self, user: &str, password: &str) -> Result<(), String> {
        let tag = self.next_tag();
        self.send(format!("{tag} LOGIN {{{}}}\r\n", user.len()).as_bytes())
            .await?;
        self.go_on(&tag).await?;
        self.send(format!("{user} {{{}}}\r\n", password.len()).as_bytes())
            .await?;
        self.go_on(&tag).await?;
        self.send(format!("{password}\r\n").as_bytes()).await?;
        self.until(&tag).await.map(|_| ())
    }

    pub(super) async fn go_on(&mut self, tag: &str) -> Result<(), String> {
        loop {
            let line = self.answer().await?.text();
            if line.starts_with('+') {
                return Ok(());
            }
            if let Some(end) = line.strip_prefix(tag) {
                return Err(said(end.trim()));
            }
        }
    }
}

/// `… {42}` at the end of a line: where the mark starts, and how many bytes follow.
fn literal_size(line: &[u8]) -> Option<(usize, usize)> {
    let body = line.strip_suffix(b"}")?;
    let at = body.iter().rposition(|c| *c == b'{')?;
    let digits = std::str::from_utf8(&body[at + 1..]).ok()?;
    Some((at, digits.trim_end_matches('+').parse().ok()?))
}

pub(super) fn starts(s: &str, word: &str) -> bool {
    s.get(..word.len())
        .is_some_and(|h| h.eq_ignore_ascii_case(word))
}

/// The words of a refusal, short and printable.
fn said(end: &str) -> String {
    let words: String = end
        .split_once(' ')
        .map_or(end, |(_, w)| w)
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect();
    format!("the mail server refuses: {words}")
}

/// The greeting and the login.
pub(super) async fn enter<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    account: &Account,
) -> Result<Wire<S>, String> {
    let mut w = Wire {
        io: BufReader::new(stream),
        left: MAX_TOTAL,
        tag: 0,
    };
    let hello = w.answer().await?.text();
    if !starts(&hello, "* OK") {
        return Err("this is not an IMAP server".into());
    }
    w.login(&account.user, &account.password).await?;
    Ok(w)
}

async fn session<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    account: &Account,
    want: &Want,
) -> Result<Vec<Fetched>, String> {
    let mut w = enter(stream, account).await?;
    w.run("EXAMINE INBOX").await?;
    let (uids, bytes) = match want {
        Want::Since {
            day,
            unread,
            most,
            bytes,
        } => {
            let only = if *unread { " UNSEEN" } else { "" };
            let found = w.run(&format!("UID SEARCH SINCE {day}{only}")).await?;
            let mut uids: Vec<u32> = found.iter().flat_map(|a| found_uids(&a.text())).collect();
            uids.sort_unstable();
            uids.drain(..uids.len().saturating_sub(*most));
            (uids, *bytes)
        }
        Want::One { uid, bytes } => (vec![*uid], *bytes),
    };
    let mut out = Vec::new();
    if !uids.is_empty() {
        let set: Vec<String> = uids.iter().map(u32::to_string).collect();
        let ask = format!(
            "UID FETCH {} (UID FLAGS BODY.PEEK[]<0.{bytes}>)",
            set.join(",")
        );
        out = w.run(&ask).await?.into_iter().filter_map(fetched).collect();
        out.retain(|f| uids.contains(&f.uid));
    }
    w.leave().await;
    Ok(out)
}

/// `* SEARCH 4 8 15`
fn found_uids(line: &str) -> Vec<u32> {
    let mut words = line.split_ascii_whitespace();
    let ours = words.next() == Some("*")
        && words
            .next()
            .is_some_and(|w| w.eq_ignore_ascii_case("SEARCH"));
    if !ours {
        return Vec::new();
    }
    words.filter_map(|w| w.parse().ok()).collect()
}

/// `* 12 FETCH (UID 4 FLAGS (\Seen) BODY[]<0> {}`, in any order.
fn fetched(mut a: Answer) -> Option<Fetched> {
    let line = a.text().to_ascii_uppercase();
    let (_, items) = line.split_once(" FETCH (")?;
    let uid = items
        .split(['(', ')', ' '])
        .skip_while(|w| *w != "UID")
        .nth(1)?
        .parse()
        .ok()?;
    Some(Fetched {
        uid,
        seen: items.contains("\\SEEN"),
        source: a.literals.drain(..).next()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    fn account() -> Account {
        Account {
            host: "imap.example.com".into(),
            port: PORT,
            user: "alice@example.com".into(),
            password: "pass \"word\" é".into(),
        }
    }

    fn since(most: usize) -> Want {
        Want::Since {
            day: "24-Dec-2026".into(),
            unread: false,
            most,
            bytes: 100,
        }
    }

    /// A server that answers each line it waits for, and keeps what it was told.
    async fn against(
        want: Want,
        script: Vec<(&'static str, Vec<u8>)>,
    ) -> (Result<Vec<Fetched>, String>, String) {
        let (ours, theirs) = duplex(1 << 16);
        let server = tokio::spawn(async move {
            let mut io = BufReader::new(theirs);
            let mut told = String::new();
            let _ = io.get_mut().write_all(b"* OK ready\r\n").await;
            for (wait, reply) in script {
                let mut line = String::new();
                if io.read_line(&mut line).await.unwrap_or(0) == 0 {
                    break;
                }
                assert!(line.contains(wait), "{line:?} instead of {wait:?}");
                told.push_str(&line);
                let _ = io.get_mut().write_all(&reply).await;
            }
            told
        });
        let got = session(ours, &account(), &want).await;
        (got, server.await.unwrap())
    }

    fn b(s: &str) -> Vec<u8> {
        s.as_bytes().to_vec()
    }

    #[tokio::test]
    async fn a_mailbox_is_read_without_changing_anything() {
        let one = "From: a@example.com\r\nSubject: {12}\r\n\r\nn4 OK\r\n)\r\n";
        let fetch = format!(
            "* 7 FETCH (FLAGS (\\Seen) UID 41 BODY[]<0> {{{}}}\r\n{one})\r\n* 8 EXISTS\r\n\
             * 8 FETCH (UID 42 BODY[]<0> {{2}}\r\nhi FLAGS ())\r\n* 9 FETCH (UID 99 FLAGS ())\r\nn4 OK done\r\n",
            one.len()
        );
        let (got, told) = against(
            since(2),
            vec![
                ("n1 LOGIN {17}", b("+ go\r\n")),
                ("alice@example.com {14}", b("+ go\r\n")),
                ("pass \"word\" é", b("* CAPABILITY IMAP4rev1\r\nn1 OK\r\n")),
                ("n2 EXAMINE INBOX", b("* 8 EXISTS\r\nn2 OK [READ-ONLY]\r\n")),
                (
                    "n3 UID SEARCH SINCE 24-Dec-2026\r",
                    b("* SEARCH 40 42 41\r\nn3 OK\r\n"),
                ),
                (
                    "n4 UID FETCH 41,42 (UID FLAGS BODY.PEEK[]<0.100>)",
                    b(&fetch),
                ),
                ("n5 LOGOUT", b("* BYE\r\nn5 OK\r\n")),
            ],
        )
        .await;
        let got = got.unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!((got[0].uid, got[0].seen), (41, true));
        assert_eq!(got[0].source, one.as_bytes());
        assert_eq!(
            (got[1].uid, got[1].seen, &got[1].source[..]),
            (42, false, &b"hi"[..])
        );
        for writes in [
            "SELECT", "STORE", "APPEND", "EXPUNGE", "COPY", "MOVE", "BODY[",
        ] {
            assert!(!told.contains(writes), "{told}");
        }
    }

    #[tokio::test]
    async fn a_refusal_is_said_in_the_words_of_the_server_without_the_password() {
        let (got, _) = against(
            since(2),
            vec![
                ("LOGIN", b("+\r\n")),
                ("alice", b("+\r\n")),
                (
                    "pass",
                    b("n1 NO [AUTHENTICATIONFAILED] Invalid credentials\r\n"),
                ),
            ],
        )
        .await;
        let e = got.unwrap_err();
        assert!(
            e.contains("Invalid credentials") && !e.contains("word"),
            "{e}"
        );
    }

    #[tokio::test]
    async fn a_hostile_server_cannot_fill_the_memory() {
        let login = |reply: &str| {
            vec![
                ("LOGIN", b("+\r\n")),
                ("alice", b("+\r\n")),
                ("pass", b(reply)),
            ]
        };
        let huge = login("* X {99999999999}\r\n");
        assert!(against(since(2), huge)
            .await
            .0
            .unwrap_err()
            .contains("too much"));
        let mut long = "x".repeat(MAX_LINE + 10);
        long.push_str("\r\n");
        let (got, _) = against(since(2), login(&long)).await;
        assert!(got.unwrap_err().contains("too long"));
        let (got, _) = against(since(2), login("* BYE\r\n")).await;
        assert_eq!(got.unwrap_err(), GONE);
    }
}
