//! The plain views of what the hive gives: the five columns, one card from the inside, and Home's
//! "done today" and "next".

use serde_json::{Map, Value, json};

use super::{CardRead, MAX_REPORT};

/// The most cards of the column `done` shown.
pub const MAX_DONE: usize = 40;

/// The most entries of each of Home's lists.
pub const MAX_HOME: usize = 12;

/// How far ahead Home's "next" looks.
pub const HORIZON_S: i64 = 14 * 86_400;

/// The board's columns, in the order the client draws them.
pub const COLUMNS: [&str; 5] = ["queue", "working", "waiting", "check", "done"];

/// The most characters of a goal, a judge's reason or a steer the card view gives.
pub const MAX_TEXT: usize = 6000;

/// The most characters of a gate's output, an error or a head's command the card view gives.
pub const MAX_LINE: usize = 2000;

/// The most recent actions of a working head the card view gives.
pub const MAX_ACTIONS: usize = 10;

/// The column of a card of the hive's column `column` with `state` and wait `cause`.
pub fn column_of(column: &str, state: &str, cause: Option<&str>) -> Option<&'static str> {
    match (column, state, cause) {
        ("in_progress", "check" | "review", _) => Some("check"),
        ("in_progress", _, _) => Some("working"),
        ("waiting", _, Some("queue")) => Some("queue"),
        ("waiting", _, _) => Some("waiting"),
        ("done", _, _) => Some("done"),
        _ => None,
    }
}

/// The whole seconds of a Unix time the hive writes as a float.
#[allow(clippy::cast_possible_truncation)] // a finite time within the bounds checked first
fn int(value: &Value) -> Option<i64> {
    value
        .as_f64()
        .filter(|f| f.is_finite() && f.abs() < 1e15)
        .map(|f| f.floor() as i64)
}

/// The client's entry of one card of the hive's board.
fn entry(card: &Value, column: &str, now: i64, local: &dyn Fn(i64) -> String) -> Value {
    let mut out = Map::new();
    for key in [
        "id",
        "title",
        "state",
        "card_class",
        "step",
        "round",
        "parent",
    ] {
        if let Some(v) = card.get(key).filter(|v| !v.is_null()) {
            out.insert(key.into(), v.clone());
        }
    }
    let created = int(&card["created_at"]);
    if let Some(at) = created {
        out.insert("created_local".into(), json!(local(at)));
    }
    let since = if column == "waiting" || column == "queue" {
        int(&card["waiting_since"]).or(created)
    } else if column == "done" {
        None
    } else {
        int(&card["updated_at"]).or(created)
    };
    if let Some(at) = since {
        out.insert("since_local".into(), json!(local(at)));
        out.insert("for_s".into(), json!((now - at).max(0)));
    }
    if card["privileged"].as_i64() == Some(1) {
        out.insert("privileged".into(), json!(true));
    }
    if column == "done"
        && let Some(at) = int(&card["finished_at"])
    {
        out.insert("finished_local".into(), json!(local(at)));
        if let Some(start) = created {
            out.insert("took_s".into(), json!((at - start).max(0)));
        }
    }
    if let Some(cause) = card["cause"].as_str() {
        let mut wait = Map::new();
        wait.insert("cause".into(), json!(cause));
        if let Some(reason) = card["reason"].as_str().filter(|r| !r.trim().is_empty()) {
            wait.insert(
                "reason".into(),
                json!(reason.chars().take(300).collect::<String>()),
            );
        }
        if let Some(cards) = card["cards"].as_array().filter(|c| !c.is_empty()) {
            wait.insert("cards".into(), Value::Array(cards.clone()));
        }
        if let Some(until) = int(&card["until"]) {
            // A hold more than a year ahead is a hold without a date.
            if until - now <= 366 * 86_400 {
                wait.insert("until_local".into(), json!(local(until)));
            } else {
                wait.insert("open_ended".into(), json!(true));
            }
        }
        out.insert("wait".into(), Value::Object(wait));
    }
    Value::Object(out)
}

/// The agents' board of `snapshot` at `now`: `{"columns": [{key, count, cards}]}` in
/// [`COLUMNS`] order, the hive's order kept in each, at most [`MAX_DONE`] done cards.
pub fn columns(snapshot: &Value, now: i64, local: &dyn Fn(i64) -> String) -> Value {
    let mut split: Vec<(&str, Vec<Value>)> = COLUMNS.iter().map(|c| (*c, Vec::new())).collect();
    for hive_column in ["in_progress", "waiting", "done"] {
        for card in snapshot["columns"][hive_column]
            .as_array()
            .map_or(&[][..], Vec::as_slice)
        {
            let Some(key) = column_of(
                hive_column,
                card["state"].as_str().unwrap_or(""),
                card["cause"].as_str(),
            ) else {
                continue;
            };
            if let Some((_, list)) = split.iter_mut().find(|(k, _)| *k == key) {
                list.push(entry(card, key, now, local));
            }
        }
    }
    let columns: Vec<Value> = split
        .into_iter()
        .map(|(key, mut cards)| {
            let count = cards.len();
            if key == "done" {
                cards.truncate(MAX_DONE);
            }
            json!({"key": key, "count": count, "cards": cards})
        })
        .collect();
    json!({"now_local": local(now), "columns": columns})
}

/// `text` cut to `n` characters, with a mark of how many were left out.
fn cut(text: &str, n: usize) -> String {
    let count = text.chars().count();
    if count <= n {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(n).collect();
    out.push_str("\n… [+");
    out.push_str(&(count - n).to_string());
    out.push(']');
    out
}

/// The string at `value`, cut to `n` characters; none for no string or a blank one.
fn text(value: &Value, n: usize) -> Option<Value> {
    value
        .as_str()
        .filter(|t| !t.trim().is_empty())
        .map(|t| json!(cut(t, n)))
}

/// `keys` of `from` copied into `out` as they are, a null left out.
fn copy(out: &mut Map<String, Value>, from: &Value, keys: &[&str]) {
    for key in keys {
        if let Some(v) = from.get(*key).filter(|v| !v.is_null()) {
            out.insert((*key).into(), v.clone());
        }
    }
}

/// `key` of `from` as the install's wall time under `name`, when it is a time.
fn time(
    out: &mut Map<String, Value>,
    name: &str,
    from: &Value,
    key: &str,
    local: &dyn Fn(i64) -> String,
) {
    if let Some(at) = int(&from[key]) {
        out.insert(name.into(), json!(local(at)));
    }
}

/// Where a card stands in the hive's queue and what it waits for.
fn wait_view(q: &Value, now: i64, local: &dyn Fn(i64) -> String) -> Value {
    let mut wait = Map::new();
    copy(
        &mut wait,
        q,
        &["column", "position", "queue_length", "retry_streak"],
    );
    if let Some(w) = q["wait"].as_object() {
        let w = Value::Object(w.clone());
        copy(&mut wait, &w, &["cause", "badge", "cards"]);
        if let Some(r) = text(&w["reason"], MAX_LINE) {
            wait.insert("reason".into(), r);
        }
        if let Some(until) = int(&w["until"]) {
            if until - now <= 366 * 86_400 {
                wait.insert("until_local".into(), json!(local(until)));
            } else {
                wait.insert("open_ended".into(), json!(true));
            }
        }
    }
    time(&mut wait, "retry_local", q, "retry_at", local);
    time(&mut wait, "since_local", q, "waiting_since", local);
    for key in ["executor_wait", "budget_wait"] {
        if let Some(v) = q.get(key).filter(|v| !v.is_null()) {
            wait.insert(key.into(), json!(cut(&v.to_string(), 300)));
        }
    }
    Value::Object(wait)
}

/// A card's epic, children, the cards it waits on and those that wait on it, as id, state and
/// title.
fn links_view(l: &Value) -> Value {
    let brief = |v: &Value| -> Value {
        let mut m = Map::new();
        copy(&mut m, v, &["id", "state", "title"]);
        Value::Object(m)
    };
    let list = |v: &Value| -> Value {
        Value::Array(
            v.as_array()
                .map_or(&[][..], Vec::as_slice)
                .iter()
                .map(|x| {
                    if x.is_string() {
                        json!({"id": x})
                    } else {
                        brief(x)
                    }
                })
                .collect(),
        )
    };
    let mut links = Map::new();
    for key in ["children", "blocked_by", "blocks", "followups"] {
        let v = list(&l[key]);
        if v.as_array().is_some_and(|a| !a.is_empty()) {
            links.insert(key.into(), v);
        }
    }
    for key in ["parent", "followup_of", "series"] {
        match &l[key] {
            Value::String(id) => {
                links.insert(key.into(), json!({"id": id}));
            }
            v @ Value::Object(_) => {
                links.insert(key.into(), brief(v));
            }
            _ => {}
        }
    }
    Value::Object(links)
}

/// Every round of a card: its runs, gate, judge, events and verdict.
fn rounds_view(rounds: &Value, local: &dyn Fn(i64) -> String) -> Value {
    let rounds: Vec<Value> = rounds
        .as_array()
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(|r| {
            let mut round = Map::new();
            copy(&mut round, r, &["round"]);
            if let Some(v) = r["verdict"].as_object() {
                let v = Value::Object(v.clone());
                let mut m = Map::new();
                copy(&mut m, &v, &["result", "by", "detail"]);
                round.insert("verdict".into(), Value::Object(m));
            }
            let runs: Vec<Value> = r["runs"]
                .as_array()
                .map_or(&[][..], Vec::as_slice)
                .iter()
                .map(|run| {
                    let mut m = Map::new();
                    copy(
                        &mut m,
                        run,
                        &[
                            "role",
                            "member",
                            "vendor",
                            "model",
                            "effort",
                            "step",
                            "status",
                            "outcome",
                            "verdict",
                            "exit_code",
                            "duration_s",
                        ],
                    );
                    time(&mut m, "started_local", run, "started_at", local);
                    time(&mut m, "ended_local", run, "ended_at", local);
                    for key in ["error", "provider_failure"] {
                        if let Some(v) = text(&run[key], MAX_LINE) {
                            m.insert(key.into(), v);
                        }
                    }
                    if let Some(first) = run["report"]
                        .as_str()
                        .and_then(|t| t.lines().find(|l| !l.trim().is_empty()))
                    {
                        m.insert("result_line".into(), json!(cut(first.trim(), 400)));
                    }
                    Value::Object(m)
                })
                .collect();
            round.insert("runs".into(), Value::Array(runs));
            if let Some(g) = r["gate"].as_object() {
                let g = Value::Object(g.clone());
                let mut m = Map::new();
                copy(&mut m, &g, &["passed", "exit_code"]);
                if let Some(v) = text(&g["output"], MAX_LINE) {
                    m.insert("output".into(), v);
                }
                time(&mut m, "at_local", &g, "at", local);
                round.insert("gate".into(), Value::Object(m));
            }
            if let Some(j) = r["judge"].as_object() {
                let j = Value::Object(j.clone());
                let mut m = Map::new();
                copy(&mut m, &j, &["verdict"]);
                if let Some(v) = text(&j["reason"], MAX_TEXT) {
                    m.insert("reason".into(), v);
                }
                time(&mut m, "at_local", &j, "at", local);
                round.insert("judge".into(), Value::Object(m));
            }
            let events: Vec<Value> = r["events"]
                .as_array()
                .map_or(&[][..], Vec::as_slice)
                .iter()
                .map(|e| {
                    let mut m = Map::new();
                    copy(&mut m, e, &["kind"]);
                    time(&mut m, "at_local", e, "at", local);
                    if let Some(v) = text(&e["data"]["reason"], MAX_LINE) {
                        m.insert("reason".into(), v);
                    }
                    Value::Object(m)
                })
                .collect();
            if !events.is_empty() {
                round.insert("events".into(), Value::Array(events));
            }
            Value::Object(round)
        })
        .collect();
    Value::Array(rounds)
}

/// What a card's working heads do now: model, how long, what they wait on, their last actions.
fn heads_view(heads: &Value, local: &dyn Fn(i64) -> String) -> Value {
    let heads: Vec<Value> = heads
        .as_array()
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(|head| {
            let mut m = Map::new();
            copy(
                &mut m,
                head,
                &[
                    "role",
                    "round",
                    "vendor",
                    "model",
                    "effort",
                    "status",
                    "running_s",
                    "heartbeat_age_s",
                ],
            );
            let w = &head["waiting_on"];
            if w.is_object() {
                let mut on = Map::new();
                copy(&mut on, w, &["for_s", "pull_requests", "workflow_runs"]);
                if let Some(v) = text(&w["now"], 300).or_else(|| text(&w["command"], 300)) {
                    on.insert("command".into(), v);
                }
                m.insert("waiting_on".into(), Value::Object(on));
            }
            let actions = head["actions"].as_array().map_or(&[][..], Vec::as_slice);
            let skip = actions.len().saturating_sub(MAX_ACTIONS);
            let actions: Vec<Value> = actions[skip..]
                .iter()
                .map(|a| {
                    let mut m = Map::new();
                    copy(&mut m, a, &["kind"]);
                    if let Some(v) = text(&a["text"], 300) {
                        m.insert("text".into(), v);
                    }
                    time(&mut m, "at_local", a, "at", local);
                    Value::Object(m)
                })
                .collect();
            m.insert("actions".into(), Value::Array(actions));
            Value::Object(m)
        })
        .collect();
    Value::Array(heads)
}

/// The client's view of one card (the dashboard's card on the agents' board, read only): what
/// it is and where it stands, what waits on what, every round with its runs, gate and judge,
/// what the working heads do now, the steers and the report. Built field by field from the
/// hive's `inspect` (which masks credentials) and `file REPORT.md`: no prompt, process id,
/// unit, path or token count; every time the install's wall time.
pub fn card_view(read: &CardRead, now: i64, local: &dyn Fn(i64) -> String) -> Value {
    let ins = &read.inspect;
    let c = &ins["card"];
    let mut out = Map::new();
    out.insert("id".into(), ins["card_id"].clone());
    copy(
        &mut out,
        c,
        &[
            "title",
            "kind",
            "state",
            "wait_reason",
            "card_class",
            "step",
            "round",
            "review",
            "source",
            "created_by",
            "acceptance_kind",
            "result",
        ],
    );
    for (key, n) in [
        ("goal", MAX_TEXT),
        ("judge_criteria", MAX_TEXT),
        ("feedback", MAX_TEXT),
        ("block_reason", MAX_LINE),
        ("acceptance", MAX_LINE),
    ] {
        if let Some(v) = text(&c[key], n) {
            out.insert(key.into(), v);
        }
    }
    time(&mut out, "created_local", c, "created_at", local);
    time(&mut out, "updated_local", c, "updated_at", local);
    time(&mut out, "finished_local", c, "finished_at", local);
    if let Some(start) = int(&c["created_at"]) {
        let end = int(&c["finished_at"]).unwrap_or(now);
        out.insert("age_s".into(), json!((end - start).max(0)));
    }

    out.insert("wait".into(), wait_view(&ins["queue"], now, local));

    out.insert("links".into(), links_view(&ins["links"]));

    out.insert("rounds".into(), rounds_view(&ins["rounds"], local));

    out.insert("heads".into(), heads_view(&ins["heads"]["heads"], local));

    // The owner's and the secretary's steers.
    let steers: Vec<Value> = ins["steers"]
        .as_array()
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(|s| {
            let mut m = Map::new();
            copy(&mut m, s, &["by", "after_round", "delivery", "method"]);
            if let Some(v) = text(&s["text"], MAX_TEXT) {
                m.insert("text".into(), v);
            }
            Value::Object(m)
        })
        .collect();
    out.insert("steers".into(), Value::Array(steers));

    // The report: the workspace's REPORT.md, else the last report a run left in the hive.
    let report = match &read.report {
        Some(f) => f["text"].as_str().map(|t| {
            json!({"text": cut(t, MAX_REPORT), "truncated": f["truncated"].as_bool().unwrap_or(false),
                   "from": "file"})
        }),
        None => ins["rounds"]
            .as_array()
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .rev()
            .flat_map(|r| r["runs"].as_array().map_or(&[][..], Vec::as_slice).iter().rev())
            .find_map(|run| run["report"].as_str().filter(|t| !t.trim().is_empty()))
            .map(|t| json!({"text": cut(t, MAX_REPORT), "truncated": false, "from": "run"})),
    };
    if let Some(r) = report {
        out.insert("report".into(), r);
    }
    out.insert("now_local".into(), json!(local(now)));
    Value::Object(out)
}

/// Whether a card is the owner's work, not the hive's own housekeeping.
fn owners(card: &Value) -> bool {
    !matches!(card["card_class"].as_str(), Some("system" | "series_run"))
}

/// Home's "done today": the owner's cards the hive finished on the owner's day `today`
/// (`day_of` gives the logical day of a Unix time), newest first.
pub fn done_today(snapshot: &Value, today: &str, day_of: &dyn Fn(i64) -> String) -> Value {
    let mut list: Vec<(i64, Value)> = snapshot["columns"]["done"]
        .as_array()
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .filter(|card| owners(card))
        .filter_map(|card| {
            let at = int(&card["finished_at"])?;
            (day_of(at) == today).then(|| (at, card.clone()))
        })
        .collect();
    list.sort_by_key(|a| std::cmp::Reverse(a.0));
    Value::Array(
        list.into_iter()
            .take(MAX_HOME)
            .map(|(_, card)| json!({"id": card["id"], "title": card["title"], "kind": "card"}))
            .collect(),
    )
}

/// Whether an open series of the hive's `series` list is one Home shows: a plugin's schedule
/// (`source` `plugin:<name>`) or a reminder series (a `reminder` text), the owner's either way.
fn owners_series(series: &Value) -> bool {
    series["source"]
        .as_str()
        .is_some_and(|s| s.starts_with("plugin:"))
        || series["reminder"]
            .as_str()
            .is_some_and(|r| !r.trim().is_empty())
}

/// Home's "next": the owner's cards the hive holds until a time within [`HORIZON_S`] of `now`,
/// and the next start of each owner's open series (`owners_series`) within it, soonest first,
/// each with that time as the install's wall time.
pub fn next(snapshot: &Value, now: i64, local: &dyn Fn(i64) -> String) -> Value {
    let within = |at: i64| at > now && at - now <= HORIZON_S;
    let cards = snapshot["columns"]["waiting"]
        .as_array()
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .filter(|card| owners(card) && card["cause"] == "hold")
        .filter_map(|card| {
            let until = int(&card["until"])?;
            within(until).then_some((until, card, "card"))
        });
    let series = snapshot["series"]
        .as_array()
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .filter(|series| owners_series(series))
        .filter_map(|series| {
            let at = int(&series["next_start"])?;
            within(at).then_some((at, series, "series"))
        });
    let mut list: Vec<(i64, &Value, &str)> = cards.chain(series).collect();
    list.sort_by_key(|a| a.0);
    Value::Array(
        list.into_iter()
            .take(MAX_HOME)
            .map(|(at, card, kind)| {
                json!({"id": card["id"], "title": card["title"], "kind": kind, "at_local": local(at)})
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(t: i64) -> String {
        format!("T{t}")
    }

    fn snapshot() -> Value {
        json!({"now": 1000.5, "done_window_s": 172_800, "archive": [], "columns": {
            "in_progress": [
                {"id": "h_00000001", "title": "runs", "state": "running", "card_class": "owner_task",
                 "step": 3, "round": 1, "created_at": 100.0, "updated_at": 400.0},
                {"id": "h_00000002", "title": "checked", "state": "check", "card_class": "owner_task",
                 "step": 2, "round": 2, "created_at": 200.0, "updated_at": 900.0}],
            "waiting": [
                {"id": "h_00000003", "title": "queued", "state": "queued", "card_class": "owner_task",
                 "created_at": 300.0, "badge": "slot", "cause": "queue", "reason": null, "cards": [],
                 "until": null, "waiting_since": 950.0},
                {"id": "h_00000004", "title": "held", "state": "created", "card_class": "owner_task",
                 "created_at": 50.0, "badge": "external", "cause": "hold", "reason": null, "cards": [],
                 "until": 5000.0, "waiting_since": 60.0},
                {"id": "h_00000005", "title": "forever", "state": "created", "card_class": "owner_task",
                 "created_at": 50.0, "badge": "external", "cause": "hold", "reason": null, "cards": [],
                 "until": 999_999_999.0, "waiting_since": 60.0},
                {"id": "h_00000006", "title": "deps", "state": "blocked", "card_class": "owner_task",
                 "created_at": 70.0, "badge": "card", "cause": "dependency", "reason": "x",
                 "cards": ["h_00000001"], "until": null, "waiting_since": 80.0},
                {"id": "h_00000007", "title": "sys", "state": "created", "card_class": "system",
                 "created_at": 50.0, "badge": "external", "cause": "hold", "reason": null, "cards": [],
                 "until": 3000.0, "waiting_since": 60.0}],
            "done": [
                {"id": "h_00000008", "title": "today", "state": "done", "card_class": "owner_task",
                 "created_at": 10.0, "finished_at": 990.0},
                {"id": "h_00000009", "title": "yesterday", "state": "done", "card_class": "owner_task",
                 "created_at": 10.0, "finished_at": 20.0},
                {"id": "h_0000000a", "title": "housekeeping", "state": "done", "card_class": "system",
                 "created_at": 10.0, "finished_at": 995.0}]}})
    }

    #[test]
    fn five_columns_split_by_state_and_cause() {
        let board = columns(&snapshot(), 1000, &local);
        let keys: Vec<&str> = board["columns"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["key"].as_str().unwrap())
            .collect();
        assert_eq!(keys, COLUMNS);
        let ids = |i: usize| -> Vec<String> {
            board["columns"][i]["cards"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c["id"].as_str().unwrap().to_owned())
                .collect()
        };
        assert_eq!(ids(0), ["h_00000003"]);
        assert_eq!(ids(1), ["h_00000001"]);
        assert_eq!(
            ids(2),
            ["h_00000004", "h_00000005", "h_00000006", "h_00000007"]
        );
        assert_eq!(ids(3), ["h_00000002"]);
        assert_eq!(ids(4), ["h_00000008", "h_00000009", "h_0000000a"]);
        let working = &board["columns"][1]["cards"][0];
        assert_eq!(working["since_local"], "T400");
        assert_eq!(working["for_s"], 600);
        let held = &board["columns"][2]["cards"][0];
        assert_eq!(held["wait"]["cause"], "hold");
        assert_eq!(held["wait"]["until_local"], "T5000");
        assert_eq!(held["for_s"], 940);
        assert_eq!(board["columns"][2]["cards"][1]["wait"]["open_ended"], true);
        assert_eq!(
            board["columns"][2]["cards"][2]["wait"]["cards"],
            json!(["h_00000001"])
        );
        let done = &board["columns"][4]["cards"][0];
        assert_eq!(done["finished_local"], "T990");
        assert_eq!(done["took_s"], 980);
        assert!(done.get("for_s").is_none());
    }

    #[test]
    fn a_privileged_card_carries_its_label_and_another_none() {
        let mut snap = snapshot();
        snap["columns"]["in_progress"][0]["privileged"] = json!(1);
        snap["columns"]["in_progress"][1]["privileged"] = json!(0);
        let board = columns(&snap, 1000, &local);
        assert_eq!(board["columns"][1]["cards"][0]["privileged"], true);
        assert!(board["columns"][3]["cards"][0].get("privileged").is_none());
    }

    #[test]
    fn home_lists_only_the_owners_cards() {
        let day_of = |t: i64| if t >= 500 { "today" } else { "before" }.to_owned();
        let done = done_today(&snapshot(), "today", &day_of);
        assert_eq!(
            done,
            json!([{"id": "h_00000008", "title": "today", "kind": "card"}])
        );
        let next = next(&snapshot(), 1000, &local);
        assert_eq!(
            next,
            json!([{"id": "h_00000004", "title": "held", "kind": "card", "at_local": "T5000"}])
        );
    }

    #[test]
    fn next_adds_the_owners_series_within_two_weeks() {
        let mut snap = snapshot();
        snap["series"] = json!([
            {"id": "h_000000a1", "title": "Питание: что вы ели?", "source": "plugin:nutrition",
             "reminder": "Что вы ели?", "next_start": 2000.0},
            {"id": "h_000000a2", "title": "Позвонить маме", "source": "msg:1", "reminder": "Позвони маме",
             "next_start": 6000.0},
            {"id": "h_000000a3", "title": "Утренняя сводка", "source": "cron:1", "reminder": null,
             "next_start": 1500.0},
            {"id": "h_000000a4", "title": "Питание: итоги", "source": "plugin:nutrition", "reminder": "Итоги",
             "next_start": 1_210_601.0},
            {"id": "h_000000a5", "title": "без времени", "source": "plugin:x", "reminder": "x", "next_start": null}]);
        let next = next(&snap, 1000, &local);
        assert_eq!(
            next,
            json!([
                {"id": "h_000000a1", "title": "Питание: что вы ели?", "kind": "series", "at_local": "T2000"},
                {"id": "h_00000004", "title": "held", "kind": "card", "at_local": "T5000"},
                {"id": "h_000000a2", "title": "Позвонить маме", "kind": "series", "at_local": "T6000"}])
        );
    }

    #[test]
    fn an_unknown_column_is_left_out() {
        assert_eq!(column_of("archive", "done", None), None);
        assert_eq!(column_of("in_progress", "review", None), Some("check"));
        assert_eq!(
            column_of("waiting", "queued", Some("retry")),
            Some("waiting")
        );
    }

    /// What `inspect <id> --json --no-github` gives of a card in its second round: a first
    /// round the judge sent back, a working head, a steer.
    pub(crate) fn inspected() -> Value {
        json!({"version": 1, "now": 1000.0, "card_id": "h_0000abcd",
            "card": {"title": "Доска: карточки открываются", "kind": "task", "card_class": "owner_task",
                "owner_visible": 1, "state": "running", "wait_reason": null, "round": 2, "step": 4,
                "review": 0, "priority": 100, "tag": null, "source": "msg:1", "created_by": "secretary",
                "created_at": 100.0, "updated_at": 900.0, "finished_at": null,
                "acceptance": "test -s REPORT.md", "acceptance_kind": "judge",
                "judge_criteria": "PR merged", "block_reason": null, "result": null, "assignee": null,
                "executor": null, "model": null, "effort": null, "workdir": "/srv/hive/cards/h_0000abcd",
                "goal": "Карточки доски открываются", "feedback": "1. Нет скриншота"},
            "links": {"parent": "h_0000eeee", "children": [], "followup_of": null, "followups": [],
                "blocked_by": [], "blocks": [{"id": "h_0000ffff", "state": "blocked"}], "series": null},
            "rounds": [
                {"round": 1, "runs": [{"run_id": 7, "role": "worker", "member": null, "vendor": "claude",
                    "model": "m-1", "effort": "high", "step": 4, "status": "exited", "unit": "hive-run-7",
                    "run_dir": "/srv/hive/cards/h_0000abcd/.hive/r1", "started_at": 200.0, "ended_at": 500.0,
                    "duration_s": 300.0, "exit_code": 0, "outcome": "ok", "verdict": null, "error": null,
                    "provider_failure": null, "tokens_in": 10, "tokens_out": 2, "report_file": "REPORT.md",
                    "report": "\nRESULT: done — first\nmore"}],
                 "gate": {"command": "test -s REPORT.md", "passed": true, "exit_code": 0, "output": "",
                    "at": 510.0, "duration_s": 0.01},
                 "judge": {"verdict": "rework", "route": "hive-judge", "reason": "1. Нет скриншота", "at": 520.0},
                 "events": [{"kind": "retry", "at": 521.0, "actor": "dispatcher",
                    "data": {"round": 1, "reason": "judge rework"}}],
                 "verdict": {"result": "FAIL", "by": "judge", "detail": "rework"}},
                {"round": 2, "runs": [{"run_id": 9, "role": "worker", "member": null, "vendor": "claude",
                    "model": "m-1", "effort": "high", "step": 4, "status": "running", "unit": "hive-run-9",
                    "run_dir": "/srv/x", "started_at": 600.0, "ended_at": null, "duration_s": null,
                    "exit_code": null, "outcome": null, "verdict": null, "error": null,
                    "provider_failure": null, "tokens_in": null, "tokens_out": null,
                    "report_file": "REPORT.md", "report": null}],
                 "gate": null, "judge": null, "events": [], "verdict": null}],
            "heads": {"heads": [{"run_id": 9, "role": "worker", "round": 2, "vendor": "claude",
                "model": "m-1", "effort": "high", "status": "running", "unit": "hive-run-9", "pid": 42,
                "started_at": 600.0, "running_s": 400.0, "heartbeat_age_s": 1.0,
                "commands": [{"pid": 43, "cmdline": "gh pr checks 5 --watch", "age_s": 60.0}],
                "pull_requests": [], "workflow_runs": [],
                "waiting_on": {"unit": "hive-run-9", "command": "gh pr checks 5 --watch",
                    "now": "gh pr checks 5 --watch", "for_s": 60.0, "linked_units": [],
                    "pull_requests": [5], "workflow_runs": []},
                "actions": [{"at": 990.0, "kind": "tool", "text": "Bash: cargo test"}],
                "log": {"size": 1, "updated_at": 999.0}}], "gate_jobs": [], "repos": []},
            "queue": {"column": "in_progress", "wait": null, "admission_class": "owner",
                "not_before": null, "retry_at": null, "retry_streak": 0, "executor_wait": null,
                "budget_wait": null},
            "steers": [{"id": 3, "by": "secretary", "text": "Снимок 1440×900", "after_round": 1,
                "delivery": "delivered", "method": "live", "reason": null, "run": 9}],
            "deliveries": [], "files": {"workdir": "/srv/hive/cards/h_0000abcd", "entries": []}})
    }

    #[test]
    fn the_card_view_gives_rounds_judge_report_and_steers_and_no_internals() {
        let read = CardRead {
            inspect: inspected(),
            report: Some(json!({"path": "REPORT.md", "size": 20, "offset": 0,
                "text": "RESULT: done — second\n", "truncated": false})),
        };
        let v = card_view(&read, 1000, &local);
        assert_eq!(v["id"], "h_0000abcd");
        assert_eq!(v["title"], "Доска: карточки открываются");
        assert_eq!(v["state"], "running");
        assert_eq!(v["goal"], "Карточки доски открываются");
        assert_eq!(v["feedback"], "1. Нет скриншота");
        assert_eq!(v["created_local"], "T100");
        assert_eq!(v["age_s"], 900);
        assert_eq!(v["wait"]["column"], "in_progress");
        assert_eq!(v["links"]["parent"], json!({"id": "h_0000eeee"}));
        assert_eq!(
            v["links"]["blocks"],
            json!([{"id": "h_0000ffff", "state": "blocked"}])
        );
        let r1 = &v["rounds"][0];
        assert_eq!(
            r1["verdict"],
            json!({"result": "FAIL", "by": "judge", "detail": "rework"})
        );
        assert_eq!(
            r1["judge"],
            json!({"verdict": "rework", "reason": "1. Нет скриншота", "at_local": "T520"})
        );
        assert_eq!(
            r1["gate"],
            json!({"passed": true, "exit_code": 0, "at_local": "T510"})
        );
        assert_eq!(r1["runs"][0]["model"], "m-1");
        assert_eq!(r1["runs"][0]["started_local"], "T200");
        assert_eq!(r1["runs"][0]["result_line"], "RESULT: done — first");
        assert_eq!(r1["events"][0]["kind"], "retry");
        assert!(v["rounds"][1].get("verdict").is_none());
        let head = &v["heads"][0];
        assert_eq!(head["waiting_on"]["pull_requests"], json!([5]));
        assert_eq!(head["waiting_on"]["command"], "gh pr checks 5 --watch");
        assert_eq!(head["actions"][0]["text"], "Bash: cargo test");
        assert_eq!(v["steers"][0]["text"], "Снимок 1440×900");
        assert_eq!(v["report"]["text"], "RESULT: done — second\n");
        assert_eq!(v["report"]["from"], "file");
        // Field by field: no workspace path, unit, pid, run directory or token count leaves.
        let all = v.to_string();
        for internal in [
            "/srv/",
            "hive-run-",
            "\"pid\"",
            "run_dir",
            "tokens_",
            "workdir",
            "_at\"",
        ] {
            assert!(!all.contains(internal), "{internal} in {all}");
        }
    }

    #[test]
    fn without_report_md_the_last_runs_report_is_shown_and_long_texts_are_cut() {
        let mut inspect = inspected();
        inspect["card"]["goal"] = json!("я".repeat(MAX_TEXT + 5));
        let v = card_view(
            &CardRead {
                inspect,
                report: None,
            },
            1000,
            &local,
        );
        assert_eq!(v["report"]["from"], "run");
        assert_eq!(v["report"]["text"], "\nRESULT: done — first\nmore");
        let goal = v["goal"].as_str().unwrap();
        assert!(goal.ends_with("… [+5]"), "{}", &goal[goal.len() - 20..]);
    }
}
