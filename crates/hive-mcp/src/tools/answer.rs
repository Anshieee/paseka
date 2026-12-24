//! The C2 output or the refusal a finished run of the CLI maps to.

use paseka_contracts::generated::c2::{
    Ack, CardStatus, HiveCreateOutput, HiveFileOutput, HiveHealthOutput, HiveInspectOutput,
    HiveListOutput,
};
use serde_json::Value;

use super::check::is_card_id;
use super::{
    Call, DEFAULT_LIST_LIMIT, MAX_ERROR_CHARS, MAX_LINE_CHARS, MAX_TITLE_CHARS, MAX_WAITING_CHARS,
    Refusal,
};
use crate::hive::Exit;

/// The JSON of a generated C2 output.
macro_rules! to_value {
    ($value:expr) => {
        serde_json::to_value($value).unwrap_or(Value::Null)
    };
}

/// The object `value` with its field `name` set to `field`, moved into it: a long field goes from
/// the C2 output to its JSON without a copy.
fn with_field(mut value: Value, name: &str, field: Value) -> Value {
    if let Value::Object(fields) = &mut value {
        fields.insert(name.to_owned(), field);
    }
    value
}

/// `text` cut to at most `max` characters.
fn cut(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// The first line of `text` with something in it, cut to `max` characters.
fn first_line(text: &str, max: usize) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(|l| cut(l, max))
}

/// The tool error of a CLI run that did not succeed.
fn failed(call: &Call, exit: &Exit) -> Refusal {
    let stderr = String::from_utf8_lossy(&exit.stderr);
    let last = stderr
        .lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .unwrap_or_default();
    if let Some(id) = call.card()
        && matches!(call, Call::Show(_) | Call::Inspect(_) | Call::File(_))
        && exit.status == Some(1)
        && last == "no such card"
    {
        return Refusal(format!("no such card {id}"));
    }
    // The CLI's refusal: its `hive: ` line and the lines it carries on (a `bash -n` message).
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    // A reminder verb's refusal exits 2, its failed send 1 (`reminder send failed: ...`); a turn
    // notice exits 2 for a job of no turn card and 3 for a run that already ended.
    let typed = exit.status == Some(2)
        || (matches!(call, Call::Reminder(_)) && exit.status == Some(1))
        || (matches!(call, Call::TurnEnded(_)) && exit.status == Some(3));
    if typed && let Some(at) = lines.iter().rposition(|l| l.starts_with("hive: ")) {
        let text = lines[at..].join(" ");
        return Refusal(cut(text.trim_start_matches("hive: "), MAX_ERROR_CHARS));
    }
    let status = exit
        .status
        .map_or_else(|| "a signal".to_owned(), |s| format!("exit {s}"));
    Refusal(format!(
        "the hive CLI failed ({status}): {}",
        cut(last, MAX_ERROR_CHARS)
    ))
}

fn bad_answer(call: &Call, why: &str) -> Refusal {
    Refusal(format!(
        "{}: the hive CLI's answer is not understood: {why}",
        call.name()
    ))
}

/// The C2 output of `call` from the CLI's `exit`.
///
/// # Errors
/// [`Refusal`] for a failed run or an answer that does not fit the output.
pub fn answer(call: &Call, exit: &Exit) -> Result<Value, Refusal> {
    if exit.status != Some(0) {
        return Err(failed(call, exit));
    }
    let stdout = String::from_utf8_lossy(&exit.stdout);
    let out = match call {
        Call::Create(_) | Call::RegisterTurn(_) => {
            let line = stdout
                .lines()
                .rfind(|l| !l.trim().is_empty())
                .unwrap_or_default();
            let card: Value =
                serde_json::from_str(line).map_err(|_| bad_answer(call, "no JSON line"))?;
            let id = card["id"].as_str().filter(|id| is_card_id(id));
            let (Some(id), Some(created), Some(state)) =
                (id, card["created"].as_bool(), card["state"].as_str())
            else {
                return Err(bad_answer(call, "no id, created or state"));
            };
            to_value!(&HiveCreateOutput {
                card_id: id.to_owned(),
                created,
                state: cut(state, 32),
                card_class: card["card_class"].as_str().map(|c| cut(c, 32)),
                owner_visible: card["owner_visible"].as_bool(),
            })
        }
        Call::List(l) => {
            let rows: Value =
                serde_json::from_str(&stdout).map_err(|_| bad_answer(call, "no JSON list"))?;
            let rows = rows
                .as_array()
                .ok_or_else(|| bad_answer(call, "no JSON list"))?;
            let limit = l
                .limit
                .and_then(|n| usize::try_from(n).ok())
                .unwrap_or(DEFAULT_LIST_LIMIT);
            let cards = rows
                .iter()
                .take(limit)
                .map(|row| {
                    status(row).ok_or_else(|| bad_answer(call, "a row without id, state or round"))
                })
                .collect::<Result<Vec<_>, _>>()?;
            to_value!(&HiveListOutput { cards })
        }
        Call::Show(_) => {
            let card: Value =
                serde_json::from_str(&stdout).map_err(|_| bad_answer(call, "no JSON card"))?;
            let mut out = status(&card).ok_or_else(|| bad_answer(call, "no id, state or round"))?;
            out.result_line = card["result"]
                .as_str()
                .and_then(|r| first_line(r, MAX_LINE_CHARS));
            out.report_line = card["runs"].as_array().and_then(|runs| {
                runs.iter()
                    .rev()
                    .filter_map(|r| r["report"].as_str())
                    .find_map(|r| first_line(r, MAX_LINE_CHARS))
            });
            to_value!(&out)
        }
        Call::Inspect(_) => {
            let snap: Value =
                serde_json::from_str(&stdout).map_err(|_| bad_answer(call, "no JSON snapshot"))?;
            let mut out =
                inspected(snap).ok_or_else(|| bad_answer(call, "no card_id, card or state"))?;
            let snapshot = std::mem::take(&mut out.snapshot);
            with_field(to_value!(&out), "snapshot", Value::Object(snapshot))
        }
        Call::Health => {
            let snap: Value =
                serde_json::from_str(&stdout).map_err(|_| bad_answer(call, "no JSON snapshot"))?;
            let mut out =
                healthy(snap).ok_or_else(|| bad_answer(call, "no dispatcher, slots or queue"))?;
            let snapshot = std::mem::take(&mut out.snapshot);
            with_field(to_value!(&out), "snapshot", Value::Object(snapshot))
        }
        Call::File(_) => {
            let mut out: HiveFileOutput =
                serde_json::from_str(&stdout).map_err(|_| bad_answer(call, "no JSON file"))?;
            match out.text.take() {
                None => to_value!(&out),
                Some(text) => with_field(to_value!(&out), "text", Value::String(text)),
            }
        }
        Call::Steer(_)
        | Call::Cancel(_)
        | Call::Resolve(_)
        | Call::Reminder(_)
        | Call::CooldownClear(_)
        | Call::TurnEnded(_)
        | Call::AcceptReview(_)
        | Call::Ask(_)
        | Call::Answer(_) => {
            to_value!(&Ack {
                ok: true,
                message: first_line(&stdout, MAX_LINE_CHARS),
            })
        }
    };
    Ok(out)
}

/// The `HiveInspectOutput` of an `inspect --json` snapshot: its summary fields and the snapshot.
fn inspected(snap: Value) -> Option<HiveInspectOutput> {
    let id = snap["card_id"]
        .as_str()
        .filter(|id| is_card_id(id))?
        .to_owned();
    let card = &snap["card"];
    let state = cut(card["state"].as_str()?, 32);
    let round = card["round"].as_u64()?;
    let title = card["title"].as_str().map(|t| cut(t, MAX_TITLE_CHARS));
    let result_line = card["result"]
        .as_str()
        .and_then(|r| first_line(r, MAX_LINE_CHARS));
    let report_line = snap["rounds"].as_array().and_then(|rounds| {
        rounds
            .iter()
            .rev()
            .filter_map(|r| r["runs"].as_array())
            .flat_map(|runs| runs.iter().rev())
            .filter_map(|r| r["report"].as_str())
            .find_map(|r| first_line(r, MAX_LINE_CHARS))
    });
    let waiting_on = snap["heads"]["heads"]
        .as_array()
        .and_then(|heads| heads.iter().find_map(|h| waiting_line(&h["waiting_on"])));
    let Value::Object(snapshot) = snap else {
        return None;
    };
    Some(HiveInspectOutput {
        card_id: id,
        state,
        round,
        title,
        result_line,
        report_line,
        waiting_on,
        snapshot,
    })
}

/// One line of a head's `waiting_on`: the command, how long it has run, the pull requests and
/// workflow runs it names.
fn waiting_line(w: &Value) -> Option<String> {
    let command = w["command"].as_str()?;
    let command: Vec<&str> = command.split_whitespace().collect();
    let mut line = command.join(" ");
    if let Some(seconds) = w["for_s"].as_f64() {
        line = format!("{} s: {line}", seconds.round());
    }
    let numbers = |key: &str, mark: &str| -> String {
        let mut out = String::new();
        for n in w[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_u64)
        {
            out.push(' ');
            out.push_str(mark);
            out.push_str(&n.to_string());
        }
        out
    };
    let tags = format!(
        "{}{}",
        numbers("pull_requests", "PR #"),
        numbers("workflow_runs", "run ")
    );
    let room = MAX_WAITING_CHARS.saturating_sub(tags.chars().count());
    Some(format!("{}{tags}", cut(&line, room)))
}

/// The `HiveHealthOutput` of a `health --json` snapshot: its summary fields and the snapshot.
fn healthy(snap: Value) -> Option<HiveHealthOutput> {
    let dispatcher = &snap["dispatcher"];
    let ticking = dispatcher["ticking"].as_bool()?;
    let tick_age_s = dispatcher["tick_age_s"].as_f64().map(|a| a.max(0.0));
    let slots_used = snap["slots"]["used"].as_u64()?;
    let concurrency = snap["slots"]["concurrency"].as_u64()?;
    let queue_length = snap["queue"]["length"].as_u64()?;
    let Value::Object(snapshot) = snap else {
        return None;
    };
    Some(HiveHealthOutput {
        ticking,
        tick_age_s,
        slots_used,
        concurrency,
        queue_length,
        snapshot,
    })
}

/// The `CardStatus` of a card row of `list --json` or `show --json`, without the report lines.
fn status(row: &Value) -> Option<CardStatus> {
    let id = row["id"].as_str().filter(|id| is_card_id(id))?;
    Some(CardStatus {
        card_id: id.to_owned(),
        state: cut(row["state"].as_str()?, 32),
        round: row["round"].as_u64()?,
        title: row["title"].as_str().map(|t| cut(t, MAX_TITLE_CHARS)),
        result_line: None,
        report_line: None,
    })
}
