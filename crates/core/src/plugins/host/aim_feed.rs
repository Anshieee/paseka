//! The dashboard's feed of the core's goals (ADR-0189 section 12): the core's entry `goals` of the
//! `days` answer, whose layer `goals` holds the goals and the user's steps due each day, and the
//! op `aims_today`, the goals Today lists. Both read the store in-process and take the due day and
//! the step's next reminder from the reminders' rules ([`goals::days_to`], [`goals::step_due_at`]).

use paseka_contracts::generated::c12::{
    Day, DayCell, DayLayer, DayState, Days, Refusal, RefusalCode,
};
use paseka_contracts::plugin_client::{AimEntry, AimNextStep, DaysEntry};
use serde::Serialize;

use super::aim_ops::{fitting, next_step, wire_entry};
use super::days::{MAX_LINE, MAX_LINES, check_days};
use super::goals::{self, AimView, Cadence, view_of};
use super::important::{cell_text, clip};
use super::{Host, date_of_days, lock, refusal};
use crate::plugins::aims::{State, Who};
use crate::plugins::layer::date_days;
use crate::plugins::registry::AimMark;

/// The entry's name in the `days` answer.
pub const ENTRY: &str = "goals";
/// The layer's id, the one the dashboard draws as the goals' deadlines.
pub const LAYER: &str = "goals";
/// The most goals `aims_today` answers.
pub const MAX_TODAY: usize = 20;
/// The most bytes of the goals of an `aims_today` answer.
pub const MAX_TODAY_BYTES: usize = 64 * 1024;
/// The days from today within which a due goal is on Today: today and tomorrow.
const TODAY_DUE: std::ops::RangeInclusive<i64> = 0..=1;
/// The layer's label, also the entry's title, and the word of the "+N more" line in Russian, one
/// per line.
const RU: &str = include_str!("aim_feed.ru.txt");

/// One goal of `aims_today`: a live goal whose next step is the user's or that is due soon.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AimToday {
    /// Its id in the store.
    pub id: i64,
    /// The state of the world to reach.
    pub gist: String,
    /// True for a draft: created automatically, waiting for the user's check.
    pub draft: bool,
    /// The next step and who owns it.
    pub next_step: Option<AimNextStep>,
    /// The due day.
    pub due: Option<Day>,
    /// The journal's newest entry.
    pub last: Option<AimEntry>,
    /// The address the source of `last` opens at, when it has one.
    pub link: Option<String>,
}

/// The layer's label and the word of its "+N more" line in `lang`.
fn words(lang: &str) -> (&'static str, &'static str) {
    let mut ru = RU.lines();
    match (lang, ru.next(), ru.next()) {
        ("ru", Some(label), Some(more)) => (label, more),
        _ => ("Goals / deadlines", "more"),
    }
}

/// One line of the layer: a goal on its due day or a user's step on the day it reminds.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Due {
    /// The day, days since 1970-01-01.
    day: i64,
    /// When in the day, Unix seconds; a due day sorts before any step of its day.
    at: i64,
    /// The goal's id.
    id: i64,
    /// The goal's gist or the step's text.
    text: String,
    /// Whether the goal is done.
    done: bool,
}

/// Whether a goal in `state` is live: it reminds and Today may list it.
fn live(state: State) -> bool {
    matches!(state, State::Open | State::Draft | State::LooksDone)
}

/// The lines of `views` under the cadence `c` at `now`: each goal but a rejected one on its due
/// day, and each live goal's step the user owns on the day of its next reminder per `marks`, today
/// when that is past.
fn due_lines(
    c: &Cadence,
    views: &[AimView],
    marks: &[AimMark],
    now: i64,
    day_of: &dyn Fn(i64) -> Option<i64>,
) -> Vec<Due> {
    let mut lines = Vec::new();
    for view in views {
        let aim = &view.aim;
        if let Some(day) = aim.due.as_deref().and_then(date_days) {
            lines.push(Due {
                day,
                at: i64::MIN,
                id: aim.id,
                text: aim.gist.clone(),
                done: aim.state == State::Done,
            });
        }
        let Some(step) = aim.next_step.as_ref() else {
            continue;
        };
        if !live(aim.state) || step.who != Who::Owner {
            continue;
        }
        let mark = marks.iter().find(|m| m.aim == aim.id);
        let at = goals::step_due_at(c, view, mark).max(now);
        if let Some(day) = day_of(at) {
            lines.push(Due {
                day,
                at,
                id: aim.id,
                text: step.text.clone(),
                done: false,
            });
        }
    }
    lines.sort_by_key(|d| (d.day, d.at, d.id));
    lines
}

/// The cell of `day` holding `due` in its order, seen from `today` (both days since 1970-01-01):
/// `no_data` without a line, `met` when every goal is done, else `missed` once the day is past
/// and `open` before.
fn cell(day: i64, due: &[&Due], today: i64, more: &str) -> DayCell {
    let day_text = date_of_days(day);
    let Some(first) = due.first() else {
        return DayCell {
            day: day_text,
            state: DayState::NoData,
            value: None,
            text: None,
            lines: None,
        };
    };
    let state = if due.iter().all(|d| d.done) {
        DayState::Met
    } else if day < today {
        DayState::Missed
    } else {
        DayState::Open
    };
    let shown = if due.len() > MAX_LINES {
        MAX_LINES - 1
    } else {
        due.len()
    };
    let mut lines: Vec<String> = due[..shown]
        .iter()
        .map(|d| clip(&d.text, MAX_LINE))
        .collect();
    if shown < due.len() {
        lines.push(format!("+{} {more}", due.len() - shown));
    }
    DayCell {
        day: day_text,
        state,
        value: Some(f64::from(u32::try_from(due.len()).unwrap_or(u32::MAX))),
        text: Some(cell_text(&first.text, due.len() - 1)),
        lines: Some(lines),
    }
}

/// The C12 `Days` `from` to `to` with the one layer `goals` labelled `label` of the sorted `due`.
fn layer(due: &[Due], from: &str, to: &str, today: i64, label: &str, more: &str) -> Days {
    let (first, last) = date_days(from).zip(date_days(to)).unwrap_or((0, -1));
    let days = (first..=last)
        .map(|day| {
            let of_day: Vec<&Due> = due.iter().filter(|d| d.day == day).collect();
            cell(day, &of_day, today, more)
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

/// The address the item of `source` opens at: its native id when that is an `https://` address.
fn link_of(source: &str) -> Option<String> {
    source
        .splitn(3, ':')
        .nth(2)
        .filter(|id| id.starts_with("https://"))
        .map(str::to_owned)
}

/// The entry `goals` refused with `message`, for a run that never read the store.
pub fn failed(lang: &str, message: &str) -> DaysEntry {
    DaysEntry {
        plugin: ENTRY.to_owned(),
        title: words(lang).0.to_owned(),
        days: None,
        refusal: Some(refusal(RefusalCode::Internal, message)),
        core: true,
    }
}

impl Host {
    /// Every goal but the rejected ones as the reminders read it, in id order, and the
    /// reminders' marks.
    ///
    /// # Errors
    /// The registry or the store failed.
    fn feed_views(&self) -> Result<(Vec<AimView>, Vec<AimMark>), String> {
        let marks = lock(&self.registry).aim_marks()?;
        let store = lock(&self.aims);
        let mut views = Vec::new();
        for aim in store.list(None).map_err(|e| e.to_string())? {
            if aim.state != State::Rejected {
                views.push(view_of(&store, aim).map_err(|e| e.to_string())?);
            }
        }
        Ok((views, marks))
    }

    /// The core's entry `goals` of the days `from` to `to` (a range the host checked) at `now`,
    /// titled in `lang`: its layer `goals`, or the refusal of a store that cannot be read.
    pub fn aim_days(&self, from: &str, to: &str, lang: &str, now: i64) -> DaysEntry {
        let (label, more) = words(lang);
        let day_of = |t: i64| date_days(&self.day_of(t));
        let built = self.feed_views().and_then(|(views, marks)| {
            let today = day_of(now).ok_or("today is not a day")?;
            let due = due_lines(&self.cadence(), &views, &marks, now, &day_of);
            let days = layer(&due, from, to, today, label, more);
            check_days(&days, from, to)?;
            Ok(days)
        });
        let (days, refused) = match built {
            Ok(days) => (Some(days), None),
            Err(e) => {
                eprintln!("paseka-plugins: the goals' days {from} to {to}: {e}");
                (
                    None,
                    Some(refusal(
                        RefusalCode::Internal,
                        format!("the goals' store: {e}"),
                    )),
                )
            }
        };
        DaysEntry {
            plugin: ENTRY.to_owned(),
            title: label.to_owned(),
            days,
            refusal: refused,
            core: true,
        }
    }

    /// The answer of `aims_today` at `now`: the live goals whose next step is the user's or that
    /// are due today or tomorrow, the due ones first by day, then the oldest next step first, at
    /// most [`MAX_TODAY`] and [`MAX_TODAY_BYTES`] of whole goals.
    ///
    /// # Errors
    /// `internal` when the store or the registry fails.
    pub fn aims_today(&self, now: i64) -> Result<Vec<AimToday>, Refusal> {
        let today = self.day_of(now);
        let (views, _) = self
            .feed_views()
            .map_err(|e| refusal(RefusalCode::Internal, format!("the goals' store: {e}")))?;
        let due_in = |view: &AimView| {
            view.aim
                .due
                .as_deref()
                .and_then(|due| goals::days_to(due, &today))
                .filter(|days| TODAY_DUE.contains(days))
        };
        let mut shown: Vec<(Option<i64>, &AimView)> = views
            .iter()
            .filter(|v| live(v.aim.state))
            .map(|v| (due_in(v), v))
            .filter(|(due, v)| {
                due.is_some()
                    || v.aim
                        .next_step
                        .as_ref()
                        .is_some_and(|s| s.who == Who::Owner)
            })
            .collect();
        shown.sort_by_key(|(due, v)| (due.is_none(), *due, v.step_set, v.aim.id));
        let items = shown.into_iter().take(MAX_TODAY).map(|(_, v)| {
            let last = v.aim.journal.last();
            AimToday {
                id: v.aim.id,
                gist: v.aim.gist.clone(),
                draft: v.aim.state == State::Draft,
                next_step: v.aim.next_step.as_ref().map(next_step),
                due: v.aim.due.clone(),
                link: last.and_then(|e| link_of(&e.source)),
                last: last.cloned().map(wire_entry),
            }
        });
        Ok(fitting(items, MAX_TODAY_BYTES)?.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_https_native_id_is_a_link() {
        assert_eq!(
            link_of("site:page:https://example.test/a:b").as_deref(),
            Some("https://example.test/a:b")
        );
        for source in [
            "mail:message:<1@example.test>",
            "site:page:http://example.test/a",
            "chat:owner:7",
        ] {
            assert_eq!(link_of(source), None, "{source}");
        }
    }
}
