//! What Oracle knows of the person's day: their calendars (iCalendar addresses) and their inbox (IMAP).
//!
//! Reading only, except the drafts a person may allow ([`drafts`]). A calendar address gives a copy of a calendar,
//! nothing more; [`imap`] knows no command that writes. The addresses and the password are in the vault (`ORACLE_CALENDAR_…`, `ORACLE_MAIL_PASSWORD`), so they
//! are masked wherever the agent could show them; the tools never return them.
//!
//! Nothing is fetched unless Oracle asks for it (its two tools) or a person adds a source, which tries it. What
//! comes back was written by other people: the tools are untrusted sources (`neo_core::taint`), and the brief,
//! which nobody watches, can start no work after reading them.

pub mod drafts;
pub mod ics;
pub mod imap;

use std::time::Duration;

use chrono::{DateTime, NaiveDate, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;
use mail_parser::{MessageParser, MimeHeaders};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Calendars at most.
pub const MAX_CALENDARS: usize = 10;
const MAX_FEED: usize = 16 * 1024 * 1024;
const FETCH_TIMEOUT: Duration = Duration::from_secs(25);
/// Bytes read of each message for the list, and of the one asked for in full.
const PREVIEW_BYTES: usize = 32 * 1024;
const FULL_BYTES: usize = 512 * 1024;
const MAX_LISTED: usize = 40;
const EXCERPT: usize = 280;
const FULL_TEXT: usize = 12_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Calendar {
    pub id: String,
    pub name: String,
}

impl Calendar {
    /// The name of its address in the vault.
    pub fn secret(&self) -> String {
        format!("ORACLE_CALENDAR_{}", self.id.to_ascii_uppercase())
    }
}

pub const MAIL_SECRET: &str = "ORACLE_MAIL_PASSWORD";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mailbox {
    pub host: String,
    pub port: u16,
    pub user: String,
}

/// Document `sources` of `oracle_state`: no secret in it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sources {
    pub calendars: Vec<Calendar>,
    pub mail: Option<Mailbox>,
}

/// The address of a calendar as people paste it. Only `https`; `http` for a calendar on this machine.
pub fn calendar_url(raw: &str) -> Result<reqwest::Url, String> {
    let raw = raw.trim();
    let https = raw
        .strip_prefix("webcal://")
        .or_else(|| raw.strip_prefix("webcals://"))
        .map(|rest| format!("https://{rest}"));
    let url = reqwest::Url::parse(https.as_deref().unwrap_or(raw))
        .map_err(|_| "this is not an address".to_owned())?;
    let here = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    match url.scheme() {
        "https" => Ok(url),
        "http" if here => Ok(url),
        _ => Err("the address of a calendar must start with https://".into()),
    }
}

/// The feed at `raw`. No error shows the address: it is a secret.
async fn feed(raw: &str) -> Result<String, String> {
    let url = calendar_url(raw)?;
    let same = reqwest::redirect::Policy::custom(|a| {
        if a.previous().len() > 3 || a.url().scheme() != "https" {
            a.stop()
        } else {
            a.follow()
        }
    });
    let client = neo_core::outbound::client_builder()
        .timeout(FETCH_TIMEOUT)
        .redirect(same)
        .build()
        .map_err(|_| "TLS is not available".to_owned())?;
    let mut resp = client
        .get(url)
        .header("Accept", "text/calendar")
        .send()
        .await
        .map_err(|_| "the calendar cannot be reached".to_owned())?;
    if !resp.status().is_success() {
        let status = resp.status().as_u16();
        return Err(format!("the calendar answers HTTP {status}"));
    }
    let mut body = Vec::new();
    while let Some(part) = resp
        .chunk()
        .await
        .map_err(|_| "the calendar was cut short".to_owned())?
    {
        if body.len() + part.len() > MAX_FEED {
            return Err("this calendar is too large".into());
        }
        body.extend_from_slice(&part);
    }
    Ok(String::from_utf8_lossy(&body).into_owned())
}

/// The appointments of the calendar at `url` between two instants.
pub async fn agenda(
    url: &str,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    home: Tz,
) -> Result<ics::Agenda, String> {
    let src = feed(url).await?;
    tokio::task::spawn_blocking(move || ics::agenda(&src, from, to, home))
        .await
        .map_err(|_| "this calendar could not be read".to_owned())?
}

/// Midnight in `tz`.
pub fn midnight(day: NaiveDate, tz: Tz) -> DateTime<Utc> {
    let l = day.and_time(NaiveTime::MIN);
    (0..4)
        .find_map(|h| {
            let l = l + chrono::Duration::hours(h);
            tz.from_local_datetime(&l).earliest()
        })
        .map_or_else(|| Utc.from_utc_datetime(&l), |d| d.with_timezone(&Utc))
}

/// How an appointment reads: `09:30-10:15`, `all day`, with dates when it crosses midnight.
pub fn event_json(e: &ics::Event, calendar: &str, tz: Tz) -> Value {
    let (a, b) = (e.start.with_timezone(&tz), e.end.with_timezone(&tz));
    let day = a.date_naive();
    let last = if e.all_day {
        (e.end - chrono::Duration::seconds(1))
            .with_timezone(&tz)
            .date_naive()
            .max(day)
    } else {
        b.date_naive()
    };
    let when = match (e.all_day, e.start == e.end) {
        (true, _) => "all day".to_owned(),
        (_, true) => a.format("%H:%M").to_string(),
        _ => format!("{}-{}", a.format("%H:%M"), b.format("%H:%M")),
    };
    let mut v =
        json!({"day": day.to_string(), "when": when, "title": e.title, "calendar": calendar});
    if last != day {
        v["until"] = json!(last.to_string());
    }
    if !e.place.is_empty() {
        v["place"] = json!(e.place);
    }
    v
}

/// Text of a message on one line, without what does not show.
fn plain(s: &str, max: usize) -> String {
    let words: Vec<&str> = s.split_whitespace().collect();
    let line = words.join(" ");
    let mut out: String = line
        .chars()
        .filter(|c| !c.is_control() && !hidden(*c))
        .take(max + 1)
        .collect();
    if out.chars().count() > max {
        out.pop();
        out.push('…');
    }
    out
}

/// Characters a reader does not see, where instructions could hide.
pub(crate) fn hidden(c: char) -> bool {
    matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{feff}' | '\u{34f}' | '\u{ad}')
        || matches!(c as u32, 0xE0000..=0xE007F)
}

/// A message for Oracle. `full`: its whole text, and the names of its attachments (never their content).
pub fn message_json(f: &imap::Fetched, tz: Tz, full: bool) -> Value {
    let Some(m) = MessageParser::default().parse(&f.source) else {
        return json!({"uid": f.uid, "unread": !f.seen, "subject": "(unreadable message)"});
    };
    let from = m.from().and_then(|a| a.first()).map(|a| {
        let address = a.address().unwrap_or_default();
        match a.name() {
            Some(n) if !n.trim().is_empty() => format!("{} <{address}>", plain(n, 80)),
            _ => address.to_owned(),
        }
    });
    let date = m
        .date()
        .and_then(|d| DateTime::from_timestamp(d.to_timestamp(), 0))
        .map(|d| d.with_timezone(&tz).format("%Y-%m-%d %H:%M").to_string());
    let text = m.body_text(0).unwrap_or_default();
    let mut v = json!({
        "uid": f.uid,
        "unread": !f.seen,
        "from": plain(&from.unwrap_or_default(), 200),
        "subject": plain(m.subject().unwrap_or("(no subject)"), 200),
        "date": date,
    });
    if full {
        let shown: String = text
            .chars()
            .filter(|c| !hidden(*c))
            .take(FULL_TEXT)
            .collect();
        v["truncated"] = json!(text.chars().count() > FULL_TEXT || f.source.len() >= FULL_BYTES);
        v["text"] = json!(shown);
        let names: Vec<String> = m
            .attachments()
            .filter_map(|p| p.attachment_name())
            .map(|n| plain(n, 120))
            .take(20)
            .collect();
        v["attachments"] = json!(names);
    } else {
        v["excerpt"] = json!(plain(&text, EXCERPT));
    }
    v
}

/// The messages received in the last `hours`, the most recent first; one day more is asked of the server, whose
/// search only knows days, in its own zone.
pub async fn inbox(
    account: &imap::Account,
    hours: i64,
    unread: bool,
    tz: Tz,
) -> Result<Vec<Value>, String> {
    let since = Utc::now() - chrono::Duration::hours(hours);
    let want = imap::Want::Since {
        day: (since - chrono::Duration::days(1))
            .format("%d-%b-%Y")
            .to_string(),
        unread,
        most: MAX_LISTED,
        bytes: PREVIEW_BYTES,
    };
    let mut got = imap::read(account, &want).await?;
    got.sort_by_key(|f| std::cmp::Reverse(f.uid));
    let recent = |f: &&imap::Fetched| {
        let sent = MessageParser::default()
            .parse_headers(&f.source)
            .and_then(|m| m.date().map(|d| d.to_timestamp()));
        sent.is_none_or(|t| t >= since.timestamp())
    };
    Ok(got
        .iter()
        .filter(recent)
        .map(|f| message_json(f, tz, false))
        .collect())
}

/// One message in full.
pub async fn message(account: &imap::Account, uid: u32, tz: Tz) -> Result<Value, String> {
    let want = imap::Want::One {
        uid,
        bytes: FULL_BYTES,
    };
    let got = imap::read(account, &want).await?;
    let one = got.first().ok_or("no such message in the inbox")?;
    Ok(message_json(one, tz, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PARIS: Tz = chrono_tz::Europe::Paris;

    #[test]
    fn only_a_secure_address_is_a_calendar() {
        let ok = |s: &str| calendar_url(s).map(|u| u.to_string());
        assert_eq!(
            ok("webcal://a.example/x.ics").unwrap(),
            "https://a.example/x.ics"
        );
        assert!(ok(" https://a.example/x.ics ").is_ok());
        assert!(ok("http://127.0.0.1:5232/x.ics").is_ok());
        for bad in [
            "http://a.example/x.ics",
            "file:///etc/passwd",
            "x",
            "",
            "http://169.254.169.254/",
        ] {
            assert!(ok(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_message_reads_as_text_whatever_its_form() {
        let source = b"From: =?utf-8?q?L=C3=A9a_Martin?= <lea@example.com>\r\nSubject: =?iso-8859-1?Q?R=E9union?=\r\nDate: Fri, 25 Dec 2026 08:05:00 +0000\r\n\
            MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
            <p>Peux-tu\r\n confirmer&nbsp;?\xe2\x80\x8b</p><script>x()</script>\r\n--b\r\nContent-Type: application/pdf; name=devis.pdf\r\nContent-Disposition: attachment; filename=devis.pdf\r\nContent-Transfer-Encoding: base64\r\n\r\nQUJD\r\n--b--\r\n";
        let f = imap::Fetched {
            uid: 7,
            seen: false,
            source: source.to_vec(),
        };
        let v = message_json(&f, PARIS, false);
        assert_eq!(v["from"], "Léa Martin <lea@example.com>");
        assert_eq!(v["subject"], "Réunion");
        assert_eq!(v["date"], "2026-12-25 09:05");
        assert_eq!(v["excerpt"], "Peux-tu confirmer ?");
        assert!(v.get("text").is_none());
        let v = message_json(&f, PARIS, true);
        assert_eq!(v["attachments"], json!(["devis.pdf"]));
        assert!(v["text"].as_str().unwrap().contains("confirmer"));
        assert!(!v.to_string().contains("QUJD"));

        let odd = imap::Fetched {
            uid: 1,
            seen: true,
            source: vec![0xff, 0, 1],
        };
        assert_eq!(message_json(&odd, PARIS, false)["uid"], 1);
    }

    #[test]
    fn an_appointment_says_when_in_the_zone_of_the_person() {
        let at = |s: &str| s.parse::<DateTime<Utc>>().unwrap();
        let mut e = ics::Event {
            start: at("2026-12-28T08:30:00Z"),
            end: at("2026-12-28T09:15:00Z"),
            all_day: false,
            title: "Point".into(),
            place: String::new(),
        };
        let v = event_json(&e, "Perso", PARIS);
        assert_eq!(
            (&v["day"], &v["when"]),
            (&json!("2026-12-28"), &json!("09:30-10:15"))
        );
        assert!(v.get("until").is_none() && v.get("place").is_none());
        e.all_day = true;
        e.start = at("2026-12-27T23:00:00Z");
        e.end = at("2026-12-28T23:00:00Z");
        let v = event_json(&e, "Perso", PARIS);
        assert_eq!(
            (&v["day"], &v["when"]),
            (&json!("2026-12-28"), &json!("all day"))
        );
        assert!(v.get("until").is_none());
        e.end = at("2026-12-30T23:00:00Z");
        assert_eq!(event_json(&e, "Perso", PARIS)["until"], "2026-12-30");
    }
}
