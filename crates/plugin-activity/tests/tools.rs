//! The activity program on a scratch store with the package of this repository (ADR-0141,
//! ADR-0147, eval `plugin.activity.zeros`): no kind shipped, a new kind only after the owner's
//! yes, an amount never guessed, a duplicate within five minutes refused, an empty day 0, goals by
//! day and week with their state, the week and the period by kind, corrections and the form of
//! Settings → Plugins. Fictional data only.

#![allow(missing_docs, clippy::unwrap_used, clippy::too_many_lines)]

use std::path::{Path, PathBuf};

use paseka_contracts::generated::c12::{
    Context, ContextLang, DatedValue, GoalState, Op, RefusalCode, Request, RequestFace,
    RequestType, Response,
};
use paseka_plugin_activity::time;
use serde_json::{Map, Value, json};

/// The program's response to `request`; these tools call no host tool.
fn handle(request: &Request) -> Response {
    paseka_plugin_activity::handle(request, &mut |tool, _| {
        panic!("{tool}: no host call expected")
    })
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("paseka-activity-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn package() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/activity")
}

/// 2026-01-15 (a Thursday) 09:00 UTC.
fn now() -> u64 {
    u64::try_from(time::days_from_civil(2026, 1, 15) * 86_400 + 9 * 3600).unwrap()
}

struct Store {
    dir: Scratch,
    lang: ContextLang,
}

impl Store {
    fn new(tag: &str) -> Self {
        Self::with_lang(tag, ContextLang::Ru)
    }

    fn with_lang(tag: &str, lang: ContextLang) -> Self {
        let store = Self {
            dir: Scratch::new(tag),
            lang,
        };
        assert!(store.op(Op::Migrate).ok, "migrate");
        assert!(store.op(Op::Seed).ok, "seed");
        store
    }

    fn request(&self, op: Op, tool: Option<&str>, args: Value) -> Request {
        Request {
            r#type: RequestType::Request,
            id: "test".to_owned(),
            op,
            tool: tool.map(str::to_owned),
            args: match args {
                Value::Object(map) => Some(map),
                _ => None,
            },
            context: Context {
                day: "2026-01-15".to_owned(),
                now: now(),
                tz: "Etc/UTC".to_owned(),
                utc_offset: 0,
                day_start: "02:00".to_owned(),
                lang: self.lang,
            },
            package: package().display().to_string(),
            store: self.dir.0.display().to_string(),
            settings: Map::new(),
            dated: None,
            face: RequestFace::Agent,
            event: None,
            on_behalf_of: None,
            may_call: true,
            broker: None,
            secrets: None,
            subscribed: None,
        }
    }

    fn op(&self, op: Op) -> Response {
        handle(&self.request(op, None, json!({})))
    }

    fn call(&self, tool: &str, args: Value) -> Response {
        handle(&self.request(Op::Call, Some(tool), args))
    }

    fn ok(&self, tool: &str, args: Value) -> Value {
        let r = self.call(tool, args);
        assert!(r.ok, "{tool}: {:?}", r.refusal);
        r.result.unwrap()
    }

    fn refused(&self, tool: &str, args: Value) -> (RefusalCode, String) {
        let r = self.call(tool, args);
        assert!(!r.ok, "{tool} was accepted: {:?}", r.result);
        let refusal = r.refusal.unwrap();
        (refusal.code, refusal.message)
    }

    fn count(&self, sql: &str) -> i64 {
        let conn = rusqlite::Connection::open(self.dir.0.join("store.sqlite")).unwrap();
        conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    fn kind(&self, name: &str, unit: &str, aggregate: &str) {
        let saved = self.ok(
            "activity_kind_upsert",
            json!({"name": name, "unit": unit, "aggregate": aggregate}),
        );
        assert_eq!(saved["created"], json!(true), "{saved}");
    }
}

fn live_entries(s: &Store) -> i64 {
    s.count("SELECT COUNT(*) FROM entry WHERE deleted = 0")
}

#[test]
fn the_package_ships_no_kind() {
    let s = Store::new("no-kind");
    assert_eq!(s.op(Op::Seed).result.unwrap()["kinds_added"], json!(0));
    let kinds = s.ok("activity_kinds", json!({}));
    // Only the built-in "Steps" is offered to turn on (ADR-0152); no kind is stored.
    let items = kinds["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{kinds}");
    assert_eq!(items[0]["id"], Value::Null);
    assert_eq!(items[0]["name"], json!("Шаги"));
    assert_eq!(items[0]["builtin"], json!("steps"));
    assert_eq!(items[0]["unit"], json!("steps"));
    assert_eq!(s.count("SELECT COUNT(*) FROM kind"), 0);
}

#[test]
fn a_new_kind_is_a_question_until_the_owner_says_yes() {
    let s = Store::new("new-kind");
    let asked = s.ok(
        "activity_log",
        json!({"words": "сделал 20 приседаний", "kind": "приседания", "amount": "20"}),
    );
    assert_eq!(asked["logged"], Value::Null);
    let question = asked["asked"]["question"].as_str().unwrap().to_owned();
    assert!(question.contains("приседания"), "{question}");
    assert!(question.contains("раз"), "{question}");
    assert_eq!(s.count("SELECT COUNT(*) FROM kind"), 0);
    assert_eq!(live_entries(&s), 0);

    let open = s.ok("activity_waiting", json!({}));
    assert_eq!(open["open"].as_array().unwrap().len(), 1);
    let id = open["open"][0]["id"].clone();
    let options = open["open"][0]["options"].clone();
    assert_eq!(options, json!(["Создать и записать", "Не создавать"]));

    let answered = s.ok(
        "activity_waiting",
        json!({"answer": {"id": id, "option": "Создать и записать"}}),
    );
    assert_eq!(answered["answered"]["applied"], json!(true), "{answered}");
    assert_eq!(answered["answered"]["logged"]["kind"], json!("приседания"));
    assert_eq!(answered["answered"]["logged"]["amount"], json!(20));
    assert_eq!(answered["open"], json!([]));
    assert_eq!(s.count("SELECT COUNT(*) FROM kind"), 1);
    assert_eq!(live_entries(&s), 1);

    let (code, _) = s.refused(
        "activity_waiting",
        json!({"answer": {"id": id, "option": "Создать и записать"}}),
    );
    assert_eq!(code, RefusalCode::Conflict);
    assert_eq!(live_entries(&s), 1);
}

#[test]
fn a_no_to_a_new_kind_stores_nothing() {
    let s = Store::new("new-kind-no");
    let asked = s.ok(
        "activity_log",
        json!({"words": "планка 2 минуты", "kind": "планка", "amount": 2, "unit": "мин", "aggregate": "max"}),
    );
    let id = asked["asked"]["id"].clone();
    let answered = s.ok(
        "activity_waiting",
        json!({"answer": {"id": id, "text": "нет, не надо"}}),
    );
    assert_eq!(answered["answered"]["applied"], json!(false));
    assert_eq!(s.count("SELECT COUNT(*) FROM kind"), 0);
    assert_eq!(live_entries(&s), 0);

    // A yes in the owner's words creates it with the unit and aggregate proposed.
    let asked = s.ok(
        "activity_log",
        json!({"words": "планка 2 минуты", "kind": "планка", "amount": 2, "unit": "мин", "aggregate": "max"}),
    );
    let id = asked["asked"]["id"].clone();
    s.ok(
        "activity_waiting",
        json!({"answer": {"id": id, "text": "Да"}}),
    );
    let kinds = s.ok("activity_kinds", json!({}));
    assert_eq!(kinds["items"][0]["name"], json!("планка"));
    assert_eq!(kinds["items"][0]["unit"], json!("min"));
    assert_eq!(kinds["items"][0]["aggregate"], json!("max"));
}

#[test]
fn an_amount_is_never_guessed() {
    let s = Store::new("amount");
    s.kind("отжимания", "раз", "sum");
    let asked = s.ok(
        "activity_log",
        json!({"words": "сделал отжимания", "kind": "отжимания"}),
    );
    assert_eq!(asked["logged"], Value::Null);
    assert_eq!(live_entries(&s), 0);
    let id = asked["asked"]["id"].clone();
    let (code, _) = s.refused(
        "activity_waiting",
        json!({"answer": {"id": id, "text": "не помню"}}),
    );
    assert_eq!(code, RefusalCode::Invalid);
    assert_eq!(live_entries(&s), 0);
    let answered = s.ok(
        "activity_waiting",
        json!({"answer": {"id": id, "text": "25"}}),
    );
    assert_eq!(answered["answered"]["logged"]["amount"], json!(25));
    assert_eq!(live_entries(&s), 1);
    for bad in [
        json!("0"),
        json!("-5"),
        json!("1.2345"),
        json!("10,000"),
        json!("много"),
    ] {
        let (code, _) = s.refused(
            "activity_log",
            json!({"words": "x", "kind": "отжимания", "amount": bad}),
        );
        assert_eq!(code, RefusalCode::Invalid, "{bad}");
    }
}

#[test]
fn equal_entries_more_than_five_minutes_apart_are_both_stored() {
    let s = Store::new("two-sets");
    s.kind("отжимания", "count", "sum");
    s.ok(
        "activity_log",
        json!({"words": "сделал 11 отжиманий", "kind": "отжимания", "amount": 11, "at": "08:00"}),
    );
    // Thirty-three minutes later: a second set of the same exercise, not a repeated delivery.
    let second = s.ok(
        "activity_log",
        json!({"words": "ещё 11 отжиманий", "kind": "отжимания", "amount": 11, "at": "08:33"}),
    );
    assert_eq!(second["logged"]["words"], json!("ещё 11 отжиманий"));
    assert_eq!(live_entries(&s), 2);
    // One minute after the second set is a repeated delivery of it: refused.
    let (code, message) = s.refused(
        "activity_log",
        json!({"words": "ещё 11 отжиманий", "kind": "отжимания", "amount": 11, "at": "08:34"}),
    );
    assert_eq!(code, RefusalCode::Duplicate, "{message}");
    assert_eq!(live_entries(&s), 2);
}

#[test]
fn a_duplicate_within_five_minutes_is_refused_and_an_empty_day_is_zero() {
    let s = Store::new("dup");
    s.kind("отжимания", "count", "sum");
    let logged = s.ok(
        "activity_log",
        json!({"words": "сделал 30 отжиманий", "kind": "отжимания", "amount": 30}),
    );
    assert_eq!(logged["logged"]["words"], json!("сделал 30 отжиманий"));
    assert_eq!(logged["logged"]["day"], json!("2026-01-15"));
    assert_eq!(logged["progress"]["value"], json!(30));
    let (code, message) = s.refused(
        "activity_log",
        json!({"words": "сделал 30 отжиманий", "kind": "отжимания", "amount": "30", "at": "08:59"}),
    );
    assert_eq!(code, RefusalCode::Duplicate, "{message}");
    assert_eq!(live_entries(&s), 1);
    s.ok(
        "activity_log",
        json!({"words": "ещё 30", "kind": "отжимания", "amount": "30", "at": "08:30", "force": true}),
    );
    s.ok(
        "activity_log",
        json!({"words": "30 утром", "kind": "отжимания", "amount": "30", "at": "07:00"}),
    );
    let day = s.ok("activity_day", json!({}));
    assert_eq!(
        day["values"],
        json!([{"kind": "отжимания", "value": 90, "unit": "раз"}])
    );
    assert_eq!(day["entries"].as_array().unwrap().len(), 3);
    assert_eq!(day["entries"][0]["detail"], json!("30 раз · отжимания"));
    // A day without an entry is 0, never unknown.
    let empty = s.ok("activity_day", json!({"day": "2026-01-10"}));
    assert_eq!(empty["values"][0]["value"], json!(0));
    assert_eq!(empty["entries"], json!([]));
    // An entry before the day start belongs to the day before.
    let early = s.ok(
        "activity_log",
        json!({"words": "ночью 10", "kind": "отжимания", "amount": 10, "at": "2026-01-15 01:30"}),
    );
    assert_eq!(early["logged"]["day"], json!("2026-01-14"));
}

#[test]
fn goals_by_day_and_week_have_their_state() {
    let s = Store::new("goals");
    s.kind("отжимания", "count", "sum");
    s.kind("шаги", "steps", "sum");
    let (code, _) = s.refused(
        "activity_goal_set",
        json!({"kind": "отжимания", "period": "month", "min": 1000}),
    );
    assert_eq!(code, RefusalCode::Invalid);
    let (code, _) = s.refused(
        "activity_goal_set",
        json!({"kind": "приседания", "period": "day", "min": 10}),
    );
    assert_eq!(code, RefusalCode::NotFound);
    s.ok(
        "activity_goal_set",
        json!({"kind": "отжимания", "period": "day", "min": 100}),
    );
    s.ok(
        "activity_goal_set",
        json!({"kind": "шаги", "period": "week", "min": "50000"}),
    );
    let day = s.ok("activity_day", json!({}));
    assert_eq!(day["stats"].as_array().unwrap().len(), 2);
    assert_eq!(day["stats"][0]["title"], json!("Отжимания за день"));
    assert_eq!(
        day["stats"][0]["stat"],
        json!({"value": 0, "target": {"min": 100}, "state": "under", "unit": "раз"})
    );
    assert_eq!(day["stats"][1]["title"], json!("Шаги за неделю"));

    let logged = s.ok(
        "activity_log",
        json!({"words": "сделал 30 отжиманий", "kind": "отжимания", "amount": 30}),
    );
    let goal = &logged["progress"]["goals"][0];
    assert_eq!(goal["value"], json!(30));
    assert_eq!(goal["remaining"], json!(70));
    assert_eq!(goal["state"], json!("under"));
    // The week runs from Monday 2026-01-12: steps on Monday and today add up.
    s.ok(
        "activity_log",
        json!({"words": "8000 шагов", "kind": "шаги", "amount": 8000, "at": "2026-01-12 20:00"}),
    );
    s.ok(
        "activity_log",
        json!({"words": "10 000 шагов", "kind": "шаги", "amount": "10 000"}),
    );
    // The Sunday before is another week.
    s.ok(
        "activity_log",
        json!({"words": "9000 шагов", "kind": "шаги", "amount": 9000, "at": "2026-01-11 20:00"}),
    );
    let goals = s.ok("activity_goals", json!({}));
    assert_eq!(goals["day"], json!("2026-01-15"));
    let items = goals["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(
        items[1],
        json!({"id": items[1]["id"], "label": "шаги", "period": "week", "unit": "шагов",
               "value": 18000, "min": 50000, "state": "under", "remaining": 32000, "pace": true})
    );
    s.ok(
        "activity_log",
        json!({"words": "70 отжиманий", "kind": "отжимания", "amount": 70, "at": "07:00"}),
    );
    let goals = s.ok("activity_goals", json!({}));
    assert_eq!(goals["items"][0]["state"], json!("met"));
    assert_eq!(goals["items"][0]["remaining"], json!(0));
    // A maximum over the value is over.
    s.ok(
        "activity_goal_set",
        json!({"kind": "отжимания", "period": "day", "min": 50, "max": 80}),
    );
    let goals = s.ok("activity_goals", json!({}));
    assert_eq!(goals["items"][0]["state"], json!("over"));
    let (code, _) = s.refused(
        "activity_goal_set",
        json!({"kind": "отжимания", "period": "day", "min": 90, "max": 80}),
    );
    assert_eq!(code, RefusalCode::Invalid);
    // A cleared goal leaves the stats; a past day keeps the goal it had.
    s.ok(
        "activity_goal_set",
        json!({"kind": "отжимания", "period": "day", "clear": true}),
    );
    let day = s.ok("activity_day", json!({}));
    assert_eq!(day["stats"].as_array().unwrap().len(), 1);
    s.ok(
        "activity_goal_set",
        json!({"kind": "шаги", "period": "day", "min": 5000, "from": "2026-01-10"}),
    );
    s.ok(
        "activity_goal_set",
        json!({"kind": "шаги", "period": "day", "min": 8000, "from": "2026-01-14"}),
    );
    let before = s.ok("activity_goals", json!({"day": "2026-01-12"}));
    let mins: Vec<Value> = before["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["period"] == json!("day"))
        .map(|i| i["min"].clone())
        .collect();
    assert_eq!(mins, vec![json!(5000)]);
    let today = s.ok("activity_goals", json!({}));
    assert!(
        today["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["period"] == json!("day")
                && i["min"] == json!(8000)
                && i["state"] == json!("met"))
    );
}

#[test]
fn the_week_and_the_period_by_kind() {
    let s = Store::new("period");
    let empty = s.ok("activity_period", json!({"week": true}));
    assert_eq!(empty["days"], json!([]));
    s.kind("отжимания", "count", "sum");
    s.kind("бег", "km", "max");
    s.ok(
        "activity_log",
        json!({"words": "пробежал 5 км", "kind": "бег", "amount": 5, "at": "2026-01-13 08:00"}),
    );
    s.ok(
        "activity_log",
        json!({"words": "пробежал 7,5 км", "kind": "бег", "amount": "7,5", "at": "2026-01-14 08:00"}),
    );
    s.ok(
        "activity_log",
        json!({"words": "ещё 3 км", "kind": "бег", "amount": "3", "at": "2026-01-14 19:00"}),
    );
    s.ok(
        "activity_log",
        json!({"words": "30 отжиманий", "kind": "отжимания", "amount": 30}),
    );
    let week = s.ok("activity_period", json!({"to": "2026-01-15", "week": true}));
    assert_eq!(week["from"], json!("2026-01-12"));
    assert_eq!(week["to"], json!("2026-01-15"));
    assert_eq!(week["metrics"], json!(["Отжимания, раз", "Бег, км"]));
    let days = week["days"].as_array().unwrap();
    assert_eq!(days.len(), 4);
    assert_eq!(
        days[0]["totals"],
        json!({"Отжимания, раз": 0, "Бег, км": 0})
    );
    // A `max` kind's day is its best entry, and its week its best day.
    assert_eq!(days[2]["totals"]["Бег, км"], json!(7.5));
    assert_eq!(week["sums"], json!({"Отжимания, раз": 30, "Бег, км": 7.5}));
    // A past week runs to its Sunday.
    let past = s.ok("activity_period", json!({"to": "2026-01-07", "week": true}));
    assert_eq!(past["from"], json!("2026-01-05"));
    assert_eq!(past["to"], json!("2026-01-11"));
    let month = s.ok("activity_period", json!({"to": "2026-01-15", "days": 30}));
    assert_eq!(month["days"].as_array().unwrap().len(), 30);
    assert_eq!(month["from"], json!("2025-12-17"));
    let (code, _) = s.refused("activity_period", json!({"days": 0}));
    assert_eq!(code, RefusalCode::Invalid);
}

#[test]
fn the_week_table_carries_each_goals_state_by_day_and_for_the_week() {
    let s = Store::new("period-states");
    s.kind("отжимания", "count", "sum");
    s.kind("бег", "km", "max");
    s.ok(
        "activity_goal_set",
        json!({"kind": "отжимания", "period": "day", "min": 20, "from": "2026-01-05"}),
    );
    s.ok(
        "activity_goal_set",
        json!({"kind": "отжимания", "period": "week", "min": 100, "from": "2026-01-05"}),
    );
    s.ok(
        "activity_log",
        json!({"words": "25 отжиманий", "kind": "отжимания", "amount": 25, "at": "2026-01-13 08:00"}),
    );
    s.ok(
        "activity_log",
        json!({"words": "пробежал 5 км", "kind": "бег", "amount": 5, "at": "2026-01-13 09:00"}),
    );
    let week = s.ok("activity_period", json!({"to": "2026-01-15", "week": true}));
    let days = week["days"].as_array().unwrap();
    // Monday without an entry is 0, under its day goal; Tuesday met; a kind without a goal has no state.
    assert_eq!(days[0]["states"], json!({"Отжимания, раз": "under"}));
    assert_eq!(days[1]["states"], json!({"Отжимания, раз": "met"}));
    // The week's goal judged on the last day shown: 25 of 100.
    assert_eq!(week["sums_states"], json!({"Отжимания, раз": "under"}));
    // A week before the goals were set has no states.
    let before = s.ok("activity_period", json!({"to": "2025-12-31", "week": true}));
    assert!(
        before["days"]
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d["states"] == json!({}))
    );
    assert_eq!(before["sums_states"], json!({}));
    // A plain period has the days' states and no week line.
    let month = s.ok("activity_period", json!({"to": "2026-01-15", "days": 30}));
    assert_eq!(
        month["days"][27]["states"],
        json!({"Отжимания, раз": "met"})
    );
    assert!(month.get("sums_states").is_none());
}

#[test]
fn the_week_table_averages_the_finished_days_against_their_own_goals() {
    let s = Store::new("period-averages");
    s.kind("отжимания", "count", "sum");
    // No day goal on Monday the 12th; 20 from Tuesday, 30 from Wednesday; 100 a week.
    for (min, from) in [(20, "2026-01-13"), (30, "2026-01-14")] {
        s.ok(
            "activity_goal_set",
            json!({"kind": "отжимания", "period": "day", "min": min, "from": from}),
        );
    }
    s.ok(
        "activity_goal_set",
        json!({"kind": "отжимания", "period": "week", "min": 100, "from": "2026-01-05"}),
    );
    for (amount, at) in [
        (10, "2026-01-12 08:00"),
        (25, "2026-01-13 08:00"),
        (15, "2026-01-14 08:00"),
        (40, "2026-01-15 08:00"),
    ] {
        s.ok(
            "activity_log",
            json!({"words": "отжимания", "kind": "отжимания", "amount": amount, "at": at}),
        );
    }
    let label = "Отжимания, раз";
    // Without today (Thursday the 15th, still running): Monday to Wednesday.
    let week = s.ok(
        "activity_period",
        json!({"to": "2026-01-15", "week": true, "exclude_today": true}),
    );
    assert_eq!(week["totals_without_today"], json!(true));
    assert_eq!(week["days"].as_array().unwrap().len(), 4);
    assert_eq!(week["sums"][label], json!(50));
    // The average of every finished day, Monday without a goal among them.
    assert_eq!(week["averages"][label], json!(16.667));
    assert_eq!(week["averages_days"][label], json!(3));
    // The shown average judged against the mean goal of the days that had one, 20 and 30.
    assert_eq!(week["averages_states"][label], json!("under"));
    assert_eq!(week["averages_goals"][label], json!({"min": 25, "days": 2}));
    // The week goal on the sums line's value: 50 of 100.
    assert_eq!(week["sums_states"][label], json!("under"));
    // Without `exclude_today` the period is whole, as before.
    let whole = s.ok("activity_period", json!({"to": "2026-01-15", "week": true}));
    assert_eq!(whole["totals_without_today"], json!(false));
    assert_eq!(whole["sums"][label], json!(90));
    assert_eq!(whole["averages"][label], json!(22.5));
    // 22.5 against 20, 30 and 30: under 26.667.
    assert_eq!(whole["averages_states"][label], json!("under"));
    assert_eq!(
        whole["averages_goals"][label],
        json!({"min": 26.667, "days": 3})
    );
    // A past week has no today to leave out.
    let past = s.ok(
        "activity_period",
        json!({"to": "2026-01-08", "week": true, "exclude_today": true}),
    );
    assert_eq!(past["totals_without_today"], json!(false));
    assert_eq!(past["days"].as_array().unwrap().len(), 7);
}

#[test]
fn corrections_keep_the_previous_version() {
    let s = Store::new("correct");
    s.kind("отжимания", "count", "sum");
    s.kind("приседания", "count", "sum");
    let r = s.call(
        "activity_log",
        json!({"words": "сделал 30 отжиманий", "kind": "отжимания", "amount": 30}),
    );
    assert!(r.ok, "{:?}", r.refusal);
    assert!(r.events.is_none(), "{:?}", r.events);
    let id = r.result.unwrap()["logged"]["id"].clone();
    let (code, _) = s.refused(
        "activity_correct",
        json!({"id": id, "reason": " ", "amount": 40}),
    );
    assert_eq!(code, RefusalCode::Invalid);
    let r = s.call(
        "activity_correct",
        json!({"id": id, "reason": "было 40", "amount": 40, "kind": "приседания"}),
    );
    assert!(r.ok, "{:?}", r.refusal);
    assert!(r.events.is_none(), "{:?}", r.events);
    let fixed = r.result.unwrap();
    assert_eq!(fixed["entry"]["amount"], json!(40));
    assert_eq!(fixed["entry"]["kind"], json!("приседания"));
    assert_eq!(fixed["entry"]["revision"], json!(2));
    let (code, _) = s.refused(
        "activity_correct",
        json!({"id": id, "reason": "x", "kind": "берпи"}),
    );
    assert_eq!(code, RefusalCode::NotFound);
    let deleted = s.ok(
        "activity_correct",
        json!({"id": id, "reason": "дубль", "delete": true}),
    );
    assert_eq!(deleted["deleted"], id);
    assert_eq!(live_entries(&s), 0);
    assert_eq!(s.count("SELECT COUNT(*) FROM entry_revision"), 2);
}

#[test]
fn the_settings_form_creates_and_edits_kinds_and_goals() {
    let s = Store::new("form");
    let found = s.ok("activity_kinds", json!({"query": "Отжимания"}));
    let items = found["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], Value::Null);
    assert_eq!(items[0]["name"], json!("Отжимания"));
    assert_eq!(items[0]["labels"]["goal_day"], json!("Цель в день"));
    assert!(found["hint"].as_str().unwrap().contains("ещё нет"));
    assert_eq!(s.count("SELECT COUNT(*) FROM kind"), 0);

    // The form sends back the entry with the owner's values, its labels and choices removed.
    let mut sent = items[0].clone();
    for key in ["labels", "choices", "order"] {
        sent.as_object_mut().unwrap().remove(key);
    }
    sent["goal_day"] = json!("50");
    sent["aliases"] = json!("push-ups, отжимание");
    let saved = s.ok("activity_kind_upsert", sent);
    assert_eq!(saved["created"], json!(true));
    assert_eq!(saved["saved"]["goal_day"], json!(50));
    assert_eq!(saved["saved"]["goal_week"], Value::Null);
    assert_eq!(saved["saved"]["aliases"], json!("push-ups, отжимание"));
    let id = saved["saved"]["id"].clone();
    assert!(id.is_i64());

    // An alias finds the kind; the entry is the kind's.
    let logged = s.ok(
        "activity_log",
        json!({"words": "did 25 push-ups", "kind": "Push-ups", "amount": 25}),
    );
    assert_eq!(logged["logged"]["kind"], json!("Отжимания"));
    assert_eq!(logged["progress"]["goals"][0]["remaining"], json!(25));

    // Edited by its id: renamed, a weekly goal set, the daily one cleared.
    let mut edit = saved["saved"].clone();
    for key in ["labels", "choices", "order"] {
        edit.as_object_mut().unwrap().remove(key);
    }
    edit["name"] = json!("отжимания от пола");
    edit["goal_day"] = json!("");
    edit["goal_week"] = json!(500);
    let saved = s.ok("activity_kind_upsert", edit.clone());
    assert_eq!(saved["created"], json!(false));
    assert_eq!(saved["saved"]["name"], json!("отжимания от пола"));
    assert_eq!(saved["saved"]["goal_day"], Value::Null);
    assert_eq!(saved["saved"]["goal_week"], json!(500));
    assert_eq!(s.count("SELECT COUNT(*) FROM kind"), 1);

    // A name of another kind is refused; an archived kind takes no entry and keeps its own.
    s.kind("шаги", "шагов", "sum");
    let mut clash = edit.clone();
    clash["name"] = json!("шаги");
    let (code, _) = s.refused("activity_kind_upsert", clash);
    assert_eq!(code, RefusalCode::Duplicate);
    s.ok(
        "activity_kind_upsert",
        json!({"id": id, "name": "отжимания от пола", "archived": true}),
    );
    let (code, _) = s.refused(
        "activity_log",
        json!({"words": "ещё 10", "kind": "отжимания от пола", "amount": 10}),
    );
    assert_eq!(code, RefusalCode::Invalid);
    assert_eq!(live_entries(&s), 1);
    let kinds = s.ok("activity_kinds", json!({}));
    let names: Vec<&str> = kinds["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["шаги", "отжимания от пола"]);
    let (code, _) = s.refused(
        "activity_kind_upsert",
        json!({"name": "бег", "aggregate": "average"}),
    );
    assert_eq!(code, RefusalCode::Invalid);
}

#[test]
fn english_labels_and_unknown_tools() {
    let s = Store::with_lang("en", ContextLang::En);
    s.kind("push-ups", "count", "sum");
    s.ok(
        "activity_goal_set",
        json!({"kind": "push-ups", "period": "week", "min": 300}),
    );
    let day = s.ok("activity_day", json!({}));
    assert_eq!(day["stats"][0]["title"], json!("Push-ups, this week"));
    assert_eq!(day["stats"][0]["stat"]["unit"], json!("times"));
    let (code, _) = s.refused("activity_month", json!({}));
    assert_eq!(code, RefusalCode::UnknownTool);
    let (code, _) = s.refused("activity_day", json!({"day": "yesterday"}));
    assert_eq!(code, RefusalCode::Invalid);
}

/// `activity_goals` is the C12 `GoalState` of the goal nudges (ADR-0143 section 1, phase 4): an
/// empty day is 0 and under with the whole minimum left, a goal done in one go has no pace, a day
/// goal is met and then over its maximum, and a week goal adds the days from Monday.
#[test]
fn activity_goals_is_the_goal_state_of_the_nudges() {
    let s = Store::new("goal-state");
    let state = |args: Value| {
        let answer = s.ok("activity_goals", args);
        let parsed: GoalState = serde_json::from_value(answer.clone()).unwrap();
        assert_eq!(
            parsed.items.len(),
            answer["items"].as_array().unwrap().len()
        );
        answer
    };
    assert_eq!(state(json!({})), json!({"day": "2026-01-15", "items": []}));
    s.kind("отжимания", "count", "sum");
    s.ok(
        "activity_kind_upsert",
        json!({"name": "бег", "unit": "km", "aggregate": "max", "one_go": true}),
    );
    s.ok(
        "activity_goal_set",
        json!({"kind": "отжимания", "period": "day", "min": 50, "max": 80}),
    );
    s.ok(
        "activity_goal_set",
        json!({"kind": "бег", "period": "week", "min": 5}),
    );
    let empty = state(json!({}));
    assert_eq!(
        empty["items"][0],
        json!({"id": "kind:1:day", "label": "отжимания", "period": "day", "unit": "раз",
               "value": 0, "min": 50, "max": 80, "state": "under", "remaining": 50, "pace": true})
    );
    assert_eq!(
        empty["items"][1],
        json!({"id": "kind:2:week", "label": "бег", "period": "week", "unit": "км",
               "value": 0, "min": 5, "state": "under", "remaining": 5, "pace": false})
    );
    // Met at the minimum, over above the maximum; the run's week holds its best day from Monday.
    s.ok(
        "activity_log",
        json!({"words": "50 отжиманий", "kind": "отжимания", "amount": 50, "at": "07:00"}),
    );
    s.ok(
        "activity_log",
        json!({"words": "пробежал 3,5 км", "kind": "бег", "amount": "3.5", "at": "2026-01-12 08:00"}),
    );
    s.ok(
        "activity_log",
        json!({"words": "пробежал 2 км", "kind": "бег", "amount": 2, "at": "2026-01-14 08:00"}),
    );
    let met = state(json!({}));
    assert_eq!(met["items"][0]["state"], json!("met"));
    assert_eq!(met["items"][0]["remaining"], json!(0));
    assert_eq!(met["items"][1]["value"], json!(3.5));
    assert_eq!(met["items"][1]["remaining"], json!(1.5));
    s.ok(
        "activity_log",
        json!({"words": "ещё 40 отжиманий", "kind": "отжимания", "amount": 40, "at": "08:30"}),
    );
    let over = state(json!({}));
    assert_eq!(over["items"][0]["value"], json!(90));
    assert_eq!(over["items"][0]["state"], json!("over"));
    // The Sunday before is another week; its day goal was not set yet.
    let sunday = state(json!({"day": "2026-01-11"}));
    assert_eq!(sunday["items"], json!([]));
}

/// C12 `GoalState.items` holds at most 64 goals; kinds have no limit of their own. With more, the
/// goals still under are kept first, as only they can be a nudge (ADR-0143 section 3).
#[test]
fn activity_goals_keep_within_the_contract_and_keep_the_gaps() {
    let s = Store::new("goal-cap");
    for i in 0..40 {
        let name = format!("вид {i}");
        s.kind(&name, "count", "sum");
        s.ok(
            "activity_goal_set",
            json!({"kind": name, "period": "day", "min": 10}),
        );
        s.ok(
            "activity_goal_set",
            json!({"kind": name, "period": "week", "min": 70}),
        );
    }
    // The first five kinds meet their day goal; their week goals stay under.
    for i in 0..5 {
        s.ok(
            "activity_log",
            json!({"words": "10", "kind": format!("вид {i}"), "amount": 10}),
        );
    }
    let answer = s.ok("activity_goals", json!({}));
    let items = answer["items"].as_array().unwrap();
    assert_eq!(items.len(), 64);
    assert!(items.iter().all(|i| i["state"] == json!("under")));
    // In the owner's order: the first kind's met day goal is out, its week goal is first.
    assert_eq!(items[0]["id"], json!("kind:1:week"));
    // 5 week goals, then 59 of kind 6 on: the day and the week of 29 kinds and the day of kind 35.
    assert_eq!(items[63]["id"], json!("kind:35:day"));
}

/// The tables show the active kinds and any kind with an entry in the period (the owner,
/// 2026-12-01): a kind imported with years-old history only is not a column of this week, but is
/// one of the week of its entries; `shown` overrides it, and an archived kind stays hidden.
#[test]
fn the_tables_show_active_kinds_and_kinds_with_entries_in_the_period() {
    let s = Store::with_lang("shown", ContextLang::En);
    let log = |kind: &str, amount: i64, at: &str| {
        s.ok(
            "activity_log",
            json!({"words": format!("{kind} {amount}"), "kind": kind, "amount": amount, "at": at}),
        );
    };
    let metrics = |args: Value| -> Vec<String> {
        s.ok("activity_period", args)["metrics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m.as_str().unwrap().split(',').next().unwrap().to_owned())
            .collect()
    };
    // A goal keeps a kind without an entry active; so does being new.
    s.kind("push-ups", "count", "sum");
    s.ok(
        "activity_goal_set",
        json!({"kind": "push-ups", "period": "day", "min": 50}),
    );
    s.kind("cycling", "km", "sum");
    log("cycling", 12, "2026-01-10 08:00");
    s.kind("pilates", "min", "sum");
    log("pilates", 45, "2023-08-16 18:00");
    s.kind("climbing", "min", "sum");
    log("climbing", 60, "2022-02-18 10:00");
    s.kind("yoga", "min", "sum");
    // An old kind that never had an entry is not new any more.
    s.kind("swimming", "min", "sum");
    let conn = rusqlite::Connection::open(s.dir.0.join("store.sqlite")).unwrap();
    conn.execute(
        "UPDATE kind SET created_at = created_at - 60 * 86400 WHERE key = 'swimming'",
        [],
    )
    .unwrap();
    drop(conn);

    let this_week = json!({"to": "2026-01-15", "week": true});
    let month = json!({"to": "2026-01-15", "days": 30});
    assert_eq!(metrics(this_week.clone()), ["Push-ups", "Cycling", "Yoga"]);
    assert_eq!(metrics(month.clone()), ["Push-ups", "Cycling", "Yoga"]);
    // The week of an old entry shows its kind beside the active ones.
    assert_eq!(
        metrics(json!({"to": "2023-08-16", "week": true})),
        ["Push-ups", "Cycling", "Pilates", "Yoga"]
    );

    // The owner's switch: always shows an old kind, never hides an active one except in a period
    // with its entries.
    let kinds = s.ok("activity_kinds", json!({"query": "climbing"}));
    assert_eq!(kinds["items"][0]["shown"], json!("auto"));
    assert_eq!(
        kinds["items"][0]["labels"]["shown"],
        json!("Show in tables")
    );
    let choices: Vec<&str> = kinds["items"][0]["choices"]["shown"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["value"].as_str().unwrap())
        .collect();
    assert_eq!(choices, ["auto", "always", "never"]);
    let saved = s.ok(
        "activity_kind_upsert",
        json!({"name": "climbing", "shown": "always"}),
    );
    assert_eq!(saved["saved"]["shown"], json!("always"));
    s.ok(
        "activity_kind_upsert",
        json!({"name": "cycling", "shown": "never"}),
    );
    assert_eq!(metrics(this_week.clone()), ["Push-ups", "Climbing", "Yoga"]);
    assert_eq!(metrics(month), ["Push-ups", "Cycling", "Climbing", "Yoga"]);
    let (code, _) = s.refused(
        "activity_kind_upsert",
        json!({"name": "cycling", "shown": "sometimes"}),
    );
    assert_eq!(code, RefusalCode::Invalid);

    // An archived kind stays hidden, even when the owner said always.
    s.ok(
        "activity_kind_upsert",
        json!({"name": "climbing", "archived": true}),
    );
    assert_eq!(metrics(this_week), ["Push-ups", "Yoga"]);

    // The Russian labels come from the package's locale file.
    let ru = Store::new("shown-ru");
    ru.kind("yoga", "min", "sum");
    let kinds = ru.ok("activity_kinds", json!({"query": "yoga"}));
    let label = kinds["items"][0]["labels"]["shown"].as_str().unwrap();
    assert!(!label.is_empty() && label != "Show in tables", "{label}");
}

/// The text of the one `notify` event of an evening tool's answer, whose result is empty; at most
/// 280 characters.
fn evening_text(response: &Response) -> String {
    assert!(response.ok, "{:?}", response.refusal);
    assert_eq!(response.result, Some(json!({})));
    let events = response.events.as_deref().unwrap();
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0].name, "notify");
    let text = events[0].payload["text"].as_str().unwrap().to_owned();
    assert!(text.chars().count() <= 280, "{text}");
    text
}

#[test]
fn the_evening_line_gives_each_goals_value_against_its_bounds() {
    let mut s = Store::new("evening");
    s.kind("push-ups", "count", "sum");
    s.kind("plank", "min", "sum");
    s.ok(
        "activity_goal_set",
        json!({"kind": "push-ups", "period": "day", "min": 40, "max": 90}),
    );
    s.ok(
        "activity_goal_set",
        json!({"kind": "plank", "period": "week", "min": 120}),
    );
    s.ok(
        "activity_log",
        json!({"words": "35 push-ups", "kind": "push-ups", "amount": 35}),
    );
    s.ok(
        "activity_log",
        json!({"words": "plank 75 min", "kind": "plank", "amount": 75, "at": "2026-01-13 20:00"}),
    );
    let mut texts = Vec::new();
    for lang in [ContextLang::En, ContextLang::Ru] {
        s.lang = lang;
        let text = evening_text(&s.call("activity_evening", json!({})));
        for number in ["35", "40", "90", "75", "120"] {
            assert!(text.contains(number), "{lang:?}: {number} not in {text}");
        }
        texts.push(text);
    }
    assert_eq!(
        texts[0],
        "Push-ups, day: 35 times (40–90); Plank, this week: 75 min (≥120)"
    );
    assert_eq!(
        texts[1],
        "Push-ups за день: 35 раз (40–90); Plank за неделю: 75 мин (≥120)"
    );
}

#[test]
fn the_evening_writes_nothing_and_a_day_without_goals_still_has_its_line() {
    let s = Store::with_lang("evening-read", ContextLang::En);
    let counter = || std::fs::read(s.dir.0.join("store.sqlite")).unwrap()[24..28].to_vec();
    let empty = evening_text(&s.call("activity_evening", json!({})));
    assert!(empty.starts_with("No goals yet"), "{empty}");
    s.kind("steps", "steps", "sum");
    s.ok(
        "activity_log",
        json!({"words": "6400 steps", "kind": "steps", "amount": 6400}),
    );
    let before = counter();
    let first = evening_text(&s.call("activity_evening", json!({})));
    let second = evening_text(&s.call("activity_evening", json!({})));
    assert_eq!(counter(), before);
    assert_eq!(first, second);
    assert_eq!(first, "Steps: 6400 steps");
}

#[test]
fn a_long_evening_line_is_cut_at_a_word_with_an_ellipsis() {
    let s = Store::with_lang("evening-long", ContextLang::En);
    let mut words = Vec::new();
    for n in 1..=12 {
        let name = format!("exercise number {n}");
        s.kind(&name, "count", "sum");
        s.ok(
            "activity_goal_set",
            json!({"kind": name, "period": "day", "min": 10}),
        );
        let part = format!("Exercise number {n}, day: 0 times (≥10);");
        words.extend(part.split_whitespace().map(str::to_owned));
    }
    let text = evening_text(&s.call("activity_evening", json!({})));
    let head = text.strip_suffix('…').unwrap_or_else(|| panic!("{text}"));
    assert!(
        text.starts_with("Exercise number 1, day: 0 times (≥10); "),
        "{text}"
    );
    let last = head.split_whitespace().next_back().unwrap();
    assert!(words.iter().any(|w| w == last), "{text}");
}

/// A live night of the layer from `start` to `end`, local `YYYY-MM-DD HH:MM` at UTC, by hand.
fn night(id: u64, start: &str, end: &str) -> Value {
    let at = |local: &str| format!("{}:00+00:00", local.replace(' ', "T"));
    let delivered = json!({
        "source_ref": format!("activity:hand:{id}"), "kind": "night",
        "start": at(start), "start_local": start, "end": at(end), "end_local": end,
        "day": &end[..10],
    });
    json!({
        "id": id, "type": "sleep", "revision": 1, "start": at(start), "start_local": start,
        "end": at(end), "end_local": end, "day": &end[..10], "value": {"kind": "night"},
        "corrected": false, "deleted": false,
        "sources": [{"source": "hand", "writer": "activity", "source_ref": delivered["source_ref"],
                     "delivered": delivered, "last_seen": now(), "removed": false}],
    })
}

/// A live weigh-in of the layer of `grams` at local `YYYY-MM-DD HH:MM` at UTC, by hand.
fn weigh_in(id: u64, local: &str, grams: i64) -> Value {
    let at = format!("{}:00+00:00", local.replace(' ', "T"));
    let delivered = json!({
        "source_ref": format!("activity:hand:{id}"), "at": at, "at_local": local,
        "day": &local[..10], "weight_g": grams, "source_type": "chat",
    });
    json!({
        "id": id, "type": "weight", "revision": 1, "at": at, "at_local": local,
        "day": &local[..10], "value": {"weight_g": grams}, "corrected": false, "deleted": false,
        "sources": [{"source": "hand", "writer": "activity", "source_ref": delivered["source_ref"],
                     "delivered": delivered, "last_seen": now(), "removed": false}],
    })
}

/// [`days_answer`] to a request of `args` with the owner's `settings`.
fn days_of(
    s: &Store,
    args: Value,
    settings: &[(&str, &str)],
    sleep: &[Value],
    weight: &[Value],
) -> Value {
    let mut request = s.request(Op::Call, Some("activity_days"), args);
    for (key, value) in settings {
        request.settings.insert((*key).to_owned(), json!(value));
    }
    days_answer(&request, sleep, weight)
}

/// The answer to `request` of `activity_days`, the layer answering `data_query` with the nights
/// `sleep` and the weigh-ins `weight`.
fn days_answer(request: &Request, sleep: &[Value], weight: &[Value]) -> Value {
    let response = paseka_plugin_activity::handle(request, &mut |tool, args| {
        assert_eq!(tool, "data_query");
        let records = match args["type"].as_str() {
            Some("sleep") => sleep,
            Some("weight") => weight,
            other => panic!("data_query of {other:?}"),
        };
        Ok(json!({"records": records}))
    });
    assert!(response.ok, "{:?}", response.refusal);
    response.result.unwrap()
}

/// The layer `id` of a `Days` answer.
fn day_layer<'a>(days: &'a Value, id: &str) -> &'a Value {
    days["layers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["id"] == json!(id))
        .unwrap()
}

/// The states of a layer's cells, in day order.
fn layer_states(layer: &Value) -> Vec<&str> {
    layer["days"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["state"].as_str().unwrap())
        .collect()
}

/// The goals of a layer's cells, in day order; `null` on a day without one.
fn day_goals(layer: &Value) -> Vec<Value> {
    layer["days"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["goal"].clone())
        .collect()
}

/// The value of the dated setting `key` from the day `from`.
fn dated(key: &str, from: &str, value: &str) -> DatedValue {
    DatedValue {
        key: key.to_owned(),
        valid_from: from.to_owned(),
        value: value.to_owned(),
    }
}

#[test]
fn each_day_up_to_today_names_the_goals_it_had() {
    let s = Store::with_lang("days-goal", ContextLang::En);
    s.kind("steps", "steps", "sum");
    for goal in [
        json!({"kind": "steps", "period": "day", "min": 8000, "from": "2026-01-13"}),
        json!({"kind": "steps", "period": "day", "min": 10000, "max": 12000, "from": "2026-01-14"}),
    ] {
        s.ok("activity_goal_set", goal);
    }
    for day in ["2026-01-12", "2026-01-13", "2026-01-15"] {
        s.ok(
            "activity_log",
            json!({"words": "9000 steps", "kind": "steps", "amount": 9000, "at": format!("{day} 08:00")}),
        );
    }
    let mut request = s.request(
        Op::Call,
        Some("activity_days"),
        json!({"from": "2026-01-12", "to": "2026-01-16", "today": "2026-01-15"}),
    );
    request.dated = Some(vec![
        dated("sleep_goal_hours", "2026-01-13", "7"),
        dated("sleep_goal_hours", "2026-01-14", "7.5"),
        dated("weight_goal_kg", "2026-01-13", "81.5"),
        dated("weight_goal_kg", "2026-01-14", "80.96"),
    ]);
    let days = days_answer(
        &request,
        &[
            night(1, "2026-01-11 23:50", "2026-01-12 06:55"),
            night(2, "2026-01-12 23:50", "2026-01-13 06:55"),
        ],
        &[
            weigh_in(3, "2026-01-12 07:00", 81_000),
            weigh_in(4, "2026-01-14 07:00", 81_040),
        ],
    );

    let steps = day_layer(&days, "steps");
    assert_eq!(
        layer_states(steps),
        ["open", "met", "no_data", "open", "no_data"]
    );
    let range = json!({"min": 10000, "max": 12000, "text": "10,000–12,000"});
    assert_eq!(
        day_goals(steps),
        [
            Value::Null,
            json!({"min": 8000, "text": "≥8000"}),
            range.clone(),
            range,
            Value::Null
        ]
    );

    let sleep = day_layer(&days, "sleep");
    assert_eq!(
        layer_states(sleep),
        ["open", "met", "no_data", "no_data", "no_data"]
    );
    let longer = json!({"min": 7.5, "text": "≥7:30"});
    assert_eq!(
        day_goals(sleep),
        [
            Value::Null,
            json!({"min": 7, "text": "≥7:00"}),
            longer.clone(),
            longer,
            Value::Null
        ]
    );

    // The 14th weighs 81.0 as shown and is judged against the ceiling as shown, 81.0.
    let weight = day_layer(&days, "weight");
    assert_eq!(
        layer_states(weight),
        ["open", "no_data", "met", "no_data", "no_data"]
    );
    let lower = json!({"max": 81, "text": "≤81.0"});
    assert_eq!(
        day_goals(weight),
        [
            Value::Null,
            json!({"max": 81.5, "text": "≤81.5"}),
            lower.clone(),
            lower,
            Value::Null
        ]
    );
}

#[test]
fn the_days_judge_steps_sleep_and_weight_and_total_the_finished_days() {
    let s = Store::new("days-week");
    s.kind("шаги", "steps", "sum");
    s.kind("бег", "km", "sum");
    s.ok(
        "activity_goal_set",
        json!({"kind": "шаги", "period": "day", "min": 8000, "from": "2026-01-01"}),
    );
    for (amount, at) in [
        (9000, "2026-01-12 20:00"),
        (5000, "2026-01-13 20:00"),
        (3000, "2026-01-15 08:00"),
    ] {
        s.ok(
            "activity_log",
            json!({"words": format!("{amount} шагов"), "kind": "шаги", "amount": amount, "at": at}),
        );
    }
    s.ok(
        "activity_log",
        json!({"words": "пробежал 5,2 км", "kind": "бег", "amount": "5,2", "at": "2026-01-12 09:00"}),
    );
    let sleep = [
        night(1, "2026-01-11 23:50", "2026-01-12 06:55"),
        night(2, "2026-01-13 00:30", "2026-01-13 06:00"),
        night(3, "2026-01-14 23:00", "2026-01-15 07:30"),
    ];
    let weight = [
        weigh_in(4, "2026-01-12 07:00", 81_640),
        weigh_in(5, "2026-01-12 20:00", 81_200),
        weigh_in(6, "2026-01-13 07:00", 82_040),
        weigh_in(7, "2026-01-15 07:00", 81_000),
    ];
    let days = days_of(
        &s,
        json!({"from": "2026-01-12", "to": "2026-01-16", "today": "2026-01-15"}),
        &[("sleep_goal_hours", "7"), ("weight_goal_kg", "81.5")],
        &sleep,
        &weight,
    );
    assert_eq!(
        (&days["from"], &days["to"]),
        (&json!("2026-01-12"), &json!("2026-01-16"))
    );
    let ids: Vec<&Value> = days["layers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| &l["id"])
        .collect();
    assert_eq!(ids, [&json!("steps"), &json!("sleep"), &json!("weight")]);

    let steps = day_layer(&days, "steps");
    assert_eq!(
        (&steps["label"], &steps["unit"]),
        (&json!("Спорт / шаги"), &json!("шаг."))
    );
    // Today runs under its goal: open; the 14th has no entry; the 16th is to come.
    assert_eq!(
        layer_states(steps),
        ["met", "missed", "no_data", "open", "no_data"]
    );
    assert_eq!(steps["days"][0]["value"], json!(9000));
    let run = steps["days"][0]["lines"][0]
        .as_str()
        .unwrap()
        .to_lowercase();
    assert_eq!(run, "бег 5,2 км");
    assert_eq!(steps["days"][1]["value"], json!(5000));
    assert_eq!(steps["days"][3]["value"], json!(3000));
    assert_eq!(
        steps["days"][4],
        json!({"day": "2026-01-16", "state": "no_data"})
    );
    assert_eq!(
        steps["total"],
        json!({"sum": 14000, "sum_text": "14\u{a0}000", "average": 7000,
               "average_text": "7000", "met": 1, "judged": 2})
    );

    let sleep = day_layer(&days, "sleep");
    assert_eq!(
        (&sleep["label"], &sleep["unit"]),
        (&json!("Сон"), &json!("ч"))
    );
    // Last night is over: today's 8:30 is met already.
    assert_eq!(
        layer_states(sleep),
        ["met", "missed", "no_data", "met", "no_data"]
    );
    assert_eq!(
        sleep["days"][0],
        json!({"day": "2026-01-12", "state": "met", "value": 7.08, "text": "7:05",
               "goal": {"min": 7, "text": "≥7:00"}, "lines": ["23:50 – 06:55"]})
    );
    assert_eq!(sleep["days"][1]["text"], json!("5:30"));
    assert_eq!(sleep["days"][1]["value"], json!(5.5));
    // No sum of sleep; the mean of 7:05 and 5:30 is 6:18, today left out.
    assert_eq!(
        sleep["total"],
        json!({"average": 6.3, "average_text": "6:18", "met": 1, "judged": 2})
    );

    let weight = day_layer(&days, "weight");
    assert_eq!(
        (&weight["label"], &weight["unit"]),
        (&json!("Вес"), &json!("кг"))
    );
    // The day's last weigh-in: 81,2 under the ceiling, then 82,0 over it; today open.
    assert_eq!(
        layer_states(weight),
        ["met", "missed", "no_data", "open", "no_data"]
    );
    assert_eq!(
        weight["days"][0],
        json!({"day": "2026-01-12", "state": "met", "value": 81.2, "text": "81,2",
               "goal": {"max": 81.5, "text": "≤81,5"}})
    );
    assert_eq!(weight["days"][1]["text"], json!("82,0"));
    assert_eq!(weight["days"][1]["value"], json!(82));
    assert_eq!(
        weight["total"],
        json!({"average": 81.6, "average_text": "81,6", "met": 1, "judged": 2})
    );
}

#[test]
fn a_layer_without_its_goal_is_open_and_todays_steps_are_met_once_reached() {
    let s = Store::with_lang("days-open", ContextLang::En);
    s.kind("steps", "steps", "sum");
    s.ok(
        "activity_goal_set",
        json!({"kind": "steps", "period": "day", "min": 5000, "from": "2026-01-01"}),
    );
    s.ok(
        "activity_log",
        json!({"words": "6000 steps", "kind": "steps", "amount": 6000, "at": "2026-01-15 08:00"}),
    );
    let days = days_of(
        &s,
        json!({"from": "2026-01-14", "to": "2026-01-15", "today": "2026-01-15"}),
        &[("sleep_goal_hours", ""), ("weight_goal_kg", " ")],
        &[night(1, "2026-01-13 23:00", "2026-01-14 07:00")],
        &[weigh_in(2, "2026-01-14 07:00", 80_000)],
    );
    let steps = day_layer(&days, "steps");
    assert_eq!(
        (&steps["label"], &steps["unit"]),
        (&json!("Sport / steps"), &json!("steps"))
    );
    // A goal without a maximum, reached: today cannot undo it.
    assert_eq!(layer_states(steps), ["no_data", "met"]);
    assert_eq!(steps["total"], json!({"met": 0, "judged": 0}));
    let sleep = day_layer(&days, "sleep");
    assert_eq!(
        (&sleep["label"], &sleep["unit"]),
        (&json!("Sleep"), &json!("h"))
    );
    assert_eq!(layer_states(sleep), ["open", "no_data"]);
    assert_eq!(day_goals(sleep), vec![Value::Null; 2]);
    assert_eq!(
        sleep["total"],
        json!({"average": 8, "average_text": "8:00", "met": 0, "judged": 0})
    );
    let weight = day_layer(&days, "weight");
    assert_eq!(
        (&weight["label"], &weight["unit"]),
        (&json!("Weight"), &json!("kg"))
    );
    assert_eq!(layer_states(weight), ["open", "no_data"]);
    assert_eq!(day_goals(weight), vec![Value::Null; 2]);
    assert_eq!(weight["days"][0]["text"], json!("80.0"));
    assert_eq!(weight["total"]["judged"], json!(0));
}

#[test]
fn a_finished_day_of_other_kinds_counts_no_steps_against_the_goal() {
    // As the Activity tab's week judges it: with a day goal of steps, a day of a run alone is 0
    // steps, missed; without a goal it stays open and has no value.
    for (goal, state, value, judged) in [
        (true, "missed", json!(0), 1),
        (false, "open", Value::Null, 0),
    ] {
        let s = Store::with_lang(
            if goal { "days-run-goal" } else { "days-run" },
            ContextLang::En,
        );
        s.kind("steps", "steps", "sum");
        s.kind("run", "km", "sum");
        if goal {
            s.ok(
                "activity_goal_set",
                json!({"kind": "steps", "period": "day", "min": 5000, "from": "2026-01-01"}),
            );
        }
        s.ok(
            "activity_log",
            json!({"words": "ran 5 km", "kind": "run", "amount": 5, "at": "2026-01-14 09:00"}),
        );
        let days = days_of(
            &s,
            json!({"from": "2026-01-14", "to": "2026-01-15", "today": "2026-01-15"}),
            &[],
            &[],
            &[],
        );
        let steps = day_layer(&days, "steps");
        assert_eq!(layer_states(steps), [state, "no_data"], "goal {goal}");
        assert_eq!(steps["days"][0]["value"], value, "goal {goal}");
        assert_eq!(steps["days"][0]["goal"].is_null(), !goal);
        assert_eq!(steps["total"]["judged"], json!(judged), "goal {goal}");
    }
}

#[test]
fn the_days_refuse_a_reversed_or_too_long_range_and_bad_dates() {
    let s = Store::new("days-range");
    for args in [
        json!({"from": "2026-01-15", "to": "2026-01-14", "today": "2026-01-15"}),
        json!({"from": "2026-01-01", "to": "2026-02-12", "today": "2026-01-15"}),
        json!({"from": "2026-02-30", "to": "2026-03-01", "today": "2026-01-15"}),
        json!({"from": "2026-01-01", "to": "2026-01-02", "today": "yesterday"}),
        json!({"from": "2026-01-01", "to": "2026-01-02"}),
    ] {
        let (code, message) = s.refused("activity_days", args.clone());
        assert_eq!(code, RefusalCode::Invalid, "{args}: {message}");
    }
}
