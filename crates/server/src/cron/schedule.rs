//! Schedule parsing and due-time math for cron jobs.
//!
//! Accepted inputs are the ones upstream accepts (recorded, see
//! `docs/fr/contributing/contract/tier1.md`, « Contrat relevé : cron, sous-agents, `execute_code` »): `30m` / `every 30m` /
//! `every 2h` / `every 1d` (recurring interval), `in 30m` (one-shot delay),
//! `every monday 9am` / `weekdays at 9am` / `daily at 9:30pm` (recurring,
//! turned into a cron expression), a 5-field cron expression, and an ISO
//! timestamp (one-shot; a timestamp without offset is read in the job's time
//! zone). Ours: `webhook`, a job without a time, run when its address is called
//! (see [`super::hooks`]).
//!
//! The store keeps [`Schedule::normalized`], which [`next_due`] accepts back
//! as is (`in 30m` has become an absolute instant by then).
//!
//! DST (cron expressions, delegated to `croner`, Vixie-cron semantics):
//! * spring-forward gap: a fixed-time job whose local time does not exist
//!   (`30 2 * * *` on the day 02:00 jumps to 03:00) runs ONCE, at the first
//!   valid minute after the gap that same day (03:00), never twice;
//! * fall-back overlap: a fixed-time job in the doubled hour runs ONCE, at its
//!   first occurrence;
//! * wildcard/interval fields (`*/15 * * * *`) skip the gap and resume on the
//!   new wall clock.
//!
//! Interval schedules (`every 30m`) count absolute minutes from the reference
//! instant, so DST never affects them.

use chrono::{DateTime, Duration, LocalResult, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;
use croner::Cron;
use serde_json::{json, Value};
use std::fmt;

/// Longest interval accepted: one year, in minutes.
const MAX_INTERVAL_MINUTES: u64 = 525_600;
/// A due job later than this is not run, only rescheduled.
const CATCH_UP_WINDOW_MINUTES: i64 = 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScheduleError {
    /// The schedule string is not understood; its text is upstream's.
    Invalid(String),
    UnknownTimezone(String),
    /// A one-shot whose instant has passed, or an expression that never fires.
    NoNextRun,
}

impl fmt::Display for ScheduleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // Verbatim from upstream (`cron.jsonl`, lines 8 and 30).
            Self::Invalid(s) => write!(
                f,
                "Invalid schedule '{s}'. Use:\n  \
                 - Interval: '30m', 'every 30m', 'every 2h' (recurring)\n  \
                 - One-shot delay: 'in 30m', 'in 2h' (fires once)\n  \
                 - Weekly/daily: 'every monday 9am', 'weekdays at 9am' (recurring)\n  \
                 - Cron: '0 9 * * *' (cron expression)\n  \
                 - Timestamp: '2026-02-03T14:00:00' (one-shot at time)"
            ),
            Self::UnknownTimezone(z) => write!(f, "unknown time zone '{z}'"),
            Self::NoNextRun => write!(f, "the schedule has no next run"),
        }
    }
}

impl std::error::Error for ScheduleError {}

/// A parsed schedule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Schedule {
    Interval {
        minutes: u64,
    },
    Cron {
        expr: String,
    },
    Once {
        run_at: DateTime<Utc>,
        tz: Tz,
    },
    /// No time at all: the job runs when its webhook is called (or by hand).
    Webhook,
}

/// How [`Schedule::Webhook`] is written.
pub const WEBHOOK: &str = "webhook";

pub fn parse_tz(tz: &str) -> Result<Tz, ScheduleError> {
    tz.parse::<Tz>()
        .map_err(|_| ScheduleError::UnknownTimezone(tz.to_owned()))
}

impl Schedule {
    /// Parses `input`; `now` anchors the relative `in 30m`, `tz` is the job's
    /// IANA time zone (used for a naive timestamp and for display).
    pub fn parse(input: &str, tz: &str, now: DateTime<Utc>) -> Result<Schedule, ScheduleError> {
        let tz = parse_tz(tz)?;
        parse_in(input, tz, now).ok_or_else(|| ScheduleError::Invalid(input.to_owned()))
    }

    /// The string to store: parses back to the same schedule.
    pub fn normalized(&self) -> String {
        match self {
            Self::Interval { minutes } => format!("every {minutes}m"),
            Self::Cron { expr } => expr.clone(),
            Self::Once { run_at, .. } => run_at.to_rfc3339(),
            Self::Webhook => WEBHOOK.to_owned(),
        }
    }

    /// The `schedule` object of the REST job (`kind` interval | cron | once).
    pub fn to_json(&self) -> Value {
        match self {
            Self::Interval { minutes } => {
                json!({"kind": "interval", "minutes": minutes, "display": self.normalized()})
            }
            Self::Cron { expr } => json!({"kind": "cron", "expr": expr, "display": expr}),
            Self::Webhook => json!({"kind": "webhook", "display": WEBHOOK}),
            Self::Once { run_at, tz } => {
                let local = run_at.with_timezone(tz);
                json!({
                    "kind": "once",
                    "run_at": local.to_rfc3339(),
                    "display": format!("once at {}", local.format("%Y-%m-%d %H:%M")),
                })
            }
        }
    }

    /// First run strictly after `after`.
    pub fn next_after(&self, tz: Tz, after: DateTime<Utc>) -> Result<DateTime<Utc>, ScheduleError> {
        match self {
            Self::Interval { minutes } => {
                let minutes = i64::try_from(*minutes).map_err(|_| ScheduleError::NoNextRun)?;
                Ok(after + Duration::minutes(minutes))
            }
            Self::Cron { expr } => {
                let cron: Cron = expr
                    .parse()
                    .map_err(|_| ScheduleError::Invalid(expr.clone()))?;
                cron.find_next_occurrence(&after.with_timezone(&tz), false)
                    .map(|d| d.with_timezone(&Utc))
                    .map_err(|_| ScheduleError::NoNextRun)
            }
            Self::Once { run_at, .. } if *run_at > after => Ok(*run_at),
            Self::Once { .. } | Self::Webhook => Err(ScheduleError::NoNextRun),
        }
    }
}

fn parse_in(input: &str, tz: Tz, now: DateTime<Utc>) -> Option<Schedule> {
    let s = input.trim();
    let lower = s.to_ascii_lowercase();
    if lower == WEBHOOK {
        return Some(Schedule::Webhook);
    }
    if let Some(rest) = lower.strip_prefix("in ") {
        let m = duration_minutes(rest)?;
        let run_at = now + Duration::minutes(i64::try_from(m).ok()?);
        return Some(Schedule::Once { run_at, tz });
    }
    if let Some(rest) = lower.strip_prefix("every ") {
        if let Some(minutes) = duration_minutes(rest) {
            return Some(Schedule::Interval { minutes });
        }
    } else if let Some(minutes) = duration_minutes(&lower) {
        return Some(Schedule::Interval { minutes });
    }
    if let Some(expr) = phrase_to_cron(&lower) {
        return Some(Schedule::Cron { expr });
    }
    let fields: Vec<&str> = s.split_whitespace().collect();
    if fields.len() == 5 {
        let expr = fields.join(" ");
        return expr.parse::<Cron>().ok().map(|_| Schedule::Cron { expr });
    }
    timestamp(s, tz).map(|run_at| Schedule::Once { run_at, tz })
}

/// `30m`, `2h`, `1d`, `90 minutes`: a positive count of minutes.
fn duration_minutes(s: &str) -> Option<u64> {
    let s = s.trim();
    let split = s.find(|c: char| !c.is_ascii_digit())?;
    let (n, unit) = s.split_at(split);
    let n: u64 = n.parse().ok()?;
    let per = match unit.trim() {
        "m" | "min" | "mins" | "minute" | "minutes" => 1,
        "h" | "hr" | "hrs" | "hour" | "hours" => 60,
        "d" | "day" | "days" => 1440,
        _ => return None,
    };
    let minutes = n.checked_mul(per)?;
    (1..=MAX_INTERVAL_MINUTES)
        .contains(&minutes)
        .then_some(minutes)
}

/// `every monday 9am`, `weekdays at 9am`, `daily at 9:30pm`, `every sunday at 14:05`.
fn phrase_to_cron(lower: &str) -> Option<String> {
    let mut words: Vec<&str> = lower.split_whitespace().collect();
    if words.first() == Some(&"every") {
        words.remove(0);
    }
    let day = match *words.first()? {
        "day" | "daily" => "*",
        "weekday" | "weekdays" => "1-5",
        "weekend" | "weekends" => "0,6",
        "sunday" | "sun" => "0",
        "monday" | "mon" => "1",
        "tuesday" | "tue" | "tues" => "2",
        "wednesday" | "wed" => "3",
        "thursday" | "thu" | "thur" | "thurs" => "4",
        "friday" | "fri" => "5",
        "saturday" | "sat" => "6",
        _ => return None,
    };
    let mut rest = &words[1..];
    if rest.first() == Some(&"at") {
        rest = &rest[1..];
    }
    let (hour, minute) = match rest {
        [t] => clock(t)?,
        [t, m] if matches!(*m, "am" | "pm") => clock(&format!("{t}{m}"))?,
        _ => return None,
    };
    Some(format!("{minute} {hour} * * {day}"))
}

/// `9am`, `9:30pm`, `14:05`, `14` into (hour, minute).
fn clock(t: &str) -> Option<(u32, u32)> {
    let (body, pm) = if let Some(b) = t.strip_suffix("am") {
        (b, Some(false))
    } else if let Some(b) = t.strip_suffix("pm") {
        (b, Some(true))
    } else {
        (t, None)
    };
    let (h, m) = match body.split_once(':') {
        Some((h, m)) => (h, m),
        None => (body, "0"),
    };
    let (mut h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    if m > 59 {
        return None;
    }
    match pm {
        Some(pm) => {
            if !(1..=12).contains(&h) {
                return None;
            }
            h %= 12;
            if pm {
                h += 12;
            }
        }
        None if h > 23 => return None,
        None => {}
    }
    Some((h, m))
}

/// ISO 8601: with an offset, or naive (read in `tz`, the earlier instant on a
/// doubled hour, refused in a gap).
fn timestamp(s: &str, tz: Tz) -> Option<DateTime<Utc>> {
    if let Ok(d) = DateTime::parse_from_rfc3339(s) {
        return Some(d.with_timezone(&Utc));
    }
    let naive = [
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M:%S%.f",
    ]
    .iter()
    .find_map(|f| NaiveDateTime::parse_from_str(s, f).ok())?;
    match tz.from_local_datetime(&naive) {
        LocalResult::Single(d) | LocalResult::Ambiguous(d, _) => Some(d.with_timezone(&Utc)),
        LocalResult::None => None,
    }
}

/// The first run of `schedule` (a stored, normalized string or any accepted
/// input) strictly after `after`, evaluated in the IANA time zone `tz`.
pub fn next_due(
    schedule: &str,
    tz: &str,
    after: DateTime<Utc>,
) -> Result<DateTime<Utc>, ScheduleError> {
    let parsed = Schedule::parse(schedule, tz, after)?;
    parsed.next_after(parse_tz(tz)?, after)
}

/// What to do with a job found overdue (the server was down or busy).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatchUp {
    RunNow,
    Skip,
}

/// Overdue by less than one hour: run it now; later: skip this occurrence
/// (the caller computes the next one).
pub fn catch_up(due: DateTime<Utc>, now: DateTime<Utc>) -> CatchUp {
    if now - due < Duration::minutes(CATCH_UP_WINDOW_MINUTES) {
        CatchUp::RunNow
    } else {
        CatchUp::Skip
    }
}
