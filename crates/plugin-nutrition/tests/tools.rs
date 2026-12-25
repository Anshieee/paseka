//! The nutrition program on a scratch store with the package of this repository: migrate and
//! seed, the seven values always numbers and an empty day zero, duplicates, corrections in place,
//! product versions, the day boundary and dated targets (ADR-0126 sections
//! 11 and 12, ADR-0133). The day's weight through the program binary with the host's scripted
//! `CallResult` lines (ADR-0167 section 10). Fictional data only.

#![allow(missing_docs, clippy::unwrap_used, clippy::too_many_lines)]

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use paseka_contracts::generated::c12::{
    Context, ContextLang, DatedValue, Op, RefusalCode, Request, RequestFace, RequestType, Response,
};
use paseka_plugin_nutrition::tools::Fail;
use paseka_plugin_nutrition::{handle, time};
use serde_json::{Map, Value, json};

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("paseka-nutrition-{tag}-{}", std::process::id()));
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

/// The host of the tests through `handle`: the layer holds no weigh-in.
#[allow(clippy::unnecessary_wraps, reason = "a host call answers a Result")]
fn no_weigh_ins(tool: &str, _args: Value) -> Result<Value, Fail> {
    assert_eq!(tool, "data_query");
    Ok(json!({"records": []}))
}

fn package() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/nutrition")
}

/// 2026-01-15 09:00 UTC.
fn now() -> u64 {
    u64::try_from(time::days_from_civil(2026, 1, 15) * 86_400 + 9 * 3600).unwrap()
}

struct Store {
    dir: Scratch,
    day_start: String,
    offset: i64,
    settings: Map<String, Value>,
    dated: Vec<DatedValue>,
    lang: ContextLang,
}

impl Store {
    fn new(tag: &str) -> Self {
        let store = Self {
            dir: Scratch::new(tag),
            day_start: "02:00".to_owned(),
            offset: 0,
            settings: Map::new(),
            dated: Vec::new(),
            lang: ContextLang::En,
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
                utc_offset: self.offset,
                day_start: self.day_start.clone(),
                lang: self.lang,
            },
            package: package().display().to_string(),
            store: self.dir.0.display().to_string(),
            settings: self.settings.clone(),
            dated: Some(self.dated.clone()),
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
        handle(&self.request(op, None, json!({})), &mut no_weigh_ins)
    }

    fn call(&self, tool: &str, args: Value) -> Response {
        handle(&self.request(Op::Call, Some(tool), args), &mut no_weigh_ins)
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
}

fn value(v: &Value, path: &str) -> Value {
    v.pointer(path).cloned().unwrap_or(Value::Null)
}

/// The records of every `data.meal` event of `response`, and how many such events it has.
fn published(response: &Response) -> (Vec<Value>, usize) {
    let meals: Vec<&Map<String, Value>> = response
        .events
        .as_deref()
        .unwrap_or_default()
        .iter()
        .filter(|e| e.name == "data.meal")
        .map(|e| &e.payload)
        .collect();
    let records = meals
        .iter()
        .flat_map(|p| p["records"].as_array().unwrap().clone())
        .collect();
    (records, meals.len())
}

/// The one record `response` publishes.
fn one_record(response: &Response) -> Value {
    assert!(response.ok, "{:?}", response.refusal);
    let (records, events) = published(response);
    assert_eq!((records.len(), events), (1, 1), "{records:?}");
    records[0].clone()
}

/// A free item with its seven values, none an estimate.
fn weighed_soup(energy: f64) -> Value {
    json!({"words": "a soup", "force": true, "items": [{"description": "soup", "values": {
        "energy_kcal": energy, "protein_g": 12.34, "fat_g": 8.06, "carbs_g": 30, "sat_fat_g": 2,
        "free_sugar_g": 4, "fibre_g": 5}}]})
}

#[test]
fn migrate_is_forward_and_idempotent_and_seed_loads_once() {
    let store = Store::new("migrate");
    let again = store.op(Op::Migrate);
    assert_eq!(again.result, Some(json!({"from": 2, "to": 2})));
    let seeded = store.count("SELECT COUNT(*) FROM product");
    assert!(seeded > 20, "{seeded}");
    let second = store.op(Op::Seed);
    assert_eq!(second.result, Some(json!({"products_added": 0})));
    assert_eq!(store.count("SELECT COUNT(*) FROM product"), seeded);
}

#[test]
fn a_catalogue_meal_answers_its_values_and_the_day_totals_equal_the_sum() {
    let store = Store::new("log");
    let found = store.ok("nutrition_find", json!({"query": "гречка"}));
    assert_eq!(value(&found, "/candidates/0/key"), json!("buckwheat-dry"));
    let logged = store.ok(
        "nutrition_log",
        json!({
            "words": "съел 150 г гречки и куриную грудку 120 г",
            "items": [{"product": "гречка", "amount": 150}, {"product": "куриная грудка", "amount": 120}]
        }),
    );
    assert_eq!(
        value(&logged, "/meal/totals/energy_kcal/value"),
        json!(658.5)
    );
    assert_eq!(value(&logged, "/meal/totals/protein_g/value"), json!(46.95));
    assert_eq!(
        value(&logged, "/meal/totals/energy_kcal/estimated"),
        json!(true)
    );
    assert_eq!(value(&logged, "/day/day"), json!("2026-01-15"));
    assert_eq!(
        value(&logged, "/day/totals/energy_kcal/value"),
        json!(658.5)
    );
    assert_eq!(value(&logged, "/day/complete"), json!(true));
    let r = store.call(
        "nutrition_log",
        json!({"words": "a coffee", "items": [{"product": "coffee", "amount": 200}]}),
    );
    assert!(r.ok);
    assert_eq!(event_names(&r), ["data.meal"]);
    let day = store.ok("nutrition_day", json!({}));
    assert_eq!(value(&day, "/totals/energy_kcal/value"), json!(662.5));
    assert_eq!(value(&day, "/totals/caffeine_mg/value"), json!(80.0));
    assert_eq!(value(&day, "/meals").as_array().map(Vec::len), Some(2));
}

#[test]
fn an_empty_day_is_zero_and_a_free_item_needs_its_seven_numbers() {
    // The owner (2026-12-01): no value is unknown. Every item carries a best guess, so an empty
    // day is 0 and an item with a missing or null value is refused.
    let store = Store::new("unknown");
    let day = store.ok("nutrition_day", json!({}));
    for key in [
        "energy_kcal",
        "protein_g",
        "fat_g",
        "carbs_g",
        "fibre_g",
        "free_sugar_share",
        "sat_fat_share",
    ] {
        assert_eq!(
            value(&day, &format!("/stats/{key}/value")),
            json!(0.0),
            "{key}"
        );
    }
    assert_eq!(value(&day, "/totals/sat_fat_g/value"), json!(0.0));
    let week = store.ok("nutrition_period", json!({"days": 2}));
    assert_eq!(value(&week, "/days/1/totals/energy_kcal"), json!(0.0));
    assert_eq!(
        value(&week, "/averages"),
        json!({}),
        "an empty day is no average"
    );
    let (code, message) = store.refused(
        "nutrition_log",
        json!({"words": "a pie", "items": [{"description": "pie", "values": {"energy_kcal": 300}}]}),
    );
    assert_eq!(code, RefusalCode::Invalid);
    assert!(message.contains("protein_g"), "{message}");
    let (code, message) = store.refused(
        "nutrition_log",
        json!({"words": "a pie", "items": [{"description": "pie", "estimate": true, "values": {
            "energy_kcal": 300, "protein_g": 5, "fat_g": 12, "carbs_g": 40, "sat_fat_g": null,
            "free_sugar_g": 18, "fibre_g": 2}}]}),
    );
    assert_eq!(code, RefusalCode::Invalid);
    assert!(
        message.contains("sat_fat_g") && message.contains("best guess"),
        "{message}"
    );
    let logged = store.ok(
        "nutrition_log",
        json!({"words": "a pie", "items": [{"description": "pie", "estimate": true, "values": {
            "energy_kcal": 300, "protein_g": 5, "fat_g": 12, "carbs_g": 40, "sat_fat_g": 5,
            "free_sugar_g": 18, "fibre_g": 2}}]}),
    );
    assert_eq!(value(&logged, "/day/totals/sat_fat_g/value"), json!(5.0));
    assert_eq!(value(&logged, "/day/complete"), json!(true));
    assert_eq!(
        value(&logged, "/day/stats/sat_fat_share/value"),
        json!(15.0)
    );
    assert_eq!(
        value(&logged, "/meal/items/0/estimates")
            .as_array()
            .map(Vec::len),
        Some(7)
    );
}

#[test]
fn the_same_meal_within_an_hour_is_refused_unless_forced() {
    let store = Store::new("duplicate");
    let meal = json!({"words": "an apple", "items": [{"product": "apple", "unit": "piece"}]});
    store.ok("nutrition_log", meal.clone());
    let (code, _) = store.refused("nutrition_log", meal.clone());
    assert_eq!(code, RefusalCode::Duplicate);
    let mut forced = meal;
    forced["force"] = json!(true);
    store.ok("nutrition_log", forced);
    assert_eq!(store.count("SELECT COUNT(*) FROM meal"), 2);
}

#[test]
fn a_correction_leaves_one_meal_and_one_revision() {
    let store = Store::new("correct");
    let logged = store.ok(
        "nutrition_log",
        json!({"words": "rice", "items": [{"product": "rice", "amount": 70}]}),
    );
    let id = value(&logged, "/meal/meal_id");
    let corrected = store.ok(
        "nutrition_correct",
        json!({"meal_id": id, "reason": "the owner said 100 g", "items": [{"product": "rice", "amount": 100}]}),
    );
    assert_eq!(value(&corrected, "/revision"), json!(1));
    assert_eq!(
        value(&corrected, "/meal/totals/energy_kcal/value"),
        json!(360.0)
    );
    assert_eq!(
        value(&corrected, "/day/totals/energy_kcal/value"),
        json!(360.0)
    );
    assert_eq!(store.count("SELECT COUNT(*) FROM meal"), 1);
    assert_eq!(store.count("SELECT COUNT(*) FROM meal_revision"), 1);
    assert_eq!(store.count("SELECT COUNT(*) FROM meal_item"), 1);
}

#[test]
fn a_new_product_version_leaves_old_meals_untouched() {
    let store = Store::new("version");
    let seven = |energy: f64| {
        json!({"energy_kcal": energy, "protein_g": 10, "fat_g": 20, "carbs_g": 50, "sat_fat_g": 5,
               "free_sugar_g": 25, "fibre_g": 3})
    };
    let first = store.ok(
        "nutrition_product_upsert",
        json!({"name": "Fictional bar", "aliases": ["the bar"], "brand": "Brand A", "portion": 50,
               "per_100": seven(400.0), "source": "label"}),
    );
    assert_eq!(value(&first, "/product/version"), json!(1));
    let old = store.ok(
        "nutrition_log",
        json!({"words": "the bar", "items": [{"product": "the bar"}]}),
    );
    assert_eq!(value(&old, "/meal/totals/energy_kcal/value"), json!(200.0));
    let estimate = store.ok(
        "nutrition_product_upsert",
        json!({"name": "Fictional bar", "per_100": {"energy_kcal": 999}, "source": "estimate"}),
    );
    assert_eq!(value(&estimate, "/new_version"), json!(false));
    assert_eq!(value(&estimate, "/kept_values"), json!(["energy_kcal"]));
    let second = store.ok(
        "nutrition_product_upsert",
        json!({"name": "Fictional bar", "brand": "Brand B", "per_100": seven(500.0), "source": "label"}),
    );
    assert_eq!(value(&second, "/new_version"), json!(true));
    assert_eq!(value(&second, "/product/version"), json!(2));
    let new = store.ok(
        "nutrition_log",
        json!({"words": "the bar again", "force": true, "items": [{"product": "the bar"}]}),
    );
    assert_eq!(value(&new, "/meal/totals/energy_kcal/value"), json!(250.0));
    let day = store.ok("nutrition_day", json!({}));
    assert_eq!(
        value(&day, "/meals/0/totals/energy_kcal/value"),
        json!(200.0)
    );
    assert_eq!(
        value(&day, "/meals/1/totals/energy_kcal/value"),
        json!(250.0)
    );
}

#[test]
fn a_meal_before_the_day_start_belongs_to_the_previous_day() {
    let store = Store::new("daystart");
    let logged = store.ok(
        "nutrition_log",
        json!({"words": "a late snack", "at": "2026-01-15 01:30", "items": [{"product": "banana", "unit": "piece"}]}),
    );
    assert_eq!(value(&logged, "/meal/day"), json!("2026-01-14"));
    assert_eq!(value(&logged, "/meal/local_at"), json!("2026-01-15 01:30"));
    let yesterday = store.ok("nutrition_day", json!({"day": "2026-01-14"}));
    assert_eq!(
        value(&yesterday, "/meals").as_array().map(Vec::len),
        Some(1)
    );
    let today = store.ok("nutrition_day", json!({}));
    assert_eq!(value(&today, "/meals").as_array().map(Vec::len), Some(0));
    let mut midnight = Store::new("midnight");
    midnight.day_start = "00:00".to_owned();
    let logged = midnight.ok(
        "nutrition_log",
        json!({"words": "a late snack", "at": "2026-01-15 01:30", "items": [{"product": "banana", "unit": "piece"}]}),
    );
    assert_eq!(value(&logged, "/meal/day"), json!("2026-01-15"));
}

#[test]
fn a_past_day_is_judged_by_the_targets_it_had() {
    let mut store = Store::new("targets");
    store.dated = vec![
        DatedValue {
            key: "protein_g_min".to_owned(),
            valid_from: "2026-01-01".to_owned(),
            value: "100".to_owned(),
        },
        DatedValue {
            key: "protein_g_min".to_owned(),
            valid_from: "2026-01-15".to_owned(),
            value: "40".to_owned(),
        },
    ];
    store
        .settings
        .insert("protein_g_min".to_owned(), json!("40"));
    let meal = |at: &str| {
        json!({"words": "chicken", "at": at, "force": true,
               "items": [{"product": "chicken breast", "amount": 200}]})
    };
    store.ok("nutrition_log", meal("2026-01-14 12:00"));
    store.ok("nutrition_log", meal("2026-01-15 08:00"));
    let past = store.ok("nutrition_day", json!({"day": "2026-01-14"}));
    assert_eq!(value(&past, "/stats/protein_g/target/min"), json!(100.0));
    assert_eq!(value(&past, "/stats/protein_g/state"), json!("under"));
    let today = store.ok("nutrition_day", json!({}));
    assert_eq!(value(&today, "/stats/protein_g/target/min"), json!(40.0));
    assert_eq!(value(&today, "/stats/protein_g/state"), json!("met"));
    // A target the owner never set has no default and is not judged.
    assert_eq!(value(&today, "/stats/fibre_g/target"), Value::Null);
    assert_eq!(value(&today, "/stats/energy_kcal/target"), Value::Null);
}

#[test]
fn the_week_carries_each_days_target_states_as_the_day_judges_them() {
    let mut store = Store::new("period-states");
    store
        .settings
        .insert("carbs_g_range".to_owned(), json!("50-60"));
    let free = |at: &str, carbs: f64| {
        json!({"words": "a pie", "at": at, "force": true, "items": [{"description": "pie", "values": {
            "energy_kcal": 300, "protein_g": 5, "fat_g": 10, "carbs_g": carbs, "sat_fat_g": 1,
            "free_sugar_g": 2, "fibre_g": 3}}]})
    };
    store.ok("nutrition_log", free("2026-01-13 12:00", 55.0));
    store.ok("nutrition_log", free("2026-01-15 08:00", 80.0));
    let week = store.ok("nutrition_period", json!({"days": 3}));
    for (i, day) in ["2026-01-13", "2026-01-14", "2026-01-15"]
        .iter()
        .enumerate()
    {
        let judged = store.ok("nutrition_day", json!({"day": day}));
        let states = value(&week, &format!("/days/{i}/states"));
        if i == 1 {
            // A day without a meal marks nothing.
            assert_eq!(states, json!({}), "{day}");
            continue;
        }
        // Every state the day judges (met, under, over) and nothing else; carbs met, then over.
        for (key, stat) in judged["stats"].as_object().unwrap() {
            let state = stat["state"].as_str().unwrap();
            if matches!(state, "met" | "under" | "over") {
                assert_eq!(states[key], json!(state), "{day} {key}");
            } else {
                assert!(states.get(key).is_none(), "{day} {key}");
            }
        }
    }
    assert_eq!(value(&week, "/days/0/states/carbs_g"), json!("met"));
    assert_eq!(value(&week, "/days/2/states/carbs_g"), json!("over"));
}

#[test]
fn the_week_runs_monday_to_sunday_and_ends_at_today_while_it_runs() {
    let store = Store::new("period-week");
    // Today is Thursday 2026-01-15: its week is Monday 12 to today.
    let running = store.ok(
        "nutrition_period",
        json!({"week": true, "exclude_today": true}),
    );
    let days: Vec<Value> = running["days"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["day"].clone())
        .collect();
    assert_eq!(
        days,
        [
            json!("2026-01-12"),
            json!("2026-01-13"),
            json!("2026-01-14"),
            json!("2026-01-15")
        ]
    );
    assert_eq!(
        (&running["from"], &running["to"]),
        (&json!("2026-01-12"), &json!("2026-01-15"))
    );
    // A day of a past week shows that whole week, Monday to Sunday, whatever `days` says.
    let past = store.ok(
        "nutrition_period",
        json!({"to": "2026-01-07", "week": true, "days": 3}),
    );
    let days = past["days"].as_array().unwrap();
    assert_eq!(days.len(), 7);
    assert_eq!(
        (&days[0]["day"], &days[6]["day"]),
        (&json!("2026-01-05"), &json!("2026-01-11"))
    );
}

#[test]
fn the_week_averages_the_finished_days_against_their_targets() {
    let mut store = Store::new("period-averages");
    store
        .settings
        .insert("carbs_g_range".to_owned(), json!("50-60"));
    store
        .settings
        .insert("free_sugar_share_max".to_owned(), json!("10"));
    let meal = |at: &str, kcal: f64, carbs: f64, sugar: f64| {
        json!({"words": "a pie", "at": at, "force": true, "items": [{"description": "pie", "values": {
            "energy_kcal": kcal, "protein_g": 5, "fat_g": 10, "carbs_g": carbs, "sat_fat_g": 1,
            "free_sugar_g": sugar, "fibre_g": 3}}]})
    };
    store.ok("nutrition_log", meal("2026-01-13 12:00", 300.0, 55.0, 2.0));
    store.ok("nutrition_log", meal("2026-01-14 12:00", 900.0, 80.0, 20.0));
    // Today, the 15th, still running.
    store.ok("nutrition_log", meal("2026-01-15 08:00", 300.0, 10.0, 2.0));
    let week = store.ok(
        "nutrition_period",
        json!({"days": 3, "exclude_today": true}),
    );
    assert_eq!(value(&week, "/totals_without_today"), json!(true));
    assert_eq!(value(&week, "/days/2/totals/carbs_g"), json!(10.0));
    assert_eq!(
        value(&week, "/sums/carbs_g"),
        json!({"sum": 135.0, "complete_days": 2})
    );
    assert_eq!(value(&week, "/averages/carbs_g"), json!(67.5));
    assert_eq!(value(&week, "/averages_days/carbs_g"), json!(2));
    // 67.5 over the range 50-60 of both days.
    assert_eq!(value(&week, "/averages_states/carbs_g"), json!("over"));
    assert_eq!(
        value(&week, "/averages_goals/carbs_g"),
        json!({"min": 50.0, "max": 60.0, "days": 2})
    );
    // A share by day, and the share of the sums (88 of 1200 kcal), not the mean of 2.67 and 8.89.
    assert_eq!(value(&week, "/days/0/totals/free_sugar_share"), json!(2.67));
    assert_eq!(value(&week, "/days/1/totals/free_sugar_share"), json!(8.89));
    assert_eq!(value(&week, "/averages/free_sugar_share"), json!(7.33));
    // Under the owner's maximum of 10 %.
    assert_eq!(
        value(&week, "/averages_states/free_sugar_share"),
        json!("met")
    );
    // Without `exclude_today` today is averaged as before.
    let whole = store.ok("nutrition_period", json!({"days": 3}));
    assert_eq!(value(&whole, "/totals_without_today"), json!(false));
    assert_eq!(value(&whole, "/averages/carbs_g"), json!(48.33));
    // A past period has no today to leave out.
    let past = store.ok(
        "nutrition_period",
        json!({"to": "2026-01-14", "days": 2, "exclude_today": true}),
    );
    assert_eq!(value(&past, "/totals_without_today"), json!(false));
    assert_eq!(value(&past, "/averages/carbs_g"), json!(67.5));
}

#[test]
fn the_day_has_fat_and_carbs_stats_with_their_targets() {
    let mut store = Store::new("kbzhu");
    store
        .settings
        .insert("carbs_g_range".to_owned(), json!("50-60"));
    store
        .settings
        .insert("fat_g_range".to_owned(), json!("10-30"));
    let free = |words: &str, fat: f64, carbs: f64| {
        json!({"words": words, "force": true, "items": [{"description": words, "values": {
            "energy_kcal": 300, "protein_g": 5, "fat_g": fat, "carbs_g": carbs, "sat_fat_g": 1,
            "free_sugar_g": 2, "fibre_g": 3}}]})
    };
    store.ok("nutrition_log", free("a pie", 12.0, 40.0));
    store.ok("nutrition_log", free("a bun", 8.0, 25.0));
    let day = store.ok("nutrition_day", json!({}));
    assert_eq!(value(&day, "/stats/fat_g/value"), json!(20.0));
    assert_eq!(value(&day, "/stats/fat_g/unit"), json!("g"));
    assert_eq!(value(&day, "/stats/fat_g/target/min"), json!(10.0));
    assert_eq!(value(&day, "/stats/fat_g/target/max"), json!(30.0));
    assert_eq!(value(&day, "/stats/fat_g/state"), json!("met"));
    assert_eq!(value(&day, "/stats/carbs_g/value"), json!(65.0));
    assert_eq!(value(&day, "/stats/carbs_g/unit"), json!("g"));
    assert_eq!(value(&day, "/stats/carbs_g/target/min"), json!(50.0));
    assert_eq!(value(&day, "/stats/carbs_g/target/max"), json!(60.0));
    assert_eq!(value(&day, "/stats/carbs_g/state"), json!("over"));
    assert_eq!(value(&day, "/targets/carbs_g/max"), json!(60.0));
    store.settings.remove("carbs_g_range");
    let day = store.ok("nutrition_day", json!({}));
    assert_eq!(value(&day, "/stats/carbs_g/value"), json!(65.0));
    assert_eq!(value(&day, "/stats/carbs_g/target"), Value::Null);
    assert_eq!(value(&day, "/stats/carbs_g/state"), json!("unknown"));
}

#[test]
fn a_late_meal_moves_between_days_each_judged_by_the_target_it_had() {
    let mut store = Store::new("late");
    store.dated = vec![
        DatedValue {
            key: "protein_g_min".to_owned(),
            valid_from: "2026-01-01".to_owned(),
            value: "100".to_owned(),
        },
        DatedValue {
            key: "protein_g_min".to_owned(),
            valid_from: "2026-01-15".to_owned(),
            value: "40".to_owned(),
        },
    ];
    store
        .settings
        .insert("protein_g_min".to_owned(), json!("40"));
    // Logged today into yesterday, after the target changed.
    let late = store.call(
        "nutrition_log",
        json!({"words": "chicken", "at": "2026-01-14 20:00",
               "items": [{"product": "chicken breast", "amount": 200}]}),
    );
    assert!(late.ok, "{:?}", late.refusal);
    assert_eq!(event_names(&late), ["data.meal"]);
    let logged = late.result.unwrap();
    assert_eq!(value(&logged, "/day/day"), json!("2026-01-14"));
    assert_eq!(
        value(&logged, "/day/stats/protein_g/target/min"),
        json!(100.0)
    );
    assert_eq!(value(&logged, "/day/stats/protein_g/state"), json!("under"));
    let past = store.ok("nutrition_day", json!({"day": "2026-01-14"}));
    assert_eq!(value(&past, "/stats/protein_g/value"), json!(45.0));
    assert_eq!(value(&past, "/stats/protein_g/state"), json!("under"));
    // Moved to today, it is judged by today's target and leaves yesterday empty under its own.
    let moved = store.call(
        "nutrition_correct",
        json!({"meal_id": value(&logged, "/meal/meal_id"), "reason": "eaten this morning",
               "at": "2026-01-15 08:00"}),
    );
    assert!(moved.ok, "{:?}", moved.refusal);
    assert_eq!(event_names(&moved), ["data.meal"]);
    let corrected = moved.result.unwrap();
    assert_eq!(value(&corrected, "/day/day"), json!("2026-01-15"));
    assert_eq!(
        value(&corrected, "/day/stats/protein_g/target/min"),
        json!(40.0)
    );
    assert_eq!(
        value(&corrected, "/day/stats/protein_g/state"),
        json!("met")
    );
    assert_eq!(value(&corrected, "/previous_day/day"), json!("2026-01-14"));
    assert_eq!(
        value(&corrected, "/previous_day/stats/protein_g/target/min"),
        json!(100.0)
    );
    let past = store.ok("nutrition_day", json!({"day": "2026-01-14"}));
    assert_eq!(value(&past, "/meals"), json!([]));
    assert_eq!(value(&past, "/stats/protein_g/target/min"), json!(100.0));
}

#[test]
fn dishes_waiting_questions_and_periods() {
    let store = Store::new("dish");
    let dish = store.ok(
        "nutrition_dish",
        json!({"name": "Lentil soup", "cooked_g": 2000, "ingredients": [
            {"product": "lentils", "amount": 300}, {"product": "potato", "amount": 400},
            {"product": "olive oil", "amount": 20}]}),
    );
    let id = value(&dish, "/dish_id");
    assert_eq!(value(&dish, "/totals/energy_kcal"), json!(1540.8));
    let bowl = store.ok(
        "nutrition_log",
        json!({"words": "a bowl of soup", "items": [{"dish_id": id, "amount": 500}]}),
    );
    // A quarter of (1056 + 308 + 176.8) kcal.
    assert_eq!(value(&bowl, "/meal/totals/energy_kcal/value"), json!(385.2));
    let asked = store.ok(
        "nutrition_waiting",
        json!({"ask": {"question": "One slice or two?", "options": ["one", "two"]}}),
    );
    let qid = value(&asked, "/asked");
    let answered = store.ok(
        "nutrition_waiting",
        json!({"answer": {"id": qid, "option": "two"}}),
    );
    assert_eq!(value(&answered, "/open"), json!([]));
    let (code, _) = store.refused(
        "nutrition_waiting",
        json!({"answer": {"id": qid, "option": "one"}}),
    );
    assert_eq!(code, RefusalCode::Conflict);
    let period = store.ok("nutrition_period", json!({"days": 3}));
    assert_eq!(value(&period, "/days").as_array().map(Vec::len), Some(3));
    assert_eq!(value(&period, "/averages/energy_kcal"), json!(385.2));
    let lookup = store.ok(
        "nutrition_lookup_barcode",
        json!({"barcode": "2001234567890"}),
    );
    assert_eq!(
        value(&lookup, "/message"),
        json!("not found locally; online lookup unavailable")
    );
}

#[test]
fn an_amount_not_given_opens_a_question_whose_first_answer_corrects_the_meal() {
    let store = Store::new("asked");
    // One apple, no weight: the program logs one piece (180 g) and asks how many it was.
    let logged = store.ok(
        "nutrition_log",
        json!({"words": "an apple", "items": [{"product": "apple", "unit": "piece"}]}),
    );
    assert_eq!(
        value(&logged, "/meal/totals/energy_kcal/value"),
        json!(93.6)
    );
    let asked = value(&logged, "/asked");
    assert_eq!(asked.as_array().map(Vec::len), Some(1), "{asked}");
    assert_eq!(
        value(&logged, "/asked/0/options"),
        json!([
            "half a piece (90 g)",
            "one piece (180 g)",
            "two pieces (360 g)"
        ])
    );
    let qid = value(&logged, "/asked/0/id");
    let meal = value(&logged, "/meal/meal_id");
    // The question is open for the web and the chat alike.
    let open = store.ok("nutrition_waiting", json!({}));
    assert_eq!(value(&open, "/open/0/id"), qid);
    assert_eq!(value(&open, "/open/0/meal_id"), meal);
    // The first answer wins and corrects the meal in place, as a revision.
    let answer = store.call(
        "nutrition_waiting",
        json!({"answer": {"id": qid, "option": "two pieces (360 g)"}}),
    );
    assert!(answer.ok, "{:?}", answer.refusal);
    assert_eq!(event_names(&answer), ["data.meal"]);
    let answered = answer.result.unwrap();
    assert_eq!(value(&answered, "/answered/applied"), json!(true));
    assert_eq!(
        value(&answered, "/answered/meal/totals/energy_kcal/value"),
        json!(187.2)
    );
    assert_eq!(value(&answered, "/open"), json!([]));
    assert_eq!(store.count("SELECT COUNT(*) FROM meal"), 1);
    assert_eq!(store.count("SELECT COUNT(*) FROM meal_revision"), 1);
    let (code, _) = store.refused(
        "nutrition_waiting",
        json!({"answer": {"id": qid, "option": "one piece (180 g)"}}),
    );
    assert_eq!(code, RefusalCode::Conflict);
    let day = store.ok("nutrition_day", json!({}));
    assert_eq!(value(&day, "/totals/energy_kcal/value"), json!(187.2));

    // A usual portion answered with free text in grams.
    let rice = store.ok(
        "nutrition_log",
        json!({"words": "rice", "items": [{"product": "rice"}]}),
    );
    assert_eq!(value(&rice, "/meal/totals/energy_kcal/value"), json!(252.0));
    let qid = value(&rice, "/asked/0/id");
    let answered = store.ok(
        "nutrition_waiting",
        json!({"answer": {"id": qid, "text": "150 г"}}),
    );
    assert_eq!(value(&answered, "/answered/applied"), json!(true));
    assert_eq!(
        value(&answered, "/answered/meal/totals/energy_kcal/value"),
        json!(540.0)
    );

    // A text without grams is kept as the answer and changes nothing.
    let buckwheat = store.ok(
        "nutrition_log",
        json!({"words": "buckwheat", "items": [{"product": "buckwheat"}]}),
    );
    let qid = value(&buckwheat, "/asked/0/id");
    let answered = store.ok(
        "nutrition_waiting",
        json!({"answer": {"id": qid, "text": "a big plate"}}),
    );
    assert_eq!(value(&answered, "/answered/applied"), json!(false));
    assert_eq!(value(&answered, "/answered/answer"), json!("a big plate"));

    // A meal corrected before the answer keeps the correction: the answer applies nothing.
    let more = store.ok(
        "nutrition_log",
        json!({"words": "more rice", "at": "08:00", "items": [{"product": "rice", "unit": "portion"}]}),
    );
    let qid = value(&more, "/asked/0/id");
    let id = value(&more, "/meal/meal_id");
    store.ok(
        "nutrition_correct",
        json!({"meal_id": id, "reason": "the owner said 100 g", "items": [{"product": "rice", "amount": 100}]}),
    );
    let answered = store.ok(
        "nutrition_waiting",
        json!({"answer": {"id": qid, "option": "two portions (140 g)"}}),
    );
    assert_eq!(value(&answered, "/answered/applied"), json!(false));

    // Amounts the owner gave open no question.
    let weighed = store.ok(
        "nutrition_log",
        json!({"words": "rice 80 g", "at": "07:00", "items": [{"product": "rice", "amount": 80}]}),
    );
    assert!(weighed.get("asked").is_none(), "{weighed}");
}

#[test]
fn nutrition_goals_are_the_targets_of_the_day_as_a_goal_state() {
    // ADR-0143 section 1: the targets of nutrition_day with the same numbers, rounded for
    // display; energy a range, protein and fibre minimums, the shares maximums.
    let mut store = Store::new("goals");
    for (key, target) in [
        ("energy_kcal_range", "1800-2200"),
        ("protein_g_min", "120"),
        ("fibre_g_min", "25"),
        ("free_sugar_share_max", "10"),
        ("sat_fat_share_max", "10"),
    ] {
        store.settings.insert(key.to_owned(), json!(target));
    }
    let empty = store.ok("nutrition_goals", json!({}));
    let state: paseka_contracts::generated::c12::GoalState =
        serde_json::from_value(empty.clone()).unwrap();
    assert_eq!(state.day, "2026-01-15");
    let ids: Vec<&str> = state.items.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "energy_kcal",
            "protein_g",
            "fibre_g",
            "free_sugar_share",
            "sat_fat_share"
        ],
        "fat and carbs have no target here"
    );
    store.ok(
        "nutrition_log",
        json!({"words": "a pie", "items": [{"description": "pie", "estimate": true, "values": {
            "energy_kcal": 300.4, "protein_g": 5.3, "fat_g": 12, "carbs_g": 40, "sat_fat_g": 5,
            "free_sugar_g": 18, "fibre_g": 2}}]}),
    );
    let day = store.ok("nutrition_day", json!({}));
    let goals = store.ok("nutrition_goals", json!({"day": "2026-01-15"}));
    let item = |id: &str| {
        goals["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"] == json!(id))
            .cloned()
            .unwrap()
    };
    assert_eq!(
        item("energy_kcal"),
        json!({"id": "energy_kcal", "label": "energy", "period": "day", "unit": "kcal",
               "value": 300.0, "min": 1800.0, "max": 2200.0, "state": "under", "remaining": 1500.0})
    );
    assert_eq!(item("protein_g")["value"], json!(5.0));
    assert_eq!(item("protein_g")["remaining"], json!(115.0));
    assert_eq!(item("fibre_g")["remaining"], json!(23.0));
    // Over a maximum: no minimum, so nothing remains; the state is the program's.
    let sugar = item("free_sugar_share");
    assert_eq!(sugar["state"], json!("over"));
    assert_eq!(sugar["max"], json!(10.0));
    assert_eq!(sugar.get("remaining"), None);
    assert_eq!(
        sugar["value"].as_f64(),
        day["stats"]["free_sugar_share"]["value"]
            .as_f64()
            .map(|v| (v * 10.0).round() / 10.0)
    );
    for key in [
        "energy_kcal",
        "protein_g",
        "fibre_g",
        "free_sugar_share",
        "sat_fat_share",
    ] {
        assert_eq!(item(key)["state"], day["stats"][key]["state"], "{key}");
    }
    assert_eq!(
        store.refused("nutrition_goals", json!({"day": "15.01"})).0,
        RefusalCode::Invalid
    );
}

/// The owner's report of the first install (2026-12-06): right after the plugin was turned on,
/// with an empty day, a goal nudge named "fibre 0 of 25 g", a target nobody set. A fresh store
/// with every target setting as the host sends it (the manifest's empty defaults) judges no
/// target and has no goal, before and after a meal (ADR-0143, amendment of 2026-12-06).
#[test]
fn a_fresh_store_has_no_target_and_no_goal_until_the_owner_sets_one() {
    let mut store = Store::new("fresh-goals");
    for key in [
        "energy_kcal_range",
        "protein_g_min",
        "fat_g_range",
        "carbs_g_range",
        "free_sugar_share_max",
        "sat_fat_share_max",
        "fibre_g_min",
    ] {
        store.settings.insert(key.to_owned(), json!(""));
    }
    let no_goal = |store: &Store| {
        let day = store.ok("nutrition_day", json!({}));
        for (key, stat) in day["stats"].as_object().unwrap() {
            assert_eq!(stat["target"], Value::Null, "{key}");
            assert_eq!(stat["state"], json!("unknown"), "{key}");
        }
        for (key, target) in day["targets"].as_object().unwrap() {
            assert_eq!(target, &json!({"min": null, "max": null}), "{key}");
        }
        let goals = store.ok("nutrition_goals", json!({}));
        assert_eq!(goals, json!({"day": "2026-01-15", "items": []}));
    };
    no_goal(&store);
    store.ok("nutrition_log", weighed_soup(400.0));
    no_goal(&store);
    // The owner's first target is the only goal.
    store.settings.insert("fibre_g_min".to_owned(), json!("30"));
    let goals = store.ok("nutrition_goals", json!({}));
    let items = goals["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{goals}");
    assert_eq!(items[0]["id"], json!("fibre_g"));
    assert_eq!(items[0]["remaining"], json!(25.0));
}

fn event_names(response: &Response) -> Vec<String> {
    response
        .events
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(|e| e.name.clone())
        .collect()
}

#[test]
fn a_logged_meal_publishes_its_record_with_its_totals_and_estimate() {
    let mut store = Store::new("publish-log");
    store.offset = 3 * 3600;
    let catalogue = store.call(
        "nutrition_log",
        json!({
            "words": "съел 150 г гречки и куриную грудку 120 г",
            "items": [{"product": "гречка", "amount": 150}, {"product": "куриная грудка", "amount": 120}]
        }),
    );
    assert_eq!(event_names(&catalogue), ["data.meal"]);
    let id = value(catalogue.result.as_ref().unwrap(), "/meal/meal_id");
    assert_eq!(
        one_record(&catalogue),
        json!({
            "source_ref": format!("nutrition:meal:{id}"), "at": "2026-01-15T12:00:00+03:00",
            "at_local": "2026-01-15 12:00", "day": "2026-01-15", "energy_kcal": 658.5,
            "protein_g": 47.0, "fat_g": 8.2, "carbs_g": 107.3, "estimate": true
        })
    );
    let soup = one_record(&store.call("nutrition_log", weighed_soup(250.04)));
    assert_eq!(
        [
            &soup["energy_kcal"],
            &soup["protein_g"],
            &soup["fat_g"],
            &soup["carbs_g"]
        ],
        [&json!(250.0), &json!(12.3), &json!(8.1), &json!(30.0)]
    );
    assert_eq!(soup["estimate"], json!(false));
    assert!(soup.get("deleted").is_none(), "{soup}");
}

/// Stores the protein of the one item of the meal `logged` answered as `null`, as a row stored
/// before every value became required keeps it.
fn forget_protein(store: &Store, logged: &Value) {
    forget(store, logged, "protein_g");
}

/// Drops `key` from the nutrients of the meal `logged`, as a legacy record without it.
fn forget(store: &Store, logged: &Value, key: &str) {
    let conn = rusqlite::Connection::open(store.dir.0.join("store.sqlite")).unwrap();
    let id = value(logged, "/meal/meal_id").as_i64().unwrap();
    let stored: String = conn
        .query_row(
            "SELECT nutrients FROM meal_item WHERE meal_id = ?1",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    let mut nutrients: Value = serde_json::from_str(&stored).unwrap();
    nutrients[key] = Value::Null;
    conn.execute(
        "UPDATE meal_item SET nutrients = ?1 WHERE meal_id = ?2",
        rusqlite::params![nutrients.to_string(), id],
    )
    .unwrap();
}

#[test]
fn an_incomplete_total_marks_the_record_an_estimate() {
    let store = Store::new("publish-incomplete");
    store.ok("nutrition_log", weighed_soup(250.0));
    let legacy = store.ok("nutrition_log", weighed_soup(300.0));
    forget_protein(&store, &legacy);
    let replay = store.call("nutrition_replay", json!({"type": "meal"}));
    let (records, _) = published(&replay);
    assert_eq!(records.len(), 2);
    assert_eq!(
        (&records[0]["estimate"], &records[0]["protein_g"]),
        (&json!(false), &json!(12.3))
    );
    assert_eq!(
        (&records[1]["estimate"], &records[1]["protein_g"]),
        (&json!(true), &json!(0.0))
    );
}

/// The text of the one `notify` event of an evening tool's answer, whose result is empty; at most
/// 280 characters.
fn evening_text(response: &Response) -> String {
    assert!(response.ok, "{:?}", response.refusal);
    assert_eq!(response.result, Some(json!({})));
    assert_eq!(event_names(response), ["notify"]);
    let text = response.events.as_deref().unwrap()[0].payload["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(text.chars().count() <= 280, "{text}");
    text
}

/// The SQLite file change counter of the store, which every committed write raises.
fn change_counter(store: &Store) -> Vec<u8> {
    std::fs::read(store.dir.0.join("store.sqlite")).unwrap()[24..28].to_vec()
}

#[test]
fn the_evening_line_gives_the_days_energy_and_protein_against_its_targets() {
    let mut store = Store::new("evening");
    store
        .settings
        .insert("energy_kcal_range".to_owned(), json!("1800-2200"));
    store
        .settings
        .insert("protein_g_min".to_owned(), json!("120"));
    store.ok(
        "nutrition_log",
        json!({"words": "a stew", "items": [{"description": "stew", "values": {
            "energy_kcal": 1850, "protein_g": 95, "fat_g": 64, "carbs_g": 210, "sat_fat_g": 21,
            "free_sugar_g": 33, "fibre_g": 27}}]}),
    );
    let mut texts = Vec::new();
    for lang in [ContextLang::En, ContextLang::Ru] {
        store.lang = lang;
        let text = evening_text(&store.call("nutrition_evening", json!({})));
        for number in ["1850", "1800", "2200", "95", "120"] {
            assert!(text.contains(number), "{lang:?}: {number} not in {text}");
        }
        texts.push(text);
    }
    assert_eq!(
        texts[0],
        "energy 1850 kcal (1800–2200), protein 95 g (≥120)"
    );
    assert_eq!(texts[1], "энергия 1850 ккал (1800–2200), белок 95 г (≥120)");
}

#[test]
fn the_evening_line_says_unknown_for_an_incomplete_total() {
    let mut store = Store::new("evening-unknown");
    store
        .settings
        .insert("protein_g_min".to_owned(), json!("120"));
    let logged = store.ok("nutrition_log", weighed_soup(450.0));
    forget_protein(&store, &logged);
    let day = store.ok("nutrition_day", json!({}));
    assert_eq!(value(&day, "/stats/protein_g/complete"), json!(false));
    assert_eq!(
        evening_text(&store.call("nutrition_evening", json!({}))),
        "energy 450 kcal, protein unknown"
    );
    store.lang = ContextLang::Ru;
    assert_eq!(
        evening_text(&store.call("nutrition_evening", json!({}))),
        "энергия 450 ккал, белок неизвестно"
    );
}

#[test]
fn the_evening_writes_nothing_and_an_empty_day_still_has_its_line() {
    let store = Store::new("evening-read");
    store.ok("nutrition_log", weighed_soup(450.0));
    let before = change_counter(&store);
    let first = evening_text(&store.call("nutrition_evening", json!({})));
    let second = evening_text(&store.call("nutrition_evening", json!({})));
    assert_eq!(change_counter(&store), before);
    assert_eq!(first, second);
    assert_eq!(
        evening_text(&store.call("nutrition_evening", json!({"day": "2026-01-10"}))),
        "energy 0 kcal, protein 0 g"
    );
}

#[test]
fn a_correction_of_items_or_time_publishes_the_meal_again_and_one_of_words_does_not() {
    let store = Store::new("publish-correct");
    let logged = store.ok(
        "nutrition_log",
        json!({"words": "rice", "items": [{"product": "rice", "amount": 70}]}),
    );
    let id = value(&logged, "/meal/meal_id");
    let grams = store.call(
        "nutrition_correct",
        json!({"meal_id": id, "reason": "the owner said 100 g", "items": [{"product": "rice", "amount": 100}]}),
    );
    assert_eq!(event_names(&grams), ["data.meal"]);
    let record = one_record(&grams);
    assert_eq!(record["source_ref"], json!(format!("nutrition:meal:{id}")));
    assert_eq!(record["energy_kcal"], json!(360.0));
    let moved = one_record(&store.call(
        "nutrition_correct",
        json!({"meal_id": id, "reason": "eaten earlier", "at": "08:00"}),
    ));
    assert_eq!(
        (&moved["at"], &moved["at_local"], &moved["energy_kcal"]),
        (
            &json!("2026-01-15T08:00:00+00:00"),
            &json!("2026-01-15 08:00"),
            &json!(360.0)
        )
    );
    let words = store.call(
        "nutrition_correct",
        json!({"meal_id": id, "reason": "typo", "words": "white rice"}),
    );
    assert!(words.ok, "{:?}", words.refusal);
    assert!(event_names(&words).is_empty(), "{:?}", words.events);
}

#[test]
fn a_deleted_meal_is_published_deleted_with_its_last_version() {
    let store = Store::new("publish-delete");
    let logged = store.ok(
        "nutrition_log",
        json!({"words": "rice", "at": "08:00", "items": [{"product": "rice", "amount": 100}]}),
    );
    let id = value(&logged, "/meal/meal_id");
    let gone = one_record(&store.call(
        "nutrition_correct",
        json!({"meal_id": id, "reason": "logged twice", "delete": true}),
    ));
    assert_eq!(
        gone,
        json!({
            "source_ref": format!("nutrition:meal:{id}"), "at": "2026-01-15T08:00:00+00:00",
            "at_local": "2026-01-15 08:00", "day": "2026-01-15", "energy_kcal": 360.0,
            "protein_g": 6.7, "fat_g": 0.7, "carbs_g": 79.0, "estimate": true, "deleted": true
        })
    );
    let replay = store.call("nutrition_replay", json!({"type": "meal"}));
    assert_eq!(published(&replay), (Vec::new(), 0));
}

#[test]
fn the_replay_sends_every_stored_meal_in_events_of_at_most_a_hundred() {
    let store = Store::new("publish-replay");
    store.ok("nutrition_log", weighed_soup(250.0));
    // A hundred copies of the logged meal in one transaction: a hundred logs would take seconds.
    let mut conn = rusqlite::Connection::open(store.dir.0.join("store.sqlite")).unwrap();
    let tx = conn.transaction().unwrap();
    for _ in 0..100 {
        tx.execute(
            "INSERT INTO meal (at, local_at, logged_at, day, words, origin, fingerprint)
             SELECT at, local_at, logged_at, day, words, origin, fingerprint FROM meal WHERE id = 1",
            [],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO meal_item (meal_id, pos, description, nutrients, estimates, source)
             SELECT last_insert_rowid(), pos, description, nutrients, estimates, source
             FROM meal_item WHERE meal_id = 1",
            [],
        )
        .unwrap();
    }
    tx.commit().unwrap();
    let replay = store.call("nutrition_replay", json!({"type": "meal"}));
    assert!(replay.ok, "{:?}", replay.refusal);
    assert_eq!(
        replay.result,
        Some(json!({"type": "meal", "sent": 101, "events": 2}))
    );
    let sizes: Vec<usize> = replay
        .events
        .as_deref()
        .unwrap()
        .iter()
        .map(|e| e.payload["records"].as_array().unwrap().len())
        .collect();
    assert_eq!(sizes, [100, 1]);
    let (records, _) = published(&replay);
    let refs: std::collections::BTreeSet<&str> = records
        .iter()
        .map(|r| r["source_ref"].as_str().unwrap())
        .collect();
    assert_eq!(refs.len(), 101);
    assert_eq!(
        (&records[100]["source_ref"], &records[100]["energy_kcal"]),
        (&json!("nutrition:meal:101"), &json!(250.0))
    );
    let (code, message) = store.refused("nutrition_replay", json!({"type": "weight"}));
    assert_eq!(code, RefusalCode::Invalid);
    assert!(message.contains("meal"), "{message}");
}

/// What one run of the program binary wrote: its `Call` lines and its response.
struct Run {
    calls: Vec<Value>,
    response: Response,
}

impl Run {
    fn ok(&self) -> &Value {
        assert!(self.response.ok, "{:?}", self.response.refusal);
        self.response.result.as_ref().unwrap()
    }

    /// The `args` of its `Call` lines, each of `data_query`.
    fn queries(&self) -> Vec<Value> {
        self.calls
            .iter()
            .map(|c| {
                assert_eq!(c["tool"], json!("data_query"));
                c["args"].clone()
            })
            .collect()
    }
}

/// Runs the program binary on `request` with the host's `answers`, one line each, after it.
fn run(request: &Request, answers: &[Value]) -> Run {
    let mut child = Command::new(env!("CARGO_BIN_EXE_paseka-plugin-nutrition"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        writeln!(stdin, "{}", serde_json::to_string(request).unwrap()).unwrap();
        for a in answers {
            writeln!(stdin, "{a}").unwrap();
        }
    }
    let mut calls = Vec::new();
    let mut response = None;
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        let line: Value = serde_json::from_str(&line.unwrap()).unwrap();
        match line["type"].as_str() {
            Some("call") => calls.push(line),
            Some("response") => response = Some(serde_json::from_value(line).unwrap()),
            other => panic!("an unexpected line of type {other:?}"),
        }
    }
    assert!(child.wait().unwrap().success());
    Run {
        calls,
        response: response.unwrap(),
    }
}

/// A `data_query` page of `records`, with `next` when given.
fn page(records: &[Value], next: Option<u64>) -> Value {
    let mut p = json!({"records": records});
    if let Some(n) = next {
        p["next"] = json!(n);
    }
    json!({"type": "result", "tool": "data_query", "ok": true, "result": p})
}

/// The host's refusal of `data_query` with `code`.
fn query_refused(code: &str) -> Value {
    json!({"type": "result", "tool": "data_query", "ok": false,
           "refusal": {"code": code, "message": "data_query: refused"}})
}

/// A live `weight` record `id` of the layer showing `grams` at UTC `at` (`YYYY-MM-DDTHH:MM`).
fn weigh_in(id: u64, at: &str, grams: i64) -> Value {
    json!({
        "id": id, "type": "weight", "revision": 1, "at": format!("{at}:00+00:00"),
        "at_local": at.replace('T', " "), "day": &at[..10], "value": {"weight_g": grams},
        "corrected": false, "deleted": false, "sources": [],
    })
}

/// A `data_query` of `weight` for the days `from..=to`, after `after` when given.
fn query(from: &str, to: &str, after: Option<u64>) -> Value {
    let mut q = json!({"type": "weight", "from": from, "to": to, "limit": 500});
    if let Some(a) = after {
        q["after"] = json!(a);
    }
    q
}

#[test]
fn the_days_weight_is_the_latest_weigh_in_by_time_across_pages() {
    let s = Store::new("weight-pages");
    let day = s.request(
        Op::Call,
        Some("nutrition_day"),
        json!({"day": "2026-01-14"}),
    );
    let run = run(
        &day,
        &[
            page(&[weigh_in(3, "2026-01-13T20:00", 78_100)], Some(3)),
            page(&[weigh_in(5, "2026-01-13T07:30", 78_650)], None),
        ],
    );
    assert_eq!(
        run.queries(),
        [
            query("2025-12-15", "2026-01-14", None),
            query("2025-12-15", "2026-01-14", Some(3))
        ]
    );
    assert_eq!(
        run.ok()["weight"],
        json!({"value": 78.1, "unit": "kg", "target": null, "state": "unknown",
               "note": "2026-01-13 20:00", "day": "2026-01-13", "local_at": "2026-01-13 20:00"})
    );
    let without = s.ok("nutrition_day", json!({"day": "2026-01-14"}));
    let mut shown = run.ok().clone();
    shown.as_object_mut().unwrap().remove("weight");
    assert_eq!(shown, without);
}

#[test]
fn the_wider_query_runs_only_when_thirty_days_hold_no_weigh_in() {
    let s = Store::new("weight-wider");
    let day = s.request(
        Op::Call,
        Some("nutrition_day"),
        json!({"day": "2026-01-14"}),
    );
    let older = run(
        &day,
        &[
            page(&[], None),
            page(&[weigh_in(2, "2025-11-02T08:00", 80_000)], None),
        ],
    );
    assert_eq!(
        older.queries(),
        [
            query("2025-12-15", "2026-01-14", None),
            query("0000-01-01", "2025-12-14", None)
        ]
    );
    assert_eq!(older.ok()["weight"]["value"], json!(80));
    assert_eq!(older.ok()["weight"]["day"], json!("2025-11-02"));
    let none = run(&day, &[page(&[], None), page(&[], None)]);
    assert_eq!(none.queries().len(), 2);
    assert_eq!(none.ok().get("weight"), None);
}

#[test]
fn no_weight_when_the_run_may_not_call() {
    let s = Store::new("weight-absent");
    let mut day = s.request(Op::Call, Some("nutrition_day"), json!({}));
    day.may_call = false;
    let relayed = run(&day, &[]);
    assert_eq!(relayed.calls, Vec::<Value>::new());
    assert_eq!(relayed.ok().get("weight"), None);
    assert_eq!(relayed.ok()["day"], json!("2026-01-15"));
}

#[test]
fn another_refusal_of_data_query_fails_the_day() {
    let s = Store::new("weight-refused");
    let day = s.request(Op::Call, Some("nutrition_day"), json!({}));
    let refused = run(&day, &[query_refused("not_allowed")]);
    assert!(!refused.response.ok, "{:?}", refused.response.result);
    assert_eq!(
        refused.response.refusal.unwrap().code,
        RefusalCode::NotAllowed
    );
}

/// A free meal of `kcal` with 5 g of protein, eaten at the local `at`.
fn kcal_meal(at: &str, kcal: f64) -> Value {
    json!({"words": "a pie", "at": at, "force": true, "items": [{"description": "pie", "values": {
        "energy_kcal": kcal, "protein_g": 5, "fat_g": 10, "carbs_g": 30, "sat_fat_g": 1,
        "free_sugar_g": 2, "fibre_g": 3}}]})
}

/// The states of the first layer of a `nutrition_days` answer, in day order.
fn day_states(days: &Value) -> Vec<Value> {
    days["layers"][0]["days"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["state"].clone())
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
fn each_day_up_to_today_names_the_energy_target_it_had() {
    let mut store = Store::new("days-goal");
    store.dated = vec![
        dated("energy_kcal_range", "2026-01-12", "1500-2000"),
        dated("energy_kcal_range", "2026-01-13", "1500-"),
        dated("energy_kcal_range", "2026-01-14", "-1799.6"),
    ];
    for day in ["2026-01-11", "2026-01-12", "2026-01-13", "2026-01-15"] {
        store.ok("nutrition_log", kcal_meal(&format!("{day} 08:00"), 1900.0));
    }
    let days = store.ok(
        "nutrition_days",
        json!({"from": "2026-01-11", "to": "2026-01-16", "today": "2026-01-15"}),
    );
    assert_eq!(
        day_states(&days),
        ["open", "met", "met", "no_data", "open", "no_data"]
    );
    let ceiling = json!({"max": 1800.0, "text": "≤1800"});
    assert_eq!(
        day_goals(&days["layers"][0]),
        [
            Value::Null,
            json!({"min": 1500.0, "max": 2000.0, "text": "1500–2000"}),
            json!({"min": 1500.0, "text": "≥1500"}),
            ceiling.clone(),
            ceiling,
            Value::Null
        ]
    );
}

#[test]
fn the_days_judge_each_finished_day_as_the_week_does_and_total_without_today() {
    let mut store = Store::new("days-week");
    store
        .settings
        .insert("energy_kcal_range".to_owned(), json!("1500-2000"));
    store
        .settings
        .insert("protein_g_min".to_owned(), json!("100"));
    store.ok("nutrition_log", kcal_meal("2026-01-12 12:00", 1800.0));
    store.ok("nutrition_log", kcal_meal("2026-01-13 12:00", 1200.0));
    store.ok("nutrition_log", kcal_meal("2026-01-13 19:00", 1300.0));
    // Nothing on the 14th; today, the 15th, runs; the 16th is to come.
    store.ok("nutrition_log", kcal_meal("2026-01-15 08:00", 900.0));
    let days = store.ok(
        "nutrition_days",
        json!({"from": "2026-01-12", "to": "2026-01-16", "today": "2026-01-15"}),
    );
    assert_eq!(
        (&days["from"], &days["to"]),
        (&json!("2026-01-12"), &json!("2026-01-16"))
    );
    let layers = days["layers"].as_array().unwrap();
    assert_eq!(layers.len(), 1);
    assert_eq!(
        (&layers[0]["id"], &layers[0]["label"], &layers[0]["unit"]),
        (&json!("food"), &json!("Food"), &json!("kcal"))
    );
    assert_eq!(
        day_states(&days),
        [
            json!("met"),
            json!("missed"),
            json!("no_data"),
            json!("open"),
            json!("no_data")
        ]
    );
    let cells = layers[0]["days"].as_array().unwrap();
    let days_listed: Vec<&Value> = cells.iter().map(|c| &c["day"]).collect();
    assert_eq!(
        days_listed,
        [
            &json!("2026-01-12"),
            &json!("2026-01-13"),
            &json!("2026-01-14"),
            &json!("2026-01-15"),
            &json!("2026-01-16")
        ]
    );
    assert_eq!(cells[0]["value"], json!(1800.0));
    assert_eq!(cells[0]["lines"], json!(["protein 5 of 100 g", "meals: 1"]));
    assert_eq!(cells[1]["value"], json!(2500.0));
    assert_eq!(
        cells[1]["lines"],
        json!(["protein 10 of 100 g", "meals: 2", "over by 500 kcal"])
    );
    assert_eq!(
        cells[2],
        json!({"day": "2026-01-14", "state": "no_data",
               "goal": {"min": 1500.0, "max": 2000.0, "text": "1500–2000"}})
    );
    assert_eq!(cells[3]["value"], json!(900.0));
    assert_eq!(cells[4], json!({"day": "2026-01-16", "state": "no_data"}));
    // The finished days only: the 12th and the 13th, today left out.
    assert_eq!(
        layers[0]["total"],
        json!({"sum": 4300.0, "average": 2150.0, "met": 1, "judged": 2})
    );
    // The plugin's own week judges the energy of those days the same way.
    let week = store.ok("nutrition_period", json!({"to": "2026-01-13", "days": 2}));
    assert_eq!(value(&week, "/days/0/states/energy_kcal"), json!("met"));
    assert_eq!(value(&week, "/days/1/states/energy_kcal"), json!("over"));
}

#[test]
fn a_finished_day_of_unknown_energy_is_open_and_left_out_of_the_total() {
    let mut store = Store::new("days-unknown");
    store
        .settings
        .insert("energy_kcal_range".to_owned(), json!("1500-2000"));
    store.ok("nutrition_log", kcal_meal("2026-01-12 12:00", 1800.0));
    store.ok("nutrition_log", kcal_meal("2026-01-13 12:00", 1700.0));
    let legacy = store.ok("nutrition_log", kcal_meal("2026-01-13 19:00", 400.0));
    forget(&store, &legacy, "energy_kcal");
    let days = store.ok(
        "nutrition_days",
        json!({"from": "2026-01-12", "to": "2026-01-14", "today": "2026-01-14"}),
    );
    assert_eq!(
        day_states(&days),
        [json!("met"), json!("open"), json!("no_data")]
    );
    // As the plugin's week averages: only the 12th, whose energy is complete, counts.
    assert_eq!(
        days["layers"][0]["total"],
        json!({"sum": 1800.0, "average": 1800.0, "met": 1, "judged": 1})
    );
}

#[test]
fn the_goals_speak_the_asked_language() {
    let mut store = Store::new("goals-ru");
    store.lang = ContextLang::Ru;
    store
        .settings
        .insert("energy_kcal_range".to_owned(), json!("1500-2000"));
    store.ok("nutrition_log", kcal_meal("2026-01-14 12:00", 1000.0));
    let goals = store.ok("nutrition_goals", json!({"day": "2026-01-14"}));
    let item = &goals["items"][0];
    assert_eq!(
        (&item["label"], &item["unit"]),
        (&json!("энергия"), &json!("ккал"))
    );
}

#[test]
fn the_days_speak_the_asked_language() {
    let mut store = Store::new("days-ru");
    store.lang = ContextLang::Ru;
    store
        .settings
        .insert("energy_kcal_range".to_owned(), json!("1500-2000"));
    store
        .settings
        .insert("protein_g_min".to_owned(), json!("100"));
    store.ok("nutrition_log", kcal_meal("2026-01-14 12:00", 1000.0));
    let days = store.ok(
        "nutrition_days",
        json!({"from": "2026-01-14", "to": "2026-01-14", "today": "2026-01-15"}),
    );
    let layer = &days["layers"][0];
    assert_eq!(
        (&layer["label"], &layer["unit"]),
        (&json!("Еда"), &json!("ккал"))
    );
    assert_eq!(layer["days"][0]["state"], json!("missed"));
    assert_eq!(
        layer["days"][0]["lines"],
        json!(["белок 5 из 100 г", "приёмов пищи: 1", "меньше на 500 ккал"])
    );
}

#[test]
fn a_day_without_an_energy_target_is_open_and_not_judged() {
    let store = Store::new("days-open");
    store.ok("nutrition_log", kcal_meal("2026-01-13 12:00", 1700.0));
    store.ok("nutrition_log", kcal_meal("2026-01-14 12:00", 2100.0));
    let days = store.ok(
        "nutrition_days",
        json!({"from": "2026-01-13", "to": "2026-01-15", "today": "2026-01-15"}),
    );
    assert_eq!(
        day_states(&days),
        [json!("open"), json!("open"), json!("no_data")]
    );
    assert_eq!(day_goals(&days["layers"][0]), vec![Value::Null; 3]);
    assert_eq!(
        days["layers"][0]["days"][0]["lines"],
        json!(["protein 5 g", "meals: 1"])
    );
    assert_eq!(
        days["layers"][0]["total"],
        json!({"sum": 3800.0, "average": 1900.0, "met": 0, "judged": 0})
    );
    // A range with no finished day has no sum and no average.
    let ahead = store.ok(
        "nutrition_days",
        json!({"from": "2026-01-16", "to": "2026-01-17", "today": "2026-01-15"}),
    );
    assert_eq!(ahead["layers"][0]["total"], json!({"met": 0, "judged": 0}));
}

#[test]
fn the_days_refuse_a_reversed_or_too_long_range_and_bad_dates() {
    let store = Store::new("days-range");
    for args in [
        json!({"from": "2026-01-15", "to": "2026-01-14", "today": "2026-01-15"}),
        json!({"from": "2026-01-01", "to": "2026-02-12", "today": "2026-01-15"}),
        json!({"from": "2026-01-01", "to": "2026-01-32", "today": "2026-01-15"}),
        json!({"from": "2026-01-01", "to": "2026-01-02", "today": "15.01.2026"}),
        json!({"from": "2026-01-01", "to": "2026-01-02"}),
    ] {
        let (code, message) = store.refused("nutrition_days", args.clone());
        assert_eq!(code, RefusalCode::Invalid, "{args}: {message}");
    }
    // Exactly 42 days is a month grid of six weeks.
    let grid = store.ok(
        "nutrition_days",
        json!({"from": "2026-01-01", "to": "2026-02-11", "today": "2026-01-15"}),
    );
    assert_eq!(grid["layers"][0]["days"].as_array().unwrap().len(), 42);
}
