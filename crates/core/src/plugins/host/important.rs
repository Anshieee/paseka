//! The calendar's important days (ADR-0190): beside the plugins' entries, the host's `days`
//! answers the entry `garden` itself, from the garden's C7 `dated`, with one layer `important`:
//! on each day of the range the birthdays and the dated events the garden holds, as the cell's
//! lines, and `no_data` on a day without any. It is no plugin's, so it has no tab (`core`).
//! The answer is read as plain JSON, taking only `day`, `kind` and `name` of each item, which
//! keeps the host's binary within its budget (ADR-0001).

use std::path::Path;
use std::time::Duration;

use paseka_contracts::generated::c12::{DayCell, DayLayer, DayState, Days, RefusalCode};
use paseka_contracts::plugin_client::DaysEntry;
use serde_json::Value;

use super::{date_of_days, refusal};
use crate::c6;
use crate::plugins::layer::date_days;

/// The entry's name in the `days` answer.
pub const ENTRY: &str = "garden";
/// The layer's id, the one the dashboard draws as the important days.
pub const LAYER: &str = "important";
/// The connect to the garden's socket, and the whole call.
const TIMEOUTS: (Duration, Duration) = (Duration::from_secs(2), Duration::from_secs(5));
/// The bounds of C12 `DayCell` a cell keeps to: its lines, the length of one, and of its text.
const MAX_LINES: usize = 3;
const MAX_LINE: usize = 120;
const MAX_TEXT: usize = 32;
/// The layer's label and the entry's title in Russian, one per line.
const RU: &str = include_str!("important.ru.txt");

/// The layer's label and the entry's title in `lang`.
fn words(lang: &str) -> (&'static str, &'static str) {
    let mut ru = RU.lines();
    match (lang, ru.next(), ru.next()) {
        ("ru", Some(label), Some(title)) => (label, title),
        _ => ("Important days", "Garden"),
    }
}

/// The entry `garden` of the days `from` to `to` (a range the host checked) in `lang`: the
/// layer `important` of the garden at `socket`, or the refusal its call met.
pub fn entry(socket: &Path, from: &str, to: &str, lang: &str) -> DaysEntry {
    let (label, title) = words(lang);
    let (days, refused) = match dated(socket, from, to) {
        Ok(answer) => (Some(layer(&answer, from, to, label)), None),
        Err(e) => {
            eprintln!("paseka-plugins: important days {from} to {to}: {e}");
            (
                None,
                Some(refusal(
                    RefusalCode::Unavailable,
                    format!("the garden's dated facts: {e}"),
                )),
            )
        }
    };
    DaysEntry {
        plugin: ENTRY.to_owned(),
        title: title.to_owned(),
        days,
        refusal: refused,
        core: true,
    }
}

/// The entry `garden` refused with `message`, for a run that never asked the garden.
pub fn failed(lang: &str, message: &str) -> DaysEntry {
    DaysEntry {
        plugin: ENTRY.to_owned(),
        title: words(lang).1.to_owned(),
        days: None,
        refusal: Some(refusal(RefusalCode::Internal, message)),
        core: true,
    }
}

/// The text of `value`'s field `key`, empty without one.
fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// The garden's C7 `dated` of `from` to `to`, its answer as JSON.
fn dated(socket: &Path, from: &str, to: &str) -> Result<Value, String> {
    let body = format!(r#"{{"from":"{from}","to":"{to}"}}"#);
    let (status, value) = c6::exchange(
        socket,
        "POST /v1/dated",
        Some(body.as_bytes()),
        TIMEOUTS,
        None,
    )
    .map_err(|e| match e {
        c6::Error::Io { error, .. } => format!("{}: {error}", socket.display()),
        other => other.to_string(),
    })?;
    if status != 200 {
        return Err(format!(
            "status {status}: {} {}",
            text(&value, "code"),
            text(&value, "message")
        ));
    }
    if value.get("truncated") == Some(&Value::Bool(true)) {
        eprintln!("paseka-plugins: important days {from} to {to}: the garden cut its answer");
    }
    Ok(value)
}

/// `text` cut to at most `max` characters, its end an ellipsis when cut.
pub(super) fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// A cell's text within C12's bound: its first line, then ` +<more>` for the `more` lines after it.
pub(super) fn cell_text(first: &str, more: usize) -> String {
    if more == 0 {
        return clip(first, MAX_TEXT);
    }
    let suffix = format!(" +{more}");
    clip(first, MAX_TEXT - suffix.chars().count()) + &suffix
}

/// The layer `important` labelled `label` of the C7 `DatedResponse` `answer`, one cell per day
/// of `from` to `to`; an item outside the range or without a day or name is left out.
pub fn layer(answer: &Value, from: &str, to: &str, label: &str) -> Days {
    let (first, last) = date_days(from).zip(date_days(to)).unwrap_or((0, -1));
    let count = usize::try_from(last - first + 1).unwrap_or(0);
    let mut by_day: Vec<Vec<String>> = vec![Vec::new(); count];
    let items = answer.get("items").and_then(Value::as_array);
    for item in items.into_iter().flatten() {
        let Some(slot) = date_days(text(item, "day"))
            .and_then(|d| usize::try_from(d - first).ok())
            .and_then(|i| by_day.get_mut(i))
        else {
            continue;
        };
        let name = text(item, "name").trim();
        if name.is_empty() {
            continue;
        }
        let line = if text(item, "kind") == "birthday" {
            clip(&format!("{name} 🎂"), MAX_LINE)
        } else {
            clip(name, MAX_LINE)
        };
        if !slot.contains(&line) {
            slot.push(line);
        }
    }
    let days = by_day
        .into_iter()
        .zip(first..)
        .map(|(mut lines, d)| {
            let day = date_of_days(d);
            if lines.is_empty() {
                return DayCell {
                    day,
                    state: DayState::NoData,
                    value: None,
                    text: None,
                    goal: None,
                    lines: None,
                };
            }
            let text = cell_text(&lines[0], lines.len() - 1);
            let value = f64::from(u32::try_from(lines.len()).unwrap_or(u32::MAX));
            lines.truncate(MAX_LINES);
            DayCell {
                day,
                state: DayState::Open,
                value: Some(value),
                text: Some(text),
                goal: None,
                lines: Some(lines),
            }
        })
        .collect();
    Days {
        from: from.to_owned(),
        to: to.to_owned(),
        layers: vec![DayLayer {
            id: LAYER.to_owned(),
            label: label.to_owned(),
            unit: String::new(),
            days,
            total: None,
        }],
    }
}

#[cfg(test)]
mod tests {
    use paseka_contracts::generated::c7::{DatedItem, DatedKind, DatedResponse};

    use super::*;

    /// `answer` as the garden's JSON.
    fn wire(answer: &DatedResponse) -> Value {
        serde_json::to_value(answer).unwrap()
    }
    use crate::plugins::host::days::check_days;

    fn item(day: &str, kind: DatedKind, name: &str) -> DatedItem {
        DatedItem {
            day: day.into(),
            kind,
            entity: format!("e-{name}"),
            name: name.into(),
            fact: format!("f-{name}"),
            text: format!("{name} on {day}."),
            year: None,
        }
    }

    #[test]
    fn each_day_holds_its_birthdays_and_events_within_c12s_bounds() {
        let long = "A very long name of a conference about examples that goes on and on and on, \
                    past every line the calendar draws, and further still";
        let answer = DatedResponse {
            items: vec![
                item("2026-12-14", DatedKind::Birthday, "Ada Example"),
                item("2026-12-16", DatedKind::Event, "Launch of the example app"),
                item("2026-12-16", DatedKind::Event, "Team dinner"),
                item("2026-12-16", DatedKind::Event, "Team dinner"),
                item("2026-12-16", DatedKind::Event, "Fourth thing"),
                item("2026-12-16", DatedKind::Event, long),
            ],
            truncated: None,
        };
        let days = layer(&wire(&answer), "2026-12-14", "2026-12-17", "Important days");
        check_days(&days, "2026-12-14", "2026-12-17").unwrap();
        let cells = &days.layers[0].days;
        assert_eq!(cells.len(), 4, "one cell a day");
        assert_eq!(cells[0].state, DayState::Open);
        assert_eq!(cells[0].text.as_deref(), Some("Ada Example 🎂"));
        assert_eq!(
            cells[0].lines.as_deref(),
            Some(&["Ada Example 🎂".to_owned()][..])
        );
        assert_eq!(cells[1].state, DayState::NoData);
        assert_eq!(cells[1].lines, None);
        assert_eq!(cells[2].value, Some(4.0), "the repeated dinner once");
        assert_eq!(
            cells[2].text.as_deref(),
            Some("Launch of the example app +3")
        );
        assert_eq!(
            cells[2].lines.as_deref().unwrap(),
            ["Launch of the example app", "Team dinner", "Fourth thing"]
        );
        assert_eq!(cells[3].day, "2026-12-17");
        assert_eq!(cells[3].state, DayState::NoData);
    }

    #[test]
    fn a_long_name_is_clipped_to_the_cells_bounds() {
        let name = "x".repeat(200);
        let answer = DatedResponse {
            items: vec![
                item("2026-12-14", DatedKind::Event, &name),
                item("2026-12-15", DatedKind::Event, &name),
                item("2026-12-15", DatedKind::Birthday, "Bo"),
            ],
            truncated: None,
        };
        let days = layer(&wire(&answer), "2026-12-14", "2026-12-15", "Important days");
        check_days(&days, "2026-12-14", "2026-12-15").unwrap();
        let cells = &days.layers[0].days;
        assert_eq!(cells[0].text.as_deref().unwrap().chars().count(), MAX_TEXT);
        assert_eq!(
            cells[0].lines.as_deref().unwrap()[0].chars().count(),
            MAX_LINE
        );
        let text = cells[1].text.as_deref().unwrap();
        assert!(text.ends_with("… +1"), "{text}");
        assert_eq!(text.chars().count(), MAX_TEXT);
    }

    #[test]
    fn the_words_follow_the_language() {
        assert_eq!(words("en"), ("Important days", "Garden"));
        let (label, title) = words("ru");
        assert!(!label.is_empty() && !title.is_empty());
        assert_ne!(label, "Important days");
    }

    #[test]
    fn an_item_outside_the_range_or_without_a_name_is_left_out() {
        let answer = DatedResponse {
            items: vec![
                item("2026-12-13", DatedKind::Event, "Before"),
                item("2026-12-14", DatedKind::Event, "  "),
                item("2026-12-16", DatedKind::Event, "After"),
            ],
            truncated: Some(true),
        };
        let days = layer(&wire(&answer), "2026-12-14", "2026-12-15", "Important days");
        let states: Vec<DayState> = days.layers[0].days.iter().map(|c| c.state).collect();
        assert_eq!(states, [DayState::NoData, DayState::NoData]);
    }
}
