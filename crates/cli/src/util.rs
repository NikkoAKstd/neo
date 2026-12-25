//! Petits utilitaires d'affichage.

/// Coupe `s` à `max` caractères (sur une frontière de caractère), avec `…` si coupé.
pub fn truncate(s: &str, max: usize) -> String {
    let mut it = s.chars();
    let head: String = it.by_ref().take(max).collect();
    if it.next().is_some() {
        format!("{}…", head.trim_end())
    } else {
        head
    }
}

/// Espaces repliés en un seul, sur une ligne.
pub fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `YYYY-MM-DD HH:MM` d'un horodatage Unix en millisecondes, à l'heure de cette machine.
pub fn fmt_ms(ms: i64) -> String {
    use chrono::{Local, Offset, TimeZone};
    let offset = Local
        .timestamp_millis_opt(ms)
        .single()
        .map_or(0, |t| t.offset().fix().local_minus_utc());
    fmt_ms_utc(ms.saturating_add(i64::from(offset) * 1000))
}

/// Le même en UTC (noms de fichiers).
pub fn fmt_ms_utc(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Jour civil depuis l'époque (algorithme de H. Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}",
        rem / 3600,
        rem % 3600 / 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_cuts_on_a_char_boundary() {
        assert_eq!(truncate("héllo wörld", 5), "héllo…");
        assert_eq!(truncate("abc", 5), "abc");
        assert_eq!(truncate("abc", 3), "abc");
    }

    #[test]
    fn dates_are_civil_utc() {
        assert_eq!(fmt_ms_utc(0), "1970-01-01 00:00");
        assert_eq!(fmt_ms_utc(1_700_000_000_000), "2023-11-14 22:13");
        assert_eq!(fmt_ms_utc(951_782_400_000), "2000-02-29 00:00");
    }

    #[test]
    fn one_line_folds_whitespace() {
        assert_eq!(one_line("a \n b\t c"), "a b c");
    }
}
