//! The dated facts of a range of days (C7 `dated`, ADR-0190): what the owner's calendar shows as
//! important days. A fact of an `event` entity falls on the day of its `valid_from` when that is
//! a date its source gave ahead of the day: 00:00 UTC of the day (the night writes a given
//! `YYYY-MM-DD` so, and a fact without a date starts at the moment it was observed) after the
//! moment the source was observed, so a meeting, a deadline or a party announced before its day
//! counts and the record of what happened that day does not. A person's `birthday` given as a
//! date (before the moment it was observed: a birthday without a date starts then) falls on each
//! of its anniversaries, 29 February on 28 February of a common year. Only
//! current facts count: never a secret, superseded, expired or merged-away one, nor one waiting
//! for the night's judge.

use rusqlite::params;

use crate::model::UnixTime;
use crate::store::{JUDGED, Store, StoreError};
use crate::wire::c7;

/// The most days of one request.
pub const MAX_DAYS: i64 = 62;
/// The most items of one answer.
pub const MAX_ITEMS: usize = 500;
/// The most characters of an item's `text`, so that a full answer stays well within a client's
/// body limit.
pub const MAX_TEXT: usize = 240;

const DAY: i64 = 86_400;

/// The day count since 1970-01-01 of `YYYY-MM-DD`, or none when `text` is no such date.
pub fn parse_day(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let num = |s: &str| -> Option<i64> {
        s.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| s.parse().ok())
            .flatten()
    };
    let (y, m, d) = (num(&text[..4])?, num(&text[5..7])?, num(&text[8..])?);
    if !(1..=12).contains(&m) || d < 1 || d > month_len(y, m) {
        return None;
    }
    Some(days_from_civil(y, m, d))
}

/// `YYYY-MM-DD` of a day count since 1970-01-01.
pub fn format_day(days: i64) -> String {
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

fn leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn month_len(y: i64, m: i64) -> i64 {
    match m {
        2 if leap(y) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 of the proleptic Gregorian date `y-m-d`.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The proleptic Gregorian date of a day count since 1970-01-01.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (
        if m <= 2 {
            yoe + era * 400 + 1
        } else {
            yoe + era * 400
        },
        m,
        d,
    )
}

/// One current fact as the queries read it: its id, entity, entity name, text and `valid_from`.
struct Row {
    fact: String,
    entity: String,
    name: String,
    text: String,
    valid_from: UnixTime,
}

/// The rows of the query `sql` with the parameters `bind`, in its order.
fn rows(store: &Store, sql: &str, bind: &[&dyn rusqlite::ToSql]) -> Result<Vec<Row>, StoreError> {
    let mut stmt = store.conn().prepare(sql)?;
    let rows = stmt.query_map(bind, |r| {
        Ok(Row {
            fact: r.get(0)?,
            entity: r.get(1)?,
            name: r.get(2)?,
            text: r.get(3)?,
            valid_from: r.get(4)?,
        })
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// What every listed fact is: current at `now` (?1), not secret, of an entity not merged away.
const CURRENT: &str = "f.superseded_at IS NULL AND f.sensitivity <> 'secret'
    AND (f.expires_at IS NULL OR f.expires_at > ?1) AND f.recorded_at <= ?1
    AND e.merged_into IS NULL AND f.valid_from % 86400 = 0";

/// The dated facts of the days `first` to `last` (day counts since 1970-01-01, a range the
/// caller checked) at `now`: by day, birthdays before events, then by name; each entity's event
/// once a day, by its earliest fact; at most [`MAX_ITEMS`], the earliest kept.
///
/// # Errors
///
/// SQLite errors.
pub fn dated(
    store: &Store,
    first: i64,
    last: i64,
    now: UnixTime,
) -> Result<c7::DatedResponse, StoreError> {
    let mut items: Vec<(i64, u8, c7::DatedItem)> = Vec::new();
    let events = rows(
        store,
        &format!(
            "SELECT f.id, f.entity, e.name, f.text, f.valid_from FROM facts f
             JOIN entities e ON e.id = f.entity
             WHERE e.kind = 'event' AND {CURRENT} AND {JUDGED} AND f.valid_from >= ?2 AND f.valid_from < ?3
               AND f.valid_from > f.observed_at
             ORDER BY f.valid_from, f.seq"
        ),
        params![now, first * DAY, (last + 1) * DAY],
    )?;
    let mut seen = std::collections::HashSet::new();
    for row in events {
        let day = row.valid_from.div_euclid(DAY);
        if !seen.insert((day, row.entity.clone())) {
            continue;
        }
        items.push((day, 1, item(day, c7::DatedKind::Event, &row, None)));
    }
    let birthdays = rows(
        store,
        &format!(
            "SELECT f.id, f.entity, e.name, f.text, f.valid_from FROM facts f
             JOIN entities e ON e.id = f.entity
             WHERE e.kind = 'person' AND f.attribute = 'birthday' AND {CURRENT} AND {JUDGED}
               AND f.valid_from < f.observed_at
             ORDER BY f.seq"
        ),
        params![now],
    )?;
    let mut people = std::collections::HashSet::new();
    for row in birthdays {
        if !people.insert(row.entity.clone()) {
            continue;
        }
        let (year, month, day_of_month) = civil_from_days(row.valid_from.div_euclid(DAY));
        let anniversaries: Vec<i64> = (first..=last)
            .filter(|&day| {
                let (y, m, d) = civil_from_days(day);
                y >= year
                    && m == month
                    && (d == day_of_month
                        || (month == 2 && day_of_month == 29 && d == 28 && !leap(y)))
            })
            .collect();
        for day in anniversaries {
            items.push((day, 0, item(day, c7::DatedKind::Birthday, &row, Some(year))));
        }
    }
    items.sort_by(|a, b| {
        (a.0, a.1)
            .cmp(&(b.0, b.1))
            .then_with(|| a.2.name.cmp(&b.2.name))
            .then_with(|| a.2.fact.cmp(&b.2.fact))
    });
    let truncated = items.len() > MAX_ITEMS;
    items.truncate(MAX_ITEMS);
    Ok(c7::DatedResponse {
        items: items.into_iter().map(|(_, _, it)| it).collect(),
        truncated: truncated.then_some(true),
    })
}

fn item(day: i64, kind: c7::DatedKind, row: &Row, year: Option<i64>) -> c7::DatedItem {
    c7::DatedItem {
        day: format_day(day),
        kind,
        entity: row.entity.clone(),
        name: row.name.clone(),
        fact: row.fact.clone(),
        text: clip(&row.text),
        year,
    }
}

/// `text` cut to [`MAX_TEXT`] characters, its end an ellipsis when cut.
pub(crate) fn clip(text: &str) -> String {
    if text.chars().count() <= MAX_TEXT {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(MAX_TEXT - 1).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_round_trip() {
        for text in [
            "1970-01-01",
            "1931-05-14",
            "2000-02-29",
            "2026-12-17",
            "2027-01-01",
        ] {
            let days = parse_day(text).expect(text);
            assert_eq!(format_day(days), text);
        }
        assert_eq!(parse_day("1970-01-02"), Some(1));
        assert_eq!(parse_day("1969-12-31"), Some(-1));
        for bad in [
            "2026-02-29",
            "2026-13-01",
            "2026-1-01",
            "17.12.2026",
            "2026-12-1x",
            "",
        ] {
            assert_eq!(parse_day(bad), None, "{bad}");
        }
    }
}
