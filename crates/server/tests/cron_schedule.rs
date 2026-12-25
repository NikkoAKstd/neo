//! Cron schedule math: parsing the upstream syntaxes, next due time, DST,
//! catch-up.

use chrono::{DateTime, Duration, TimeZone, Utc};
use neo_server::cron::schedule::{catch_up, next_due, CatchUp, Schedule, ScheduleError};

fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap()
}

const UPSTREAM_ERROR: &str = "Invalid schedule 'n'importe quoi'. Use:\n  \
- Interval: '30m', 'every 30m', 'every 2h' (recurring)\n  \
- One-shot delay: 'in 30m', 'in 2h' (fires once)\n  \
- Weekly/daily: 'every monday 9am', 'weekdays at 9am' (recurring)\n  \
- Cron: '0 9 * * *' (cron expression)\n  \
- Timestamp: '2026-02-03T14:00:00' (one-shot at time)";

#[test]
fn daily_at_seven_in_paris() {
    // Winter (UTC+1) then summer (UTC+2).
    let due = next_due("0 7 * * *", "Europe/Paris", utc(2026, 1, 10, 12, 0)).unwrap();
    assert_eq!(due, utc(2026, 1, 11, 6, 0));
    let due = next_due("0 7 * * *", "Europe/Paris", utc(2026, 7, 10, 12, 0)).unwrap();
    assert_eq!(due, utc(2026, 7, 11, 5, 0));
    // Strictly after: asking at the due instant gives the next day.
    let due = next_due("0 7 * * *", "Europe/Paris", utc(2026, 1, 11, 6, 0)).unwrap();
    assert_eq!(due, utc(2026, 1, 12, 6, 0));
}

#[test]
fn spring_forward_gap_runs_once_shifted_to_the_first_valid_minute() {
    // 2026-03-29: Paris jumps 02:00 -> 03:00, so 02:30 does not exist. Rule
    // (croner, Vixie-cron): a fixed-time job runs once, at the first valid
    // minute after the gap, that same day (03:00 CEST = 01:00 UTC).
    let before = next_due("30 2 * * *", "Europe/Paris", utc(2026, 3, 28, 0, 0)).unwrap();
    assert_eq!(before, utc(2026, 3, 28, 1, 30), "28th: 02:30 CET");
    let gap = next_due("30 2 * * *", "Europe/Paris", before).unwrap();
    assert_eq!(gap, utc(2026, 3, 29, 1, 0));
    let after = next_due("30 2 * * *", "Europe/Paris", gap).unwrap();
    assert_eq!(
        after,
        utc(2026, 3, 30, 0, 30),
        "30th: 02:30 CEST, no repeat"
    );
}

#[test]
fn fall_back_overlap_runs_exactly_once() {
    // 2026-10-25: Paris 03:00 CEST -> 02:00 CET, 02:30 happens twice. The
    // job runs at the first one only (00:30 UTC).
    let first = next_due("30 2 * * *", "Europe/Paris", utc(2026, 10, 24, 12, 0)).unwrap();
    assert_eq!(first, utc(2026, 10, 25, 0, 30));
    let next = next_due("30 2 * * *", "Europe/Paris", first).unwrap();
    assert_eq!(
        next,
        utc(2026, 10, 26, 1, 30),
        "26th: 02:30 CET, not 01:30Z on the 25th"
    );
}

#[test]
fn unknown_timezone_and_invalid_expression_are_errors() {
    let now = utc(2026, 1, 1, 0, 0);
    let e = next_due("0 7 * * *", "Mars/Olympus", now).unwrap_err();
    assert!(matches!(e, ScheduleError::UnknownTimezone(ref z) if z == "Mars/Olympus"));
    assert!(e.to_string().contains("Mars/Olympus"));
    let e = next_due("n'importe quoi", "UTC", now).unwrap_err();
    assert!(matches!(e, ScheduleError::Invalid(_)));
    assert_eq!(e.to_string(), UPSTREAM_ERROR, "verbatim upstream text");
    for bad in [
        "99 * * * *",
        "* * * *",
        "* * * * * *",
        "",
        "every 0m",
        "in 0m",
        "every blue",
    ] {
        assert!(
            matches!(next_due(bad, "UTC", now), Err(ScheduleError::Invalid(_))),
            "{bad:?}"
        );
    }
}

#[test]
fn intervals_are_relative_to_the_reference_instant() {
    let now = utc(2026, 1, 1, 10, 0);
    assert_eq!(
        next_due("30m", "UTC", now).unwrap(),
        utc(2026, 1, 1, 10, 30)
    );
    assert_eq!(
        next_due("every 30m", "UTC", now).unwrap(),
        utc(2026, 1, 1, 10, 30)
    );
    assert_eq!(
        next_due("every 2h", "UTC", now).unwrap(),
        utc(2026, 1, 1, 12, 0)
    );
    assert_eq!(
        next_due("Every 1d", "UTC", now).unwrap(),
        utc(2026, 1, 2, 10, 0)
    );
    assert_eq!(
        next_due("every 90 minutes", "UTC", now).unwrap(),
        utc(2026, 1, 1, 11, 30)
    );
}

#[test]
fn schedule_objects_match_the_recorded_shapes() {
    let now = utc(2026, 1, 1, 10, 0);
    let s = Schedule::parse("every 1h", "UTC", now).unwrap();
    assert_eq!(
        s.to_json(),
        serde_json::json!({"kind":"interval","minutes":60,"display":"every 60m"})
    );
    assert_eq!(s.normalized(), "every 60m");
    let s = Schedule::parse("*/15 * * * *", "UTC", now).unwrap();
    assert_eq!(
        s.to_json(),
        serde_json::json!({"kind":"cron","expr":"*/15 * * * *","display":"*/15 * * * *"})
    );
    // One-shot delay and timestamp become a `once` with an absolute run_at.
    let s = Schedule::parse("in 30m", "UTC", now).unwrap();
    assert_eq!(s.to_json()["kind"], "once");
    assert_eq!(s.to_json()["run_at"], "2026-01-01T10:30:00+00:00");
    assert_eq!(
        next_due(&s.normalized(), "UTC", now).unwrap(),
        utc(2026, 1, 1, 10, 30)
    );
    let s = Schedule::parse("2026-02-03T14:00:00", "Europe/Paris", now).unwrap();
    assert_eq!(
        next_due(&s.normalized(), "UTC", now).unwrap(),
        utc(2026, 2, 3, 13, 0)
    );
    // Once the instant is past there is no next run.
    assert!(matches!(
        next_due(&s.normalized(), "UTC", utc(2026, 3, 1, 0, 0)),
        Err(ScheduleError::NoNextRun)
    ));
}

#[test]
fn weekly_and_daily_phrases_become_cron_expressions() {
    let now = utc(2026, 1, 1, 0, 0); // a Thursday
    let s = Schedule::parse("every monday 9am", "UTC", now).unwrap();
    assert_eq!(s.normalized(), "0 9 * * 1");
    assert_eq!(
        next_due("every monday 9am", "UTC", now).unwrap(),
        utc(2026, 1, 5, 9, 0)
    );
    assert_eq!(
        Schedule::parse("weekdays at 9am", "UTC", now)
            .unwrap()
            .normalized(),
        "0 9 * * 1-5"
    );
    assert_eq!(
        Schedule::parse("daily at 9:30pm", "UTC", now)
            .unwrap()
            .normalized(),
        "30 21 * * *"
    );
    assert_eq!(
        Schedule::parse("every sunday at 14:05", "UTC", now)
            .unwrap()
            .normalized(),
        "5 14 * * 0"
    );
}

#[test]
fn catch_up_runs_a_short_delay_and_skips_a_long_one() {
    let due = utc(2026, 1, 1, 7, 0);
    assert_eq!(catch_up(due, due + Duration::minutes(59)), CatchUp::RunNow);
    assert_eq!(catch_up(due, due), CatchUp::RunNow);
    assert_eq!(catch_up(due, due - Duration::minutes(5)), CatchUp::RunNow);
    assert_eq!(catch_up(due, due + Duration::minutes(60)), CatchUp::Skip);
    assert_eq!(catch_up(due, due + Duration::minutes(61)), CatchUp::Skip);
}
