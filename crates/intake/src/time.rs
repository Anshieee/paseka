//! UTC seconds and their civil form, without a time crate.

use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds since 1970, UTC.
pub fn now_s() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// `YYYY-MM-DD HH:MM:SS` of `s` seconds since 1970, UTC.
#[allow(
    clippy::many_single_char_names,
    reason = "the names of the published algorithm"
)]
pub fn stamp(s: i64) -> String {
    let days = s.div_euclid(86_400);
    let rest = s.rem_euclid(86_400);
    // Civil date of a day count (H. Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn now_is_the_second_of_the_system_clock() {
        let clock = || {
            let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
            i64::try_from(since.as_secs()).unwrap()
        };
        let before = clock();
        let now = super::now_s();
        let after = clock();
        assert!((before..=after).contains(&now), "{before} {now} {after}");
    }

    #[test]
    fn stamps_are_right_on_both_sides_of_a_year_a_leap_day_and_a_century() {
        for (second, stamp) in [
            (-1, "1969-12-31 23:59:59"),
            (59, "1970-01-01 00:00:59"),
            (60, "1970-01-01 00:01:00"),
            (3_599, "1970-01-01 00:59:59"),
            (3_600, "1970-01-01 01:00:00"),
            (920_246_399, "1999-02-28 23:59:59"),
            (920_246_400, "1999-03-01 00:00:00"),
            (951_782_399, "2000-02-28 23:59:59"),
            (951_782_400, "2000-02-29 00:00:00"),
            (951_868_800, "2000-03-01 00:00:00"),
            (978_307_199, "2000-12-31 23:59:59"),
            (978_307_200, "2001-01-01 00:00:00"),
            (4_107_542_399, "2100-02-28 23:59:59"),
            (4_107_542_400, "2100-03-01 00:00:00"),
        ] {
            assert_eq!(super::stamp(second), stamp, "{second}");
        }
    }

    #[test]
    fn stamps_are_utc_civil_times() {
        assert_eq!(super::stamp(0), "1970-01-01 00:00:00");
        assert_eq!(super::stamp(1_796_040_000), "2026-11-30 12:00:00");
    }
}
