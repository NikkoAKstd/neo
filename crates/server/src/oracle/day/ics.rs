//! Reads a calendar feed (iCalendar, RFC 5545): the appointments of a window of time, those that repeat
//! included. Only what a person would see on a day view is kept: when, what, where.
//!
//! The feed comes from outside: sizes and counts are bounded, and a line that makes no sense is skipped rather
//! than trusted. A repetition rule of a kind not read here (`BYWEEKNO`, hourly…) is counted in
//! [`Agenda::unread`], never guessed.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use chrono::{
    DateTime, Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc, Weekday,
};
use chrono_tz::Tz;

/// Appointments read in a feed, and shown for a window.
const MAX_EVENTS: usize = 50_000;
const MAX_SHOWN: usize = 200;
/// Characters kept of a title and of a place.
const MAX_TEXT: usize = 200;
/// Days walked from its start for a repetition that ends after a number of times.
const MAX_WALK: usize = 60 * 366;
/// Days tried against a rule, for a whole feed.
const MAX_TRIED: u32 = 1_500_000;

/// An occurrence. `all_day`: the dates alone count, `end` is the day after the last one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub all_day: bool,
    pub title: String,
    pub place: String,
}

#[derive(Debug, Default)]
pub struct Agenda {
    pub events: Vec<Event>,
    /// Repeating appointments whose rule is not read here: only their first date was considered.
    pub unread: usize,
    pub truncated: bool,
}

struct Prop<'a> {
    name: String,
    params: Vec<(String, String)>,
    value: &'a str,
}

impl Prop<'_> {
    fn param(&self, name: &str) -> Option<&str> {
        let found = self.params.iter().find(|(n, _)| n == name);
        found.map(|(_, v)| v.as_str())
    }
}

/// `NAME;PARAM=value;PARAM="quoted: value":value`
fn prop(line: &str) -> Option<Prop<'_>> {
    let mut quoted = false;
    let colon = line.char_indices().find_map(|(i, c)| {
        if c == '"' {
            quoted = !quoted;
        }
        (c == ':' && !quoted).then_some(i)
    })?;
    let (head, value) = (&line[..colon], &line[colon + 1..]);
    let mut parts = head.split(';');
    let name = parts.next()?.trim().to_ascii_uppercase();
    let params = parts
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| (k.to_ascii_uppercase(), v.trim_matches('"').to_owned()))
        .collect();
    Some(Prop {
        name,
        params,
        value,
    })
}

fn text(v: &str) -> String {
    let mut out = String::new();
    let mut chars = v.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n' | 'N') => out.push(' '),
                Some(c) => out.push(c),
                None => {}
            },
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out.trim().chars().take(MAX_TEXT).collect()
}

/// A date of the feed, in the zone its author wrote it in.
#[derive(Debug, Clone, Copy)]
struct When {
    local: NaiveDateTime,
    tz: Tz,
    all_day: bool,
}

/// `local` in `tz`. In the hour skipped by summer time, an hour later, as calendars do.
fn instant(local: NaiveDateTime, tz: Tz) -> DateTime<Utc> {
    let at = |l: NaiveDateTime| tz.from_local_datetime(&l).earliest();
    at(local)
        .or_else(|| at(local + Duration::hours(1)))
        .map_or_else(|| Utc.from_utc_datetime(&local), |d| d.with_timezone(&Utc))
}

impl When {
    fn utc(&self) -> DateTime<Utc> {
        instant(self.local, self.tz)
    }
}

fn when(p: &Prop<'_>, raw: &str, home: Tz) -> Option<When> {
    let raw = raw.trim();
    if p.param("VALUE") == Some("DATE") || raw.len() == 8 {
        let d = NaiveDate::parse_from_str(raw.get(..8)?, "%Y%m%d").ok()?;
        return Some(When {
            local: d.and_time(NaiveTime::MIN),
            tz: home,
            all_day: true,
        });
    }
    let (raw, utc) = match raw.strip_suffix('Z') {
        Some(r) => (r, true),
        None => (raw, false),
    };
    let local = NaiveDateTime::parse_from_str(raw, "%Y%m%dT%H%M%S").ok()?;
    let tz = match p.param("TZID") {
        _ if utc => chrono_tz::UTC,
        Some(id) => zone(id).unwrap_or(home),
        None => home,
    };
    Some(When {
        local,
        tz,
        all_day: false,
    })
}

/// A zone by its IANA name, or by the name Windows gives it (Outlook and Exchange write those).
fn zone(id: &str) -> Option<Tz> {
    if let Ok(tz) = id.parse::<Tz>() {
        return Some(tz);
    }
    // `/mozilla.org/20050126_1/Europe/Paris`
    let tail: Vec<&str> = id.rsplitn(3, '/').collect();
    if let [city, area, _] = tail[..] {
        if let Ok(tz) = format!("{area}/{city}").parse::<Tz>() {
            return Some(tz);
        }
    }
    let name = match id {
        "Romance Standard Time" => "Europe/Paris",
        "W. Europe Standard Time" => "Europe/Berlin",
        "Central Europe Standard Time" => "Europe/Budapest",
        "Central European Standard Time" => "Europe/Warsaw",
        "GMT Standard Time" => "Europe/London",
        "Greenwich Standard Time" => "Atlantic/Reykjavik",
        "E. Europe Standard Time" => "Europe/Chisinau",
        "FLE Standard Time" => "Europe/Kiev",
        "GTB Standard Time" => "Europe/Bucharest",
        "Turkey Standard Time" => "Europe/Istanbul",
        "Russian Standard Time" => "Europe/Moscow",
        "Israel Standard Time" => "Asia/Jerusalem",
        "South Africa Standard Time" => "Africa/Johannesburg",
        "Morocco Standard Time" => "Africa/Casablanca",
        "Arabian Standard Time" => "Asia/Dubai",
        "India Standard Time" => "Asia/Kolkata",
        "SE Asia Standard Time" => "Asia/Bangkok",
        "Singapore Standard Time" => "Asia/Singapore",
        "China Standard Time" => "Asia/Shanghai",
        "Tokyo Standard Time" => "Asia/Tokyo",
        "Korea Standard Time" => "Asia/Seoul",
        "AUS Eastern Standard Time" => "Australia/Sydney",
        "New Zealand Standard Time" => "Pacific/Auckland",
        "Eastern Standard Time" => "America/New_York",
        "Central Standard Time" => "America/Chicago",
        "Mountain Standard Time" => "America/Denver",
        "US Mountain Standard Time" => "America/Phoenix",
        "Pacific Standard Time" => "America/Los_Angeles",
        "Atlantic Standard Time" => "America/Halifax",
        "SA Pacific Standard Time" => "America/Bogota",
        "E. South America Standard Time" => "America/Sao_Paulo",
        "Argentina Standard Time" => "America/Argentina/Buenos_Aires",
        _ => return None,
    };
    name.parse().ok()
}

/// `P1DT2H30M`, `PT45M`, `P2W`.
fn duration(v: &str) -> Option<Duration> {
    let v = v.trim().trim_start_matches('+').strip_prefix('P')?;
    let mut total = Duration::zero();
    let mut n = String::new();
    for c in v.chars() {
        if c.is_ascii_digit() && n.len() < 6 {
            n.push(c);
            continue;
        }
        if c == 'T' {
            continue;
        }
        let k: i64 = std::mem::take(&mut n).parse().ok()?;
        total += match c {
            'W' => Duration::weeks(k),
            'D' => Duration::days(k),
            'H' => Duration::hours(k),
            'M' => Duration::minutes(k),
            'S' => Duration::seconds(k),
            _ => return None,
        };
    }
    Some(total)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Freq {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

#[derive(Debug, Clone)]
struct Rule {
    freq: Freq,
    interval: i64,
    count: Option<usize>,
    until: Option<DateTime<Utc>>,
    /// `(2, Tue)`: the second Tuesday; `(0, Tue)`: each Tuesday.
    by_day: Vec<(i64, Weekday)>,
    by_month_day: Vec<i64>,
    by_month: Vec<u32>,
    by_set_pos: Vec<i64>,
    week_start: Weekday,
    /// What is left of [`MAX_TRIED`], shared by the rules of a feed.
    left: Rc<Cell<u32>>,
}

fn weekday(s: &str) -> Option<Weekday> {
    Some(match s {
        "MO" => Weekday::Mon,
        "TU" => Weekday::Tue,
        "WE" => Weekday::Wed,
        "TH" => Weekday::Thu,
        "FR" => Weekday::Fri,
        "SA" => Weekday::Sat,
        "SU" => Weekday::Sun,
        _ => return None,
    })
}

fn numbers<T: std::str::FromStr>(v: &str) -> Option<Vec<T>> {
    v.split(',').map(|n| n.trim().parse().ok()).collect()
}

/// `None`: a rule of a kind not read here.
fn rule(v: &str, start: &When, left: &Rc<Cell<u32>>) -> Option<Rule> {
    let mut r = Rule {
        freq: Freq::Daily,
        interval: 1,
        count: None,
        until: None,
        by_day: Vec::new(),
        by_month_day: Vec::new(),
        by_month: Vec::new(),
        by_set_pos: Vec::new(),
        week_start: Weekday::Mon,
        left: left.clone(),
    };
    let mut freq = false;
    for (k, v) in v.split(';').filter_map(|p| p.split_once('=')) {
        match k.trim().to_ascii_uppercase().as_str() {
            "FREQ" => {
                freq = true;
                r.freq = match v {
                    "DAILY" => Freq::Daily,
                    "WEEKLY" => Freq::Weekly,
                    "MONTHLY" => Freq::Monthly,
                    "YEARLY" => Freq::Yearly,
                    _ => return None,
                }
            }
            "INTERVAL" => r.interval = v.parse().ok().filter(|n| (1..=10_000).contains(n))?,
            "COUNT" => r.count = Some(v.parse().ok()?),
            "UNTIL" => {
                let p = Prop {
                    name: String::new(),
                    params: Vec::new(),
                    value: v,
                };
                let w = when(&p, v, start.tz)?;
                // A date alone includes that whole day.
                let end = if w.all_day {
                    Duration::seconds(86_399)
                } else {
                    Duration::zero()
                };
                r.until = Some(instant(w.local + end, w.tz));
            }
            "BYDAY" => {
                for d in v.split(',') {
                    let d = d.trim();
                    let (n, day) = d.split_at_checked(d.len().checked_sub(2)?)?;
                    let n = if n.is_empty() { 0 } else { n.parse().ok()? };
                    r.by_day.push((n, weekday(day)?));
                }
            }
            "BYMONTHDAY" => r.by_month_day = numbers(v)?,
            "BYMONTH" => r.by_month = numbers(v)?,
            "BYSETPOS" => r.by_set_pos = numbers(v)?,
            "WKST" => r.week_start = weekday(v)?,
            _ => return None,
        }
    }
    freq.then_some(r)
}

fn month_len(d: NaiveDate) -> i64 {
    let first = d.with_day(1).unwrap_or(d);
    let next = first + chrono::Months::new(1);
    (next - first).num_days()
}

impl Rule {
    fn week_of(&self, d: NaiveDate) -> NaiveDate {
        let back = d.weekday().days_since(self.week_start);
        d - Duration::days(i64::from(back))
    }

    /// The first and last day of the period of `d` (`BYSETPOS` picks in it).
    fn period(&self, d: NaiveDate) -> (NaiveDate, NaiveDate) {
        match self.freq {
            Freq::Daily => (d, d),
            Freq::Weekly => {
                let first = self.week_of(d);
                (first, first + Duration::days(6))
            }
            Freq::Monthly => {
                let first = d.with_day(1).unwrap_or(d);
                (first, first + Duration::days(month_len(d) - 1))
            }
            Freq::Yearly => (
                NaiveDate::from_ymd_opt(d.year(), 1, 1).unwrap_or(d),
                NaiveDate::from_ymd_opt(d.year(), 12, 31).unwrap_or(d),
            ),
        }
    }

    /// `n`-th weekday of its month, or of its year for a yearly rule that names no month.
    fn ordinal(&self, d: NaiveDate, n: i64) -> bool {
        let (index, len) = if self.freq == Freq::Yearly && self.by_month.is_empty() {
            let len = if d.leap_year() { 366 } else { 365 };
            (i64::from(d.ordinal0()), len)
        } else {
            (i64::from(d.day0()), month_len(d))
        };
        if n > 0 {
            index / 7 + 1 == n
        } else {
            (len - 1 - index) / 7 + 1 == -n
        }
    }

    fn fits(&self, d: NaiveDate, start: NaiveDate) -> bool {
        match self.left.get() {
            0 => return false,
            n => self.left.set(n - 1),
        }
        let steps = match self.freq {
            Freq::Daily => (d - start).num_days(),
            Freq::Weekly => (self.week_of(d) - self.week_of(start)).num_days() / 7,
            Freq::Monthly => {
                i64::from(d.year() - start.year()) * 12 + i64::from(d.month())
                    - i64::from(start.month())
            }
            Freq::Yearly => i64::from(d.year() - start.year()),
        };
        if steps % self.interval != 0 {
            return false;
        }
        if !self.by_month.is_empty() && !self.by_month.contains(&d.month()) {
            return false;
        }
        let day = i64::from(d.day());
        let from_end = day - month_len(d) - 1;
        let named = |n: &i64| *n == day || *n == from_end;
        if !self.by_month_day.is_empty() && !self.by_month_day.iter().any(named) {
            return false;
        }
        if !self.by_day.is_empty() {
            let mut days = self.by_day.iter().filter(|(_, w)| *w == d.weekday());
            return days.any(|(n, _)| *n == 0 || self.ordinal(d, *n));
        }
        if !self.by_month_day.is_empty() {
            return true;
        }
        match self.freq {
            Freq::Daily => true,
            Freq::Weekly => d.weekday() == start.weekday(),
            Freq::Monthly => d.day() == start.day(),
            Freq::Yearly => {
                d.day() == start.day() && (!self.by_month.is_empty() || d.month() == start.month())
            }
        }
    }

    fn picked(&self, d: NaiveDate, start: NaiveDate) -> bool {
        if !self.fits(d, start) {
            return false;
        }
        if self.by_set_pos.is_empty() {
            return true;
        }
        let (first, last) = self.period(d);
        let all: Vec<NaiveDate> = first
            .iter_days()
            .take_while(|x| *x <= last)
            .filter(|x| self.fits(*x, start))
            .collect();
        let Some(i) = all.iter().position(|x| *x == d) else {
            return false;
        };
        let (i, n) = (i as i64, all.len() as i64);
        self.by_set_pos.iter().any(|p| *p == i + 1 || *p == i - n)
    }

    /// The days it falls on, from `from` to `to` included.
    fn days(&self, start: NaiveDate, from: NaiveDate, to: NaiveDate) -> Vec<NaiveDate> {
        // The start is always an occurrence, even when the rule would not name it.
        let hit = |d: NaiveDate| d == start || self.picked(d, start);
        let walk = |a: NaiveDate| a.iter_days().take_while(move |d| *d <= to);
        match self.count {
            None => walk(start.max(from)).filter(|d| hit(*d)).collect(),
            Some(n) => walk(start)
                .take(MAX_WALK)
                .filter(|d| hit(*d))
                .take(n)
                .filter(|d| *d >= from)
                .collect(),
        }
    }
}

#[derive(Default)]
struct Raw {
    uid: String,
    start: Option<When>,
    end: Option<When>,
    lasts: Option<Duration>,
    title: String,
    place: String,
    rule: Option<String>,
    skip: Vec<DateTime<Utc>>,
    more: Vec<When>,
    replaces: Option<DateTime<Utc>>,
    cancelled: bool,
}

impl Raw {
    fn read(&mut self, p: &Prop<'_>, home: Tz) {
        match p.name.as_str() {
            "UID" => self.uid = p.value.trim().to_owned(),
            "DTSTART" => self.start = when(p, p.value, home),
            "DTEND" => self.end = when(p, p.value, home),
            "DURATION" => self.lasts = duration(p.value),
            "SUMMARY" => self.title = text(p.value),
            "LOCATION" => self.place = text(p.value),
            "RRULE" => self.rule = Some(p.value.trim().to_owned()),
            "EXDATE" => self.skip.extend(
                p.value
                    .split(',')
                    .filter_map(|v| Some(when(p, v, home)?.utc())),
            ),
            "RDATE" => self
                .more
                .extend(p.value.split(',').filter_map(|v| when(p, v, home))),
            "RECURRENCE-ID" => self.replaces = when(p, p.value, home).map(|w| w.utc()),
            "STATUS" => self.cancelled = p.value.trim().eq_ignore_ascii_case("CANCELLED"),
            _ => {}
        }
    }

    fn lasts(&self, start: &When) -> Duration {
        let given = match (&self.end, self.lasts) {
            (Some(e), _) if start.all_day => e.local - start.local,
            (Some(e), _) => e.utc() - start.utc(),
            (None, Some(d)) => d,
            (None, None) if start.all_day => Duration::days(1),
            (None, None) => Duration::zero(),
        };
        given.clamp(Duration::zero(), Duration::days(366))
    }
}

/// Lines continued on the next one are joined again.
fn unfold(src: &str) -> String {
    src.replace("\r\n", "\n")
        .replace("\n ", "")
        .replace("\n\t", "")
}

/// The appointments of `src` that touch `[from, to)`, in order. `home`: the zone of dates that name none.
pub fn agenda(
    src: &str,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    home: Tz,
) -> Result<Agenda, String> {
    let src = unfold(src);
    if !src
        .trim_start_matches('\u{feff}')
        .trim_start()
        .starts_with("BEGIN:VCALENDAR")
    {
        return Err("this address does not return a calendar (iCalendar)".into());
    }
    let mut raws: Vec<Raw> = Vec::new();
    let mut truncated = false;
    // Blocks open inside the current VEVENT (an alarm has a DURATION of its own).
    let mut cur: Option<(Raw, usize)> = None;
    for line in src.lines() {
        let Some(p) = prop(line) else { continue };
        let block = p.value.trim().to_ascii_uppercase();
        match (p.name.as_str(), &mut cur) {
            ("BEGIN", Some((_, inner))) => *inner += 1,
            ("BEGIN", None) if block == "VEVENT" => cur = Some((Raw::default(), 0)),
            ("END", Some((_, inner))) if *inner > 0 => *inner -= 1,
            ("END", Some(_)) => {
                if raws.len() >= MAX_EVENTS {
                    truncated = true;
                    break;
                }
                raws.extend(cur.take().map(|(r, _)| r));
            }
            (_, Some((raw, 0))) => raw.read(&p, home),
            _ => {}
        }
    }
    let mut replaced: HashMap<String, HashSet<DateTime<Utc>>> = HashMap::new();
    for r in &raws {
        if let Some(at) = r.replaces {
            replaced.entry(r.uid.clone()).or_default().insert(at);
        }
    }
    let left = Rc::new(Cell::new(MAX_TRIED));
    let mut out = Agenda {
        truncated,
        ..Agenda::default()
    };
    for r in raws.iter().filter(|r| !r.cancelled) {
        let Some(start) = r.start else { continue };
        let lasts = r.lasts(&start);
        let rule = match (&r.rule, r.replaces) {
            (Some(v), None) => match rule(v, &start, &left) {
                Some(rule) => Some(rule),
                None => {
                    out.unread += 1;
                    None
                }
            },
            _ => None,
        };
        let mut starts = vec![start.local];
        if let Some(rule) = &rule {
            let lo = (from - lasts).with_timezone(&start.tz).date_naive() - Duration::days(1);
            let hi = to.with_timezone(&start.tz).date_naive() + Duration::days(1);
            starts = rule
                .days(start.local.date(), lo, hi)
                .into_iter()
                .map(|d| d.and_time(start.local.time()))
                .filter(|l| rule.until.is_none_or(|u| instant(*l, start.tz) <= u))
                .collect();
        }
        let gone = replaced.get(&r.uid).filter(|_| r.replaces.is_none());
        let more = r.more.iter().map(|w| (w.local, w.tz));
        for (local, tz) in starts.into_iter().map(|l| (l, start.tz)).chain(more) {
            let at = instant(local, tz);
            // A whole day ends at midnight there, not 24 hours later.
            let end = if start.all_day {
                instant(local + lasts, tz)
            } else {
                at + lasts
            };
            let touches = at < to && (end > from || (end == at && at >= from));
            let off = r.skip.contains(&at) || gone.is_some_and(|g| g.contains(&at));
            if touches && !off {
                out.events.push(Event {
                    start: at,
                    end,
                    all_day: start.all_day,
                    title: r.title.clone(),
                    place: r.place.clone(),
                });
            }
        }
    }
    out.events
        .sort_by(|a, b| (a.start, &a.title).cmp(&(b.start, &b.title)));
    out.events.dedup();
    out.truncated |= left.get() == 0;
    if out.events.len() > MAX_SHOWN {
        out.events.truncate(MAX_SHOWN);
        out.truncated = true;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PARIS: Tz = chrono_tz::Europe::Paris;

    fn at(s: &str) -> DateTime<Utc> {
        let l = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap();
        instant(l, PARIS)
    }

    fn read(body: &str, from: &str, to: &str) -> Agenda {
        let src = format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{body}END:VCALENDAR\r\n");
        agenda(&src, at(from), at(to), PARIS).unwrap()
    }

    /// The local start of each occurrence of a rule, in a window.
    fn starts(start: &str, rule: &str, from: &str, to: &str) -> Vec<String> {
        let body = format!(
            "BEGIN:VEVENT\r\nUID:1\r\nDTSTART;TZID=Europe/Paris:{start}\r\nDURATION:PT1H\r\nRRULE:{rule}\r\nSUMMARY:x\r\nEND:VEVENT\r\n"
        );
        let a = read(&body, from, to);
        assert_eq!(a.unread, 0, "{rule}");
        let local = |e: &Event| {
            e.start
                .with_timezone(&PARIS)
                .format("%m-%d %H:%M")
                .to_string()
        };
        a.events.iter().map(local).collect()
    }

    #[test]
    fn a_day_shows_its_appointments_with_their_zone() {
        let body = "BEGIN:VTIMEZONE\r\nTZID:Romance Standard Time\r\nBEGIN:STANDARD\r\nDTSTART:16010101T030000\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n\
            BEGIN:VEVENT\r\nUID:a\r\nDTSTART;TZID=\"Romance Standard Time\":20261228T093000\r\nDTEND;TZID=\"Romance Standard Time\":20261228T101500\r\nSUMMARY:Point \\, équipe\r\nLOCATION:Salle\r\n  bleue\r\nBEGIN:VALARM\r\nDURATION:PT5M\r\nSUMMARY:Rappel\r\nEND:VALARM\r\nEND:VEVENT\r\n\
            BEGIN:VEVENT\r\nUID:b\r\nDTSTART:20261228T130000Z\r\nDURATION:PT1H30M\r\nSUMMARY:Appel\r\nEND:VEVENT\r\n\
            BEGIN:VEVENT\r\nUID:c\r\nDTSTART;VALUE=DATE:20261227\r\nDTEND;VALUE=DATE:20261230\r\nSUMMARY:Congés\r\nEND:VEVENT\r\n\
            BEGIN:VEVENT\r\nUID:d\r\nDTSTART:20261228T150000Z\r\nSTATUS:CANCELLED\r\nSUMMARY:Annulé\r\nEND:VEVENT\r\n\
            BEGIN:VEVENT\r\nUID:e\r\nDTSTART:20261229T080000Z\r\nSUMMARY:Demain\r\nEND:VEVENT\r\n";
        let a = read(body, "2026-12-28 00:00", "2026-12-29 00:00");
        let got: Vec<_> = a
            .events
            .iter()
            .map(|e| (e.title.as_str(), e.all_day))
            .collect();
        assert_eq!(
            got,
            [
                ("Congés", true),
                ("Point , équipe", false),
                ("Appel", false)
            ]
        );
        assert_eq!(a.events[1].start, at("2026-12-28 09:30"));
        assert_eq!(a.events[1].end, at("2026-12-28 10:15"));
        assert_eq!(a.events[1].place, "Salle bleue");
        assert_eq!(a.events[2].end, at("2026-12-28 15:30"));
        assert_eq!(a.events[0].end, at("2026-12-30 00:00"));
    }

    #[test]
    fn repetitions_fall_on_the_days_their_rule_names() {
        let dec = ("2026-12-01 00:00", "2027-01-01 00:00");
        let of = |start: &str, rule: &str| starts(start, rule, dec.0, dec.1);
        assert_eq!(
            of("20260105T090000", "FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE").len(),
            // Weeks of Nov 23 (none left), Dec 7 and Dec 21.
            4
        );
        assert_eq!(
            of("20260105T090000", "FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE"),
            ["12-07 09:00", "12-09 09:00", "12-21 09:00", "12-23 09:00"]
        );
        assert_eq!(
            of("20250114T140000", "FREQ=MONTHLY;BYDAY=2TU"),
            ["12-08 14:00"]
        );
        assert_eq!(
            of("20250131T140000", "FREQ=MONTHLY;BYDAY=-1FR"),
            ["12-25 14:00"]
        );
        assert_eq!(
            of("20250131T140000", "FREQ=MONTHLY;BYMONTHDAY=-1"),
            ["12-31 14:00"]
        );
        assert_eq!(
            of(
                "20250131T180000",
                "FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1"
            ),
            ["12-31 18:00"]
        );
        assert_eq!(of("19901225T120000", "FREQ=YEARLY"), ["12-25 12:00"]);
        assert_eq!(of("20260630T120000", "FREQ=YEARLY;INTERVAL=2"), [""; 0]);
        // Ten times, the last on Dec 3; until Dec 2 at 9:00 in Paris, included.
        assert_eq!(of("20261124T090000", "FREQ=DAILY;COUNT=10").len(), 3);
        assert_eq!(
            of("20261124T090000", "FREQ=DAILY;UNTIL=20261202T080000Z").len(),
            2
        );
        assert_eq!(of("20261124T090000", "FREQ=DAILY;UNTIL=20261202").len(), 2);
        // Nine o'clock stays nine o'clock on both sides of summer time.
        assert_eq!(
            starts(
                "20260101T090000",
                "FREQ=DAILY",
                "2026-03-28 00:00",
                "2026-03-31 00:00"
            ),
            ["03-28 09:00", "03-29 09:00", "03-30 09:00"]
        );
    }

    #[test]
    fn an_occurrence_can_be_removed_or_moved() {
        let body = "BEGIN:VEVENT\r\nUID:s\r\nDTSTART;TZID=Europe/Paris:20261207T090000\r\nDURATION:PT30M\r\nRRULE:FREQ=DAILY;COUNT=4\r\nEXDATE;TZID=Europe/Paris:20261208T090000\r\nSUMMARY:Point\r\nEND:VEVENT\r\n\
            BEGIN:VEVENT\r\nUID:s\r\nRECURRENCE-ID;TZID=Europe/Paris:20261209T090000\r\nDTSTART;TZID=Europe/Paris:20261209T160000\r\nDURATION:PT30M\r\nSUMMARY:Point déplacé\r\nEND:VEVENT\r\n";
        let a = read(body, "2026-12-07 00:00", "2026-12-20 00:00");
        let got: Vec<_> = a
            .events
            .iter()
            .map(|e| (e.start, e.title.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                (at("2026-12-07 09:00"), "Point"),
                (at("2026-12-09 16:00"), "Point déplacé"),
                (at("2026-12-10 09:00"), "Point"),
            ]
        );
    }

    #[test]
    fn a_strange_feed_is_refused_or_read_without_guessing() {
        let (a, b) = (at("2026-12-01 00:00"), at("2027-01-01 00:00"));
        assert!(agenda("<html>login</html>", a, b, PARIS).is_err());
        let odd = "BEGIN:VEVENT\r\nUID:1\r\nDTSTART:20261203T080000Z\r\nRRULE:FREQ=HOURLY\r\nSUMMARY:x\r\nEND:VEVENT\r\n\
            BEGIN:VEVENT\r\nDTSTART:pas une date\r\nEND:VEVENT\r\n\
            BEGIN:VEVENT\r\nDTSTART;VALUE=DATE:é\r\nDURATION:P99999999999D\r\nRRULE:BYDAY=é\r\nEND:VEVENT\r\n\
            BEGIN:VEVENT\r\nDTSTART:99991231T235959Z\r\nRRULE:FREQ=DAILY\r\nEND:VEVENT\r\n";
        let got = read(odd, "2026-12-01 00:00", "2027-01-01 00:00");
        assert_eq!((got.events.len(), got.unread), (1, 1));
    }

    #[test]
    fn an_endless_feed_is_cut_short() {
        let one = "BEGIN:VEVENT\r\nUID:1\r\nDTSTART:19700101T080000Z\r\nRRULE:FREQ=DAILY;COUNT=99999\r\nSUMMARY:x\r\nEND:VEVENT\r\n";
        let a = read(&one.repeat(20_000), "2026-12-01 00:00", "2026-12-02 00:00");
        assert_eq!(
            a.events.len(),
            1,
            "the same appointment written twice shows once"
        );
        assert!(a.truncated, "it says that it stopped");
    }
}
