//! The plugins' days (ADR-0187 section 2): the client op `days` calls the `[days]` read tool of
//! every enabled plugin with `{"from", "to", "today"}`, all at once, and answers per plugin, in
//! name order, its C12 `Days` of the asked range or the refusal it met. One plugin's failure is
//! its entry's refusal and one audit line, never the whole answer's. The core's own entries of the
//! garden's important days (ADR-0190) and of its goals' due days (ADR-0189) follow them.

use std::thread;
use std::time::Instant;

use paseka_contracts::generated::c12::{DayGoal, Days, Op, Refusal, RefusalCode, RequestFace};
use paseka_contracts::plugin_client::{DaysAnswer, DaysEntry};
use serde_json::{Map, Value, json};

use super::{DEADLINE, Host, aim_feed, answer, important, refusal};
use crate::plugins::layer::date_days;
use crate::plugins::manifest::{Package, text_in};

/// The most days of one `days` request, `from` and `to` included: a month grid of six weeks.
pub const MAX_DAYS: i64 = 42;

/// Checks the range of a `days` request.
///
/// # Errors
/// `invalid` when `from` or `to` is not a date `YYYY-MM-DD`, `to` is before `from`, or the range
/// holds more than [`MAX_DAYS`] days.
pub fn check_range(from: &str, to: &str) -> Result<(), Refusal> {
    let date = |name: &str, text: &str| {
        date_days(text).ok_or_else(|| {
            refusal(
                RefusalCode::Invalid,
                format!("`{name}` is not a date YYYY-MM-DD: {text:?}"),
            )
        })
    };
    let (first, last) = (date("from", from)?, date("to", to)?);
    if last < first {
        return Err(refusal(
            RefusalCode::Invalid,
            format!("`to` {to} is before `from` {from}"),
        ));
    }
    if last - first + 1 > MAX_DAYS {
        return Err(refusal(
            RefusalCode::Invalid,
            format!("{from} to {to} is more than {MAX_DAYS} days"),
        ));
    }
    Ok(())
}

/// The most layers of one plugin's `Days`, the lines of one cell, and the lengths of the strings
/// C12 bounds, in characters (C12 `Days`, `DayLayer`, `DayCell`, `DayGoal`, `DayTotal`).
const MAX_LAYERS: usize = 8;
const MAX_CELLS: usize = 42;
pub(super) const MAX_LINES: usize = 3;
const MAX_LABEL: usize = 48;
const MAX_UNIT: usize = 16;
const MAX_TEXT: usize = 32;
pub(super) const MAX_LINE: usize = 120;

/// Whether `goal` has a bound and a text within C12 `DayGoal`.
fn goal_ok(goal: &DayGoal) -> bool {
    (goal.min.is_some() || goal.max.is_some())
        && !goal.text.is_empty()
        && goal.text.chars().count() <= MAX_TEXT
}

/// Checks a plugin's `Days` against the bounds of C12 that serde does not hold: the asked range,
/// the layer ids, the counts and the lengths of the strings, a bound in each goal, and one cell per
/// day inside the range. The dashboard draws a layer's id into the page, so an answer outside them
/// is refused.
///
/// # Errors
/// The first bound the answer breaks, in words.
pub fn check_days(days: &Days, from: &str, to: &str) -> Result<(), String> {
    if days.from != from || days.to != to {
        return Err(format!(
            "asked for {from} to {to}, answered {} to {}",
            days.from, days.to
        ));
    }
    if days.layers.len() > MAX_LAYERS {
        return Err(format!(
            "{} layers, more than {MAX_LAYERS}",
            days.layers.len()
        ));
    }
    let len = |s: &str| s.chars().count();
    let range = date_days(from).zip(date_days(to));
    for layer in &days.layers {
        let id = &layer.id;
        let mut chars = id.chars();
        let id_ok = chars.next().is_some_and(|c| c.is_ascii_lowercase())
            && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
            && id.len() <= 32;
        if !id_ok {
            return Err(format!(
                "the layer id {id:?} is not ^[a-z][a-z0-9_]{{0,31}}$"
            ));
        }
        if layer.label.is_empty() || len(&layer.label) > MAX_LABEL {
            return Err(format!(
                "the label of layer {id} is empty or over {MAX_LABEL} characters"
            ));
        }
        if len(&layer.unit) > MAX_UNIT {
            return Err(format!(
                "the unit of layer {id} is over {MAX_UNIT} characters"
            ));
        }
        if layer.days.len() > MAX_CELLS {
            return Err(format!("layer {id} has more than {MAX_DAYS} days"));
        }
        for cell in &layer.days {
            let inside = date_days(&cell.day)
                .zip(range)
                .is_some_and(|(d, (first, last))| (first..=last).contains(&d));
            if !inside {
                return Err(format!(
                    "layer {id} has a day {:?} outside {from} to {to}",
                    cell.day
                ));
            }
            if cell.text.as_deref().is_some_and(|t| len(t) > MAX_TEXT) {
                return Err(format!(
                    "layer {id}, {}: the text is over {MAX_TEXT} characters",
                    cell.day
                ));
            }
            if cell.goal.as_ref().is_some_and(|g| !goal_ok(g)) {
                return Err(format!(
                    "layer {id}, {}: the goal has no bound, or its text is empty or over {MAX_TEXT} characters",
                    cell.day
                ));
            }
            let lines = cell.lines.as_deref().unwrap_or_default();
            if lines.len() > MAX_LINES || lines.iter().any(|l| l.is_empty() || len(l) > MAX_LINE) {
                return Err(format!(
                    "layer {id}, {}: more than {MAX_LINES} lines, or one empty or over {MAX_LINE} characters",
                    cell.day
                ));
            }
        }
        if let Some(total) = &layer.total {
            let long = [&total.sum_text, &total.average_text]
                .into_iter()
                .flatten()
                .any(|t| len(t) > MAX_TEXT);
            if long || total.met > total.judged {
                return Err(format!(
                    "the total of layer {id} has a text over {MAX_TEXT} characters or more met days than judged"
                ));
            }
        }
    }
    Ok(())
}

impl Host {
    /// The days `from` to `to` (a range [`check_range`] accepts) of every enabled plugin with
    /// `[days]`, in name order, each its title in `lang` and either the C12 `Days` its tool
    /// answered for that range or the refusal it met, with an audit line; then, with
    /// `garden.socket` set, the core's own entry `garden` of the important days
    /// ([`important::entry`], ADR-0190), and last the core's entry `goals` of its goals' due
    /// days ([`Host::aim_days`], ADR-0189). The runs, the garden's call and the goals' read go at
    /// once, so the answer waits at most one run's deadline.
    pub fn days(&self, from: &str, to: &str, lang: &str) -> DaysAnswer {
        let asked: Vec<(Package, String)> = self
            .packages()
            .into_iter()
            .filter_map(|package| {
                let tool = package.manifest.days.as_ref()?.tool.clone();
                self.enabled(package.name()).then_some((package, tool))
            })
            .collect();
        let mut args = Map::new();
        args.insert("from".into(), json!(from));
        args.insert("to".into(), json!(to));
        args.insert("today".into(), json!(self.day_of(super::now())));
        let args = &args;
        let garden = self.settings.garden.as_deref();
        let (answered, garden_entry, aims_entry) = thread::scope(|scope| {
            let garden_run = garden.map(|socket| {
                thread::Builder::new()
                    .name("garden-dated".into())
                    .spawn_scoped(scope, move || important::entry(socket, from, to, lang))
            });
            let aims_run = thread::Builder::new()
                .name("aim-days".into())
                .spawn_scoped(scope, move || self.aim_days(from, to, lang, super::now()));
            let runs: Vec<_> = asked
                .iter()
                .map(|(package, tool)| {
                    thread::Builder::new()
                        .name("plugin-days".into())
                        .spawn_scoped(scope, move || self.days_of(package, tool, args, lang))
                })
                .collect();
            let answered: Vec<Result<Days, Refusal>> = runs
                .into_iter()
                .map(|run| match run {
                    Ok(run) => run.join().unwrap_or_else(|_| {
                        Err(refusal(RefusalCode::Internal, "the run's thread panicked"))
                    }),
                    Err(e) => Err(refusal(
                        RefusalCode::Internal,
                        format!("the run's thread: {e}"),
                    )),
                })
                .collect();
            let garden_entry = garden_run.map(|run| match run {
                Ok(run) => run
                    .join()
                    .unwrap_or_else(|_| important::failed(lang, "the run's thread panicked")),
                Err(e) => important::failed(lang, &format!("the run's thread: {e}")),
            });
            let aims_entry = match aims_run {
                Ok(run) => run
                    .join()
                    .unwrap_or_else(|_| aim_feed::failed(lang, "the run's thread panicked")),
                Err(e) => aim_feed::failed(lang, &format!("the run's thread: {e}")),
            };
            (answered, garden_entry, aims_entry)
        });
        let mut plugins: Vec<DaysEntry> = asked
            .iter()
            .zip(answered)
            .map(|((package, tool), answered)| {
                let checked = answered.and_then(|days| {
                    check_days(&days, from, to)
                        .map(|()| days)
                        .map_err(|e| refusal(RefusalCode::Internal, e))
                });
                let (days, refused) = match checked {
                    Ok(days) => (Some(days), None),
                    Err(refused) => {
                        self.audit(
                            package.name(),
                            &format!("days {from} to {to} of {tool} failed: {}", refused.message),
                        );
                        (None, Some(refused))
                    }
                };
                DaysEntry {
                    plugin: package.name().to_owned(),
                    title: text_in(&package.manifest.title, lang),
                    days,
                    refusal: refused,
                    core: false,
                }
            })
            .collect();
        plugins.extend(garden_entry);
        plugins.push(aims_entry);
        DaysAnswer { plugins }
    }

    /// One run of `package`'s `[days]` tool `tool` with `args`, its answer read as C12 `Days`.
    fn days_of(
        &self,
        package: &Package,
        tool: &str,
        args: &Map<String, Value>,
        lang: &str,
    ) -> Result<Days, Refusal> {
        self.invoke(
            package,
            Op::Call,
            Some(tool),
            args.clone(),
            RequestFace::Host,
            None,
            None,
            lang,
            Instant::now() + DEADLINE,
            false,
        )
        .and_then(answer)
        .and_then(|value| {
            serde_json::from_value::<Days>(value)
                .map_err(|e| refusal(RefusalCode::Internal, format!("not a C12 Days: {e}")))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(id: &str) -> Value {
        json!({"id": id, "label": "Food", "unit": "kcal", "days": [
            {"day": "2026-12-16", "state": "met", "value": 2010, "lines": ["3 meals"]},
            {"day": "2026-12-17", "state": "open"}
        ], "total": {"sum": 2010, "met": 1, "judged": 1}})
    }

    fn days(layers: Vec<Value>) -> Days {
        serde_json::from_value(
            json!({"from": "2026-12-16", "to": "2026-12-17", "layers": Value::Array(layers)}),
        )
        .unwrap()
    }

    #[test]
    fn an_answer_within_the_bounds_of_c12_passes() {
        let ok = days(vec![layer("food"), layer("steps_2")]);
        assert_eq!(check_days(&ok, "2026-12-16", "2026-12-17"), Ok(()));
    }

    #[test]
    fn an_answer_outside_the_bounds_of_c12_is_refused() {
        let mut long_line = layer("food");
        long_line["days"][0]["lines"] = json!(["x".repeat(121)]);
        let mut four = layer("food");
        four["days"][0]["lines"] = json!(["a", "b", "c", "d"]);
        let mut outside = layer("food");
        outside["days"][0]["day"] = json!("2026-12-01");
        let mut over = layer("food");
        over["total"]["met"] = json!(2);
        let mut long_text = layer("food");
        long_text["days"][0]["text"] = json!("x".repeat(33));
        let with_goal = |goal: Value| {
            let mut layer = layer("food");
            layer["days"][0]["goal"] = goal;
            days(vec![layer])
        };
        for (what, bad) in [
            ("a space in the id", days(vec![layer("food x")])),
            ("an id with a capital", days(vec![layer("Food")])),
            ("an empty id", days(vec![layer("")])),
            ("nine layers", days(vec![layer("food"); 9])),
            ("a line over 120 characters", days(vec![long_line])),
            ("four lines", days(vec![four])),
            ("a day outside the range", days(vec![outside])),
            ("more met than judged", days(vec![over])),
            ("a text over 32 characters", days(vec![long_text])),
            ("a goal without a bound", with_goal(json!({"text": "2000"}))),
            (
                "a goal of an empty text",
                with_goal(json!({"max": 2000, "text": ""})),
            ),
            (
                "a goal's text over 32 characters",
                with_goal(json!({"max": 2000, "text": "x".repeat(33)})),
            ),
        ] {
            assert!(
                check_days(&bad, "2026-12-16", "2026-12-17").is_err(),
                "{what}"
            );
        }
        assert!(
            check_days(&days(vec![]), "2026-12-15", "2026-12-17").is_err(),
            "another range"
        );
    }

    #[test]
    fn a_range_of_one_to_forty_two_days_in_order_is_accepted() {
        assert!(check_range("2026-12-17", "2026-12-17").is_ok());
        assert!(check_range("2026-11-30", "2027-01-10").is_ok());
        assert!(check_range("2024-02-28", "2024-03-01").is_ok());
    }

    #[test]
    fn a_range_backwards_too_long_or_not_of_dates_is_invalid() {
        for (from, to) in [
            ("2026-12-17", "2026-12-16"),
            ("2026-11-30", "2027-01-11"),
            ("2026-12-17", "2026-12-32"),
            ("2026-02-29", "2026-03-01"),
            ("17.12.2026", "2026-12-17"),
            ("", "2026-12-17"),
        ] {
            let refused = check_range(from, to).unwrap_err();
            assert_eq!(refused.code, RefusalCode::Invalid, "{from} {to}");
        }
    }
}
