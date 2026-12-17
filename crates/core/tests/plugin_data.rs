//! The core data types through the plugin host (ADR-0160 sections 1 to 3, ADR-0167 sections 5,
//! 6 and 8), with fixture packages run by the scripted `paseka-plugin-fake`: the connector `watch`
//! writes `workout` and `steps_day`, the plugin `moves` reads both with no `[[uses]]`, `rogue` sends `data.workout` without writing it, `kitchen` writes `meal` into the
//! data layer, `diary` reads it with `data_query` and `coach` with a tool. `scale` writes and
//! reads `weight` and corrects it with `data_correct`, and `weigher` reads it with a tool.
//! `garmin` writes sleep, and `activity` writes the owner's sleep by hand, reads it and corrects
//! it. A product's new record from a run of face `host` is dropped unless the layer holds it or
//! the run is the writer's first replay (ADR-0177 section 8). Fictional data only.

#![allow(missing_docs, clippy::unwrap_used)]

mod common;

use std::fs;
use std::path::Path;

use common::Scratch;
use common::packages::{audit, head, settings, stage, tool, write_package};
use paseka_contracts::generated::c12::{DataType, Event, Face};
use paseka_contracts::plugin_client::ClientRequest;
use paseka_core::plugins::host::now;
use paseka_core::plugins::layer::{self, Cause, Layer, Query, Select};
use paseka_core::plugins::{Host, client};
use serde_json::{Map, Value, json};

fn writes(ty: &str, replay: &str) -> String {
    format!("\n[[writes]]\ntype = \"{ty}\"\nreplay = \"{replay}\"\n")
}

fn reads(ty: &str, tool: &str) -> String {
    format!("\n[[reads]]\ntype = \"{ty}\"\ntool = \"{tool}\"\n")
}

/// The writer of both types; its replay keeps its request.
fn watch() -> String {
    head("watch", "connector")
        + &tool("fake_data", "write")
        + &tool("fake_keep", "write")
        + &writes("steps_day", "fake_keep")
        + &writes("workout", "fake_keep")
}

/// The reader of both types; its tool keeps each event.
fn moves() -> String {
    head("moves", "product")
        + &tool("fake_keep", "write")
        + &reads("workout", "fake_keep")
        + &reads("steps_day", "fake_keep")
}

/// A host over the packages `(name, plugin.toml)` in a scratch install.
fn host(scratch: &Scratch, packages: &[(&str, String)]) -> Host {
    let dir = scratch.0.join("plugins");
    for (name, toml) in packages {
        write_package(&dir, name, toml);
    }
    Host::open(settings(scratch)).unwrap()
}

/// The lines `fake_keep` kept in `plugin`'s store.
fn kept(scratch: &Scratch, plugin: &str) -> Vec<Value> {
    match fs::read_to_string(scratch.0.join("state").join(plugin).join("kept")) {
        Ok(text) => text
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => panic!("{e}"),
    }
}

fn run(id: &str) -> Value {
    json!({
        "source_ref": format!("watch:activity:{id}"), "sport": "trail_running",
        "source_type": "trail_running", "title": "Morning loop",
        "start": "2026-01-14T07:05:00+03:00", "start_local": "2026-01-14 07:05",
        "day": "2026-01-14", "duration_s": 3120, "distance_m": 8240
    })
}

fn steps(day: &str) -> Value {
    json!({"source_ref": format!("watch:steps:{day}"), "day": day, "steps": 8412})
}

/// `plugin` answers `fake_data` with `events`.
fn send(host: &Host, plugin: &str, events: &Value) {
    let mut args = Map::new();
    args.insert("events".to_owned(), events.clone());
    host.call(plugin, "fake_data", args, Face::Client, "en")
        .unwrap();
}

#[test]
fn a_writers_records_reach_its_reader_with_no_uses_and_again_on_a_resend() {
    let scratch = Scratch::new();
    let host = host(&scratch, &[("watch", watch()), ("moves", moves())]);
    host.enable("watch", "en").unwrap();
    host.enable("moves", "en").unwrap();
    let batch = json!([
        {"name": "data.workout", "day": "2026-01-14", "payload": {"records": [run("1"), run("2")]}},
        {"name": "data.steps_day", "payload": {"records": [steps("2026-01-14")]}}
    ]);
    send(&host, "watch", &batch);
    assert_eq!(host.deliver_due(now() + 1), 2);
    let taken = kept(&scratch, "moves");
    assert_eq!(taken.len(), 2, "{taken:?}");
    assert_eq!(taken[0]["face"], json!("host"));
    assert_eq!(taken[0]["event"]["name"], json!("data.workout"));
    assert_eq!(taken[0]["event"]["emitter"], json!("watch"));
    assert_eq!(taken[0]["event"]["day"], json!("2026-01-14"));
    assert_eq!(
        taken[0]["event"]["payload"],
        json!({"records": [run("1"), run("2")]})
    );
    assert_eq!(taken[1]["event"]["name"], json!("data.steps_day"));
    assert_eq!(
        taken[1]["event"]["payload"],
        json!({"records": [steps("2026-01-14")]})
    );
    // The same record again is a new delivery: the reader's idempotency is its own.
    send(
        &host,
        "watch",
        &json!([{"name": "data.workout", "payload": {"records": [run("1")]}}]),
    );
    assert_eq!(host.deliver_due(now() + 1), 1);
    let taken = kept(&scratch, "moves");
    assert_eq!(taken.len(), 3);
    assert_eq!(taken[2]["event"]["payload"], json!({"records": [run("1")]}));
    assert_ne!(taken[2]["event"]["id"], taken[0]["event"]["id"]);
    // Off, the reader gets nothing.
    host.disable("moves", "en").unwrap();
    send(
        &host,
        "watch",
        &json!([{"name": "data.workout", "payload": {"records": [run("3")]}}]),
    );
    assert_eq!(host.deliver_due(now() + 1), 0);
    assert_eq!(kept(&scratch, "moves").len(), 3);
}

#[test]
fn a_data_event_of_a_package_that_does_not_write_its_type_is_dropped() {
    let scratch = Scratch::new();
    let rogue = head("rogue", "product") + &tool("fake_data", "write");
    let host = host(
        &scratch,
        &[("watch", watch()), ("moves", moves()), ("rogue", rogue)],
    );
    for name in ["watch", "moves", "rogue"] {
        host.enable(name, "en").unwrap();
    }
    let rogue_run = json!({"name": "data.workout", "payload": {"records": [
        {"source_ref": "rogue:activity:1", "sport": "running", "source_type": "running",
         "start": "2026-01-14T07:05:00Z", "start_local": "2026-01-14 07:05",
         "day": "2026-01-14", "duration_s": 60}
    ]}});
    send(&host, "rogue", &json!([rogue_run]));
    // A type C12 does not define is dropped the same way.
    send(
        &host,
        "watch",
        &json!([{"name": "data.heart_rate_day", "payload": {"records": [steps("2026-01-14")]}}]),
    );
    assert_eq!(host.deliver_due(now() + 1), 0);
    assert_eq!(kept(&scratch, "moves"), Vec::<Value>::new());
    assert!(
        audit(&host, "rogue")
            .contains(&"dropped event data.workout: rogue does not write workout".to_owned()),
        "{:?}",
        audit(&host, "rogue")
    );
    assert!(
        audit(&host, "watch").contains(
            &"dropped event data.heart_rate_day: C12 defines no such data type".to_owned()
        ),
        "{:?}",
        audit(&host, "watch")
    );
}

#[test]
fn an_invalid_record_is_dropped_by_its_source_ref_and_the_rest_is_delivered() {
    let scratch = Scratch::new();
    let host = host(&scratch, &[("watch", watch()), ("moves", moves())]);
    host.enable("watch", "en").unwrap();
    host.enable("moves", "en").unwrap();
    let mut local = run("2");
    local["start"] = json!("2026-01-14T07:05:00");
    local["title"] = json!("Private words");
    let mut nameless = run("3");
    nameless.as_object_mut().unwrap().remove("source_ref");
    let records = json!([run("1"), local, nameless, run("4")]);
    send(
        &host,
        "watch",
        &json!([{"name": "data.workout", "payload": {"records": records}}]),
    );
    assert_eq!(host.deliver_due(now() + 1), 1);
    let taken = kept(&scratch, "moves");
    assert_eq!(
        taken[0]["event"]["payload"],
        json!({"records": [run("1"), run("4")]})
    );
    let lines = audit(&host, "watch");
    let dropped: Vec<&String> = lines.iter().filter(|l| l.starts_with("dropped")).collect();
    assert_eq!(
        dropped,
        [
            "dropped a workout record \"watch:activity:2\" of watch: start is not RFC 3339 with its offset",
            "dropped a workout record without source_ref of watch: missing field `source_ref`",
        ],
        "{lines:?}"
    );
    assert!(!lines.iter().any(|l| l.contains("Private")));
    // A batch of 101 records is no `data.workout` payload.
    let many: Vec<Value> = (0..101).map(|i| run(&i.to_string())).collect();
    send(
        &host,
        "watch",
        &json!([{"name": "data.workout", "payload": {"records": many}}]),
    );
    assert_eq!(host.deliver_due(now() + 1), 0);
    assert!(
        audit(&host, "watch").contains(
            &"dropped event data.workout: its payload is not 1 to 100 records".to_owned()
        )
    );
}

#[test]
fn turning_a_reader_or_a_writer_on_calls_the_writers_replay() {
    let scratch = Scratch::new();
    let broken = head("broken", "connector")
        + &tool("fake_refuse", "write")
        + &writes("workout", "fake_refuse");
    let host = host(
        &scratch,
        &[("watch", watch()), ("moves", moves()), ("broken", broken)],
    );
    // No reader yet: no replay.
    host.enable("watch", "en").unwrap();
    assert_eq!(kept(&scratch, "watch"), Vec::<Value>::new());
    host.enable("broken", "en").unwrap();
    // The reader on: each enabled writer's replay per type it reads; the failing one is an audit
    // line and the reader is on.
    let entry = host.enable("moves", "en").unwrap();
    assert!(entry.enabled);
    let replays = kept(&scratch, "watch");
    let asked: Vec<(&Value, &Value)> = replays.iter().map(|r| (&r["face"], &r["args"])).collect();
    assert_eq!(
        asked,
        [
            (&json!("host"), &json!({"type": "workout"})),
            (&json!("host"), &json!({"type": "steps_day"})),
        ]
    );
    assert!(
        audit(&host, "broken")
            .contains(&"replay of workout for moves failed: the fake refuses".to_owned()),
        "{:?}",
        audit(&host, "broken")
    );
    // The writer on while its reader is: its own replay, per type it writes.
    host.disable("watch", "en").unwrap();
    host.enable("watch", "en").unwrap();
    let replays = kept(&scratch, "watch");
    let asked: Vec<&Value> = replays[2..].iter().map(|r| &r["args"]).collect();
    assert_eq!(
        asked,
        [&json!({"type": "steps_day"}), &json!({"type": "workout"})]
    );
}

fn connector() -> String {
    head("bad", "connector") + &tool("fake_keep", "read")
}

fn product() -> String {
    head("bad", "product") + &tool("fake_keep", "read")
}

/// Each `(plugin.toml, needle)` of `cases` as the package `bad` in `dir`: refused at install and
/// at enable with a line holding the needle.
fn assert_refused(host: &Host, dir: &Path, cases: &[(String, &str)]) {
    for (toml, needle) in cases {
        write_package(dir, "bad", toml);
        let refused = host.package("bad").unwrap_err();
        assert!(
            refused.message.contains(needle),
            "{needle}: {}",
            refused.message
        );
        assert!(host.enable("bad", "en").is_err());
    }
}

#[test]
fn the_host_refuses_a_connector_that_breaks_its_class() {
    let scratch = Scratch::new();
    let cases: Vec<(String, &str)> = vec![
        (
            connector()
                + &writes("workout", "fake_keep")
                + "\n[[schedule]]\nid = \"day_line\"\nevening = true\ntool = \"fake_keep\"\n\
                   quiet_hours = true\n",
            "schedule day_line: a connector has no evening schedule",
        ),
        (
            connector() + &writes("workout", "fake_keep") + "\n[goals]\ntool = \"fake_keep\"\n",
            "a connector has no [goals]",
        ),
        (
            connector() + &writes("workout", "fake_keep") + "\n[days]\ntool = \"fake_keep\"\n",
            "a connector has no [days]",
        ),
        (
            connector()
                + &writes("workout", "fake_keep")
                + "\n[[uses]]\nplugin = \"moves\"\nversion = \"^0.1\"\nrequired = false\n",
            "a connector has no [[uses]]",
        ),
        (
            connector() + &writes("workout", "fake_keep") + &reads("steps_day", "fake_keep"),
            "a connector has no [[reads]]",
        ),
        (
            connector(),
            "a connector writes at least one data type in [[writes]]",
        ),
    ];
    let host = host(&scratch, &[]);
    let dir = scratch.0.join("plugins");
    assert_refused(&host, &dir, &cases);
    // A tab view in a connector.
    write_package(
        &dir,
        "bad",
        &(connector() + &writes("workout", "fake_keep")),
    );
    host.package("bad").unwrap();
    fs::create_dir_all(dir.join("bad/views")).unwrap();
    fs::write(dir.join("bad/views/web.json"), "{}").unwrap();
    let refused = host.package("bad").unwrap_err();
    assert!(
        refused
            .message
            .contains("a connector has no tab view views/web.json"),
        "{}",
        refused.message
    );
}

#[test]
fn the_host_refuses_a_package_that_breaks_the_reads_and_writes_rules() {
    let scratch = Scratch::new();
    let cases: Vec<(String, &str)> = vec![
        (
            connector() + &writes("heart_rate_day", "fake_keep"),
            "[[writes]] heart_rate_day: heart_rate_day is not a core type of C12",
        ),
        (
            product() + &reads("kcal_burned_day", "fake_keep"),
            "[[reads]] kcal_burned_day: kcal_burned_day is not a core type of C12",
        ),
        (
            product() + &reads("workout", "fake_keep") + &reads("workout", "fake_keep"),
            "[[reads]] workout twice",
        ),
        (
            connector() + &writes("weight", "fake_keep") + &writes("weight", "fake_keep"),
            "[[writes]] weight twice",
        ),
        (
            connector() + &writes("workout", "fake_replay"),
            "[[writes]] workout replay fake_replay is not a tool of the plugin",
        ),
        (
            product() + &reads("weight", "fake_take"),
            "[[reads]] weight tool fake_take is not a tool of the plugin",
        ),
        (
            product() + "\n[[reads]]\ntype = \"workout\"\n",
            "[[reads]] workout names no tool: workout is a delivered type",
        ),
        (
            connector() + "\n[[writes]]\ntype = \"weight\"\n",
            "[[writes]] weight names no replay: a connector replays each type it writes",
        ),
        (
            product() + "\n[[writes]]\ntype = \"steps_day\"\n",
            "[[writes]] steps_day names no replay: steps_day is a delivered type",
        ),
        (
            product() + "\n[[writes]]\ntype = \"meal\"\nimport = \"fake_keep\"\n",
            "unknown field `import`",
        ),
        (
            connector() + "\n[[provides]]\ntype = \"workout\"\nreplay = \"fake_keep\"\n",
            "unknown field `provides`",
        ),
        (
            product() + "\n[[consumes]]\ntype = \"workout\"\ntool = \"fake_keep\"\n",
            "unknown field `consumes`",
        ),
    ];
    assert_refused(&host(&scratch, &[]), &scratch.0.join("plugins"), &cases);
}

#[test]
fn a_product_may_write_a_stored_type_and_read_it_without_a_tool() {
    let scratch = Scratch::new();
    let scale = head("scale", "product")
        + &tool("fake_keep", "write")
        + "\n[[reads]]\ntype = \"weight\"\n\n[[writes]]\ntype = \"weight\"\n";
    let host = host(&scratch, &[("scale", scale)]);
    let entry = host.enable("scale", "en").unwrap();
    assert_eq!(
        (entry.reads, entry.writes),
        (
            vec![DataType::Weight.as_str().to_owned()],
            vec![DataType::Weight.as_str().to_owned()]
        )
    );
}

/// The writer `garmin` of steps, workouts and weight, and `scale`, a reader of weight alone that
/// names no tool.
#[test]
fn a_writers_run_lists_its_types_that_an_enabled_package_reads() {
    let scratch = Scratch::new();
    let garmin = head("garmin", "connector")
        + &tool("fake_context", "read")
        + &tool("fake_keep", "write")
        + &writes("steps_day", "fake_keep")
        + &writes("workout", "fake_keep")
        + &writes("weight", "fake_keep");
    let scale = head("scale", "product")
        + &tool("fake_context", "read")
        + "\n[[reads]]\ntype = \"weight\"\n";
    let host = host(&scratch, &[("garmin", garmin), ("scale", scale)]);
    let subscribed = |plugin: &str| {
        host.call(plugin, "fake_context", Map::new(), Face::Client, "en")
            .unwrap()["subscribed"]
            .clone()
    };
    host.enable("garmin", "en").unwrap();
    assert_eq!(subscribed("garmin"), json!([]));
    host.enable("scale", "en").unwrap();
    assert_eq!(subscribed("garmin"), json!(["weight"]));
    // A package that writes no type is told nothing.
    assert_eq!(subscribed("scale"), Value::Null);
    host.disable("scale", "en").unwrap();
    assert_eq!(subscribed("garmin"), json!([]));
}

/// The writer of meals: `fake_keep` is its replay, `fake_call` asks the host.
fn kitchen() -> String {
    head("kitchen", "product")
        + &tool("fake_data", "write")
        + &tool("fake_keep", "write")
        + &tool("fake_call", "read")
        + &writes("meal", "fake_keep")
}

/// A reader of meals with no tool, which also reads workouts.
fn diary() -> String {
    head("diary", "product")
        + &tool("fake_call", "read")
        + &tool("fake_keep", "write")
        + "\n[[reads]]\ntype = \"meal\"\n"
        + &reads("workout", "fake_keep")
}

/// A reader of meals whose tool keeps each change event.
fn coach() -> String {
    head("coach", "product") + &tool("fake_keep", "write") + &reads("meal", "fake_keep")
}

fn meal(id: u32, at_local: &str, kcal: f64) -> Value {
    json!({
        "source_ref": format!("kitchen:meal:{id}"),
        "at": format!("{}:00+03:00", at_local.replace(' ', "T")),
        "at_local": at_local, "day": &at_local[..10],
        "energy_kcal": kcal, "protein_g": 31.5, "fat_g": 12, "carbs_g": 60.2, "estimate": false
    })
}

/// `kitchen` sends `records` as one `data.meal` event.
fn send_meals(host: &Host, records: &[Value]) {
    send(
        host,
        "kitchen",
        &json!([{"name": "data.meal", "payload": {"records": records}}]),
    );
}

/// The `CallResult` of `plugin`'s `data_query` with `args`.
fn query(host: &Host, plugin: &str, args: &Value) -> Value {
    let mut call = Map::new();
    call.insert("tool".to_owned(), json!("data_query"));
    call.insert("args".to_owned(), args.clone());
    host.call(plugin, "fake_call", call, Face::Client, "en")
        .unwrap()
}

fn january(extra: &Value) -> Value {
    let mut args = json!({"type": "meal", "from": "2026-01-01", "to": "2026-01-31", "limit": 50});
    args.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    args
}

#[test]
fn a_writers_meals_are_filed_once_and_a_reader_queries_them_with_their_paths() {
    let scratch = Scratch::new();
    let host = host(&scratch, &[("kitchen", kitchen()), ("diary", diary())]);
    host.enable("kitchen", "en").unwrap();
    host.enable("diary", "en").unwrap();
    let records = [
        meal(1, "2026-01-14 08:05", 410.0),
        meal(2, "2026-01-14 13:20", 640.5),
    ];
    send_meals(&host, &records);
    assert_eq!(host.deliver_due(now() + 1), 1);
    let answer = query(&host, "diary", &january(&json!({})));
    assert_eq!(answer["ok"], json!(true), "{answer}");
    let page = &answer["result"];
    assert_eq!(page.get("next"), None);
    let shown = page["records"].as_array().unwrap();
    assert_eq!(shown.len(), 2);
    assert_eq!(shown[1]["type"], json!("meal"));
    assert_eq!(shown[1]["at_local"], json!("2026-01-14 13:20"));
    assert_eq!(shown[1]["day"], json!("2026-01-14"));
    assert_eq!(shown[1]["revision"], json!(1));
    assert_eq!(shown[1]["value"]["energy_kcal"], json!(640.5));
    assert_eq!(shown[1]["value"]["estimate"], json!(false));
    let path = &shown[1]["sources"][0];
    assert_eq!(path["source_ref"], json!("kitchen:meal:2"));
    assert_eq!(path["writer"], json!("kitchen"));
    assert_eq!(path["source"], json!("kitchen"));
    assert_eq!(path["removed"], json!(false));
    assert_eq!(path["delivered"], records[1]);
    // The same event again changes nothing.
    send_meals(&host, &records);
    assert_eq!(host.deliver_due(now() + 1), 1);
    let again = query(&host, "diary", &january(&json!({})));
    let ids = |page: &Value| -> Vec<(Value, Value)> {
        page["result"]["records"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| (r["id"].clone(), r["revision"].clone()))
            .collect()
    };
    assert_eq!(ids(&again), ids(&answer));
    assert_eq!(ids(&again).len(), 2);
}

#[test]
fn a_deleted_meal_is_hidden_unless_the_query_asks_for_deleted_records() {
    let scratch = Scratch::new();
    let host = host(&scratch, &[("kitchen", kitchen()), ("diary", diary())]);
    host.enable("kitchen", "en").unwrap();
    host.enable("diary", "en").unwrap();
    send_meals(
        &host,
        &[
            meal(1, "2026-01-14 08:05", 410.0),
            meal(2, "2026-01-14 13:20", 640.5),
        ],
    );
    let mut gone = meal(2, "2026-01-14 13:20", 640.5);
    gone["deleted"] = json!(true);
    send_meals(&host, &[gone]);
    assert_eq!(host.deliver_due(now() + 1), 2);
    let live = query(&host, "diary", &january(&json!({})));
    let refs = |answer: &Value| -> Vec<Value> {
        answer["result"]["records"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["sources"][0]["source_ref"].clone())
            .collect()
    };
    assert_eq!(refs(&live), [json!("kitchen:meal:1")]);
    let all = query(&host, "diary", &january(&json!({"deleted": true})));
    assert_eq!(
        refs(&all),
        [json!("kitchen:meal:1"), json!("kitchen:meal:2")]
    );
    let deleted = &all["result"]["records"][1];
    assert_eq!(deleted["deleted"], json!(true));
    assert_eq!(deleted["sources"][0]["removed"], json!(true));
}

#[test]
fn a_reader_with_a_tool_gets_the_cores_change_event_and_one_without_gets_none() {
    let scratch = Scratch::new();
    let host = host(
        &scratch,
        &[
            ("kitchen", kitchen()),
            ("diary", diary()),
            ("coach", coach()),
        ],
    );
    for name in ["kitchen", "diary", "coach"] {
        host.enable(name, "en").unwrap();
    }
    let records = [
        meal(1, "2026-01-14 08:05", 410.0),
        meal(2, "2026-01-14 13:20", 640.5),
    ];
    send_meals(&host, &records);
    // The writer's event goes to the layer only; its filing writes the change event.
    assert_eq!(host.deliver_due(now() + 1), 1);
    assert_eq!(kept(&scratch, "coach"), Vec::<Value>::new());
    assert_eq!(host.deliver_due(now() + 1), 1);
    let taken = kept(&scratch, "coach");
    assert_eq!(taken.len(), 1, "{taken:?}");
    let event = &taken[0]["event"];
    assert_eq!(taken[0]["face"], json!("host"));
    assert_eq!(event["name"], json!("data.meal"));
    assert_eq!(event["emitter"], json!("core"));
    let changed = event["payload"]["records"].as_array().unwrap();
    assert_eq!(changed.len(), 2);
    assert_eq!(changed[0]["sources"][0]["delivered"], records[0]);
    assert_eq!(changed[1]["value"]["energy_kcal"], json!(640.5));
    assert_eq!(kept(&scratch, "diary"), Vec::<Value>::new());
    // A redelivery changes nothing and tells nobody; a revised meal is one change.
    send_meals(
        &host,
        &[records[0].clone(), meal(2, "2026-01-14 13:20", 700.0)],
    );
    host.deliver_due(now() + 1);
    host.deliver_due(now() + 1);
    let taken = kept(&scratch, "coach");
    assert_eq!(taken.len(), 2, "{taken:?}");
    let revised = taken[1]["event"]["payload"]["records"].as_array().unwrap();
    assert_eq!(revised.len(), 1);
    assert_eq!(revised[0]["revision"], json!(2));
    assert_eq!(revised[0]["value"]["energy_kcal"], json!(700.0));
}

#[test]
fn data_query_is_refused_to_a_non_reader_for_a_delivered_type_and_outside_its_limits() {
    let scratch = Scratch::new();
    let host = host(&scratch, &[("kitchen", kitchen()), ("diary", diary())]);
    host.enable("kitchen", "en").unwrap();
    host.enable("diary", "en").unwrap();
    let refused = |plugin: &str, args: &Value| -> (Value, String) {
        let answer = query(&host, plugin, args);
        assert_eq!(answer["ok"], json!(false), "{answer}");
        let message = answer["refusal"]["message"].as_str().unwrap().to_owned();
        assert!(!message.contains('\n'), "{message}");
        (answer["refusal"]["code"].clone(), message)
    };
    assert_eq!(
        refused("kitchen", &january(&json!({}))),
        (
            json!("not_allowed"),
            "data_query: kitchen does not read meal".to_owned()
        )
    );
    let (code, message) = refused("diary", &january(&json!({"type": "workout"})));
    assert_eq!(code, json!("invalid"));
    assert!(message.contains("workout is delivered"), "{message}");
    for limit in [0, 501] {
        let (code, message) = refused("diary", &january(&json!({"limit": limit})));
        assert_eq!(code, json!("invalid"));
        assert!(message.contains("limit is 1 to 500"), "{message}");
    }
    assert_eq!(
        query(&host, "diary", &january(&json!({"limit": 500})))["ok"],
        json!(true)
    );
}

#[test]
fn data_query_pages_with_next() {
    let scratch = Scratch::new();
    let host = host(&scratch, &[("kitchen", kitchen()), ("diary", diary())]);
    host.enable("kitchen", "en").unwrap();
    host.enable("diary", "en").unwrap();
    send_meals(
        &host,
        &[
            meal(1, "2026-01-14 08:05", 410.0),
            meal(2, "2026-01-14 13:20", 640.5),
            meal(3, "2026-01-15 19:00", 520.0),
        ],
    );
    host.deliver_due(now() + 1);
    let first = query(&host, "diary", &january(&json!({"limit": 2})));
    let ids = |answer: &Value| -> Vec<Value> {
        answer["result"]["records"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].clone())
            .collect()
    };
    let shown = ids(&first);
    assert_eq!(shown.len(), 2);
    let next = first["result"]["next"].clone();
    assert_eq!(next, shown[1]);
    let second = query(
        &host,
        "diary",
        &january(&json!({"limit": 2, "after": next})),
    );
    assert_eq!(ids(&second).len(), 1);
    assert_eq!(second["result"].get("next"), None);
    assert_ne!(ids(&second)[0], shown[1]);
    let by_id = query(
        &host,
        "diary",
        &json!({"type": "meal", "ids": [shown[1].clone()], "limit": 5}),
    );
    assert_eq!(ids(&by_id), [shown[1].clone()]);
    let one_day = query(
        &host,
        "diary",
        &json!({"type": "meal", "from": "2026-01-15", "to": "2026-01-15", "limit": 5}),
    );
    assert_eq!(one_day["result"]["records"][0]["day"], json!("2026-01-15"));
    assert_eq!(ids(&one_day).len(), 1);
}

/// The `args` of each replay `kitchen` was asked for.
fn replays(scratch: &Scratch) -> Vec<Value> {
    kept(scratch, "kitchen")
        .into_iter()
        .map(|line| line["args"].clone())
        .collect()
}

#[test]
fn a_writers_first_run_replays_its_meals_once() {
    let scratch = Scratch::new();
    let host = host(&scratch, &[("kitchen", kitchen())]);
    host.enable("kitchen", "en").unwrap();
    assert_eq!(replays(&scratch), [json!({"type": "meal"})]);
    assert_eq!(kept(&scratch, "kitchen")[0]["face"], json!("host"));
    send_meals(&host, &[meal(1, "2026-01-14 08:05", 410.0)]);
    host.disable("kitchen", "en").unwrap();
    host.enable("kitchen", "en").unwrap();
    assert_eq!(replays(&scratch).len(), 1);
    assert!(audit(&host, "kitchen").contains(&"replay of meal for core".to_owned()));
}

#[test]
fn the_first_reader_of_meals_calls_the_writers_replay_and_a_second_does_not() {
    let scratch = Scratch::new();
    let host = host(
        &scratch,
        &[
            ("kitchen", kitchen()),
            ("diary", diary()),
            ("coach", coach()),
        ],
    );
    host.enable("kitchen", "en").unwrap();
    let first_run = replays(&scratch).len();
    host.enable("diary", "en").unwrap();
    assert_eq!(replays(&scratch).len(), first_run + 1);
    assert_eq!(replays(&scratch)[first_run], json!({"type": "meal"}));
    host.enable("coach", "en").unwrap();
    assert_eq!(replays(&scratch).len(), first_run + 1);
    assert!(audit(&host, "kitchen").contains(&"replay of meal for diary".to_owned()));
}

#[test]
fn a_meal_the_hosts_checks_refuse_is_not_filed() {
    let scratch = Scratch::new();
    let host = host(&scratch, &[("kitchen", kitchen()), ("diary", diary())]);
    host.enable("kitchen", "en").unwrap();
    host.enable("diary", "en").unwrap();
    let mut negative = meal(2, "2026-01-14 13:20", -5.0);
    negative["protein_g"] = json!(10);
    let mut fine = meal(3, "2026-01-14 19:00", 300.0);
    fine["fat_g"] = json!(12.25);
    let mut leap = meal(4, "2026-02-28 09:00", 300.0);
    leap["at"] = json!("2026-02-30T09:00:00+03:00");
    send_meals(
        &host,
        &[meal(1, "2026-01-14 08:05", 410.0), negative, fine, leap],
    );
    assert_eq!(host.deliver_due(now() + 1), 1);
    let all = query(&host, "diary", &january(&json!({"deleted": true})));
    let refs: Vec<&Value> = all["result"]["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["sources"][0]["source_ref"])
        .collect();
    assert_eq!(refs, [&json!("kitchen:meal:1")]);
    let lines = audit(&host, "kitchen");
    let dropped: Vec<&String> = lines.iter().filter(|l| l.starts_with("dropped")).collect();
    assert_eq!(
        dropped,
        [
            "dropped a meal record \"kitchen:meal:2\" of kitchen: energy_kcal is not a number of at least 0 with one decimal",
            "dropped a meal record \"kitchen:meal:3\" of kitchen: fat_g is not a number of at least 0 with one decimal",
            "dropped a meal record \"kitchen:meal:4\" of kitchen: at is not RFC 3339 with seconds and its offset",
        ],
        "{lines:?}"
    );
}

#[test]
fn a_package_tool_may_not_take_the_hosts_name() {
    let scratch = Scratch::new();
    let host = host(&scratch, &[]);
    let dir = scratch.0.join("plugins");
    assert_refused(
        &host,
        &dir,
        &[
            (
                product() + &tool("data_query", "read"),
                "tool data_query is the host's own tool",
            ),
            (
                product() + &tool("data_correct", "write"),
                "tool data_correct is the host's own tool",
            ),
        ],
    );
}

/// The writer and reader of weight: `fake_call` corrects with `data_correct`, and as its replay
/// (face `host`) makes the call of `call.json` in its store; it also writes workouts.
fn scale() -> String {
    head("scale", "product")
        + &tool("fake_data", "write")
        + &tool("fake_keep", "write")
        + &tool("fake_call", "read")
        + "\n[[reads]]\ntype = \"weight\"\n"
        + &writes("weight", "fake_call")
        + &writes("workout", "fake_keep")
}

/// A reader of weight whose tool keeps each change event.
fn weigher() -> String {
    head("weigher", "product") + &tool("fake_keep", "write") + &reads("weight", "fake_keep")
}

fn weigh_in(id: u32, at_local: &str, grams: u64) -> Value {
    json!({
        "source_ref": format!("scale:weight:{id}"),
        "at": format!("{}:00+02:00", at_local.replace(' ', "T")),
        "at_local": at_local, "day": &at_local[..10], "weight_g": grams,
        "source_type": "index_scale"
    })
}

/// The `CallResult` of `plugin`'s `data_correct` with `args`.
fn correct(host: &Host, plugin: &str, args: &Value) -> Value {
    let mut call = Map::new();
    call.insert("tool".to_owned(), json!("data_correct"));
    call.insert("args".to_owned(), args.clone());
    host.call(plugin, "fake_call", call, Face::Client, "en")
        .unwrap()
}

/// `scale`'s and `weigher`'s host with one weigh-in filed; answers it as `data_query` shows it.
fn weighed(scratch: &Scratch, extra: &[(&str, String)]) -> (Host, Value) {
    let mut packages = vec![("scale", scale()), ("weigher", weigher())];
    packages.extend(extra.iter().cloned());
    let host = host(scratch, &packages);
    host.enable("scale", "en").unwrap();
    host.enable("weigher", "en").unwrap();
    send(
        &host,
        "scale",
        &json!([{"name": "data.weight",
                 "payload": {"records": [weigh_in(1, "2026-01-14 07:52", 78_450)]}}]),
    );
    host.deliver_due(now() + 1);
    host.deliver_due(now() + 1);
    let answer = query(
        &host,
        "scale",
        &json!({"type": "weight", "from": "2026-01-14", "to": "2026-01-14", "limit": 5}),
    );
    (host, answer["result"]["records"][0].clone())
}

/// The change events `weigher` kept, each as its records.
fn changes(scratch: &Scratch) -> Vec<Value> {
    kept(scratch, "weigher")
        .into_iter()
        .map(|line| {
            assert_eq!(line["event"]["emitter"], json!("core"));
            assert_eq!(line["event"]["name"], json!("data.weight"));
            line["event"]["payload"]["records"].clone()
        })
        .collect()
}

#[test]
fn the_owners_correction_of_a_weight_is_a_revision_and_its_reader_is_told() {
    let scratch = Scratch::new();
    let (host, filed) = weighed(&scratch, &[]);
    assert_eq!(filed["value"]["weight_g"], json!(78_450));
    assert_eq!(changes(&scratch).len(), 1);
    let id = filed["id"].clone();
    let answer = correct(
        &host,
        "scale",
        &json!({"type": "weight", "id": id, "revision": 1, "weight_g": 78_000,
                "reason": "The scale reads 450 g heavy."}),
    );
    assert_eq!(answer["ok"], json!(true), "{answer}");
    let record = &answer["result"];
    assert_eq!(
        (&record["id"], &record["revision"], &record["corrected"]),
        (&id, &json!(2), &json!(true))
    );
    assert_eq!(record["value"]["weight_g"], json!(78_000));
    assert_eq!(record["sources"][0]["delivered"]["weight_g"], json!(78_450));
    // The owner saw revision 1, now stale.
    let stale = correct(
        &host,
        "scale",
        &json!({"type": "weight", "id": id, "revision": 1, "weight_g": 77_900, "reason": "again"}),
    );
    assert_eq!(stale["ok"], json!(false));
    assert_eq!(stale["refusal"]["code"], json!("conflict"));
    assert_eq!(
        stale["refusal"]["message"],
        json!(format!("data_correct: record {id} is at revision 2, not 1"))
    );
    // The reader with a tool gets the corrected record from `core`.
    host.deliver_due(now() + 1);
    let told = changes(&scratch);
    assert_eq!(told.len(), 2, "{told:?}");
    assert_eq!(told[1][0]["corrected"], json!(true));
    assert_eq!(told[1][0]["value"]["weight_g"], json!(78_000));
    // A later delivery of the scale's path keeps the owner's value.
    send(
        &host,
        "scale",
        &json!([{"name": "data.weight",
                 "payload": {"records": [weigh_in(1, "2026-01-14 07:52", 78_470)]}}]),
    );
    host.deliver_due(now() + 1);
    let shown = query(
        &host,
        "scale",
        &json!({"type": "weight", "ids": [id], "limit": 1}),
    );
    assert_eq!(
        shown["result"]["records"][0]["value"]["weight_g"],
        json!(78_000)
    );
    // A deletion with its reason.
    let deleted = correct(
        &host,
        "scale",
        &json!({"type": "weight", "id": id, "delete": true, "reason": "Not my weigh-in."}),
    );
    assert_eq!(deleted["result"]["deleted"], json!(true), "{deleted}");
    host.deliver_due(now() + 1);
    assert_eq!(changes(&scratch).last().unwrap()[0]["deleted"], json!(true));
}

#[test]
fn data_correct_is_refused_with_one_line_each() {
    let scratch = Scratch::new();
    let store = scratch.0.join("state/scale");
    fs::create_dir_all(&store).unwrap();
    fs::write(
        store.join("call.json"),
        json!({"tool": "data_correct",
               "args": {"type": "weight", "id": 1, "weight_g": 70_000, "reason": "a replay"}})
        .to_string(),
    )
    .unwrap();
    let (host, filed) = weighed(&scratch, &[("kitchen", kitchen()), ("diary", diary())]);
    let id = filed["id"].clone();
    for name in ["kitchen", "diary"] {
        host.enable(name, "en").unwrap();
    }
    let refused = |plugin: &str, args: &Value| -> (Value, String) {
        let answer = correct(&host, plugin, args);
        assert_eq!(answer["ok"], json!(false), "{answer}");
        let message = answer["refusal"]["message"].as_str().unwrap().to_owned();
        assert!(!message.contains('\n'), "{message}");
        (answer["refusal"]["code"].clone(), message)
    };
    let cases = [
        (
            "kitchen",
            json!({"type": "meal", "id": 1, "delete": true, "reason": "x"}),
            "invalid",
            "data_correct: a meal is corrected by its writer".to_owned(),
        ),
        (
            "scale",
            json!({"type": "workout", "id": 1, "delete": true, "reason": "x"}),
            "invalid",
            "data_correct: workout is delivered to its readers' tools, the core keeps none"
                .to_owned(),
        ),
        (
            "diary",
            json!({"type": "weight", "id": id, "delete": true, "reason": "x"}),
            "not_allowed",
            "data_correct: diary does not write weight".to_owned(),
        ),
        (
            "scale",
            json!({"type": "weight", "id": id, "revision": 2, "weight_g": 78_000, "reason": "x"}),
            "conflict",
            format!("data_correct: record {id} is at revision 1, not 2"),
        ),
        (
            "scale",
            json!({"type": "weight", "id": id, "weight_g": 78_000, "reason": " "}),
            "invalid",
            "data_correct: a correction gives its reason".to_owned(),
        ),
        (
            "scale",
            json!({"type": "weight", "id": 999, "weight_g": 78_000, "reason": "x"}),
            "not_found",
            "data_correct: no live weight record 999".to_owned(),
        ),
    ];
    for (plugin, args, code, message) in cases {
        assert_eq!(refused(plugin, &args), (json!(code), message));
    }
    // A run of face `host` (the replay) is not the owner acting.
    let answers = lines_of(&store.join("answers"));
    assert_ne!(answers, Vec::<Value>::new());
    for answer in &answers {
        assert_eq!(answer["ok"], json!(false), "{answer}");
        assert_eq!(answer["refusal"]["code"], json!("not_allowed"));
        assert_eq!(
            answer["refusal"]["message"],
            json!("data_correct: the owner corrects in a run of face agent or client, not host")
        );
    }
    let shown = records_of(&scratch, layer::Type::Weight, "2026-01-14");
    assert_eq!(shown.len(), 1);
    assert_eq!((shown[0].revision, shown[0].corrected), (1, false));
}

/// The JSON lines of the file at `path`.
fn lines_of(path: &Path) -> Vec<Value> {
    fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

/// The layer's records of `ty` of `day`, deleted ones too.
fn records_of(scratch: &Scratch, ty: layer::Type, day: &str) -> Vec<layer::Record> {
    Layer::open(&scratch.0.join("state/data.sqlite"), 0)
        .unwrap()
        .query(&Query {
            ty,
            select: Select::Days { from: day, to: day },
            deleted: true,
            after: None,
            limit: 5,
        })
        .unwrap()
        .records
}

/// The schema of `x.ivan.glucose`: an instant, a decimal `mmol_l` from 0.5 to 40 and an
/// optional text `note`.
const GLUCOSE: &str = r#"{"time": "instant", "fields": {
    "mmol_l": {"type": "decimal", "required": true, "unit": "mmol/L", "min": 0.5, "max": 40},
    "note": {"type": "text", "required": false}}}"#;

fn introduces(ty: &str) -> String {
    format!("\n[[introduces]]\ntype = \"{ty}\"\nschema = \"schema/types/glucose.json\"\n")
}

/// The connector `meter` of author `ivan`: it introduces and writes `x.ivan.glucose`, and
/// corrects it with `fake_call`.
fn meter() -> String {
    head("meter", "connector")
        + "author = \"ivan\"\n"
        + &tool("fake_data", "write")
        + &tool("fake_keep", "write")
        + &tool("fake_call", "read")
        + &tool("fake_context", "read")
        + &writes("x.ivan.glucose", "fake_keep")
        + &introduces("x.ivan.glucose")
}

/// A reader of `x.ivan.glucose` whose tool keeps each change event.
fn sugar() -> String {
    head("sugar", "product")
        + &tool("fake_keep", "write")
        + &tool("fake_call", "read")
        + &reads("x.ivan.glucose", "fake_keep")
}

/// A reader of `x.ivan.glucose` with no tool.
fn notes() -> String {
    head("notes", "product")
        + &tool("fake_call", "read")
        + "\n[[reads]]\ntype = \"x.ivan.glucose\"\n"
}

/// Writes `text` as the schema file `schema/types/glucose.json` of the installed `package`.
fn put_schema(scratch: &Scratch, package: &str, text: &str) {
    let dir = scratch.0.join("plugins").join(package).join("schema/types");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("glucose.json"), text).unwrap();
}

/// A host with `meter`, `sugar`, `notes` and `extra` installed and on.
fn glucose_host(scratch: &Scratch, extra: &[(&str, String)]) -> Host {
    let mut packages = vec![("meter", meter()), ("sugar", sugar()), ("notes", notes())];
    packages.extend(extra.iter().cloned());
    let host = host(scratch, &packages);
    put_schema(scratch, "meter", GLUCOSE);
    for (name, _) in &packages {
        host.enable(name, "en").unwrap();
    }
    host
}

fn glucose(writer: &str, id: u32, at_local: &str, mmol_l: f64) -> Value {
    json!({
        "source_ref": format!("{writer}:glucose:{id}"),
        "at": format!("{}:00+03:00", at_local.replace(' ', "T")),
        "at_local": at_local, "day": &at_local[..10], "value": {"mmol_l": mmol_l}
    })
}

/// `writer` sends `records` as one `data.x.ivan.glucose` event.
fn send_glucose(host: &Host, writer: &str, records: &[Value]) {
    send(
        host,
        writer,
        &json!([{"name": "data.x.ivan.glucose", "payload": {"records": records}}]),
    );
}

fn glucose_query(host: &Host, plugin: &str) -> Value {
    let args = json!({"type": "x.ivan.glucose", "from": "2026-01-01", "to": "2026-01-31",
                      "limit": 50});
    let answer = query(host, plugin, &args);
    assert_eq!(answer["ok"], json!(true), "{answer}");
    answer["result"].clone()
}

fn source_refs(page: &Value) -> Vec<Value> {
    page["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["sources"][0]["source_ref"].clone())
        .collect()
}

#[test]
fn a_user_type_is_filed_never_merged_and_read_by_each_reader_as_a_core_type() {
    let scratch = Scratch::new();
    let host = glucose_host(&scratch, &[]);
    let context = host
        .call("meter", "fake_context", Map::new(), Face::Client, "en")
        .unwrap();
    assert_eq!(context["subscribed"], json!(["x.ivan.glucose"]));
    let records = [
        glucose("meter", 1, "2026-01-14 08:05", 5.4),
        glucose("meter", 2, "2026-01-14 08:05", 5.4),
    ];
    send_glucose(&host, "meter", &records);
    assert_eq!(host.deliver_due(now() + 1), 1);
    assert_eq!(host.deliver_due(now() + 1), 1);
    let taken = kept(&scratch, "sugar");
    assert_eq!(taken.len(), 1, "{taken:?}");
    let event = &taken[0]["event"];
    assert_eq!(event["name"], json!("data.x.ivan.glucose"));
    assert_eq!(event["emitter"], json!("core"));
    let changed = event["payload"]["records"].as_array().unwrap();
    assert_eq!(changed.len(), 2);
    assert_eq!(changed[0]["type"], json!("x.ivan.glucose"));
    assert_eq!(changed[0]["value"], json!({"mmol_l": 5.4}));
    for reader in ["sugar", "notes"] {
        let page = glucose_query(&host, reader);
        assert_eq!(
            source_refs(&page),
            [json!("meter:glucose:1"), json!("meter:glucose:2")],
            "{reader}"
        );
        assert_eq!(page["records"][1]["at_local"], json!("2026-01-14 08:05"));
        assert_eq!(page["records"][1]["sources"][0]["delivered"], records[1]);
    }
}

#[test]
fn a_user_type_record_outside_its_schema_is_dropped_whole_with_one_audit_line() {
    let scratch = Scratch::new();
    let host = glucose_host(&scratch, &[]);
    let mut missing = glucose("meter", 2, "2026-01-14 09:00", 5.0);
    missing["value"] = json!({});
    let mut text = glucose("meter", 3, "2026-01-14 09:00", 5.0);
    text["value"]["mmol_l"] = json!("5.0");
    let high = glucose("meter", 4, "2026-01-14 09:00", 41.0);
    let mut unknown = glucose("meter", 5, "2026-01-14 09:00", 5.0);
    unknown["value"]["mg_dl"] = json!(90);
    let mut long = glucose("meter", 6, "2026-01-14 09:00", 5.0);
    long["value"]["note"] = json!("a".repeat(201));
    let mut interval = glucose("meter", 7, "2026-01-14 09:00", 5.0);
    interval["start"] = json!("2026-01-14T08:00:00+03:00");
    send_glucose(
        &host,
        "meter",
        &[
            glucose("meter", 1, "2026-01-14 08:05", 5.4),
            missing,
            text,
            high,
            unknown,
            long,
            interval,
        ],
    );
    let dropped: Vec<String> = audit(&host, "meter")
        .into_iter()
        .filter(|line| line.starts_with("dropped"))
        .collect();
    let why = |id: u32, what: &str| {
        format!("dropped a x.ivan.glucose record \"meter:glucose:{id}\" of meter: {what}")
    };
    assert_eq!(
        dropped,
        [
            why(2, "mmol_l is missing"),
            why(3, "mmol_l is not a number"),
            why(4, "mmol_l is outside its min and max"),
            why(5, "mg_dl is not a field of the type"),
            why(6, "note is longer than 200 characters"),
            why(7, "start is not a time field of x.ivan.glucose"),
        ]
    );
    host.deliver_due(now() + 1);
    assert_eq!(
        source_refs(&glucose_query(&host, "notes")),
        [json!("meter:glucose:1")]
    );
}

#[test]
fn the_host_refuses_a_package_that_breaks_the_introduces_rules() {
    let scratch = Scratch::new();
    let authored = || head("bad", "product") + "author = \"ivan\"\n" + &tool("fake_keep", "read");
    let cases: Vec<(String, &str)> = vec![
        (
            authored() + &introduces("glucose"),
            "[[introduces]] glucose: a package introduces only a user type x.<author>.<type>",
        ),
        (
            authored() + &introduces("weight"),
            "[[introduces]] weight: a package introduces only a user type x.<author>.<type>",
        ),
        (
            authored() + &introduces("x.olga.glucose"),
            "[[introduces]] x.olga.glucose: author ivan introduces only x.ivan.<type>",
        ),
        (
            product() + &introduces("x.ivan.glucose"),
            "[[introduces]] x.ivan.glucose needs the top-level key author",
        ),
        (
            product() + &reads("x.Ivan.glucose", "fake_keep"),
            "[[reads]] x.Ivan.glucose: a user type is x.<author>.<type>",
        ),
        (
            authored() + &introduces("x.ivan.glucose"),
            "[[introduces]] x.ivan.glucose schema schema/types/glucose.json: No such file",
        ),
    ];
    let host = host(&scratch, &[]);
    let dir = scratch.0.join("plugins");
    assert_refused(&host, &dir, &cases);
    // A schema of the wrong form.
    let introducer = authored() + &introduces("x.ivan.glucose");
    for (schema, needle) in [
        (
            r#"{"time": "week", "fields": {"mmol_l": {"type": "decimal", "required": true}}}"#,
            "time is not instant, interval or day",
        ),
        (
            r#"{"time": "instant", "fields": {"mmol_l": {"type": "float", "required": true}}}"#,
            "field mmol_l: type is not integer, decimal, text or bool",
        ),
        (
            r#"{"time": "instant", "fields": {"mmol_l": {"type": "decimal"}}}"#,
            "field mmol_l: required is not true or false",
        ),
        (
            r#"{"time": "instant", "fields": {"ok": {"type": "bool", "required": true, "max": 1}}}"#,
            "field ok: max is only for an integer or a decimal",
        ),
    ] {
        write_package(&dir, "bad", &introducer);
        put_schema(&scratch, "bad", schema);
        let refused = host.package("bad").unwrap_err();
        let want =
            format!("[[introduces]] x.ivan.glucose schema schema/types/glucose.json: {needle}");
        assert!(refused.message.ends_with(&want), "{}", refused.message);
        assert!(host.enable("bad", "en").is_err());
    }
    // A type another installed package introduces.
    fs::remove_dir_all(dir.join("bad")).unwrap();
    write_package(&dir, "meter", &meter());
    put_schema(&scratch, "meter", GLUCOSE);
    write_package(&dir, "copy", &introducer.replace("\"bad\"", "\"copy\""));
    put_schema(&scratch, "copy", GLUCOSE);
    let refused = host.enable("copy", "en").unwrap_err();
    assert_eq!(
        refused.message,
        "[[introduces]] x.ivan.glucose: the installed package meter introduces it"
    );
}

#[test]
fn a_writer_of_a_user_type_nobody_introduces_is_accepted_and_its_writes_are_dropped() {
    let scratch = Scratch::new();
    let lonely = head("lonely", "product")
        + &tool("fake_data", "write")
        + &tool("fake_call", "read")
        + "\n[[reads]]\ntype = \"x.nobody.thing\"\n\n[[writes]]\ntype = \"x.nobody.thing\"\n";
    let host = host(&scratch, &[("lonely", lonely)]);
    host.enable("lonely", "en").unwrap();
    let thing = json!({"source_ref": "lonely:thing:1", "day": "2026-01-14", "value": {"n": 1}});
    send(
        &host,
        "lonely",
        &json!([{"name": "data.x.nobody.thing", "payload": {"records": [thing]}}]),
    );
    let dropped: Vec<String> = audit(&host, "lonely")
        .into_iter()
        .filter(|line| line.starts_with("dropped"))
        .collect();
    assert_eq!(
        dropped,
        ["dropped event data.x.nobody.thing: no installed package introduces x.nobody.thing"]
    );
    assert_eq!(host.deliver_due(now() + 1), 0);
    let answer = query(
        &host,
        "lonely",
        &json!({"type": "x.nobody.thing", "from": "2026-01-01", "to": "2026-01-31", "limit": 5}),
    );
    assert_eq!(answer["ok"], json!(true), "{answer}");
    assert_eq!(answer["result"]["records"], json!([]));
}

#[test]
fn the_owners_correction_of_a_user_type_is_a_revision_within_its_schema() {
    let scratch = Scratch::new();
    let host = glucose_host(&scratch, &[]);
    send_glucose(
        &host,
        "meter",
        &[glucose("meter", 1, "2026-01-14 08:05", 5.4)],
    );
    host.deliver_due(now() + 1);
    let id = glucose_query(&host, "notes")["records"][0]["id"].clone();
    let answer = correct(
        &host,
        "meter",
        &json!({"type": "x.ivan.glucose", "id": id, "revision": 1,
                "at": "2026-01-14T08:00:00+03:00", "at_local": "2026-01-14 08:00",
                "value": {"mmol_l": 5.1}, "reason": "The strip was old."}),
    );
    assert_eq!(answer["ok"], json!(true), "{answer}");
    let record = &answer["result"];
    assert_eq!(
        (&record["revision"], &record["corrected"]),
        (&json!(2), &json!(true))
    );
    assert_eq!(record["value"], json!({"mmol_l": 5.1}));
    assert_eq!(record["at_local"], json!("2026-01-14 08:00"));
    let layer = Layer::open(&scratch.0.join("state/data.sqlite"), 0).unwrap();
    let revisions = layer.revisions(id.as_i64().unwrap()).unwrap();
    assert_eq!(revisions.len(), 1);
    assert_eq!(revisions[0].cause, Cause::OwnerCorrected);
    assert_eq!(revisions[0].previous["value"], json!({"mmol_l": 5.4}));
    for (args, message) in [
        (
            json!({"type": "x.ivan.glucose", "id": id, "value": {"mmol_l": 50}, "reason": "x"}),
            "data_correct: mmol_l is outside its min and max",
        ),
        (
            json!({"type": "x.ivan.glucose", "id": id, "start": "2026-01-14T08:00:00+03:00",
                   "start_local": "2026-01-14 08:00", "reason": "x"}),
            "data_correct: start is not a time field of x.ivan.glucose",
        ),
    ] {
        let refused = correct(&host, "meter", &args);
        assert_eq!(refused["refusal"]["code"], json!("invalid"), "{refused}");
        assert_eq!(refused["refusal"]["message"], json!(message));
    }
}

/// A product that writes `x.ivan.glucose` and `weight`.
fn pen() -> String {
    head("pen", "product")
        + &tool("fake_data", "write")
        + "\n[[writes]]\ntype = \"x.ivan.glucose\"\n\n[[writes]]\ntype = \"weight\"\n"
}

#[test]
fn turning_the_introducer_off_keeps_its_type_and_records() {
    let scratch = Scratch::new();
    let host = glucose_host(&scratch, &[("pen", pen())]);
    send_glucose(
        &host,
        "meter",
        &[glucose("meter", 1, "2026-01-14 08:05", 5.4)],
    );
    host.deliver_due(now() + 1);
    host.disable("meter", "en").unwrap();
    send_glucose(&host, "pen", &[glucose("pen", 1, "2026-01-14 12:30", 6.2)]);
    host.deliver_due(now() + 1);
    assert_eq!(
        source_refs(&glucose_query(&host, "notes")),
        [json!("meter:glucose:1"), json!("pen:glucose:1")]
    );
}

#[test]
fn a_user_type_named_like_a_core_type_gets_a_hint_and_is_installed() {
    let scratch = Scratch::new();
    let names = ["weights", "body_weight", "slep", "meals", "glucose"];
    let toml = names.iter().fold(
        head("ivan", "product") + "author = \"ivan\"\n" + &tool("fake_keep", "write"),
        |toml, name| toml + &introduces(&format!("x.ivan.{name}")),
    );
    let host = host(&scratch, &[("ivan", toml)]);
    put_schema(&scratch, "ivan", GLUCOSE);
    let entry = host.enable("ivan", "en").unwrap();
    let hints: Vec<(String, String)> = entry
        .type_hints
        .unwrap()
        .into_iter()
        .map(|h| (h.r#type, h.core))
        .collect();
    let hint = |ty: &str, core: &str| (format!("x.ivan.{ty}"), core.to_owned());
    assert_eq!(
        hints,
        [
            hint("weights", "weight"),
            hint("body_weight", "weight"),
            hint("slep", "sleep"),
            hint("meals", "meal"),
        ]
    );
}

/// The `ClientResponse` of `plugin_remove` of `plugin`, with `confirm` when given.
fn plugin_remove(host: &Host, plugin: &str, confirm: Option<&Value>) -> Value {
    let mut request = json!({"op": "plugin_remove", "plugin": plugin});
    if let Some(token) = confirm {
        request["confirm"] = token.clone();
    }
    let request: ClientRequest = serde_json::from_value(request).unwrap();
    serde_json::to_value(client::handle(host, &request)).unwrap()
}

/// Asks to remove `plugin`, then removes it with the answer's token; answers the removal.
fn removed(host: &Host, plugin: &str) -> Value {
    let asked = plugin_remove(host, plugin, None);
    assert_eq!(asked["ok"], json!(true), "{asked}");
    let answer = plugin_remove(host, plugin, Some(&asked["result"]["confirm"]));
    assert_eq!(answer["ok"], json!(true), "{answer}");
    answer["result"].clone()
}

/// The code and the message of a refused answer.
fn refusal_of(answer: &Value) -> (Value, Value) {
    assert_eq!(answer["ok"], json!(false), "{answer}");
    (
        answer["refusal"]["code"].clone(),
        answer["refusal"]["message"].clone(),
    )
}

/// `meter` and `pen` on with one glucose record each delivered, and `pen`'s weigh-in filed.
fn two_writers(scratch: &Scratch) -> Host {
    let host = glucose_host(scratch, &[("pen", pen())]);
    send_glucose(
        &host,
        "meter",
        &[glucose("meter", 1, "2026-01-14 08:05", 5.4)],
    );
    send_glucose(&host, "pen", &[glucose("pen", 1, "2026-01-14 12:30", 6.2)]);
    let weight = json!({
        "source_ref": "pen:weight:1", "at": "2026-01-14T07:52:00+02:00",
        "at_local": "2026-01-14 07:52", "day": "2026-01-14", "weight_g": 78_450
    });
    send(
        &host,
        "pen",
        &json!([{"name": "data.weight", "payload": {"records": [weight]}}]),
    );
    host.deliver_due(now() + 1);
    host.deliver_due(now() + 1);
    host
}

/// What removing `meter` 0.1.0 with `records` of its type and `delivery` pending filings takes.
fn meter_removal(records: u64, delivery: u64) -> Value {
    json!({
        "plugin": "meter", "version": "0.1.0",
        "types": [{"type": "x.ivan.glucose", "records": records}], "store": true,
        "registry": {"plugin": 1, "setting": 0, "prompt_override": 0, "goal_state": 0,
                     "core_state": 0, "delivery": delivery},
        "removed": false
    })
}

#[test]
fn removing_an_introducer_first_answers_what_it_would_remove_and_refuses_a_stale_token() {
    let scratch = Scratch::new();
    let host = two_writers(&scratch);
    let stale = (
        json!("conflict"),
        json!("the confirmation of removing meter is stale: ask again"),
    );
    assert_eq!(
        refusal_of(&plugin_remove(&host, "meter", None)),
        (
            json!("conflict"),
            json!("meter is on: turn it off before removing it")
        )
    );
    host.disable("meter", "en").unwrap();
    let mut asked = plugin_remove(&host, "meter", None)["result"].clone();
    let token = asked.as_object_mut().unwrap().remove("confirm").unwrap();
    assert_eq!(token.as_str().unwrap().len(), 64);
    assert_eq!(asked, meter_removal(2, 0));
    assert_eq!(
        source_refs(&glucose_query(&host, "notes")),
        [json!("meter:glucose:1"), json!("pen:glucose:1")]
    );

    // Another record filed since the answer, then another package in its place.
    send_glucose(&host, "pen", &[glucose("pen", 2, "2026-01-14 18:00", 5.9)]);
    host.deliver_due(now() + 1);
    assert_eq!(
        refusal_of(&plugin_remove(&host, "meter", Some(&token))),
        stale
    );
    let token = plugin_remove(&host, "meter", None)["result"]["confirm"].clone();
    write_package(
        &scratch.0.join("plugins"),
        "meter",
        &meter().replace("\"0.1.0\"", "\"0.1.1\""),
    );
    assert_eq!(
        refusal_of(&plugin_remove(&host, "meter", Some(&token))),
        stale
    );
    assert_eq!(
        source_refs(&glucose_query(&host, "notes")),
        [
            json!("meter:glucose:1"),
            json!("pen:glucose:1"),
            json!("pen:glucose:2")
        ]
    );
}

#[test]
fn a_confirmed_removal_takes_the_introduced_type_with_every_writers_records() {
    let scratch = Scratch::new();
    let host = two_writers(&scratch);
    host.disable("meter", "en").unwrap();
    // A record of the type not filed yet goes with the type.
    send_glucose(&host, "pen", &[glucose("pen", 2, "2026-01-14 18:00", 5.9)]);

    let mut want = meter_removal(2, 1);
    want["removed"] = json!(true);
    assert_eq!(removed(&host, "meter"), want);
    assert_eq!(glucose_query(&host, "notes")["records"], json!([]));
    let plugins = scratch.0.join("plugins");
    assert!(!plugins.join("meter").exists());
    assert!(!scratch.0.join("state/meter").exists());
    assert_eq!(
        refusal_of(&plugin_remove(&host, "meter", None)).0,
        json!("unknown_plugin")
    );
    let lines = audit(&host, "meter");
    assert!(
        lines.iter().any(|l| l.starts_with("enabled 0.1.0 ")),
        "{lines:?}"
    );
    assert_eq!(
        lines.last().unwrap(),
        "removed 0.1.0 with records [2 x.ivan.glucose], store true, rows plugin 1 setting 0 \
         prompt_override 0 goal_state 0 core_state 0 delivery 1"
    );
    let weights = records_of(&scratch, layer::Type::Weight, "2026-01-14");
    assert_eq!(weights.len(), 1);
    assert_eq!(weights[0].sources[0].source_ref, "pen:weight:1");

    write_package(&plugins, "meter", &meter());
    put_schema(&scratch, "meter", GLUCOSE);
    let again = plugin_remove(&host, "meter", None)["result"].clone();
    assert_eq!(
        again["types"],
        json!([{"type": "x.ivan.glucose", "records": 0}])
    );
    assert_eq!(
        (&again["store"], &again["registry"]["plugin"]),
        (&json!(false), &json!(0))
    );
    host.enable("meter", "en").unwrap();
    host.deliver_due(now() + 1);
    assert_eq!(glucose_query(&host, "notes")["records"], json!([]));
}

#[test]
fn a_removal_interrupted_after_the_layer_step_completes_on_the_next_plugin_remove() {
    let scratch = Scratch::new();
    let host = glucose_host(&scratch, &[]);
    send_glucose(
        &host,
        "meter",
        &[glucose("meter", 1, "2026-01-14 08:05", 5.4)],
    );
    host.deliver_due(now() + 1);
    host.disable("meter", "en").unwrap();
    // The crash: the layer's step is done, the registry's and the files' are not.
    let removed_records = Layer::open(&scratch.0.join("state/data.sqlite"), 0)
        .unwrap()
        .remove("meter", &["x.ivan.glucose"])
        .unwrap();
    assert_eq!(removed_records, [1]);

    let removal = removed(&host, "meter");
    assert_eq!(
        removal["types"],
        json!([{"type": "x.ivan.glucose", "records": 0}])
    );
    assert_eq!(removal["registry"]["plugin"], json!(1));
    assert!(!scratch.0.join("plugins/meter").exists());
    assert!(!scratch.0.join("state/meter").exists());
    assert_eq!(
        refusal_of(&plugin_remove(&host, "meter", None)).0,
        json!("unknown_plugin")
    );
}

/// The connector `garmin`, a writer of sleep whose replay keeps its request.
fn garmin_sleep() -> String {
    head("garmin", "connector")
        + &tool("fake_data", "write")
        + &tool("fake_keep", "write")
        + &writes("sleep", "fake_keep")
}

/// The product `activity`: it writes the owner's sleep by hand, reads sleep with `data_query` and
/// corrects it with `data_correct`.
fn activity_sleep() -> String {
    head("activity", "product")
        + &tool("fake_data", "write")
        + &tool("fake_call", "read")
        + "\n[[reads]]\ntype = \"sleep\"\n\n[[writes]]\ntype = \"sleep\"\n"
}

/// `garmin`'s night of `day` from `start` to `end` (local `HH:MM` at +02:00, the start on the day
/// before when later than the end) scored `score`, with its four stages.
fn garmin_night(day: &str, start: &str, end: &str, score: i64) -> Value {
    let before = if start > end {
        let d = day[8..].parse::<u32>().unwrap() - 1;
        format!("{}{d:02}", &day[..8])
    } else {
        day.to_owned()
    };
    json!({
        "source_ref": format!("garmin:sleep:{day}"), "kind": "night",
        "start": format!("{before}T{start}:00+02:00"), "start_local": format!("{before} {start}"),
        "end": format!("{day}T{end}:00+02:00"), "end_local": format!("{day} {end}"),
        "day": day, "asleep_s": 23_700, "deep_s": 5_400, "light_s": 12_600, "rem_s": 5_700,
        "awake_s": 1_800, "score": score
    })
}

/// The owner's sleep `kind` by hand `activity:hand:<id>` on `day` from `start` to `end` at +02:00.
fn hand_sleep(id: u32, kind: &str, day: &str, start: &str, end: &str) -> Value {
    json!({
        "source_ref": format!("activity:hand:{id}"), "kind": kind,
        "start": format!("{day}T{start}:00+02:00"), "start_local": format!("{day} {start}"),
        "end": format!("{day}T{end}:00+02:00"), "end_local": format!("{day} {end}"),
        "day": day
    })
}

/// `plugin` sends `records` as one `data.sleep` event, then the layer files it.
fn send_sleep(host: &Host, plugin: &str, records: &[Value]) {
    send(
        host,
        plugin,
        &json!([{"name": "data.sleep", "payload": {"records": records}}]),
    );
    host.deliver_due(now() + 1);
}

/// `garmin`'s, `activity`'s and `dreamer`'s host, all on: `dreamer` reads sleep with a tool.
fn sleepers(scratch: &Scratch) -> Host {
    let dreamer =
        head("dreamer", "product") + &tool("fake_keep", "write") + &reads("sleep", "fake_keep");
    let host = host(
        scratch,
        &[
            ("garmin", garmin_sleep()),
            ("activity", activity_sleep()),
            ("dreamer", dreamer),
        ],
    );
    for name in ["garmin", "activity", "dreamer"] {
        host.enable(name, "en").unwrap();
    }
    host
}

/// The sleep records `activity` queries for `day`, deleted ones too.
fn sleeps_of(host: &Host, day: &str) -> Vec<Value> {
    let answer = query(
        host,
        "activity",
        &json!({"type": "sleep", "from": day, "to": day, "deleted": true, "limit": 10}),
    );
    assert_eq!(answer["ok"], json!(true), "{answer}");
    answer["result"]["records"].as_array().unwrap().clone()
}

/// The source refs of `record`'s paths in link order.
fn refs_of(record: &Value) -> Vec<&str> {
    record["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["source_ref"].as_str().unwrap())
        .collect()
}

/// The causes of the kept revisions of the sleep record `id`, oldest first.
fn sleep_causes(scratch: &Scratch, id: &Value) -> Vec<Cause> {
    let layer = Layer::open(&scratch.0.join("state/data.sqlite"), 0).unwrap();
    layer
        .revisions(id.as_i64().unwrap())
        .unwrap()
        .into_iter()
        .map(|r| r.cause)
        .collect()
}

#[test]
fn a_garmin_night_and_a_hand_night_are_one_record_with_the_hand_interval_and_garmins_measures() {
    let scratch = Scratch::new();
    let host = sleepers(&scratch);
    send_sleep(
        &host,
        "garmin",
        &[garmin_night("2026-01-14", "01:47", "08:52", 81)],
    );
    send_sleep(
        &host,
        "activity",
        &[hand_sleep(3, "night", "2026-01-14", "01:30", "09:00")],
    );
    let records = sleeps_of(&host, "2026-01-14");
    assert_eq!(records.len(), 1, "{records:?}");
    let night = &records[0];
    assert_eq!(
        refs_of(night),
        ["garmin:sleep:2026-01-14", "activity:hand:3"]
    );
    assert_eq!(night["sources"][1]["source"], json!("hand"));
    assert_eq!(
        (
            &night["start"],
            &night["start_local"],
            &night["end"],
            &night["end_local"],
            &night["day"]
        ),
        (
            &json!("2026-01-14T01:30:00+02:00"),
            &json!("2026-01-14 01:30"),
            &json!("2026-01-14T09:00:00+02:00"),
            &json!("2026-01-14 09:00"),
            &json!("2026-01-14")
        )
    );
    assert_eq!(
        night["value"],
        json!({"kind": "night", "asleep_s": 23_700, "deep_s": 5_400, "light_s": 12_600,
               "rem_s": 5_700, "awake_s": 1_800, "score": 81})
    );
    assert_eq!(sleep_causes(&scratch, &night["id"]), [Cause::SourceAdded]);
    host.deliver_due(now() + 1);
    let told: Vec<(Value, Value, usize)> = kept(&scratch, "dreamer")
        .into_iter()
        .map(|line| {
            let records = &line["event"]["payload"]["records"];
            (
                line["event"]["emitter"].clone(),
                line["event"]["name"].clone(),
                records[0]["sources"].as_array().unwrap().len(),
            )
        })
        .collect();
    assert_eq!(
        told,
        [
            (json!("core"), json!("data.sleep"), 1),
            (json!("core"), json!("data.sleep"), 2)
        ]
    );
}

#[test]
fn a_nap_beside_a_night_stays_a_record_of_its_own() {
    let scratch = Scratch::new();
    let host = sleepers(&scratch);
    send_sleep(
        &host,
        "garmin",
        &[garmin_night("2026-01-14", "23:10", "07:40", 70)],
    );
    // A nap inside the night's window is still a nap, and one after it too.
    send_sleep(
        &host,
        "activity",
        &[
            hand_sleep(4, "nap", "2026-01-14", "02:00", "02:40"),
            hand_sleep(5, "nap", "2026-01-14", "14:00", "14:40"),
        ],
    );
    let records = sleeps_of(&host, "2026-01-14");
    let shown: Vec<(Vec<&str>, &Value)> = records
        .iter()
        .map(|r| (refs_of(r), &r["value"]["kind"]))
        .collect();
    assert_eq!(
        shown,
        [
            (vec!["garmin:sleep:2026-01-14"], &json!("night")),
            (vec!["activity:hand:4"], &json!("nap")),
            (vec!["activity:hand:5"], &json!("nap")),
        ]
    );
    assert_eq!(records[1]["value"], json!({"kind": "nap"}));
}

#[test]
fn a_rescored_garmin_night_is_source_changed_and_never_overrides_the_owners_correction() {
    let scratch = Scratch::new();
    let host = sleepers(&scratch);
    send_sleep(
        &host,
        "garmin",
        &[garmin_night("2026-01-14", "01:47", "08:52", 81)],
    );
    send_sleep(
        &host,
        "garmin",
        &[garmin_night("2026-01-14", "01:47", "08:52", 77)],
    );
    let night = sleeps_of(&host, "2026-01-14")[0].clone();
    assert_eq!(
        (&night["revision"], &night["value"]["score"]),
        (&json!(2), &json!(77))
    );
    let id = night["id"].clone();
    let answer = correct(
        &host,
        "activity",
        &json!({"type": "sleep", "id": id, "revision": 2,
                "start": "2026-01-14T01:30:00+02:00", "start_local": "2026-01-14 01:30",
                "reason": "Went to bed at 1:30."}),
    );
    assert_eq!(answer["ok"], json!(true), "{answer}");
    // Garmin scores the night again and moves its start: the owner's start stays.
    let mut moved = garmin_night("2026-01-14", "01:52", "08:52", 79);
    moved["light_s"] = json!(12_300);
    send_sleep(&host, "garmin", &[moved]);
    let night = &sleeps_of(&host, "2026-01-14")[0];
    assert_eq!(
        (&night["corrected"], &night["start"], &night["end"]),
        (
            &json!(true),
            &json!("2026-01-14T01:30:00+02:00"),
            &json!("2026-01-14T08:52:00+02:00")
        )
    );
    assert_eq!(
        (&night["value"]["score"], &night["value"]["light_s"]),
        (&json!(79), &json!(12_300))
    );
    assert_eq!(
        night["sources"][0]["delivered"]["start"],
        json!("2026-01-14T01:52:00+02:00")
    );
    assert_eq!(
        sleep_causes(&scratch, &id),
        [
            Cause::SourceChanged,
            Cause::OwnerCorrected,
            Cause::SourceChanged
        ]
    );
}

#[test]
fn a_night_the_hosts_checks_refuse_is_not_filed() {
    let scratch = Scratch::new();
    let host = sleepers(&scratch);
    let mut negative = garmin_night("2026-01-12", "23:00", "07:00", 70);
    negative["deep_s"] = json!(-60);
    let over = garmin_night("2026-01-13", "23:00", "07:00", 101);
    let mut long = garmin_night("2026-01-14", "06:00", "07:00", 70);
    long["start"] = json!("2026-01-13T05:59:00+02:00");
    long["start_local"] = json!("2026-01-13 05:59");
    send_sleep(
        &host,
        "garmin",
        &[
            negative,
            over,
            long,
            garmin_night("2026-01-15", "23:00", "07:00", 70),
        ],
    );
    let answer = query(
        &host,
        "activity",
        &json!({"type": "sleep", "from": "2026-01-01", "to": "2026-01-31", "deleted": true,
                "limit": 10}),
    );
    let records = answer["result"]["records"].as_array().unwrap();
    let refs: Vec<Vec<&str>> = records.iter().map(refs_of).collect();
    assert_eq!(refs, [vec!["garmin:sleep:2026-01-15"]]);
    let lines = audit(&host, "garmin");
    let dropped: Vec<&String> = lines.iter().filter(|l| l.starts_with("dropped")).collect();
    assert_eq!(
        dropped,
        [
            "dropped a sleep record \"garmin:sleep:2026-01-12\" of garmin: not a sleep record: a field has the wrong type",
            "dropped a sleep record \"garmin:sleep:2026-01-13\" of garmin: score is above 100",
            "dropped a sleep record \"garmin:sleep:2026-01-14\" of garmin: end is more than 24 hours after start",
        ],
        "{lines:?}"
    );
}

#[test]
fn the_owners_correction_of_a_nights_interval_is_a_revision() {
    let scratch = Scratch::new();
    let host = sleepers(&scratch);
    send_sleep(
        &host,
        "garmin",
        &[garmin_night("2026-01-14", "01:47", "08:52", 81)],
    );
    let night = sleeps_of(&host, "2026-01-14")[0].clone();
    let id = night["id"].clone();
    let answer = correct(
        &host,
        "activity",
        &json!({"type": "sleep", "id": id, "revision": 1,
                "start": "2026-01-14T01:30:00+02:00", "start_local": "2026-01-14 01:30",
                "end": "2026-01-15T00:10:00+02:00", "end_local": "2026-01-15 00:10",
                "kind": "night", "reason": "Slept late."}),
    );
    assert_eq!(answer["ok"], json!(true), "{answer}");
    let record = &answer["result"];
    assert_eq!(
        (&record["id"], &record["revision"], &record["corrected"]),
        (&id, &json!(2), &json!(true))
    );
    // The record's day is the local date of its end.
    assert_eq!(
        (&record["start_local"], &record["end_local"], &record["day"]),
        (
            &json!("2026-01-14 01:30"),
            &json!("2026-01-15 00:10"),
            &json!("2026-01-15")
        )
    );
    assert_eq!(record["value"]["score"], json!(81));
    assert_eq!(sleep_causes(&scratch, &id), [Cause::OwnerCorrected]);
    let refused = correct(
        &host,
        "activity",
        &json!({"type": "sleep", "id": id, "kind": "siesta", "reason": "x"}),
    );
    assert_eq!(refused["ok"], json!(false), "{refused}");
    assert_eq!(refused["refusal"]["code"], json!("invalid"));
}

/// `plugin` sends `events` from a run of face `host`, a delivery to its `fake_data`.
fn send_from_host(scratch: &Scratch, host: &Host, plugin: &str, events: &Value) {
    stage(scratch, plugin, events);
    let tick = Event {
        id: "1".to_owned(),
        name: "tick".to_owned(),
        emitter: "core".to_owned(),
        day: None,
        at: 0,
        payload: Map::new(),
    };
    host.deliver(plugin, "fake_data", tick).unwrap();
}

/// One `data.<ty>` event of `records`.
fn data_event(ty: &str, records: &[Value]) -> Value {
    json!([{"name": format!("data.{ty}"), "payload": {"records": records}}])
}

/// `kitchen`, a writer of meals whose replay sends the events staged in its store.
fn replaying_kitchen() -> String {
    head("kitchen", "product") + &tool("fake_data", "write") + &writes("meal", "fake_data")
}

#[test]
fn a_products_new_record_from_a_host_run_is_dropped_with_an_audit_line() {
    let scratch = Scratch::new();
    let host = host(&scratch, &[("kitchen", kitchen())]);
    host.enable("kitchen", "en").unwrap();
    let records = [meal(1, "2026-01-14 08:05", 410.0)];
    send_from_host(&scratch, &host, "kitchen", &data_event("meal", &records));
    assert_eq!(host.deliver_due(now() + 1), 0);
    assert_eq!(
        records_of(&scratch, layer::Type::Meal, "2026-01-14"),
        Vec::<layer::Record>::new()
    );
    assert!(
        audit(&host, "kitchen").contains(
            &"dropped a meal record \"kitchen:meal:1\" of kitchen: a run of face host adds no \
              record"
                .to_owned()
        ),
        "{:?}",
        audit(&host, "kitchen")
    );
}

#[test]
fn a_record_a_host_run_dropped_is_filed_from_a_client_run() {
    let scratch = Scratch::new();
    let host = host(&scratch, &[("kitchen", kitchen())]);
    host.enable("kitchen", "en").unwrap();
    let records = [meal(1, "2026-01-14 08:05", 410.0)];
    send_from_host(&scratch, &host, "kitchen", &data_event("meal", &records));
    send_meals(&host, &records);
    assert_eq!(host.deliver_due(now() + 1), 1);
    let meals = records_of(&scratch, layer::Type::Meal, "2026-01-14");
    assert_eq!(meals.len(), 1);
    assert_eq!(meals[0].sources[0].source_ref, "kitchen:meal:1");
}

#[test]
fn a_host_replay_resending_a_held_record_files_it() {
    let scratch = Scratch::new();
    let host = host(
        &scratch,
        &[("kitchen", replaying_kitchen()), ("diary", diary())],
    );
    host.enable("kitchen", "en").unwrap();
    send_meals(&host, &[meal(1, "2026-01-14 08:05", 410.0)]);
    assert_eq!(host.deliver_due(now() + 1), 1);
    stage(
        &scratch,
        "kitchen",
        &data_event("meal", &[meal(1, "2026-01-14 08:05", 520.0)]),
    );
    // The first reader of meals calls kitchen's replay, a run of face `host`.
    host.enable("diary", "en").unwrap();
    assert!(audit(&host, "kitchen").contains(&"replay of meal for diary".to_owned()));
    assert_eq!(host.deliver_due(now() + 1), 1);
    let meals = records_of(&scratch, layer::Type::Meal, "2026-01-14");
    assert_eq!(meals.len(), 1);
    assert_eq!(meals[0].value["energy_kcal"], json!(520.0));
}

#[test]
fn the_first_replay_of_a_kept_type_adds_records() {
    let scratch = Scratch::new();
    let host = host(&scratch, &[("kitchen", replaying_kitchen())]);
    stage(
        &scratch,
        "kitchen",
        &data_event("meal", &[meal(1, "2026-01-14 08:05", 410.0)]),
    );
    host.enable("kitchen", "en").unwrap();
    assert!(audit(&host, "kitchen").contains(&"replay of meal for core".to_owned()));
    assert_eq!(host.deliver_due(now() + 1), 1);
    let meals = records_of(&scratch, layer::Type::Meal, "2026-01-14");
    assert_eq!(meals.len(), 1);
    assert_eq!(meals[0].sources[0].source_ref, "kitchen:meal:1");
}

#[test]
fn a_connectors_new_records_are_filed_from_a_client_run_and_a_host_run() {
    let scratch = Scratch::new();
    let host = host(&scratch, &[("garmin", garmin_sleep())]);
    host.enable("garmin", "en").unwrap();
    send_sleep(
        &host,
        "garmin",
        &[garmin_night("2026-01-14", "23:10", "06:40", 81)],
    );
    send_from_host(
        &scratch,
        &host,
        "garmin",
        &data_event("sleep", &[garmin_night("2026-01-16", "23:30", "07:05", 77)]),
    );
    host.deliver_due(now() + 1);
    for (day, source_ref) in [
        ("2026-01-14", "garmin:sleep:2026-01-14"),
        ("2026-01-16", "garmin:sleep:2026-01-16"),
    ] {
        let nights = records_of(&scratch, layer::Type::Sleep, day);
        assert_eq!(nights.len(), 1, "{day}");
        assert_eq!(nights[0].sources[0].source_ref, source_ref);
    }
}
