//! UTC dates and times as a tool's arguments and results give them.

use paseka_civil::{civil_from_days, days_from_civil, month_len};

/// `unix` as an RFC 3339 date-time in UTC, `YYYY-MM-DDTHH:MM:SSZ`; a negative time is before
/// 1970.
#[must_use]
pub fn rfc3339(unix: i64) -> String {
    let (days, seconds) = (unix.div_euclid(86_400), unix.rem_euclid(86_400));
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        seconds / 3_600,
        seconds % 3_600 / 60,
        seconds % 60
    )
}

/// [`rfc3339`] of the second `at` falls in; `NaN` is 1970-01-01.
#[must_use]
#[allow(
    clippy::cast_possible_truncation,
    reason = "the cast saturates far outside any date a fact holds"
)]
pub fn rfc3339_f64(at: f64) -> String {
    rfc3339(at.floor() as i64)
}

/// Unix seconds of `text`, an RFC 3339 date-time or a `YYYY-MM-DD` date in UTC; a date stands
/// for its first second, or its last one with `end_of_day`. `None` for anything else.
pub fn parse_utc(text: &str, end_of_day: bool) -> Option<i64> {
    let b = text.as_bytes();
    let num = |from: usize, len: usize| -> Option<i64> {
        let digits = b.get(from..from + len)?;
        digits.iter().try_fold(0i64, |acc, &d| {
            d.is_ascii_digit().then(|| acc * 10 + i64::from(d - b'0'))
        })
    };
    if b.get(4) != Some(&b'-') || b.get(7) != Some(&b'-') {
        return None;
    }
    let (y, m, d) = (num(0, 4)?, num(5, 2)?, num(8, 2)?);
    if !(1..=12).contains(&m) || !(1..=month_len(y, m)).contains(&d) {
        return None;
    }
    let day = days_from_civil(y, m, d) * 86_400;
    if b.len() == 10 {
        return Some(if end_of_day { day + 86_399 } else { day });
    }
    if !matches!(b[10], b'T' | b't' | b' ') || b.get(13) != Some(&b':') || b.get(16) != Some(&b':')
    {
        return None;
    }
    let (hh, mm, ss) = (num(11, 2)?, num(14, 2)?, num(17, 2)?);
    if hh > 23 || mm > 59 || ss > 60 {
        return None;
    }
    let mut at = 19;
    if b.get(at) == Some(&b'.') {
        at += 1;
        let digits = b[at..].iter().take_while(|c| c.is_ascii_digit()).count();
        if digits == 0 {
            return None;
        }
        at += digits;
    }
    let offset = match b.get(at..)? {
        [b'Z' | b'z'] => 0,
        [sign @ (b'+' | b'-'), _, _, b':', _, _] => {
            let (oh, om) = (num(at + 1, 2)?, num(at + 4, 2)?);
            if oh > 23 || om > 59 {
                return None;
            }
            let offset = oh * 3_600 + om * 60;
            if *sign == b'-' { -offset } else { offset }
        }
        _ => return None,
    };
    Some(day + hh * 3_600 + mm * 60 + ss - offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_before_the_epoch_formats_back_to_its_day() {
        let birth = parse_utc("1931-05-14", false).unwrap();
        assert_eq!(birth, -1_219_276_800);
        assert_eq!(rfc3339(birth), "1931-05-14T00:00:00Z");
        let end = parse_utc("1931-05-14", true).unwrap();
        assert_eq!(rfc3339(end), "1931-05-14T23:59:59Z");
        assert_eq!(rfc3339_f64(-0.5), "1969-12-31T23:59:59Z");
        assert_eq!(rfc3339_f64(1_714_521_600.0), "2024-05-01T00:00:00Z");
    }
}
