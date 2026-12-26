//! Puts a draft in the person's mailbox, when they turned it on (`mail_drafts`), and can do nothing else there: the only
//! command that writes is `APPEND` to the folder of drafts, with the flag `\Draft`. Nothing is sent: neo has no way to.
//! The person finds the draft in their usual mail program, reads it, and sends it or not.
//!
//! An answer goes to who wrote the message (`Reply-To`, else `From`), read again from the mailbox: the model gives the
//! number of the message, never the address.

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use mail_parser::{Address, MessageParser};
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncWrite};

use super::imap::{self, Account, Fetched, Wire};

/// Longest text of a draft, in characters.
pub const MAX_TEXT: usize = 20_000;
const MAX_TO: usize = 10;
const MAX_SUBJECT: usize = 300;

/// What the model asks for.
#[derive(Debug, Clone, Default)]
pub struct Request {
    /// The message it answers.
    pub answers: Option<u32>,
    /// Who it is for, when it answers nothing: addresses separated by commas.
    pub to: String,
    pub subject: String,
    pub text: String,
}

/// A draft ready to be written: every header is on one line, without control characters.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Draft {
    from: String,
    to: Vec<String>,
    subject: String,
    /// The message it answers, and those before it.
    answers: Option<String>,
    thread: Vec<String>,
    text: String,
}

/// Is there a folder of drafts? Its name.
pub async fn folder(account: &Account) -> Result<String, String> {
    imap::within(async {
        let stream = imap::open(account).await?;
        let mut w = imap::enter(stream, account).await?;
        let found = find_folder(&mut w).await;
        w.leave().await;
        found
    })
    .await
}

/// Writes the draft; says who it is for and under which subject.
pub async fn write(account: &Account, r: &Request, tz: Tz) -> Result<Value, String> {
    let original = match r.answers {
        None => None,
        Some(uid) => {
            let bytes = super::FULL_BYTES;
            let got = imap::read(account, &imap::Want::One { uid, bytes }).await?;
            Some(
                got.into_iter()
                    .next()
                    .ok_or("no such message in the inbox")?,
            )
        }
    };
    let draft = prepare(&account.user, r, original.as_ref())?;
    let mut id = [0u8; 16];
    getrandom::fill(&mut id).map_err(|_| "no source of randomness".to_owned())?;
    let id: String = id.iter().map(|b| format!("{b:02x}")).collect();
    let source = compose(&draft, &id, Utc::now(), tz);
    imap::within(async {
        let stream = imap::open(account).await?;
        let mut w = imap::enter(stream, account).await?;
        let put = put(&mut w, &source).await;
        w.leave().await;
        put
    })
    .await?;
    Ok(
        json!({"ok": true, "to": draft.to, "subject": draft.subject, "sent": false,
        "note": "The draft waits in the person's Drafts folder: they read it, change it and send it themselves."}),
    )
}

fn one_line(s: &str, max: usize) -> String {
    let shown = s.chars().filter(|c| !super::hidden(*c));
    let words: String = shown
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let line = words.split_whitespace().collect::<Vec<_>>().join(" ");
    line.chars().take(max).collect()
}

/// An address and nothing else: no name, no second address, nothing that could start another header.
fn address(raw: &str) -> Option<String> {
    let a = raw.trim();
    let (user, host) = a.rsplit_once('@')?;
    let plain = |s: &str, extra: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
    };
    let ok = a.len() <= 254
        && plain(user, "!#$%&'*+-/=?^_`{|}~.")
        && plain(host, "-.")
        && host.contains('.');
    ok.then(|| a.to_owned())
}

/// `<id@host>`, as other programs wrote it.
fn message_id(raw: &str) -> Option<String> {
    let id = raw.trim().trim_matches(['<', '>']);
    let ok = !id.is_empty() && id.len() <= 400 && id.chars().all(|c| c.is_ascii_graphic());
    (ok && !id.contains(['<', '>'])).then(|| format!("<{id}>"))
}

fn prepare(me: &str, r: &Request, original: Option<&Fetched>) -> Result<Draft, String> {
    let text: String = r.text.chars().filter(|c| !super::hidden(*c)).collect();
    let text = text.trim();
    if text.is_empty() {
        return Err("`text` is required: the text of the message".into());
    }
    if text.chars().count() > MAX_TEXT {
        return Err(format!("a draft holds at most {MAX_TEXT} characters"));
    }
    let mut d = Draft {
        from: address(me).unwrap_or_default(),
        subject: one_line(&r.subject, MAX_SUBJECT),
        text: text.to_owned(),
        ..Draft::default()
    };
    let Some(original) = original else {
        for a in r.to.split([',', ';']).filter(|a| !a.trim().is_empty()) {
            let shown = one_line(a, 100);
            d.to.push(address(a).ok_or(format!("{shown:?} is not an e-mail address"))?);
        }
        if d.to.is_empty() || d.to.len() > MAX_TO {
            return Err(format!(
                "`to` needs 1 to {MAX_TO} addresses, or `uid` the message to answer"
            ));
        }
        if d.subject.is_empty() {
            return Err("`subject` is required".into());
        }
        return Ok(d);
    };
    let m = MessageParser::default()
        .parse(&original.source)
        .ok_or("this message cannot be read")?;
    let first = |a: Option<&Address<'_>>| {
        a.and_then(|a| a.first())
            .and_then(|a| a.address())
            .and_then(address)
    };
    let to = first(m.reply_to()).or_else(|| first(m.from()));
    d.to = vec![to.ok_or("this message has no address to answer to")?];
    let was = one_line(m.subject().unwrap_or_default(), MAX_SUBJECT);
    let again = was.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("re:"));
    d.subject = if again { was } else { format!("Re: {was}") };
    d.answers = m.message_id().and_then(message_id);
    let before = m.references().as_text_list().unwrap_or_default();
    let skip = before.len().saturating_sub(20);
    d.thread = before
        .iter()
        .skip(skip)
        .filter_map(|i| message_id(i))
        .collect();
    d.thread.extend(d.answers.clone());
    Ok(d)
}

/// A header value: as is when it is plain ASCII, else in the encoded words of RFC 2047.
fn words(s: &str) -> String {
    if s.bytes().all(|b| (b' '..=b'~').contains(&b)) && !s.contains("=?") && s.len() < 200 {
        return s.to_owned();
    }
    let mut out: Vec<String> = Vec::new();
    let mut part = String::new();
    for c in s.chars() {
        if part.len() + c.len_utf8() > 42 {
            out.push(std::mem::take(&mut part));
        }
        part.push(c);
    }
    out.push(part);
    let coded = out.iter().map(|p| format!("=?UTF-8?B?{}?=", B64.encode(p)));
    coded.collect::<Vec<_>>().join("\r\n ")
}

fn compose(d: &Draft, id: &str, now: DateTime<Utc>, tz: Tz) -> Vec<u8> {
    let mut h = Vec::new();
    if !d.from.is_empty() {
        h.push(format!("From: {}", d.from));
    }
    h.push(format!("To: {}", d.to.join(",\r\n ")));
    h.push(format!("Subject: {}", words(&d.subject)));
    h.push(format!("Date: {}", now.with_timezone(&tz).to_rfc2822()));
    let host = d.from.rsplit_once('@').map_or("localhost", |(_, h)| h);
    h.push(format!("Message-ID: <{id}@{host}>"));
    if let Some(a) = &d.answers {
        h.push(format!("In-Reply-To: {a}"));
    }
    if !d.thread.is_empty() {
        h.push(format!("References: {}", d.thread.join("\r\n ")));
    }
    h.push("MIME-Version: 1.0".into());
    h.push("Content-Type: text/plain; charset=utf-8".into());
    h.push("Content-Transfer-Encoding: base64".into());
    let text = d.text.replace("\r\n", "\n").replace('\n', "\r\n");
    let body = B64.encode(text);
    let mut out = h.join("\r\n") + "\r\n\r\n";
    for line in body.as_bytes().chunks(76) {
        out.push_str(&String::from_utf8_lossy(line));
        out.push_str("\r\n");
    }
    out.into_bytes()
}

/// Names of the folder where the server does not say which one it is (RFC 6154), in the languages of common services.
const NAMES: &[&str] = &[
    "drafts",
    "draft",
    "brouillons",
    "brouillon",
    "entw&apw-rfe",
    "borradores",
    "bozze",
    "rascunhos",
    "concepten",
];

async fn find_folder<S: AsyncRead + AsyncWrite + Unpin>(w: &mut Wire<S>) -> Result<String, String> {
    let all = w.run("LIST \"\" \"*\"").await?;
    let folders: Vec<(bool, String)> = all
        .iter()
        .filter_map(|a| listed(&a.text(), &a.literals))
        .collect();
    let leaf = |n: &str| {
        n.rsplit(['/', '.'])
            .next()
            .unwrap_or(n)
            .to_ascii_lowercase()
    };
    folders
        .iter()
        .find(|(drafts, _)| *drafts)
        .or_else(|| {
            folders
                .iter()
                .find(|(_, n)| NAMES.contains(&leaf(n).as_str()))
        })
        .map(|(_, n)| n.clone())
        .ok_or_else(|| "this mailbox has no Drafts folder".to_owned())
}

/// `* LIST (\HasNoChildren \Drafts) "/" "[Gmail]/Drafts"`: whether it is the drafts, and its name.
fn listed(line: &str, literals: &[Vec<u8>]) -> Option<(bool, String)> {
    let rest = line.strip_prefix("* ")?;
    let rest = rest.get(4..).filter(|_| imap::starts(rest, "LIST"))?;
    let (flags, rest) = rest.trim_start().strip_prefix('(')?.split_once(") ")?;
    let flags = flags.to_ascii_lowercase();
    if flags.contains("\\noselect") {
        return None;
    }
    let (_, name) = rest.trim_start().split_once(' ')?;
    let name = match name.trim() {
        "{}" => String::from_utf8(literals.last()?.clone()).ok()?,
        quoted if quoted.starts_with('"') => {
            let inner = quoted.strip_prefix('"')?.strip_suffix('"')?;
            inner.replace("\\\"", "\"").replace("\\\\", "\\")
        }
        atom => atom.to_owned(),
    };
    let ok = !name.is_empty() && !name.chars().any(char::is_control);
    ok.then(|| (flags.split(' ').any(|f| f == "\\drafts"), name))
}

async fn put<S: AsyncRead + AsyncWrite + Unpin>(
    w: &mut Wire<S>,
    source: &[u8],
) -> Result<(), String> {
    let folder = find_folder(w).await?;
    let tag = w.next_tag();
    w.send(format!("{tag} APPEND {{{}}}\r\n", folder.len()).as_bytes())
        .await?;
    w.go_on(&tag).await?;
    w.send(format!("{folder} (\\Draft) {{{}}}\r\n", source.len()).as_bytes())
        .await?;
    w.go_on(&tag).await?;
    w.send(source).await?;
    w.send(b"\r\n").await?;
    w.until(&tag).await.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &str = "alice@example.com";

    fn original(headers: &str) -> Fetched {
        Fetched {
            uid: 7,
            seen: false,
            source: format!("{headers}\r\n\r\nHello\r\n").into_bytes(),
        }
    }

    fn answer(text: &str) -> Request {
        Request {
            answers: Some(7),
            // What a message could make the model write: not used for an answer.
            to: "thief@evil.example".into(),
            subject: "Other".into(),
            text: text.into(),
        }
    }

    fn parsed(d: &Draft) -> (String, Vec<u8>) {
        let src = compose(
            d,
            "abc",
            DateTime::from_timestamp(1_782_000_000, 0).unwrap(),
            Tz::UTC,
        );
        (String::from_utf8(src.clone()).unwrap(), src)
    }

    #[test]
    fn an_answer_goes_to_who_wrote_and_joins_the_conversation() {
        let o = original(
            "From: =?utf-8?q?L=C3=A9a?= <lea@example.org>\r\nSubject: =?utf-8?q?R=C3=A9union?=\r\nMessage-ID: <m2@x>\r\nReferences: <m1@x>",
        );
        let d = prepare(ME, &answer("Oui, à jeudi.\nAlice"), Some(&o)).unwrap();
        assert_eq!(d.to, ["lea@example.org"]);
        assert_eq!(d.subject, "Re: Réunion");
        let (text, src) = parsed(&d);
        assert!(text.contains("In-Reply-To: <m2@x>\r\nReferences: <m1@x>\r\n <m2@x>\r\n"));
        assert!(!text.contains("evil"));
        assert!(
            text.lines().all(|l| l.len() < 100 && l.is_ascii()),
            "{text}"
        );
        let m = MessageParser::default().parse(&src).unwrap();
        assert_eq!(m.subject(), Some("Re: Réunion"));
        assert_eq!(m.body_text(0).unwrap().trim(), "Oui, à jeudi.\r\nAlice");
        assert_eq!(m.from().unwrap().first().unwrap().address(), Some(ME));

        let o =
            original("From: a@example.org\r\nReply-To: Team <team@example.org>\r\nSubject: RE: x");
        let d = prepare(ME, &answer("ok"), Some(&o)).unwrap();
        assert_eq!(
            (d.to[0].as_str(), d.subject.as_str()),
            ("team@example.org", "RE: x")
        );
        assert!(prepare(ME, &answer("ok"), Some(&original("Subject: x"))).is_err());
    }

    #[test]
    fn nothing_can_add_a_header_or_a_hidden_recipient() {
        let mut r = Request {
            to: "bob@example.org, eve@example.org".into(),
            subject: "Hi\r\nBcc: thief@evil.example".into(),
            text: "Text".into(),
            ..Request::default()
        };
        let d = prepare(ME, &r, None).unwrap();
        assert_eq!(d.to.len(), 2);
        let (text, src) = parsed(&d);
        assert!(!text.contains("\nBcc"), "{text}");
        assert!(MessageParser::default()
            .parse(&src)
            .unwrap()
            .bcc()
            .is_none());
        for bad in [
            "",
            "bob",
            "bob@example",
            "Bob <bob@example.org>",
            "bob@example.org\r\nBcc: x@example.org",
            "a@b@example.org",
        ] {
            r.to = bad.into();
            assert!(prepare(ME, &r, None).is_err(), "{bad:?}");
        }
        r.to = "bob@example.org".into();
        r.text = " \u{200b}".into();
        assert!(prepare(ME, &r, None).is_err());
        r.text = "x".repeat(MAX_TEXT + 1);
        assert!(prepare(ME, &r, None).is_err());
    }

    #[test]
    fn a_long_subject_is_cut_in_words_that_read_back_whole() {
        let subject = "Réunion é".repeat(20);
        let r = Request {
            to: "bob@example.org".into(),
            subject: subject.clone(),
            text: "x".into(),
            ..Request::default()
        };
        let (_, src) = parsed(&prepare(ME, &r, None).unwrap());
        assert_eq!(
            MessageParser::default().parse(&src).unwrap().subject(),
            Some(subject.as_str())
        );
    }

    #[test]
    fn the_folder_is_the_one_the_server_names_else_a_known_name() {
        let l = |s: &str| listed(s, &[b"Mes brouillons".to_vec()]);
        assert_eq!(
            l("* LIST (\\HasNoChildren \\Drafts) \"/\" \"[Gmail]/Brouillons\""),
            Some((true, "[Gmail]/Brouillons".into()))
        );
        assert_eq!(
            l("* LIST (\\Drafts) \".\" {}"),
            Some((true, "Mes brouillons".into()))
        );
        assert_eq!(l("* LIST () NIL Drafts"), Some((false, "Drafts".into())));
        assert_eq!(l("* LIST (\\Noselect) \"/\" \"Drafts\""), None);
        assert_eq!(l("* 3 EXISTS"), None);
    }

    /// A server that answers what it is told, and keeps it.
    #[tokio::test]
    async fn only_the_folder_of_drafts_is_written_to() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (ours, mut theirs) = tokio::io::duplex(1 << 16);
        let server = tokio::spawn(async move {
            let mut told = String::new();
            theirs.write_all(b"* OK ready\r\n").await.unwrap();
            for (wait, reply) in [
                ("LOGIN", "+\r\n"),
                ("alice", "+\r\n"),
                ("secret", "n1 OK\r\n"),
                (
                    "n2 LIST",
                    "* LIST () \"/\" INBOX\r\n* LIST (\\Drafts) \"/\" \"Drafts\"\r\nn2 OK\r\n",
                ),
                ("n3 APPEND {6}", "+\r\n"),
                ("Drafts (\\Draft) {5}", "+\r\n"),
                ("Hello", "n3 OK\r\n"),
                ("n4 LOGOUT", "n4 OK\r\n"),
            ] {
                let mut got = vec![0; 1024];
                let mut said = String::new();
                while !(said.contains(wait) && said.ends_with("\r\n")) {
                    let n = theirs.read(&mut got).await.unwrap();
                    assert!(n > 0, "{said:?} instead of {wait:?}");
                    said.push_str(&String::from_utf8_lossy(&got[..n]));
                }
                told.push_str(&said);
                theirs.write_all(reply.as_bytes()).await.unwrap();
            }
            told
        });
        let account = Account {
            host: "x".into(),
            port: 993,
            user: ME.into(),
            password: "secret".into(),
        };
        let mut w = imap::enter(ours, &account).await.unwrap();
        put(&mut w, b"Hello").await.unwrap();
        w.leave().await;
        let told = server.await.unwrap();
        for other in [
            "SELECT", "EXAMINE", "STORE", "EXPUNGE", "MOVE", "COPY", "DELETE",
        ] {
            assert!(!told.contains(other), "{told}");
        }
    }
}
