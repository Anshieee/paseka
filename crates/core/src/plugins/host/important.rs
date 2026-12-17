//! The calendar's important days (ADR-0190): beside the plugins' entries, the host's `days`
//! answers the entry `garden` itself, from the garden's C7 `dated`, with one layer `important`:
//! on each day of the range the birthdays and the dated events the garden holds, as the cell's
//! lines, and `no_data` on a day without any. It is no plugin's, so it has no tab (`core`).

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use paseka_contracts::generated::c7::{DatedKind, DatedRequest, DatedResponse, Error as Refused};
use paseka_contracts::generated::c12::{DayCell, DayLayer, DayState, Days, RefusalCode};
use paseka_contracts::plugin_client::DaysEntry;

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
        Ok(answer) => {
            if answer.truncated == Some(true) {
                eprintln!(
                    "paseka-plugins: important days {from} to {to}: the garden cut its answer at {} items",
                    answer.items.len()
                );
            }
            (Some(layer(&answer, from, to, label)), None)
        }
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

/// The garden's C7 `dated` of `from` to `to`.
fn dated(socket: &Path, from: &str, to: &str) -> Result<DatedResponse, String> {
    let request = DatedRequest {
        from: from.to_owned(),
        to: to.to_owned(),
    };
    let body = serde_json::to_vec(&request).map_err(|e| e.to_string())?;
    let (status, value) = c6::exchange(socket, "POST /v1/dated", Some(&body), TIMEOUTS, None)
        .map_err(|e| match e {
            c6::Error::Io { error, .. } => format!("{}: {error}", socket.display()),
            c6::Error::Timeout => "the call timed out".to_owned(),
            c6::Error::Malformed(what) => format!("malformed answer: {what}"),
            other => other.to_string(),
        })?;
    if status != 200 {
        return Err(serde_json::from_value::<Refused>(value).map_or_else(
            |_| format!("status {status}"),
            |e| format!("{} {}", e.code.as_str(), e.message),
        ));
    }
    serde_json::from_value(value).map_err(|e| format!("not a C7 DatedResponse: {e}"))
}

/// `text` cut to at most `max` characters, its end an ellipsis when cut.
fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// The layer `important` labelled `label` of `answer`, one cell per day of `from` to `to`.
pub fn layer(answer: &DatedResponse, from: &str, to: &str, label: &str) -> Days {
    let mut by_day: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for item in &answer.items {
        let line = match item.kind {
            DatedKind::Birthday => format!("{} 🎂", item.name),
            DatedKind::Event => item.name.clone(),
        };
        let line = clip(line.trim(), MAX_LINE);
        let lines = by_day.entry(item.day.as_str()).or_default();
        if !line.is_empty() && !lines.contains(&line) {
            lines.push(line);
        }
    }
    let range = date_days(from).zip(date_days(to));
    let days = range
        .map(|(first, last)| (first..=last).map(date_of_days).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .map(
            |day| match by_day.get(day.as_str()).filter(|l| !l.is_empty()) {
                None => DayCell {
                    day,
                    state: DayState::NoData,
                    value: None,
                    text: None,
                    lines: None,
                },
                Some(lines) => {
                    let more = lines.len() - 1;
                    let text = if more == 0 {
                        clip(&lines[0], MAX_TEXT)
                    } else {
                        let suffix = format!(" +{more}");
                        clip(&lines[0], MAX_TEXT - suffix.chars().count()) + &suffix
                    };
                    DayCell {
                        day,
                        state: DayState::Open,
                        value: Some(f64::from(u32::try_from(lines.len()).unwrap_or(u32::MAX))),
                        text: Some(text),
                        lines: Some(lines.iter().take(MAX_LINES).cloned().collect()),
                    }
                }
            },
        )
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
    use paseka_contracts::generated::c7::DatedItem;

    use super::*;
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
        let days = layer(&answer, "2026-12-14", "2026-12-17", "Important days");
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
        let days = layer(&answer, "2026-12-14", "2026-12-15", "Important days");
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
}
