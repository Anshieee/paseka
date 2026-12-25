//! The plugins' host with the real `paseka-plugin-nutrition` and the scripted `paseka-plugin-fake`
//! (ADR-0129): enable migrates, seeds and copies the skills; the agent's and the client's faces
//! give the same totals; off hides the tools, answers `off` and keeps the data; on again shows it;
//! off records a declined offer until on (ADR-0129, amendment of 2026-12-06); the day starts at
//! `engine.day_start`; a `Call` outside `[[uses]]` or to a `write` tool is refused. The evening
//! summary is one inbox event a day with nutrition's line of the day (ADR-0139); enum values carry
//! their labels. The goal nudges (ADR-0143): nutrition's goal state is kept after its writes with
//! the numbers of `nutrition_day`, the core's settings are checked, and `goals_context` gives one
//! offer, counts a used one and pauses after a skipped one. A source plugin (ADR-0151) gets its
//! run's broker and its declared secrets, never in a relayed call, and its hourly job; a
//! package's `rights.network` follows the host's grammar at load. The data events of one response
//! are written to the outbox in one commit. Activity logs, corrects and reads weight through the data
//! layer (ADR-0167 section 10); the owner's sleep by hand joins a watch's night there and shows the
//! owner's interval. The last test runs `paseka-plugins serve` and speaks MCP and the client socket
//! to it, `skill_manage` writing an own skill and refused the core's (ADR-0195 section 2).
//! Fictional data only.

#![allow(missing_docs, clippy::unwrap_used, clippy::too_many_lines)]

mod common;

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use common::inbox::{inbox_event, serve_inbox};
use common::packages::{settings_in, write_package};
use common::{client_request, day_start_before, turned_on_before_today, waking_at};
use paseka_contracts::generated::c12::{DataType, Face, RefusalCode, SettingType, ViewKind};
use paseka_contracts::plugin_client::{
    ClientOp, GoalOfferEntry, GoalsNone, GoalsNudgedOutcome, PluginEntry,
};
use paseka_core::plugins::host::{date_of_days, now};
use paseka_core::plugins::layer::{self, Cause, Layer, Query, Select};
use paseka_core::plugins::manifest::Package;
use paseka_core::plugins::{Host, Settings, client, mcp};
use serde_json::{Map, Value, json};

const FAKE_TOML: &str = r#"name = "fake"
version = "0.1.0"
contract = "1.0.0"
class = "developer"
default_enabled = false
title_en = "Fake"
summary_en = "The tests' scripted plugin."
program = "paseka-plugin-fake"

[[tool]]
name = "fake_call"
kind = "read"
faces = ["agent", "client"]
description_en = "Relays one call."
input = "schema/tools.json#/any"

[[tool]]
name = "fake_context"
kind = "read"
faces = ["client"]
description_en = "Echoes the request's context."
input = "schema/tools.json#/any"

[[tool]]
name = "fake_emit"
kind = "write"
faces = ["client"]
description_en = "Answers one data.steps_day event per day asked."
input = "schema/tools.json#/any"

[[tool]]
name = "fake_keep"
kind = "write"
faces = []
description_en = "Keeps the event delivered to it."
input = "schema/tools.json#/any"

[[uses]]
plugin = "nutrition"
version = "^0.3"
tools = ["nutrition_day", "nutrition_log"]
required = false
"#;

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let dir = PathBuf::from(format!("/tmp/paseka-plugins-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).unwrap();
        }
    }
}

/// The directory of this build's binaries, holding the nutrition program when the workspace
/// was built.
fn bin_dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_BIN_EXE_paseka-plugin-fake"))
        .parent()
        .unwrap()
        .to_path_buf();
    assert!(
        dir.join("paseka-plugin-nutrition").is_file(),
        "no paseka-plugin-nutrition in {}; build the workspace (cargo test --workspace)",
        dir.display()
    );
    dir
}

/// A scratch install: the nutrition package of this repository and the fake one.
fn install(tag: &str) -> (Scratch, Settings) {
    let scratch = Scratch::new(tag);
    let root = scratch.0.clone();
    let plugins = root.join("plugins");
    copy_tree(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/nutrition"),
        &plugins.join("nutrition"),
    );
    write_package(&plugins, "fake", FAKE_TOML);
    let settings = Settings {
        socket: root.join("run/plugins.sock"),
        skills_dir: Some(root.join("skills")),
        day_start: 120,
        bin_dir: bin_dir(),
        ..settings_in(&root)
    };
    (scratch, settings)
}

fn args(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

fn meal() -> Map<String, Value> {
    args(json!({
        "words": "съел 150 г гречки и куриную грудку 120 г",
        "items": [{"product": "гречка", "amount": 150}, {"product": "куриная грудка", "amount": 120}]
    }))
}

fn energy(day: &Value) -> Value {
    day.pointer("/totals/energy_kcal/value")
        .cloned()
        .unwrap_or(Value::Null)
}

fn count(store: &Path, sql: &str) -> i64 {
    let conn = rusqlite::Connection::open(store.join("store.sqlite")).unwrap();
    conn.query_row(sql, [], |r| r.get(0)).unwrap()
}

/// The file change counter of an SQLite database in rollback-journal mode (header bytes 24..28):
/// one more per committed write transaction.
fn change_counter(db: &Path) -> u32 {
    let bytes = fs::read(db).unwrap();
    u32::from_be_bytes([bytes[24], bytes[25], bytes[26], bytes[27]])
}

/// An answer that changes many days (a Garmin type filed at once, card `h_d7bbef9a`: 128 days took
/// 8.5 s on a busy disk) writes its events to the outbox in one transaction, not one each.
#[test]
fn the_events_of_one_response_are_one_commit() {
    let (scratch, settings) = install("emit-batch");
    let manifest = settings.dir.join("fake/plugin.toml");
    let toml = fs::read_to_string(&manifest).unwrap()
        + "\n[[writes]]\ntype = \"steps_day\"\nreplay = \"fake_keep\"\n";
    fs::write(&manifest, toml).unwrap();
    let host = Host::open(settings).unwrap();
    host.enable("fake", "en").unwrap();
    let db = scratch.0.join("state/host.sqlite");
    let before = change_counter(&db);
    host.call(
        "fake",
        "fake_emit",
        args(json!({"days": 40})),
        Face::Client,
        "en",
    )
    .unwrap();
    let commits = change_counter(&db).wrapping_sub(before);
    let conn = rusqlite::Connection::open(&db).unwrap();
    let written: i64 = conn
        .query_row(
            "SELECT count(*) FROM outbox WHERE name = 'data.steps_day'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(written, 40);
    // One commit for the 40 events; one more at most for the host's own bookkeeping.
    assert!(
        commits <= 2,
        "40 events took {commits} write transactions of host.sqlite"
    );
}

#[test]
fn enable_migrates_seeds_and_copies_skills_and_off_keeps_the_data() {
    let (scratch, settings) = install("toggle");
    let host = Host::open(settings).unwrap();
    let names: Vec<String> = host.entries("en").into_iter().map(|e| e.name).collect();
    assert_eq!(names, ["fake", "nutrition"]);
    let off = host
        .call("nutrition", "nutrition_day", Map::new(), Face::Client, "en")
        .unwrap_err();
    assert_eq!(off.code, RefusalCode::Off);

    let entry = host.enable("nutrition", "ru").unwrap();
    assert!(entry.enabled);
    assert_eq!(entry.title, "Питание и КБЖУ");
    assert_eq!(entry.tabs, [ViewKind::Web, ViewKind::Card]);
    let skill = scratch
        .0
        .join("skills/plugin-nutrition/nutrition-logging/SKILL.md");
    assert!(skill.is_file());
    let store = host.store_dir("nutrition");
    assert!(count(&store, "SELECT COUNT(*) FROM product") > 20);
    let tools: Vec<String> = host.agent_tools(|_, t| t.name.clone());
    assert!(tools.contains(&"nutrition_log".to_owned()), "{tools:?}");
    assert!(!tools.contains(&"nutrition_replay".to_owned()));

    let logged = host
        .call("nutrition", "nutrition_log", meal(), Face::Agent, "ru")
        .unwrap();
    assert_eq!(energy(&logged["day"]), json!(658.5));
    let day = host
        .call("nutrition", "nutrition_day", Map::new(), Face::Client, "en")
        .unwrap();
    assert_eq!(energy(&day), energy(&logged["day"]));
    let face = host
        .call(
            "nutrition",
            "nutrition_replay",
            Map::new(),
            Face::Client,
            "en",
        )
        .unwrap_err();
    assert_eq!(face.code, RefusalCode::Face);

    let bytes = fs::read(store.join("store.sqlite")).unwrap();
    let entry = host.disable("nutrition", "en").unwrap();
    assert!(!entry.enabled);
    assert!(!scratch.0.join("skills/plugin-nutrition").exists());
    assert_eq!(host.agent_tools(|_, _| ()).len(), 0);
    let off = host
        .call("nutrition", "nutrition_day", Map::new(), Face::Agent, "en")
        .unwrap_err();
    assert_eq!(off.code, RefusalCode::Off);
    assert_eq!(
        host.view("nutrition", ViewKind::Web).unwrap_err().code,
        RefusalCode::Off
    );
    assert_eq!(fs::read(store.join("store.sqlite")).unwrap(), bytes);

    host.enable("nutrition", "en").unwrap();
    let day = host
        .call("nutrition", "nutrition_day", Map::new(), Face::Agent, "en")
        .unwrap();
    assert_eq!(energy(&day), json!(658.5));
    assert_eq!(day["meals"].as_array().map(Vec::len), Some(1));
    let audit: Vec<String> = host
        .audit_lines("nutrition")
        .into_iter()
        .map(|(_, what)| what)
        .collect();
    assert_eq!(
        audit.iter().filter(|w| *w == "seeded").count(),
        1,
        "{audit:?}"
    );
    assert_eq!(
        audit.iter().filter(|w| w.starts_with("enabled")).count(),
        2,
        "{audit:?}"
    );
    assert_eq!(
        audit.iter().filter(|w| w.starts_with("disabled")).count(),
        1,
        "{audit:?}"
    );
    let view = host.view("nutrition", ViewKind::Card).unwrap();
    assert!(view.components.len() <= 4);
}

/// The agent's `plugin_enable` and `plugin_disable` are the console's `toggle` on the client
/// socket (ADR-0129, amendment of 2026-12-06): on lists the plugin's tools on the MCP face at
/// once, off records the owner's no in `PluginEntry.declined`, also for a plugin that was never
/// on, and on clears it.
#[test]
fn toggle_lists_the_tools_at_once_and_off_records_a_declined_offer_until_on() {
    let (_scratch, settings) = install("declined");
    let host = Arc::new(Host::open(settings).unwrap());
    let face = mcp::Server::new(Arc::clone(&host), "token".to_owned());
    let listed = || -> Vec<String> {
        face.list()["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str().map(str::to_owned))
            .collect()
    };
    let toggle = |name: &str, on: bool| -> PluginEntry {
        let mut asked = client_request(ClientOp::Toggle, Some(name));
        asked.enabled = Some(on);
        let answer = client::handle(&host, &asked);
        assert!(answer.ok, "{answer:?}");
        serde_json::from_value(answer.result.unwrap()).unwrap()
    };
    let states = || -> Vec<(String, bool, Option<bool>)> {
        host.entries("en")
            .into_iter()
            .map(|e| (e.name, e.enabled, e.declined))
            .collect()
    };
    let declines = || {
        host.audit_lines("nutrition")
            .iter()
            .filter(|(_, what)| what.starts_with("declined"))
            .count()
    };

    // A fresh install: every plugin off, none declined, no plugin tool on the agent's face.
    assert_eq!(
        states(),
        [
            ("fake".to_owned(), false, None),
            ("nutrition".to_owned(), false, None)
        ]
    );
    assert!(!listed().iter().any(|n| n.starts_with("nutrition_")));

    // The owner says no to nutrition: off on a plugin that is off records it, once.
    let no = toggle("nutrition", false);
    assert_eq!((no.enabled, no.declined), (false, Some(true)));
    toggle("nutrition", false);
    assert_eq!(declines(), 1);
    assert_eq!(
        serde_json::to_value(&no).unwrap()["declined"],
        json!(true),
        "the client socket shows it"
    );

    // The owner changes his mind: on clears it and the tools are listed at once.
    let on = toggle("nutrition", true);
    assert_eq!((on.enabled, on.declined), (true, None));
    assert!(listed().contains(&"nutrition_log".to_owned()));
    assert!(serde_json::to_value(&on).unwrap().get("declined").is_none());

    // Off again: the tools leave and the plugin is declined again; the fake is untouched.
    let off = toggle("nutrition", false);
    assert_eq!((off.enabled, off.declined), (false, Some(true)));
    assert!(!listed().contains(&"nutrition_log".to_owned()));
    assert_eq!(declines(), 2);
    assert_eq!(states()[0], ("fake".to_owned(), false, None));
}

#[test]
fn the_day_starts_at_engine_day_start() {
    let (_scratch, settings) = install("daystart");
    let host = Host::open(settings).unwrap();
    // 2026-01-15 01:30 UTC with the day starting at 02:00 belongs to 2026-01-14.
    let at = 20_468 * 86_400 + 90 * 60;
    assert_eq!(date_of_days(20_468), "2026-01-15");
    assert_eq!(host.day_of(at), "2026-01-14");
    assert_eq!(host.day_of(at + 1800), "2026-01-15");
    assert_eq!(host.next_boundary(at), at + 1800);
    assert_eq!(host.context(at, "en").day, "2026-01-14");
    assert_eq!(host.context(at, "en").day_start, "02:00");
    host.enable("nutrition", "en").unwrap();
    let logged = host
        .call(
            "nutrition",
            "nutrition_log",
            args(json!({"words": "a late snack", "at": "2026-01-15 01:30",
                        "items": [{"product": "banana", "unit": "piece"}]})),
            Face::Agent,
            "en",
        )
        .unwrap();
    assert_eq!(logged["meal"]["day"], json!("2026-01-14"));
}

#[test]
fn the_evening_summary_is_one_inbox_event_a_day_with_the_food_block() {
    let (scratch, mut settings) = install("evening");
    let (inbox_root, inbox_socket) = serve_inbox(&scratch.0);
    settings.inbox = Some((inbox_root.clone(), inbox_socket));
    let host = Host::open(settings).unwrap();

    // The nutrition plugin has no evening summary of its own: no `summary_time` setting; its
    // block is the notify of its evening schedule's `nutrition_evening`.
    let package = host.package("nutrition").unwrap();
    assert_eq!(package.evening_tool(), Some("nutrition_evening"));
    let keys: Vec<String> = host
        .settings_of("nutrition", "ru")
        .unwrap()
        .into_iter()
        .map(|s| s.key)
        .collect();
    assert!(keys.contains(&"ask_time".to_owned()), "{keys:?}");
    assert!(!keys.contains(&"summary_time".to_owned()), "{keys:?}");

    // The core's own setting: empty (off) by default, HH:MM or empty.
    let core: Vec<_> = host
        .core_settings("ru")
        .into_iter()
        .filter(|s| s.key == "summary_time")
        .collect();
    assert_eq!(core.len(), 1);
    assert_eq!(core[0].value, "");
    assert_eq!(host.summary_at(now()), None);
    assert!(
        core[0].label.starts_with("Вечерняя сводка в"),
        "{}",
        core[0].label
    );
    assert_eq!(
        host.set_core_setting("summary_time", "25:00", "en")
            .unwrap_err()
            .code,
        RefusalCode::Invalid
    );
    assert_eq!(
        host.set_core_setting("other", "10:00", "en")
            .unwrap_err()
            .code,
        RefusalCode::NotFound
    );
    assert_eq!(
        host.set_core_setting("summary_time", "21:45", "en")
            .unwrap()
            .value,
        "21:45"
    );

    // No plugin on: nothing to send, so no summary that day.
    let t = now();
    let at = host.summary_at(t).unwrap();
    let day = host.day_of(at);
    assert_eq!(host.evening(at - 60), Some(at));
    assert_eq!(
        host.evening(at + 60),
        Some(host.summary_at(host.next_boundary(t) + 60).unwrap())
    );
    assert_eq!(
        inbox_event(&inbox_root, &format!("core:evening:{day}")).1,
        0
    );

    // A new day on the host (its record cleared) with nutrition on and a meal.
    let host2_settings = host.settings().clone();
    drop(host);
    let registry = rusqlite::Connection::open(host2_settings.state.join("host.sqlite")).unwrap();
    registry
        .execute("DELETE FROM core_state WHERE key = 'last_summary_day'", [])
        .unwrap();
    let host = Host::open(host2_settings).unwrap();
    host.enable("nutrition", "en").unwrap();
    host.call("nutrition", "nutrition_log", meal(), Face::Agent, "en")
        .unwrap();
    let today = host
        .call(
            "nutrition",
            "nutrition_day",
            args(json!({"day": day})),
            Face::Client,
            "en",
        )
        .unwrap();
    assert_eq!(host.evening(at - 60), Some(at));
    assert_eq!(
        inbox_event(&inbox_root, &format!("core:evening:{day}")).1,
        0
    );

    // At its time: one event of kind `evening_summary` with nutrition's line of the day.
    let next = host.evening(at + 60).unwrap();
    assert!(next > at + 86_000, "{next} {at}");
    let (packet, n) = inbox_event(&inbox_root, &format!("core:evening:{day}"));
    assert_eq!(n, 1);
    let packet = packet.unwrap();
    assert_eq!(packet["kind"], json!("evening_summary"));
    let payload: Value = serde_json::from_str(packet["payload"].as_str().unwrap()).unwrap();
    assert_eq!(payload["day"], json!(day));
    let blocks = payload["blocks"].as_array().unwrap();
    assert_eq!(blocks.len(), 1, "{payload}");
    assert_eq!(blocks[0]["plugin"], json!("nutrition"));
    assert_eq!(blocks[0]["title"], json!("Nutrition and macros"));
    let kcal = energy(&today).as_f64().unwrap().round();
    let text = blocks[0]["text"].as_str().unwrap();
    assert!(text.starts_with(&format!("energy {kcal} kcal")), "{text}");
    assert!(text.contains(", protein "), "{text}");

    // Once a day: later the same day, and after a restart, nothing more is sent.
    host.evening(at + 120);
    let settings = host.settings().clone();
    drop(host);
    let host = Host::open(settings).unwrap();
    host.evening(at + 180);
    assert_eq!(
        inbox_event(&inbox_root, &format!("core:evening:{day}")).1,
        1
    );

    // Empty turns it off.
    host.set_core_setting("summary_time", "", "en").unwrap();
    assert_eq!(host.evening(at + 240), None);
}

#[test]
fn nutritions_reply_and_photo_texts_are_long_text_settings_with_their_defaults() {
    let (_scratch, settings) = install("prompt-settings");
    let host = Host::open(settings).unwrap();
    host.enable("nutrition", "en").unwrap();
    let entries = host.settings_of("nutrition", "en").unwrap();
    let entry = |key: &str| entries.iter().find(|s| s.key == key).unwrap().clone();
    let reply = entry("reply_prompt");
    let photo = entry("photo_prompt");
    for (setting, label, start) in [
        (
            &reply,
            "How the bot reports a stored meal",
            "After a meal is stored, answer the owner in two short lines",
        ),
        (
            &photo,
            "How the bot estimates a meal from a photo",
            "The owner sent a photo of food.",
        ),
    ] {
        assert_eq!(setting.r#type, SettingType::TextLong);
        assert_eq!(setting.label, label);
        assert_eq!(setting.value, setting.default);
        assert!(setting.default.starts_with(start), "{}", setting.default);
        assert!(setting.default.contains("\n\n1. "), "{}", setting.default);
        assert!(!setting.dated);
    }

    let edited = "Answer in one line.\nKeep every number.";
    let set = host
        .set_setting("nutrition", "reply_prompt", edited, None, "en")
        .unwrap();
    assert_eq!(set.value, edited);
    let refused = host
        .set_setting("nutrition", "photo_prompt", &"x".repeat(4_001), None, "en")
        .unwrap_err();
    assert_eq!(refused.code, RefusalCode::Invalid);
    assert_eq!(
        refused.message,
        "photo_prompt must be at most 4000 characters"
    );
    for from in ["abcd-efghi", "2026-13-01", "2026-02-30", "2026-2-3", ""] {
        let refused = host
            .set_setting("nutrition", "protein_g_min", "120", Some(from), "en")
            .unwrap_err();
        assert_eq!(refused.message, "valid_from must be YYYY-MM-DD", "{from}");
    }
    let kept = host.settings_of("nutrition", "en").unwrap();
    let value = |key: &str| kept.iter().find(|s| s.key == key).unwrap().value.clone();
    assert_eq!(value("reply_prompt"), edited);
    assert_eq!(value("photo_prompt"), photo.default);
}

#[test]
fn a_future_valid_from_is_ignored_for_an_undated_setting() {
    let (scratch, settings) = install("undated-future");
    let host = Host::open(settings).unwrap();
    host.enable("nutrition", "en").unwrap();
    let today = host.day_of(now());
    let future = date_of_days(date_days(&today) + 400);
    let set = host
        .set_setting("nutrition", "ask_time", "20:00", None, "en")
        .unwrap();
    assert_eq!(set.value, "20:00");
    assert_eq!(set.valid_from, None);

    // One call: a dated target from the future, and an undated ask time for today.
    let answer = host
        .agent_settings(
            &args(json!({
                "plugin": "nutrition",
                "set": {"protein_g_min": 150, "ask_time": "21:00"},
                "valid_from": future
            })),
            "en",
        )
        .unwrap();
    let entry = |key: &str| {
        answer["settings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["key"] == json!(key))
            .unwrap()
            .clone()
    };
    let ask = entry("ask_time");
    assert_eq!(ask["value"], json!("21:00"), "{ask}");
    assert_eq!(ask["dated"], json!(false));
    assert_eq!(ask["valid_from"], Value::Null, "{ask}");
    let protein = entry("protein_g_min");
    assert_eq!(protein["value"], json!(""), "{protein}");
    assert_eq!(protein["valid_from"], Value::Null, "{protein}");

    // The undated row is dated today (one row), the dated one holds the future day.
    let conn = rusqlite::Connection::open(scratch.0.join("state/host.sqlite")).unwrap();
    let rows = |key: &str| {
        let mut stmt = conn
            .prepare(
                "SELECT valid_from, value FROM setting
                 WHERE plugin = 'nutrition' AND key = ?1 ORDER BY valid_from",
            )
            .unwrap();
        let rows = stmt
            .query_map([key], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .unwrap();
        rows.collect::<Result<Vec<_>, _>>().unwrap()
    };
    assert_eq!(rows("ask_time"), vec![(today.clone(), "21:00".to_owned())]);
    assert_eq!(rows("protein_g_min"), vec![(future, "150".to_owned())]);
    // What is in force today: the undated setting is already 21:00, the dated one still its default.
    let now_entries = host.settings_of("nutrition", "en").unwrap();
    let value = |key: &str| {
        now_entries
            .iter()
            .find(|s| s.key == key)
            .unwrap()
            .value
            .clone()
    };
    assert_eq!(value("ask_time"), "21:00");
    assert_eq!(value("protein_g_min"), "");
}

#[test]
fn enum_values_carry_labels_in_the_asked_language() {
    let (_scratch, settings) = install("labels");
    let host = Host::open(settings).unwrap();
    let mode = |lang: &str| {
        host.settings_of("nutrition", lang)
            .unwrap()
            .into_iter()
            .find(|s| s.key == "energy_target_mode")
            .unwrap()
    };
    let ru = mode("ru");
    assert_eq!(ru.options, Some(vec!["fixed".to_owned()]));
    assert_eq!(
        ru.option_labels,
        Some(vec!["Фиксированный диапазон".to_owned()])
    );
    assert_eq!(
        mode("en").option_labels,
        Some(vec!["Fixed range".to_owned()])
    );
}

#[test]
fn calls_between_plugins_are_relayed_only_for_used_read_tools() {
    let (_scratch, settings) = install("relay");
    let host = Host::open(settings).unwrap();
    host.enable("nutrition", "en").unwrap();
    host.enable("fake", "en").unwrap();
    let relay = |tool: &str| {
        host.call(
            "fake",
            "fake_call",
            args(json!({"tool": tool, "args": {}})),
            Face::Client,
            "en",
        )
        .unwrap()
    };
    let read = relay("nutrition_day");
    assert_eq!(read["ok"], json!(true), "{read}");
    assert!(read["result"]["day"].is_string(), "{read}");
    let write = relay("nutrition_log");
    assert_eq!(write["ok"], json!(false));
    assert_eq!(write["refusal"]["code"], json!("not_allowed"));
    let unlisted = relay("nutrition_find");
    assert_eq!(unlisted["refusal"]["code"], json!("not_allowed"));
    let context = host
        .call("fake", "fake_context", Map::new(), Face::Client, "en")
        .unwrap();
    assert_eq!(context["face"], json!("client"));
    assert_eq!(context["context"]["day_start"], json!("02:00"));
    host.disable("nutrition", "en").unwrap();
    let off = relay("nutrition_day");
    assert_eq!(off["refusal"]["code"], json!("off"));
    assert_eq!(off["refusal"]["message"], json!("unavailable: off"));
}

/// A reader of meals without a tool: it asks the host's `data_query` through `fake_call`.
const DIARY_TOML: &str = r#"name = "diary"
version = "0.1.0"
contract = "1.0.0"
class = "product"
default_enabled = false
title_en = "Diary"
summary_en = "The tests' reader of meals."
program = "paseka-plugin-fake"

[[tool]]
name = "fake_call"
kind = "read"
faces = ["client"]
description_en = "Relays one call."
input = "schema/tools.json#/any"

[[reads]]
type = "meal"
"#;

/// The `meal` records `diary` reads from the layer, deleted ones too when `deleted`.
fn layer_meals(host: &Host, deleted: bool) -> Vec<Value> {
    let call = args(json!({"tool": "data_query", "args": {
        "type": "meal", "from": "2000-01-01", "to": "2100-12-31", "deleted": deleted, "limit": 50
    }}));
    let answer = host
        .call("diary", "fake_call", call, Face::Client, "en")
        .unwrap();
    answer["result"]["records"].as_array().unwrap().clone()
}

/// The causes of the revisions of the layer's record shown for `source_ref`, in order.
fn causes(state: &Path, source_ref: &str) -> Vec<String> {
    let conn = rusqlite::Connection::open(state.join("data.sqlite")).unwrap();
    let mut stmt = conn
        .prepare(
            "SELECT r.cause FROM revision r JOIN source s ON s.record_id = r.record_id
             WHERE s.source_ref = ?1 ORDER BY r.revision",
        )
        .unwrap();
    stmt.query_map([source_ref], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn nutritions_meals_reach_the_data_layer_from_before_its_upgrade_and_after_each_write() {
    let (_scratch, settings) = install("meals");
    let diary = settings.dir.join("diary");
    fs::create_dir_all(diary.join("schema")).unwrap();
    fs::write(diary.join("plugin.toml"), DIARY_TOML).unwrap();
    fs::write(
        diary.join("schema/tools.json"),
        r#"{"any": {"type": "object"}}"#,
    )
    .unwrap();
    // The package before it published meals: the same one without its `[[writes]]`.
    let manifest = settings.dir.join("nutrition/plugin.toml");
    let current = fs::read_to_string(&manifest).unwrap();
    let writes = "[[writes]]\ntype = \"meal\"\nreplay = \"nutrition_replay\"\n";
    assert!(current.contains(writes));
    fs::write(&manifest, current.replace(writes, "")).unwrap();
    let state = settings.state.clone();
    let host = Host::open(settings).unwrap();
    host.enable("diary", "en").unwrap();
    host.enable("nutrition", "en").unwrap();
    let before = host
        .call("nutrition", "nutrition_log", meal(), Face::Agent, "en")
        .unwrap();
    let before_ref = format!("nutrition:meal:{}", before["meal"]["meal_id"]);
    host.deliver_due(now() + 1);
    assert_eq!(layer_meals(&host, true), Vec::<Value>::new());

    // The upgrade: its first run with `[[writes]] meal` replays the meals stored before.
    fs::write(&manifest, &current).unwrap();
    host.enable("nutrition", "en").unwrap();
    host.deliver_due(now() + 1);
    let shown = layer_meals(&host, false);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!(shown[0]["sources"][0]["source_ref"], json!(before_ref));
    assert_eq!(shown[0]["sources"][0]["writer"], json!("nutrition"));
    assert_eq!(shown[0]["value"]["energy_kcal"], json!(658.5));
    assert_eq!(shown[0]["value"]["estimate"], json!(true));
    assert!(
        host.audit_lines("nutrition")
            .iter()
            .any(|(_, what)| what == "replay of meal for core")
    );

    // A meal logged now is filed.
    let lunch = host
        .call(
            "nutrition",
            "nutrition_log",
            args(json!({"words": "rice 70 g", "items": [{"product": "rice", "amount": 70}]})),
            Face::Agent,
            "en",
        )
        .unwrap();
    let lunch_id = lunch["meal"]["meal_id"].clone();
    let lunch_ref = format!("nutrition:meal:{lunch_id}");
    host.deliver_due(now() + 1);
    let shown = layer_meals(&host, false);
    assert_eq!(shown.len(), 2, "{shown:?}");
    let filed = |records: &[Value], source_ref: &str| -> Value {
        records
            .iter()
            .find(|r| r["sources"][0]["source_ref"] == json!(source_ref))
            .cloned()
            .unwrap_or(Value::Null)
    };
    assert_eq!(
        filed(&shown, &lunch_ref)["value"]["energy_kcal"],
        json!(252.0)
    );

    // A correction is sent again and changes the shown record.
    host.call(
        "nutrition",
        "nutrition_correct",
        args(
            json!({"meal_id": lunch_id, "reason": "the owner said 100 g",
                    "items": [{"product": "rice", "amount": 100}]}),
        ),
        Face::Agent,
        "en",
    )
    .unwrap();
    host.deliver_due(now() + 1);
    let shown = layer_meals(&host, false);
    assert_eq!(
        filed(&shown, &lunch_ref)["value"]["energy_kcal"],
        json!(360.0)
    );
    assert_eq!(causes(&state, &lunch_ref), ["source_changed"]);

    // A deleted meal is hidden unless the query asks for deleted records.
    host.call(
        "nutrition",
        "nutrition_correct",
        args(json!({"meal_id": lunch_id, "reason": "logged twice", "delete": true})),
        Face::Agent,
        "en",
    )
    .unwrap();
    host.deliver_due(now() + 1);
    let shown = layer_meals(&host, false);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!(shown[0]["sources"][0]["source_ref"], json!(before_ref));
    let all = layer_meals(&host, true);
    let gone = filed(&all, &lunch_ref);
    assert_eq!(gone["deleted"], json!(true));
    assert_eq!(gone["sources"][0]["removed"], json!(true));
}

/// The source plugin of ADR-0151 as the fake: a network host, a declared secret and an hourly
/// job, used by the fake package (which reads its context through a relayed call).
fn install_source(tag: &str) -> (Scratch, Settings) {
    let (scratch, mut settings) = install(tag);
    let dir = settings.dir.join("source");
    fs::create_dir_all(dir.join("schema")).unwrap();
    fs::write(
        dir.join("schema/tools.json"),
        r#"{"any": {"type": "object"}}"#,
    )
    .unwrap();
    let toml = FAKE_TOML
        .replace("name = \"fake\"", "name = \"source\"")
        .replace(
            "[[uses]]\nplugin = \"nutrition\"\nversion = \"^0.3\"\ntools = [\"nutrition_day\", \"nutrition_log\"]\nrequired = false\n",
            "",
        )
        + "\n[[tool]]\nname = \"fake_connect\"\nkind = \"write\"\nfaces = [\"client\"]\n\
           description_en = \"Asks the broker.\"\ninput = \"schema/tools.json#/any\"\n\
           \n[[tool]]\nname = \"fake_touch\"\nkind = \"write\"\nfaces = []\n\
           description_en = \"Syncs.\"\ninput = \"schema/tools.json#/any\"\n\
           \n[rights]\nnetwork = [\"sync.example.invalid:443\"]\nsecrets = [\"SOURCE_KEY\"]\n\
           \n[connector]\nsecrets = [\"SOURCE_KEY\"]\nhosts = [\"sync.example.invalid:443\"]\n\
           \n[[schedule]]\nid = \"sync\"\nevery = \"1h\"\ntool = \"fake_touch\"\nquiet_hours = true\n";
    fs::write(dir.join("plugin.toml"), toml).unwrap();
    // The fake reads the source's context through a relayed call.
    let fake = settings.dir.join("fake/plugin.toml");
    let text = fs::read_to_string(&fake).unwrap()
        + "\n[[uses]]\nplugin = \"source\"\nversion = \"^0.1\"\ntools = [\"fake_context\"]\nrequired = false\n";
    fs::write(&fake, text).unwrap();
    let stash = scratch.0.join("stash");
    let store = paseka_stash::Store::new(&stash);
    for (name, value) in [("SOURCE_KEY", "kk1"), ("OTHER", "kk2")] {
        let secret = paseka_stash::Secret {
            name: name.to_owned(),
            comment: String::new(),
            value: value.to_owned(),
        };
        store.put(&secret, 1).unwrap();
    }
    settings.stash = Some(stash);
    (scratch, settings)
}

#[test]
fn a_source_plugin_gets_its_broker_its_own_secrets_and_its_hourly_job() {
    let (scratch, settings) = install_source("source");
    let host = Host::open(settings).unwrap();
    host.enable("source", "en").unwrap();
    host.enable("fake", "en").unwrap();
    let context = host
        .call("source", "fake_context", Map::new(), Face::Client, "en")
        .unwrap();
    let broker = context["broker"].as_str().unwrap_or_default();
    assert!(broker.ends_with("/source/broker.sock"), "{context}");
    // Only the declared secret, with its value from the stash.
    assert_eq!(context["secrets"], json!({"SOURCE_KEY": "kk1"}));
    // The broker answers the run, and only for the listed host.
    let reply = host
        .call(
            "source",
            "fake_connect",
            args(json!({"connect": "elsewhere.example.invalid:443"})),
            Face::Client,
            "en",
        )
        .unwrap();
    assert_eq!(reply, json!({"error": "not_allowed"}));
    // A plugin without rights gets neither; a relayed call into the source neither.
    let fake = host
        .call("fake", "fake_context", Map::new(), Face::Client, "en")
        .unwrap();
    assert_eq!(
        (&fake["broker"], &fake["secrets"]),
        (&Value::Null, &Value::Null)
    );
    let relayed = host
        .call(
            "fake",
            "fake_call",
            args(json!({"tool": "fake_context", "args": {}})),
            Face::Client,
            "en",
        )
        .unwrap();
    assert_eq!(relayed["ok"], json!(true), "{relayed}");
    assert_eq!(relayed["result"]["on_behalf_of"], json!("fake"));
    assert_eq!(
        (&relayed["result"]["broker"], &relayed["result"]["secrets"]),
        (&Value::Null, &Value::Null)
    );
    // The job runs at once, then once an hour, with face host.
    let touched = scratch.0.join("state/source/touched");
    let start = now();
    assert_eq!(host.run_jobs(start), Some(start + 3_600));
    assert_eq!(fs::read_to_string(&touched).unwrap(), "\"host\"\n");
    assert_eq!(host.run_jobs(start + 60), Some(start + 3_600));
    assert_eq!(fs::read_to_string(&touched).unwrap().lines().count(), 1);
    assert_eq!(host.run_jobs(start + 3_600), Some(start + 7_200));
    assert_eq!(fs::read_to_string(&touched).unwrap().lines().count(), 2);
    // Off, no job runs.
    host.disable("source", "en").unwrap();
    assert_eq!(host.run_jobs(start + 7_200), None);
    assert_eq!(fs::read_to_string(&touched).unwrap().lines().count(), 2);
}

// ---------------------------------------------------------------------------------------------
// The daemon over its two sockets.

struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Starts `paseka-plugins serve` on `config`, whose `plugins.listen` asks for port 0, and returns
/// it with the MCP port it bound, read from its ready line: no port is chosen before the daemon
/// binds it, so no other listener can take it in between.
fn serve_daemon(config: &Path) -> (Daemon, u16) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_paseka-plugins"))
        .arg("serve")
        .arg("--config")
        .arg(config)
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stderr = child.stderr.take().unwrap();
    let daemon = Daemon(child);
    let (tx, rx) = std::sync::mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            eprintln!("{line}");
            let port = line
                .strip_prefix("paseka-plugins: ready: mcp ")
                .and_then(|rest| rest.split_whitespace().next())
                .and_then(|addr| addr.parse::<std::net::SocketAddr>().ok())
                .map(|addr| addr.port());
            if let Some(port) = port {
                let _ = tx.send(port);
            }
        }
    });
    let port = rx
        .recv_timeout(Duration::from_secs(20))
        .expect("the daemon's ready line");
    assert_ne!(port, 0, "the ready line names the bound port");
    (daemon, port)
}

struct Http {
    status: u16,
    session: Option<String>,
    body: Value,
}

fn post(port: u16, token: &str, session: Option<&str>, body: &Value) -> Http {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let body = body.to_string();
    let mut head = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\n",
        body.len()
    );
    if let Some(id) = session {
        head.push_str("Mcp-Session-Id: ");
        head.push_str(id);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).unwrap();
    stream.write_all(body.as_bytes()).unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).unwrap();
    let text = String::from_utf8(raw).unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap();
    let session = head.split("\r\n").find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("mcp-session-id")
            .then(|| value.trim().to_owned())
    });
    Http {
        status,
        session,
        body: serde_json::from_str(body).unwrap_or(Value::Null),
    }
}

fn rpc(port: u16, token: &str, session: &str, id: u64, method: &str, params: &Value) -> Value {
    let answer = post(
        port,
        token,
        Some(session),
        &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
    );
    assert_eq!(answer.status, 200, "{}", answer.body);
    answer.body["result"].clone()
}

fn tool_names(port: u16, token: &str, session: &str) -> Vec<String> {
    rpc(port, token, session, 2, "tools/list", &json!({}))["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_owned))
        .collect()
}

fn cli(config: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_paseka-plugins"))
        .args(args)
        .arg("--config")
        .arg(config)
        .env_remove("PASEKA_CONFIG")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn the_daemon_serves_the_same_totals_over_mcp_and_the_client_socket() {
    let (scratch, settings) = install("daemon");
    let config = scratch.0.join("paseka.toml");
    fs::write(
        &config,
        format!(
            "[engine]\nday_start = \"02:00\"\nskills_dir = \"{}\"\n\n[plugins]\ndir = \"{}\"\nstate = \"{}\"\nsocket = \"{}\"\nlisten = \"127.0.0.1:0\"\nenv_file = \"{}\"\n",
            scratch.0.join("skills").display(),
            settings.dir.display(),
            settings.state.display(),
            settings.socket.display(),
            settings.env_file.display(),
        ),
    )
    .unwrap();
    let (_daemon, port) = serve_daemon(&config);
    let until = Instant::now() + Duration::from_secs(20);
    while std::os::unix::net::UnixStream::connect(&settings.socket).is_err() {
        assert!(Instant::now() < until, "the daemon did not start");
        thread::sleep(Duration::from_millis(50));
    }
    // The core's skills are written read-only before the host serves (ADR-0195 section 1).
    let core = scratch.0.join("skills/core/outbound-writing/SKILL.md");
    while !core.exists() {
        assert!(
            Instant::now() < until,
            "the core layer is written at the start"
        );
        thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        fs::metadata(&core).unwrap().permissions().mode() & 0o777,
        0o444
    );
    let token = fs::read_to_string(&settings.env_file)
        .unwrap()
        .trim()
        .strip_prefix("Authorization=Bearer ")
        .unwrap()
        .to_owned();

    let on = cli(&config, &["enable", "nutrition"]);
    assert!(on.starts_with("nutrition 0.3.5 on"), "{on}");

    let init = post(
        port,
        &token,
        None,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                           "clientInfo": {"name": "test", "version": "0"}}}),
    );
    assert_eq!(init.status, 200, "{}", init.body);
    let session = init.session.unwrap();
    let denied = post(
        port,
        "wrong",
        Some(&session),
        &json!({"jsonrpc": "2.0", "id": 9, "method": "ping"}),
    );
    assert_eq!(denied.status, 401);
    let names = tool_names(port, &token, &session);
    assert!(names.contains(&"nutrition_log".to_owned()), "{names:?}");
    assert!(!names.iter().any(|n| n.starts_with("fake_")), "{names:?}");
    // Nutrition has `[goals]`: the host's goal_nudges tool is listed, and goals_context answers
    // on the client socket.
    assert!(names.contains(&"goal_nudges".to_owned()), "{names:?}");
    let paused = rpc(
        port,
        &token,
        &session,
        2,
        "tools/call",
        &json!({"name": "goal_nudges", "arguments": {"pause_until": "today"}}),
    );
    assert_eq!(paused["isError"], json!(false), "{paused}");
    let context = client::send(
        &settings.socket,
        &client_request(ClientOp::GoalsContext, None),
    )
    .unwrap();
    assert_eq!(context.result, Some(json!({"none": "paused"})));
    let mut nudged = client_request(ClientOp::GoalsNudged, None);
    nudged.offer_id = Some("g-unknown".to_owned());
    nudged.used = Some(true);
    let answer = client::send(&settings.socket, &nudged).unwrap();
    assert_eq!(answer.refusal.unwrap().code, RefusalCode::NotFound);

    // The agent's own skill writer (ADR-0195 section 2), listed with `engine.skills_dir`: it
    // writes the agent's own layer and refuses the core's.
    assert!(names.contains(&"skill_manage".to_owned()), "{names:?}");
    let skill_text = "---\nname: tidy-notes\ndescription: When the owner asks to tidy notes.\n\
                   ---\n# Tidy notes\n\n## When to use\n- Tidy the notes.\n";
    let created = rpc(
        port,
        &token,
        &session,
        4,
        "tools/call",
        &json!({"name": "skill_manage", "arguments":
                {"action": "create", "name": "tidy-notes", "content": skill_text}}),
    );
    assert_eq!(created["isError"], json!(false), "{created}");
    assert_eq!(created["structuredContent"]["path"], json!("tidy-notes"));
    let written = scratch.0.join("skills/tidy-notes/SKILL.md");
    assert_eq!(fs::read_to_string(&written).unwrap(), skill_text);
    assert_eq!(
        fs::metadata(&written).unwrap().permissions().mode() & 0o777,
        0o644
    );
    let refused = rpc(
        port,
        &token,
        &session,
        5,
        "tools/call",
        &json!({"name": "skill_manage", "arguments":
                {"action": "edit", "name": "outbound-writing", "content": skill_text}}),
    );
    assert_eq!(refused["isError"], json!(true), "{refused}");
    assert_eq!(
        refused["structuredContent"]["error"],
        json!(
            "Skill 'outbound-writing' belongs to the core layer, which is read-only; create \
             your own skill instead."
        )
    );
    assert_eq!(
        fs::metadata(&core).unwrap().permissions().mode() & 0o777,
        0o444
    );

    let called = rpc(
        port,
        &token,
        &session,
        3,
        "tools/call",
        &json!({"name": "nutrition_log", "arguments": Value::Object(meal())}),
    );
    assert_eq!(called["isError"], json!(false), "{called}");
    let mcp_day = called["structuredContent"]["day"].clone();
    assert_eq!(energy(&mcp_day), json!(658.5));

    let mut day = client_request(ClientOp::Call, Some("nutrition"));
    day.tool = Some("nutrition_day".to_owned());
    let answer = client::send(&settings.socket, &day).unwrap();
    assert!(answer.ok, "{:?}", answer.refusal);
    let socket_day = answer.result.unwrap();
    assert_eq!(energy(&socket_day), energy(&mcp_day));
    assert_eq!(socket_day["stats"], mcp_day["stats"]);

    let mut view = client_request(ClientOp::View, Some("nutrition"));
    view.view = Some(ViewKind::Web);
    let answer = client::send(&settings.socket, &view).unwrap();
    assert!(
        answer.result.unwrap()["components"]
            .as_array()
            .is_some_and(|c| !c.is_empty())
    );
    let mut set = client_request(ClientOp::SettingsSet, Some("nutrition"));
    set.key = Some("protein_g_min".to_owned());
    set.value = Some("100".to_owned());
    let answer = client::send(&settings.socket, &set).unwrap();
    assert_eq!(answer.result.unwrap()["value"], json!("100"));
    let answer = client::send(&settings.socket, &client_request(ClientOp::Waiting, None)).unwrap();
    assert_eq!(answer.result, Some(json!([])));
    let answer = client::send(&settings.socket, &day).unwrap();
    assert_eq!(
        answer.result.unwrap()["stats"]["protein_g"]["target"]["min"],
        json!(100.0)
    );

    let off = cli(&config, &["disable", "nutrition"]);
    assert!(off.starts_with("nutrition 0.3.5 off"), "{off}");
    assert!(!tool_names(port, &token, &session).contains(&"nutrition_log".to_owned()));
    let answer = client::send(&settings.socket, &day).unwrap();
    assert!(!answer.ok);
    assert_eq!(answer.refusal.unwrap().code, RefusalCode::Off);

    cli(&config, &["enable", "nutrition"]);
    let answer = client::send(&settings.socket, &day).unwrap();
    assert_eq!(energy(&answer.result.unwrap()), json!(658.5));
    let listed = cli(&config, &["list"]);
    assert!(
        listed.lines().any(|l| l.starts_with("nutrition 0.3.5 on")),
        "{listed}"
    );
    assert!(
        listed.lines().any(|l| l.starts_with("fake 0.1.0 off")),
        "{listed}"
    );
}

/// A stand-in for the hive's CLI: it appends its arguments to `$HIVE_CONFIG.log`, answers
/// `create --json` with a new card id and `stop` with one line.
const FAKE_HIVE: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$HIVE_CONFIG.log"
case "$1" in
create) n=$(wc -l < "$HIVE_CONFIG.log"); printf '{"id": "h_%08d", "created": true}\n' "$n" ;;
stop) echo "$2 stopped" ;;
esac
"#;

/// The fake hive's log once a line containing every one of `needles` is in it.
fn hive_line(log: &Path, needles: &[&str]) -> String {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let text = fs::read_to_string(log).unwrap_or_default();
        if let Some(line) = text
            .lines()
            .find(|line| needles.iter().all(|n| line.contains(n)))
        {
            return line.to_owned();
        }
        assert!(
            Instant::now() < until,
            "no hive call with {needles:?} in:\n{text}"
        );
        thread::sleep(Duration::from_millis(50));
    }
}

fn hive_calls(log: &Path) -> usize {
    fs::read_to_string(log).unwrap_or_default().lines().count()
}

#[test]
fn the_schedules_become_hive_series_and_the_agent_sets_the_targets() {
    let (scratch, settings) = install("series");
    let hive = scratch.0.join("hive.sh");
    fs::write(&hive, FAKE_HIVE).unwrap();
    let hive_config = scratch.0.join("hive.toml");
    let log = scratch.0.join("hive.toml.log");
    let config = scratch.0.join("paseka.toml");
    fs::write(
        &config,
        format!(
            "[engine]\nday_start = \"02:00\"\nskills_dir = \"{}\"\n\n[plugins]\ndir = \"{}\"\nstate = \"{}\"\nsocket = \"{}\"\nlisten = \"127.0.0.1:0\"\nenv_file = \"{}\"\n\n[hive_mcp]\nhive_command = \"/bin/sh {}\"\nhive_config = \"{}\"\n",
            scratch.0.join("skills").display(),
            settings.dir.display(),
            settings.state.display(),
            settings.socket.display(),
            settings.env_file.display(),
            hive.display(),
            hive_config.display(),
        ),
    )
    .unwrap();
    let (_daemon, port) = serve_daemon(&config);
    let until = Instant::now() + Duration::from_secs(20);
    while std::os::unix::net::UnixStream::connect(&settings.socket).is_err() {
        assert!(Instant::now() < until, "the daemon did not start");
        thread::sleep(Duration::from_millis(50));
    }
    let token = fs::read_to_string(&settings.env_file)
        .unwrap()
        .trim()
        .strip_prefix("Authorization=Bearer ")
        .unwrap()
        .to_owned();

    // On, with both times empty (the defaults): no series.
    cli(&config, &["enable", "nutrition"]);
    thread::sleep(Duration::from_millis(500));
    assert_eq!(hive_calls(&log), 0, "{:?}", fs::read_to_string(&log));

    // The owner sets the ask time on the web: one daily reminder series at that time.
    let mut set = client_request(ClientOp::SettingsSet, Some("nutrition"));
    set.key = Some("ask_time".to_owned());
    set.value = Some("13:00".to_owned());
    assert!(client::send(&settings.socket, &set).unwrap().ok);
    let ask = hive_line(&log, &["create", "--cron=0 13 * * *"]);
    for want in [
        "--kind=series_run",
        "--source=plugin:nutrition",
        "--reminder=What did you eat since the last meal you told me about?",
    ] {
        assert!(ask.contains(want), "{want} not in {ask}");
    }

    // The agent sets the targets the owner named in the chat. The evening summary is the core's
    // (ADR-0139), not a schedule of the plugin: nutrition has no `summary_time` to set.
    let init = post(
        port,
        &token,
        None,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                           "clientInfo": {"name": "test", "version": "0"}}}),
    );
    let session = init.session.unwrap();
    assert!(tool_names(port, &token, &session).contains(&"plugin_settings".to_owned()));
    let set = rpc(
        port,
        &token,
        &session,
        3,
        "tools/call",
        &json!({"name": "plugin_settings", "arguments": {"plugin": "nutrition", "set": {
            "energy_kcal_range": "2000-2200", "protein_g_min": 140}}}),
    );
    assert_eq!(set["isError"], json!(false), "{set}");
    let summary = rpc(
        port,
        &token,
        &session,
        6,
        "tools/call",
        &json!({"name": "plugin_settings", "arguments": {"plugin": "nutrition", "set": {
            "summary_time": "21:30"}}}),
    );
    assert_eq!(summary["isError"], json!(true), "{summary}");
    // A wrong value is refused and stores nothing, not even the valid one beside it.
    let wrong = rpc(
        port,
        &token,
        &session,
        4,
        "tools/call",
        &json!({"name": "plugin_settings", "arguments": {"plugin": "nutrition", "set": {
            "fibre_g_min": 30, "protein_g_min": "a lot"}}}),
    );
    assert_eq!(wrong["isError"], json!(true), "{wrong}");
    // The web reads the same targets through the client socket.
    let mut day = client_request(ClientOp::Call, Some("nutrition"));
    day.tool = Some("nutrition_day".to_owned());
    let stats = client::send(&settings.socket, &day)
        .unwrap()
        .result
        .unwrap()["stats"]
        .clone();
    assert_eq!(
        stats["energy_kcal"]["target"]["min"],
        json!(2000.0),
        "{stats}"
    );
    assert_eq!(
        stats["energy_kcal"]["target"]["max"],
        json!(2200.0),
        "{stats}"
    );
    assert_eq!(stats["protein_g"]["target"]["min"], json!(140.0), "{stats}");
    // The refused fibre target was not stored, and no target has a default.
    assert_eq!(stats["fibre_g"]["target"], Value::Null, "{stats}");

    // A changed time stops the old series and makes a new one.
    let card = format!("h_{:08}", 1);
    rpc(
        port,
        &token,
        &session,
        5,
        "tools/call",
        &json!({"name": "plugin_settings", "arguments": {"plugin": "nutrition", "set": {"ask_time": "07:15"}}}),
    );
    hive_line(&log, &["stop", card.as_str()]);
    hive_line(&log, &["create", "--cron=15 7 * * *"]);

    // Off stops every series of the plugin; nothing new is made while it is off.
    cli(&config, &["disable", "nutrition"]);
    let calls = {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let text = fs::read_to_string(&log).unwrap_or_default();
            if text.lines().filter(|l| l.starts_with("stop")).count() == 2 {
                break text.lines().count();
            }
            assert!(Instant::now() < until, "not every series stopped:\n{text}");
            thread::sleep(Duration::from_millis(50));
        }
    };
    thread::sleep(Duration::from_millis(500));
    assert_eq!(hive_calls(&log), calls);
}

/// The first install from scratch (2026-12-06): right after nutrition was turned on, with an
/// empty day, a goal nudge named "fibre 0 of 25 g", a target the owner never set. A fresh plugin
/// has no goal until the owner sets one, and the day it is turned on gives no nudge
/// (ADR-0143, amendment of 2026-12-06).
#[test]
fn a_fresh_plugin_has_no_goal_and_its_first_day_no_nudge() {
    let (_scratch, mut settings) = install("goals-fresh");
    settings.day_start = day_start_before(now(), 360);
    let host = Host::open(settings).unwrap();
    host.enable("nutrition", "en").unwrap();
    // Late in the waking day, when an empty day is behind pace on any minimum.
    waking_at(&host, now(), 600, 900);
    let today = host.day_of(now());
    let day = host
        .call("nutrition", "nutrition_day", Map::new(), Face::Client, "en")
        .unwrap();
    for (key, stat) in day["stats"].as_object().unwrap() {
        assert_eq!(stat["target"], Value::Null, "{key}");
    }
    let goals = host
        .call(
            "nutrition",
            "nutrition_goals",
            Map::new(),
            Face::Client,
            "en",
        )
        .unwrap();
    assert_eq!(goals["items"], json!([]), "{goals}");
    let stored = host.goal_states(&today);
    assert_eq!(stored.len(), 1, "{stored:?}");
    assert_eq!(stored[0].1.items, []);
    assert_eq!(
        host.goals_context(now(), "en").none,
        Some(GoalsNone::NoGaps)
    );
    // A target set on the day the plugin was turned on is a goal, but that day gives no offer:
    // what was eaten before the plugin was on was never logged.
    host.set_setting("nutrition", "protein_g_min", "120", None, "en")
        .unwrap();
    assert_eq!(host.goal_states(&today)[0].1.items.len(), 1);
    assert_eq!(host.nudgeable_states(&today), []);
    assert_eq!(
        host.goals_context(now(), "en").none,
        Some(GoalsNone::NoGaps)
    );
    // From the next day on it is nudged about.
    turned_on_before_today(&host, "nutrition");
    let offer = host.goals_context(now(), "en").offer.expect("an offer");
    let labels: Vec<&str> = offer
        .items
        .iter()
        .filter_map(GoalOfferEntry::gap)
        .map(|i| i.label.as_str())
        .collect();
    assert_eq!(labels, ["protein"]);
    // Enabling a plugin that is on (an upgrade, a rerun of bootstrap) keeps its first day; off
    // and on again, today is its first day again.
    host.enable("nutrition", "en").unwrap();
    assert_eq!(host.nudgeable_states(&today).len(), 1);
    host.disable("nutrition", "en").unwrap();
    host.enable("nutrition", "en").unwrap();
    assert_eq!(host.nudgeable_states(&today), []);
}

#[test]
fn nutrition_goals_follow_the_writes_with_the_numbers_of_nutrition_day() {
    let (_scratch, settings) = install("goals-state");
    let host = Host::open(settings).unwrap();
    let today = host.day_of(now());
    assert_eq!(host.goal_states(&today), []);
    // Enable fetches the state: a fresh plugin has no goal.
    host.enable("nutrition", "en").unwrap();
    let states = host.goal_states(&today);
    assert_eq!(states.len(), 1, "{states:?}");
    assert_eq!(states[0].0, "nutrition");
    assert_eq!(states[0].1.items, []);
    // A setting change refreshes it.
    host.set_setting("nutrition", "protein_g_min", "120", None, "en")
        .unwrap();
    let protein = |host: &Host| {
        host.goal_states(&today)[0]
            .1
            .items
            .iter()
            .find(|i| i.id == "protein_g")
            .cloned()
            .unwrap()
    };
    assert_eq!(protein(&host).remaining, Some(120.0));
    // A write refreshes it, with the same numbers as nutrition_day, rounded for display.
    host.call("nutrition", "nutrition_log", meal(), Face::Agent, "en")
        .unwrap();
    let day = host
        .call("nutrition", "nutrition_day", Map::new(), Face::Client, "en")
        .unwrap();
    let goals = host
        .call(
            "nutrition",
            "nutrition_goals",
            Map::new(),
            Face::Client,
            "en",
        )
        .unwrap();
    let stored = serde_json::to_value(&host.goal_states(&today)[0].1).unwrap();
    assert_eq!(stored, goals);
    for item in goals["items"].as_array().unwrap() {
        let key = item["id"].as_str().unwrap();
        let stat = &day["stats"][key];
        assert_eq!(item["state"], stat["state"], "{key}");
        let decimals = if key.ends_with("_share") { 10.0 } else { 1.0 };
        let shown = (stat["value"].as_f64().unwrap() * decimals).round() / decimals;
        assert_eq!(item["value"].as_f64(), Some(shown), "{key}");
        assert_eq!(item["min"], stat["target"]["min"], "{key}");
    }
    let p = protein(&host);
    let eaten = day["stats"]["protein_g"]["value"].as_f64().unwrap();
    assert!(p.value > 0.0 && p.value < 120.0, "{p:?}");
    assert_eq!(p.remaining, Some((120.0 - eaten).round()));
    // Off: the row is dropped, and the agent's tool goes with the last plugin with goals.
    assert!(host.has_goals());
    host.disable("nutrition", "en").unwrap();
    assert_eq!(host.goal_states(&today), []);
    assert!(!host.has_goals());
}

#[test]
fn goals_with_a_write_tool_are_refused() {
    let (scratch, _settings) = install("goals-write");
    let dir = scratch.0.join("plugins/bad");
    fs::create_dir_all(dir.join("schema")).unwrap();
    fs::write(
        dir.join("schema/tools.json"),
        r#"{"any": {"type": "object"}}"#,
    )
    .unwrap();
    let toml = FAKE_TOML
        .replace("name = \"fake\"", "name = \"bad\"")
        .replace(
            "kind = \"read\"\nfaces = [\"client\"]",
            "kind = \"write\"\nfaces = [\"client\"]",
        )
        + "\n[goals]\ntool = \"fake_context\"\n";
    fs::write(dir.join("plugin.toml"), toml).unwrap();
    let error = Package::load(&dir).unwrap_err();
    assert!(
        error.contains("[goals] tool fake_context is not a read tool"),
        "{error}"
    );
}

#[test]
fn a_package_named_core_is_refused_as_the_data_layers_name() {
    let scratch = Scratch::new("core-name");
    let dir = scratch.0.join("core");
    fs::create_dir_all(&dir).unwrap();
    let toml = FAKE_TOML.replace("name = \"fake\"", "name = \"core\"");
    fs::write(dir.join("plugin.toml"), toml).unwrap();
    for error in [
        Package::load(&dir).unwrap_err(),
        Package::check(&dir).unwrap_err(),
    ] {
        assert!(error.contains("name \"core\" is reserved"), "{error}");
    }
}

/// The package `net` in `scratch` asking for the `rights.network` items `network`, loaded.
fn load_with_network(scratch: &Scratch, network: &str) -> Result<Package, String> {
    let dir = scratch.0.join("net");
    fs::create_dir_all(&dir).unwrap();
    let toml = FAKE_TOML.replace("name = \"fake\"", "name = \"net\"")
        + &format!("\n[rights]\nnetwork = [{network}]\n");
    fs::write(dir.join("plugin.toml"), toml).unwrap();
    Package::load(&dir)
}

#[test]
fn rights_network_takes_host_port_and_subdomain_masks_and_refuses_the_rest() {
    let scratch = Scratch::new("rights-network");
    let loaded = load_with_network(
        &scratch,
        r#""notes.example.test:443", "*.example.com:443", "*.a.example.org:8443""#,
    )
    .unwrap();
    assert_eq!(
        loaded.network(),
        [
            "notes.example.test:443",
            "*.example.com:443",
            "*.a.example.org:8443"
        ]
    );
    let grammar = "is not host:port, *.domain:port with a domain of at least two labels, \
                   or *:443 for an own plugin";
    for entry in [
        "*.com:443",
        "*:80",
        "host",
        "host:0",
        "host:70000",
        "a b:443",
        "*.*.x.y:443",
    ] {
        let error = load_with_network(&scratch, &format!("{entry:?}")).unwrap_err();
        assert!(
            error.contains(&format!("entry {entry:?} {grammar}")),
            "{error}"
        );
        assert_eq!(error.lines().count(), 1, "{error}");
    }
    let error = load_with_network(&scratch, r#""*:443""#).unwrap_err();
    assert!(
        error.ends_with(r#"rights.network entry "*:443" is allowed only for an own plugin"#),
        "{error}"
    );
}

#[test]
fn every_first_party_package_loads() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
    let mut names = Vec::new();
    for entry in fs::read_dir(&root).unwrap() {
        let dir = entry.unwrap().path();
        names.push(Package::load(&dir).unwrap().manifest.name);
    }
    names.sort();
    assert_eq!(names, ["activity", "finances", "garmin", "nutrition"]);
}

#[test]
fn core_settings_of_the_goal_nudges_are_checked_and_labelled() {
    let (_scratch, settings) = install("goals-settings");
    let host = Host::open(settings).unwrap();
    let entry = |key: &str, lang: &str| {
        host.core_settings(lang)
            .into_iter()
            .find(|s| s.key == key)
            .unwrap()
    };
    for (key, value) in [
        ("quiet_start", "01:00"),
        ("quiet_end", "08:00"),
        ("goal_nudges", "true"),
        ("goal_nudges_intensity", "normally"),
        ("goal_nudges_max_per_day", ""),
        ("goal_nudges_min_gap_hours", ""),
        ("goal_nudges_exclude", ""),
        ("goal_nudges_lone_message", "false"),
    ] {
        assert_eq!(entry(key, "ru").value, value, "{key}");
        assert!(!entry(key, "ru").label.is_empty(), "{key}");
    }
    assert_eq!(
        entry("goal_nudges", "ru").label,
        "Подмешивать в ответы, чего не хватает до целей"
    );
    assert_eq!(
        entry("goal_nudges_intensity", "ru").option_labels,
        Some(vec![
            "Редко".to_owned(),
            "Обычно".to_owned(),
            "Часто".to_owned()
        ])
    );
    let exclude = entry("goal_nudges_exclude", "ru");
    assert_eq!(exclude.options, Some(vec!["nutrition".to_owned()]));
    assert_eq!(
        exclude.option_labels,
        Some(vec!["Питание и КБЖУ".to_owned()])
    );
    let invalid =
        |key: &str, value: &str| host.set_core_setting(key, value, "en").unwrap_err().code;
    assert_eq!(
        invalid("goal_nudges_max_per_day", "7"),
        RefusalCode::Invalid
    );
    assert_eq!(
        invalid("goal_nudges_min_gap_hours", "0"),
        RefusalCode::Invalid
    );
    assert_eq!(invalid("goal_nudges_exclude", "fake"), RefusalCode::Invalid);
    assert_eq!(invalid("quiet_start", "08:00"), RefusalCode::Invalid);
    assert_eq!(invalid("quiet_end", "8:00"), RefusalCode::Invalid);
    assert_eq!(invalid("goal_nudges_other", "1"), RefusalCode::NotFound);
    let set = |key: &str, value: &str| host.set_core_setting(key, value, "en").unwrap().value;
    assert_eq!(set("goal_nudges_max_per_day", "6"), "6");
    assert_eq!(
        set("goal_nudges_exclude", " nutrition , nutrition"),
        "nutrition"
    );
    // An empty text restores the default.
    assert_eq!(set("goal_nudges_max_per_day", ""), "");
    assert_eq!(set("goal_nudges_max_per_day", "6"), "6");
    assert_eq!(set("quiet_start", "00:30"), "00:30");
    let n = host.nudging();
    assert_eq!((n.max_per_day, n.min_gap_hours, n.quiet_start), (6, 4, 30));
    assert_eq!(n.exclude, ["nutrition"]);
}

#[test]
fn goals_context_offers_counts_a_used_nudge_and_pauses_after_a_skip() {
    let (_scratch, mut settings) = install("goals-gate");
    // The scenario runs about 2.7 h of host time from the real now. The logical day starts 6 h
    // before now, so its next boundary is 18 h away and the day never turns inside it; with
    // the fixed 02:00 the test failed from 23:17 to 02:00 UTC (a boundary 60 minutes after now
    // reproduces it: no offer "after M").
    settings.day_start = day_start_before(now(), 360);
    let host = Host::open(settings).unwrap();
    host.enable("nutrition", "en").unwrap();
    turned_on_before_today(&host, "nutrition");
    host.set_setting("nutrition", "protein_g_min", "120", None, "en")
        .unwrap();
    host.call("nutrition", "nutrition_log", meal(), Face::Agent, "en")
        .unwrap();
    // Now is 10 h into a 15 h waking window: f = 0.67, so the protein eaten is behind.
    waking_at(&host, now(), 600, 900);
    let goals = host
        .call(
            "nutrition",
            "nutrition_goals",
            Map::new(),
            Face::Client,
            "en",
        )
        .unwrap();
    let t = now();
    let first = host.goals_context(t, "ru");
    let offer = first.offer.expect("an offer");
    let protein = offer
        .items
        .iter()
        .filter_map(GoalOfferEntry::gap)
        .find(|i| i.label == "protein")
        .unwrap();
    let mine = goals["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == json!("protein_g"))
        .unwrap();
    assert_eq!(Some(protein.value), mine["value"].as_f64());
    assert_eq!(Some(protein.remaining), mine["remaining"].as_f64());
    assert_eq!(protein.plugin, "nutrition");
    // One offer out: no second until it is reported.
    assert_eq!(
        host.goals_context(t + 5, "ru").none,
        Some(GoalsNone::Pending)
    );
    let used = host.goals_nudged(&offer.id, true, t + 10).unwrap();
    assert_eq!(used.outcome, GoalsNudgedOutcome::Used);
    // A second report changes nothing; an unknown id is refused.
    assert_eq!(
        host.goals_nudged(&offer.id, false, t + 11).unwrap().outcome,
        GoalsNudgedOutcome::Used
    );
    assert_eq!(
        host.goals_nudged("g-0-none", true, t).unwrap_err().code,
        RefusalCode::NotFound
    );
    // Used: none closer than M hours.
    assert_eq!(
        host.goals_context(t + 60, "ru").none,
        Some(GoalsNone::MinGap)
    );
    host.set_core_setting("goal_nudges_min_gap_hours", "1", "en")
        .unwrap();
    let second = host
        .goals_context(t + 3_600 + 10, "ru")
        .offer
        .expect("after M");
    // Skipped: the 30-minute pause; and N = 2 now holds after a second used one.
    host.goals_nudged(&second.id, false, t + 3_600 + 20)
        .unwrap();
    assert_eq!(
        host.goals_context(t + 3_600 + 60, "ru").none,
        Some(GoalsNone::SkipPause)
    );
    let third = host
        .goals_context(t + 3_600 + 20 + 1_800, "ru")
        .offer
        .expect("after the pause");
    // Unreported for 10 minutes: counts as skipped, so the pause follows.
    assert_eq!(
        host.goals_context(t + 3_600 + 20 + 1_800 + 600, "ru").none,
        Some(GoalsNone::SkipPause)
    );
    // A late report still counts: the owner saw the line. Two used today is N.
    let late = t + 3_600 + 20 + 1_800 + 601;
    host.goals_nudged(&third.id, true, late).unwrap();
    assert_eq!(
        host.goals_context(late + 3_600 + 1, "ru").none,
        Some(GoalsNone::MaxPerDay)
    );
}

#[test]
fn goals_context_is_silent_when_paused_excluded_off_or_quiet() {
    let (_scratch, settings) = install("goals-quiet");
    let host = Host::open(settings).unwrap();
    host.enable("nutrition", "en").unwrap();
    turned_on_before_today(&host, "nutrition");
    // A goal behind pace, so each reason below is what holds the offer back.
    host.set_setting("nutrition", "protein_g_min", "120", None, "en")
        .unwrap();
    waking_at(&host, now(), 600, 900);
    let t = now();
    let none = |host: &Host| host.goals_context(t, "en").none;
    // The paused day.
    let paused = host
        .agent_goal_nudges(&args(json!({"pause_until": "today"})), "en")
        .unwrap();
    assert_eq!(paused["pause_until"], json!(host.day_of(t)));
    assert_eq!(none(&host), Some(GoalsNone::Paused));
    host.agent_goal_nudges(&args(json!({"pause_until": ""})), "en")
        .unwrap();
    // The agent's tool sets a key of the goal nudges and refuses the others.
    let set = host
        .agent_goal_nudges(
            &args(json!({"set": {"goal_nudges_intensity": "rarely"}})),
            "en",
        )
        .unwrap();
    assert_eq!(set["changed"], json!(["goal_nudges_intensity"]));
    assert_eq!(host.nudging().max_per_day, 1);
    host.set_core_setting("goal_nudges_intensity", "", "en")
        .unwrap();
    assert_eq!(
        host.agent_goal_nudges(&args(json!({"set": {"summary_time": "21:00"}})), "en")
            .unwrap_err()
            .code,
        RefusalCode::NotFound
    );
    assert_eq!(
        host.agent_goal_nudges(
            &args(json!({"set": {"goal_nudges_intensity": "rude"}, "pause_until": "today"})),
            "en"
        )
        .unwrap_err()
        .code,
        RefusalCode::Invalid
    );
    // Nothing was stored from the refused call.
    let read = host.agent_goal_nudges(&Map::new(), "en").unwrap();
    assert_eq!(read["pause_until"], Value::Null);
    assert_eq!(read["changed"], json!([]));
    // Excluded.
    host.set_core_setting("goal_nudges_exclude", "nutrition", "en")
        .unwrap();
    assert_eq!(none(&host), Some(GoalsNone::NoGaps));
    host.set_core_setting("goal_nudges_exclude", "", "en")
        .unwrap();
    // Off.
    host.set_core_setting("goal_nudges", "false", "en").unwrap();
    assert_eq!(none(&host), Some(GoalsNone::Off));
    host.set_core_setting("goal_nudges", "true", "en").unwrap();
    // The quiet window and the last call.
    waking_at(&host, now(), 900 + 30, 900);
    assert_eq!(none(&host), Some(GoalsNone::Quiet));
    waking_at(&host, now(), 900 - 60, 900);
    assert_eq!(none(&host), Some(GoalsNone::LastCall));
}

/// ADR-0143 section 8: with `goal_nudges_lone_message` on, one `goal_nudge` event three hours
/// before the quiet window when the owner was silent since it ended and a gap is left; never
/// twice a day, never after an owner turn of the day, and counted as a used nudge.
#[test]
fn the_lone_goal_nudge_is_one_inbox_event_when_the_owner_was_silent() {
    let (scratch, mut settings) = install("lone");
    let (inbox_root, inbox_socket) = serve_inbox(&scratch.0);
    settings.inbox = Some((inbox_root.clone(), inbox_socket));
    let host = Host::open(settings).unwrap();
    host.enable("nutrition", "en").unwrap();
    turned_on_before_today(&host, "nutrition");
    host.set_setting("nutrition", "fibre_g_min", "25", None, "en")
        .unwrap();
    // The check is three hours before the quiet window: 22:00 by default.
    let t = now();
    assert_eq!(host.moment(host.lone_at(t)).minute, 22 * 60);
    // Now is 10 h into a 13 h waking window, so the quiet window starts in 3 h and the check
    // is this minute; the empty day's fibre (0 of the owner's 25 g) is behind.
    waking_at(&host, now(), 600, 780);
    let at = host.lone_at(t);
    assert_eq!(at, t - t.rem_euclid(60));
    let day = host.day_of(t);
    let id = format!("core:goals:{day}");
    // Off by default: nothing, and no wake-up for it.
    assert_eq!(host.core_value("goal_nudges_lone_message"), "false");
    assert_eq!(host.lone_message(at), None);
    assert_eq!(inbox_event(&inbox_root, &id).1, 0);
    host.set_core_setting("goal_nudges_lone_message", "true", "en")
        .unwrap();
    // The owner's last turn was before the quiet window ended (it opened no offer there).
    assert_eq!(
        host.goals_context(t - 700 * 60, "en").none,
        Some(GoalsNone::Quiet)
    );
    assert_eq!(host.lone_message(at - 60), Some(at));
    assert_eq!(inbox_event(&inbox_root, &id).1, 0);
    // At its time: one event of kind `goal_nudge` with the stored gaps.
    let next = host.lone_message(at).unwrap();
    assert!(next > at + 86_000, "{next} {at}");
    let (packet, n) = inbox_event(&inbox_root, &id);
    assert_eq!(n, 1);
    let packet = packet.unwrap();
    assert_eq!(packet["kind"], json!("goal_nudge"));
    let payload: Value = serde_json::from_str(packet["payload"].as_str().unwrap()).unwrap();
    assert_eq!(payload["source"], json!("core"));
    assert_eq!(payload["day"], json!(day));
    assert_eq!(payload["lang"], json!("en"));
    let fibre = payload["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["label"] == json!("fibre"))
        .unwrap_or_else(|| panic!("{payload}"));
    assert_eq!(fibre["plugin"], json!("nutrition"));
    assert_eq!(
        (fibre["value"].as_f64(), fibre["remaining"].as_f64()),
        (Some(0.0), Some(25.0))
    );
    // It counts as a used nudge: a reply before the last call gets no offer within M hours.
    assert_eq!(
        host.goals_context(at + 120, "en").none,
        Some(GoalsNone::MinGap)
    );
    // Once a day: later the same day, and after a restart, nothing more is sent.
    assert_eq!(host.lone_message(at + 180), Some(next));
    let settings = host.settings().clone();
    drop(host);
    let host = Host::open(settings).unwrap();
    host.lone_message(at + 240);
    assert_eq!(inbox_event(&inbox_root, &id).1, 1);

    // The same day again with its record cleared: the owner wrote today, so no message.
    let settings = host.settings().clone();
    drop(host);
    let registry = rusqlite::Connection::open(settings.state.join("host.sqlite")).unwrap();
    registry
        .execute(
            "DELETE FROM core_state WHERE key = 'goal_nudges.last_lone_day'",
            [],
        )
        .unwrap();
    registry.execute("DELETE FROM goal_offer", []).unwrap();
    let host = Host::open(settings).unwrap();
    host.goals_context(at - 3_600, "en");
    host.lone_message(at + 300);
    assert_eq!(inbox_event(&inbox_root, &id).1, 1);
    let audit: Vec<String> = host
        .audit_lines("core")
        .into_iter()
        .map(|(_, l)| l)
        .collect();
    assert!(
        audit.contains(&format!("goal nudge of {day} published as {id}")),
        "{audit:?}"
    );
    assert!(
        audit.contains(&format!("goal nudge of {day}: none (spoke)")),
        "{audit:?}"
    );
}

/// The finances package of this repository with its real program (ADR-0144, evals
/// `plugin.finances.toggle` and `.rights`): enable seeds the categories in the owner's language
/// and copies the skill, a record from the agent's face reads the same on the client's, a record
/// without its currency is a question on Home, off answers `off` and keeps the store byte for
/// byte, on again shows the record.
#[test]
fn the_finances_package_is_a_plugin_of_the_host() {
    let (scratch, settings) = install("finances");
    copy_tree(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/finances"),
        &settings.dir.join("finances"),
    );
    assert!(
        settings.bin_dir.join("paseka-plugin-finances").is_file(),
        "no paseka-plugin-finances in {}; build the workspace (cargo test --workspace)",
        settings.bin_dir.display()
    );
    let host = Host::open(settings).unwrap();
    let entry = host.enable("finances", "ru").unwrap();
    assert!(entry.enabled);
    assert_eq!(entry.title, "Финансы");
    assert!(
        scratch
            .0
            .join("skills/plugin-finances/finances-logging/SKILL.md")
            .is_file()
    );
    let logged = host
        .call(
            "finances",
            "finances_log",
            args(
                json!({"words": "такси 12 евро", "amount": "12", "currency": "EUR",
                        "category": "такси"}),
            ),
            Face::Agent,
            "ru",
        )
        .unwrap();
    assert_eq!(logged["logged"]["category"], json!("транспорт"));
    let month = host
        .call("finances", "finances_month", Map::new(), Face::Client, "ru")
        .unwrap();
    assert_eq!(month["expenses"]["value"], json!(12));
    assert_eq!(month["expenses"]["unit"], json!("EUR"));
    assert_eq!(month["records"].as_array().map(Vec::len), Some(1));

    let asked = host
        .call(
            "finances",
            "finances_log",
            args(json!({"words": "обед 9", "amount": "9", "category": "еда вне дома"})),
            Face::Agent,
            "ru",
        )
        .unwrap();
    assert_eq!(asked["logged"], Value::Null);
    let waiting: Vec<_> = host
        .waiting("ru")
        .into_iter()
        .filter(|w| w.plugin == "finances")
        .collect();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].options[0], "9 EUR");
    let view = host.view("finances", ViewKind::Web).unwrap();
    assert!(
        view.components
            .iter()
            .any(|c| c.tool.as_deref() == Some("finances_period"))
    );

    // ADR-0150: no salary plan, no series; the day of the month and the time make a monthly one
    // on that day and the two after it; a day out of 1 to 28 makes none.
    let monthly = |host: &Host| -> Vec<String> {
        host.wanted_series()
            .into_iter()
            .filter(|w| w.plugin == "finances" && w.schedule == "salary")
            .map(|w| w.cron)
            .collect()
    };
    assert_eq!(monthly(&host), Vec::<String>::new());
    host.set_setting("finances", "salary_day", "27", None, "ru")
        .unwrap();
    assert_eq!(monthly(&host), ["0 10 27,28,29 * *"]);
    let wanted = host.wanted_series();
    let w = wanted.iter().find(|w| w.schedule == "salary").unwrap();
    assert_eq!(w.tool.as_deref(), Some("finances_salary"));
    assert!(w.text.starts_with("Has your salary come in?"), "{}", w.text);
    host.set_setting("finances", "salary_time", "09:30", None, "ru")
        .unwrap();
    assert_eq!(monthly(&host), ["30 9 27,28,29 * *"]);
    host.set_setting("finances", "salary_day", "30", None, "ru")
        .unwrap();
    assert_eq!(monthly(&host), Vec::<String>::new());
    host.set_setting("finances", "salary_day", "", None, "ru")
        .unwrap();
    assert_eq!(monthly(&host), Vec::<String>::new());

    let store = host.store_dir("finances");
    let bytes = fs::read(store.join("store.sqlite")).unwrap();
    host.disable("finances", "en").unwrap();
    assert!(!scratch.0.join("skills/plugin-finances").exists());
    let off = host
        .call("finances", "finances_month", Map::new(), Face::Agent, "en")
        .unwrap_err();
    assert_eq!(off.code, RefusalCode::Off);
    assert_eq!(fs::read(store.join("store.sqlite")).unwrap(), bytes);
    host.enable("finances", "en").unwrap();
    let month = host
        .call("finances", "finances_month", Map::new(), Face::Agent, "en")
        .unwrap();
    assert_eq!(month["records"].as_array().map(Vec::len), Some(1));
}

/// The activity package of this repository with its real program (ADR-0147, evals
/// `plugin.activity.toggle` and `.rights`): enable copies the skill and seeds no kind, its views
/// are the tab and the settings form, a kind the owner has not got is a question on Home and its
/// yes logs the entry, an entry from the agent's face reads the same on the client's, off answers
/// `off` and keeps the store byte for byte, on again shows the entry.
#[test]
fn the_activity_package_is_a_plugin_of_the_host() {
    let (scratch, settings) = install("activity");
    copy_tree(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/activity"),
        &settings.dir.join("activity"),
    );
    assert!(
        settings.bin_dir.join("paseka-plugin-activity").is_file(),
        "no paseka-plugin-activity in {}; build the workspace (cargo test --workspace)",
        settings.bin_dir.display()
    );
    let host = Host::open(settings).unwrap();
    let entry = host.enable("activity", "ru").unwrap();
    assert!(entry.enabled);
    assert_eq!(entry.title, "Спорт и движение");
    assert_eq!(entry.tabs, [ViewKind::Web, ViewKind::Settings]);
    assert!(
        scratch
            .0
            .join("skills/plugin-activity/activity-logging/SKILL.md")
            .is_file()
    );
    let kinds = host
        .call("activity", "activity_kinds", Map::new(), Face::Client, "ru")
        .unwrap();
    // No kind is seeded: only the built-in "Steps" is offered to turn on (ADR-0152).
    assert_eq!(kinds["items"][0]["id"], Value::Null);
    assert_eq!(kinds["items"][0]["builtin"], json!("steps"));
    assert_eq!(kinds["items"].as_array().map(Vec::len), Some(1));

    let asked = host
        .call(
            "activity",
            "activity_log",
            args(json!({"words": "сделал 30 отжиманий", "kind": "отжимания", "amount": 30})),
            Face::Agent,
            "ru",
        )
        .unwrap();
    assert_eq!(asked["logged"], Value::Null);
    let waiting: Vec<_> = host
        .waiting("ru")
        .into_iter()
        .filter(|w| w.plugin == "activity")
        .collect();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].options[0], "Создать и записать");
    let answered = host
        .call(
            "activity",
            "activity_waiting",
            args(json!({"answer": {"id": waiting[0].id, "option": "Создать и записать"}})),
            Face::Client,
            "ru",
        )
        .unwrap();
    assert_eq!(answered["answered"]["applied"], json!(true));
    host.call(
        "activity",
        "activity_goal_set",
        args(json!({"kind": "отжимания", "period": "day", "min": 100})),
        Face::Agent,
        "ru",
    )
    .unwrap();
    let day = host
        .call("activity", "activity_day", Map::new(), Face::Client, "ru")
        .unwrap();
    assert_eq!(day["entries"].as_array().map(Vec::len), Some(1));
    assert_eq!(day["stats"][0]["stat"]["value"], json!(30));
    assert_eq!(day["stats"][0]["stat"]["state"], json!("under"));
    let view = host.view("activity", ViewKind::Web).unwrap();
    assert!(
        view.components
            .iter()
            .any(|c| c.tool.as_deref() == Some("activity_period"))
    );
    let form = host.view("activity", ViewKind::Settings).unwrap();
    assert_eq!(form.components[0].tool.as_deref(), Some("activity_kinds"));
    assert_eq!(
        form.components[0].write_tool.as_deref(),
        Some("activity_kind_upsert")
    );

    let store = host.store_dir("activity");
    let bytes = fs::read(store.join("store.sqlite")).unwrap();
    host.disable("activity", "en").unwrap();
    assert!(!scratch.0.join("skills/plugin-activity").exists());
    let off = host
        .call("activity", "activity_day", Map::new(), Face::Agent, "en")
        .unwrap_err();
    assert_eq!(off.code, RefusalCode::Off);
    assert_eq!(fs::read(store.join("store.sqlite")).unwrap(), bytes);
    host.enable("activity", "en").unwrap();
    let day = host
        .call("activity", "activity_day", Map::new(), Face::Agent, "en")
        .unwrap();
    assert_eq!(day["entries"].as_array().map(Vec::len), Some(1));
}

/// Phase 4 of ADR-0143 with the activity package and its real program: the host keeps the state
/// of `activity_goals` after each write, an empty day is 0 and under, a goal done in one go has
/// no pace, and `goals_context` offers the push-ups still missing with the program's numbers.
#[test]
fn activity_goals_feed_the_goal_nudges() {
    let (_scratch, mut settings) = install("activity-goals");
    // The goal state is fetched in the install language, Russian as on the reference deployment.
    settings.lang = "ru";
    copy_tree(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/activity"),
        &settings.dir.join("activity"),
    );
    let host = Host::open(settings).unwrap();
    let today = host.day_of(now());
    host.enable("activity", "ru").unwrap();
    assert_eq!(host.goal_states(&today)[0].1.items, []);
    let write = |tool: &str, a: Value| {
        host.call("activity", tool, args(a), Face::Agent, "ru")
            .unwrap()
    };
    write(
        "activity_kind_upsert",
        json!({"name": "отжимания", "unit": "count", "aggregate": "sum"}),
    );
    write(
        "activity_kind_upsert",
        json!({"name": "бег", "unit": "km", "aggregate": "max", "one_go": true}),
    );
    write(
        "activity_goal_set",
        json!({"kind": "отжимания", "period": "day", "min": 100}),
    );
    write(
        "activity_goal_set",
        json!({"kind": "бег", "period": "week", "min": 5}),
    );
    let item = |label: &str| {
        let states = host.goal_states(&today);
        assert_eq!(states.len(), 1, "{states:?}");
        assert_eq!(states[0].0, "activity");
        states[0]
            .1
            .items
            .iter()
            .find(|i| i.label == label)
            .cloned()
            .unwrap()
    };
    let push_ups = item("отжимания");
    assert_eq!(
        (
            push_ups.value,
            push_ups.min,
            push_ups.remaining,
            push_ups.pace
        ),
        (0.0, Some(100.0), Some(100.0), Some(true))
    );
    assert_eq!(push_ups.state.as_str(), "under");
    assert_eq!(push_ups.unit, "раз");
    let run = item("бег");
    assert_eq!(run.period.as_str(), "week");
    assert_eq!(run.pace, Some(false));
    write(
        "activity_log",
        json!({"words": "сделал 30 отжиманий", "kind": "отжимания", "amount": 30}),
    );
    assert_eq!(item("отжимания").remaining, Some(70.0));
    // 10 h of a 15 h waking window: 30 of 100 is behind; the run has no pace and is offered too,
    // once activity has been on since before today.
    waking_at(&host, now(), 600, 900);
    assert_eq!(
        host.goals_context(now(), "ru").none,
        Some(GoalsNone::NoGaps)
    );
    turned_on_before_today(&host, "activity");
    let offer = host.goals_context(now(), "ru").offer.expect("an offer");
    let gap = offer
        .items
        .iter()
        .filter_map(GoalOfferEntry::gap)
        .find(|i| i.label == "отжимания")
        .unwrap();
    assert_eq!(gap.plugin, "activity");
    assert_eq!(
        (gap.value, gap.min, gap.remaining),
        (30.0, Some(100.0), 70.0)
    );
    assert_eq!(gap.unit, "раз");
    assert!(
        offer
            .items
            .iter()
            .filter_map(GoalOfferEntry::gap)
            .any(|i| i.label == "бег" && (i.remaining - 5.0).abs() < 1e-9)
    );
}

/// The garmin package of this repository with its real program (ADR-0151, evals
/// `plugin.garmin.toggle` and `.rights`): off by default, its only view is the settings page,
/// the hourly job runs at once on enable and, with activity reading its types but without the
/// owner's key in the stash, fetches nothing and says in the status to send /secret; off, no job
/// runs. No network is reached: a run without the key never asks the broker.
#[test]
fn the_garmin_package_is_a_source_plugin_of_the_host() {
    let (scratch, mut settings) = install("garmin");
    for package in ["garmin", "activity"] {
        copy_tree(
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../plugins")
                .join(package),
            &settings.dir.join(package),
        );
    }
    assert!(
        settings.bin_dir.join("paseka-plugin-garmin").is_file(),
        "no paseka-plugin-garmin in {}; build the workspace (cargo test --workspace)",
        settings.bin_dir.display()
    );
    // A stash without the key: the plugin is told nothing.
    let stash = scratch.0.join("stash");
    paseka_stash::Store::new(&stash)
        .put(
            &paseka_stash::Secret {
                name: "OTHER".to_owned(),
                comment: String::new(),
                value: "kk2".to_owned(),
            },
            1,
        )
        .unwrap();
    settings.stash = Some(stash);
    let host = Host::open(settings).unwrap();
    host.enable("activity", "ru").unwrap();
    let entry = host.enable("garmin", "ru").unwrap();
    assert!(entry.enabled);
    assert_eq!(entry.title, "Garmin");
    assert_eq!(entry.tabs, [ViewKind::Settings]);
    let start = now();
    assert_eq!(host.run_jobs(start), Some(start + 3_600));
    let status = host
        .call("garmin", "garmin_status", Map::new(), Face::Client, "ru")
        .unwrap();
    assert_eq!(status["connected"], json!(false));
    assert_eq!(status["trouble"], json!("no_key"));
    let first = status["items"][0]["text"].as_str().unwrap();
    assert!(
        first.contains("/secret") && first.contains("GARMIN_API_KEY"),
        "{first}"
    );
    let synced = host
        .call("garmin", "garmin_sync", Map::new(), Face::Agent, "ru")
        .unwrap();
    assert_eq!(synced["synced"], json!(false));
    host.disable("garmin", "ru").unwrap();
    assert_eq!(host.run_jobs(start + 3_600), None);
}

/// Every package of this repository loads under the host's data rules, and the client operation
/// `plugins` lists its declared data types (ADR-0160 section 6, ADR-0167 section 5): garmin writes
/// steps, workouts, weight and sleep, activity reads steps, workouts, weight and sleep and writes
/// weight and sleep, nutrition reads weight and writes meals, finances neither.
#[test]
fn the_plugins_operation_gives_the_packages_data_types() {
    let (_scratch, settings) = install("data-types");
    let packages = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
    let mut names: Vec<String> = fs::read_dir(&packages)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["activity", "finances", "garmin", "nutrition"]);
    for name in &names {
        copy_tree(&packages.join(name), &settings.dir.join(name));
    }
    let host = Host::open(settings).unwrap();
    for name in &names {
        host.package(name).unwrap();
    }
    let answer = client::handle(&host, &client_request(ClientOp::Plugins, None));
    assert!(answer.ok, "{answer:?}");
    let entries: Vec<PluginEntry> = serde_json::from_value(answer.result.unwrap()).unwrap();
    let core = |names: &[String]| -> Vec<DataType> {
        names
            .iter()
            .map(|n| serde_json::from_value(json!(n)).unwrap())
            .collect()
    };
    let types = |name: &str| {
        let entry = entries.iter().find(|e| e.name == name).unwrap();
        (core(&entry.reads), core(&entry.writes))
    };
    let four = vec![
        DataType::StepsDay,
        DataType::Workout,
        DataType::Weight,
        DataType::Sleep,
    ];
    assert_eq!(types("garmin"), (vec![], four.clone()));
    assert_eq!(
        types("activity"),
        (four, vec![DataType::Weight, DataType::Sleep])
    );
    assert_eq!(
        types("nutrition"),
        (vec![DataType::Weight], vec![DataType::Meal])
    );
    assert_eq!(types("finances"), (vec![], vec![]));
}

/// Home's "Waiting for you" from the daemon's kept list: with the refresher running, a read after the
/// list was asked starts no program; asking or answering a question through `<name>_waiting`
/// shows on the next read at once, without waiting for the refresher.
#[test]
fn the_daemon_answers_waiting_from_its_kept_list() {
    let (_scratch, settings) = install("waiting-cache");
    copy_tree(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/finances"),
        &settings.dir.join("finances"),
    );
    let host = std::sync::Arc::new(Host::open(settings).unwrap());
    host.enable("finances", "ru").unwrap();
    let refresher = std::sync::Arc::clone(&host);
    thread::spawn(move || refresher.refresh_waiting());
    let asked = host
        .call(
            "finances",
            "finances_waiting",
            args(json!({"ask": {"question": "Это доход?", "options": ["да", "нет"]}})),
            Face::Client,
            "ru",
        )
        .unwrap();
    assert!(asked.is_object(), "{asked}");
    let open = host.waiting("ru");
    assert_eq!(open.len(), 1, "{open:?}");
    // The refresher may still be asking behind the first read; then no read starts a program.
    let deadline = Instant::now() + Duration::from_secs(10);
    let quiet = loop {
        let before = host.runs();
        let again = host.waiting("ru");
        assert_eq!(again, open);
        thread::sleep(Duration::from_millis(200));
        if host.runs() == before {
            break true;
        }
        if Instant::now() > deadline {
            break false;
        }
    };
    assert!(
        quiet,
        "every read of the waiting list ran the plugins' programs"
    );
    let before = host.runs();
    for _ in 0..5 {
        assert_eq!(host.waiting("ru"), open);
    }
    assert_eq!(host.runs(), before);

    // The owner answers on Home: the next read no longer shows the question.
    host.call(
        "finances",
        "finances_waiting",
        args(json!({"answer": {"id": open[0].id, "option": "нет"}})),
        Face::Client,
        "ru",
    )
    .unwrap();
    assert_eq!(host.waiting("ru"), Vec::new());
}

/// The fake connector `garmin` of weight: `fake_data` sends its events.
const GARMIN_TOML: &str = r#"name = "garmin"
version = "0.1.0"
contract = "1.0.0"
class = "connector"
default_enabled = false
title_en = "Garmin"
summary_en = "The tests' scripted scale."
program = "paseka-plugin-fake"

[[tool]]
name = "fake_data"
kind = "write"
faces = ["client"]
description_en = "Answers the events it is given."
input = "schema/tools.json#/any"

[[tool]]
name = "fake_keep"
kind = "write"
faces = []
description_en = "Its replay."
input = "schema/tools.json#/any"

[[writes]]
type = "weight"
replay = "fake_keep"
"#;

/// A Garmin `weight` record as the connector sends it.
fn garmin_weight(id: u32, at: &str, at_local: &str, grams: i64) -> Value {
    json!({"source_ref": format!("garmin:weight:{id}"), "at": at, "at_local": at_local,
           "day": &at_local[..10], "weight_g": grams, "source_type": "index_scale"})
}

/// Every `weight` record of the layer, deleted ones too, read beside the host.
fn layer_weights(state: &Path) -> (Layer, Vec<layer::Record>) {
    let layer = Layer::open(&state.join("data.sqlite"), 120).unwrap();
    let page = layer
        .query(&Query {
            ty: layer::Type::Weight,
            select: Select::Days {
                from: "2000-01-01",
                to: "2100-12-31",
            },
            deleted: true,
            after: None,
            limit: 500,
        })
        .unwrap();
    (layer, page.records)
}

/// The layer's record with the path `source_ref`.
fn path_of<'a>(records: &'a [layer::Record], source_ref: &str) -> &'a layer::Record {
    records
        .iter()
        .find(|r| r.sources.iter().any(|s| s.source_ref == source_ref))
        .unwrap_or_else(|| panic!("no record with {source_ref}"))
}

/// Activity logs, corrects and reads weight through the data layer with the real program
/// (ADR-0167 section 10): a hand weigh-in joins Garmin's of the same morning, the same weight by
/// hand within the hour is refused unless forced, a correction and a deletion go through
/// `data_correct`, and the view shows the day's last record by time and the change over 30 days.
#[test]
fn activity_logs_corrects_and_reads_weight_through_the_data_layer() {
    let (scratch, settings) = install("weight-layer");
    let state = settings.state.clone();
    let dir = settings.dir.clone();
    let garmin = dir.join("garmin");
    fs::create_dir_all(garmin.join("schema")).unwrap();
    fs::write(garmin.join("plugin.toml"), GARMIN_TOML).unwrap();
    fs::write(
        garmin.join("schema/tools.json"),
        r#"{"any": {"type": "object"}}"#,
    )
    .unwrap();
    copy_tree(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/activity"),
        &dir.join("activity"),
    );
    let host = Host::open(settings).unwrap();
    host.enable("garmin", "en").unwrap();
    host.enable("activity", "ru").unwrap();
    let scale = [
        garmin_weight(
            7001,
            "2025-12-17T07:50:00+03:00",
            "2025-12-17 07:50",
            80_000,
        ),
        garmin_weight(
            7004,
            "2026-01-13T07:50:00+03:00",
            "2026-01-13 07:50",
            78_200,
        ),
        garmin_weight(
            7010,
            "2026-01-16T07:45:00+00:00",
            "2026-01-16 07:45",
            78_100,
        ),
    ];
    host.call(
        "garmin",
        "fake_data",
        args(json!({"events": [{"name": "data.weight", "payload": {"records": scale}}]})),
        Face::Client,
        "en",
    )
    .unwrap();
    assert!(host.deliver_due(now() + 1) >= 1);
    assert_eq!(layer_weights(&state).1.len(), 3);

    let call = |tool: &str, a: Value| host.call("activity", tool, args(a), Face::Agent, "ru");
    let logged = call(
        "activity_weight_log",
        json!({"weight_kg": "78,1", "at": "2026-01-16 08:10", "words": "78,1 после пробежки"}),
    )
    .unwrap();
    assert_eq!(logged["logged"]["id"], Value::Null);
    host.deliver_due(now() + 1);
    let (_, records) = layer_weights(&state);
    let morning = path_of(&records, "garmin:weight:7010");
    let morning_refs: Vec<&str> = morning
        .sources
        .iter()
        .map(|s| s.source_ref.as_str())
        .collect();
    assert_eq!(morning_refs, ["garmin:weight:7010", "activity:hand:1"]);
    assert_eq!(
        morning.sources[1].delivered["words"],
        json!("78,1 после пробежки")
    );
    // The same weight by hand within the hour is refused; force logs another weigh-in.
    let twin = call(
        "activity_weight_log",
        json!({"weight_kg": 78.1, "at": "2026-01-16 08:40"}),
    )
    .unwrap_err();
    assert_eq!(twin.code, RefusalCode::Duplicate);
    call(
        "activity_weight_log",
        json!({"weight_kg": 78.1, "at": "2026-01-16 08:40", "force": true}),
    )
    .unwrap();
    host.deliver_due(now() + 1);
    let view = call("activity_weight", json!({"to": "2026-01-16", "days": 7})).unwrap();
    let forced = view["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["local_at"] == json!("2026-01-16 08:40"))
        .unwrap()
        .clone();
    assert_eq!(forced["detail"], json!("вручную"));
    // Corrected and deleted through data_correct.
    let fixed = call(
        "activity_weight_correct",
        json!({"id": forced["id"], "weight_kg": "78", "reason": "весы показали 78"}),
    )
    .unwrap();
    assert_eq!(fixed["weigh_in"]["fixed"], json!(true));
    assert_eq!(fixed["weigh_in"]["weight_kg"], json!(78));
    let deleted = call(
        "activity_weight_correct",
        json!({"id": forced["id"], "delete": true, "reason": "записал дважды"}),
    )
    .unwrap();
    assert_eq!(deleted["deleted"], forced["id"]);
    let (layer, records) = layer_weights(&state);
    let gone = records
        .iter()
        .find(|r| r.id == forced["id"].as_i64().unwrap())
        .unwrap();
    assert!(gone.deleted);
    let causes: Vec<Cause> = layer
        .revisions(gone.id)
        .unwrap()
        .into_iter()
        .map(|r| r.cause)
        .collect();
    assert_eq!(causes, [Cause::OwnerCorrected, Cause::OwnerDeleted]);
    drop(layer);
    // The view: the day's last record by time and the change over 30 days.
    let view = call("activity_weight", json!({"to": "2026-01-16", "days": 7})).unwrap();
    let days = view["days"].as_array().unwrap();
    assert_eq!(days[3], json!({"day": "2026-01-13", "weight_kg": 78.2}));
    assert_eq!(days[6], json!({"day": "2026-01-16", "weight_kg": 78.1}));
    let last = &view["last_weigh_in"];
    assert_eq!(last["detail"], json!("Garmin, весы + вручную"));
    assert_eq!(last["change_30d_kg"], json!(-1.9));
    drop(scratch);
}

/// Nutrition shows the day's weight from the data layer (ADR-0167 section 10), with the real
/// activity and nutrition programs: a weigh-in `activity_weight_log` sends and the delivery loop
/// files is in `nutrition_day` for its day and for a later day without one, the later of two on
/// one day; a day before the first has none and no error; one more than 31 days back is found by
/// the wider query.
#[test]
fn nutrition_shows_the_days_weight_that_activity_logged() {
    let (_scratch, settings) = install("nutrition-weight");
    copy_tree(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/activity"),
        &settings.dir.join("activity"),
    );
    let host = Host::open(settings).unwrap();
    host.enable("activity", "en").unwrap();
    host.enable("nutrition", "en").unwrap();
    // The evening weigh-in is logged first, so the layer's id order is not the order by time.
    for (kg, at) in [(78.1, "2026-01-12 21:00"), (78.6, "2026-01-12 07:30")] {
        host.call(
            "activity",
            "activity_weight_log",
            args(json!({"weight_kg": kg, "at": at})),
            Face::Agent,
            "en",
        )
        .unwrap();
    }
    host.deliver_due(now() + 1);
    let weight = |day: &str| {
        let answer = host
            .call(
                "nutrition",
                "nutrition_day",
                args(json!({"day": day})),
                Face::Client,
                "en",
            )
            .unwrap();
        assert_eq!(answer["day"], json!(day));
        answer.get("weight").cloned()
    };
    let evening = json!({"value": 78.1, "unit": "kg", "target": null, "state": "unknown",
                         "note": "2026-01-12 21:00", "day": "2026-01-12",
                         "local_at": "2026-01-12 21:00"});
    assert_eq!(weight("2026-01-12"), Some(evening.clone()));
    assert_eq!(weight("2026-01-20"), Some(evening.clone()));
    assert_eq!(weight("2026-01-11"), None);
    assert_eq!(weight("2026-03-01"), Some(evening));
}

/// Days since the epoch of `YYYY-MM-DD`.
fn date_days(day: &str) -> i64 {
    (0..40_000).find(|n| date_of_days(*n) == day).unwrap()
}

/// A Garmin `sleep` night of `day` from `start` to `end` (UTC `HH:MM`, the start the day before
/// when later than the end) with its stages and `score`.
fn garmin_night(day: &str, start: &str, end: &str, score: u32) -> Value {
    let start_day = if start > end {
        date_of_days(date_days(day) - 1)
    } else {
        day.to_owned()
    };
    json!({
        "source_ref": format!("garmin:sleep:{day}"), "kind": "night",
        "start": format!("{start_day}T{start}:00+00:00"), "start_local": format!("{start_day} {start}"),
        "end": format!("{day}T{end}:00+00:00"), "end_local": format!("{day} {end}"), "day": day,
        "asleep_s": 23_400, "deep_s": 5_400, "light_s": 12_600, "rem_s": 5_400, "awake_s": 1_200,
        "score": score,
    })
}

/// Every live `sleep` record of the layer, read beside the host, with its shown local interval.
fn layer_sleeps(state: &Path) -> Vec<(layer::Record, String, String)> {
    let layer = Layer::open(&state.join("data.sqlite"), 120).unwrap();
    let page = layer
        .query(&Query {
            ty: layer::Type::Sleep,
            select: Select::Days {
                from: "2000-01-01",
                to: "2100-12-31",
            },
            deleted: false,
            after: None,
            limit: 500,
        })
        .unwrap();
    page.records
        .into_iter()
        .map(|r| {
            let layer::Time::Interval { start, end } = &r.time else {
                panic!("sleep {} is not an interval", r.id)
            };
            let (start, end) = (start.local.clone(), end.local.clone());
            (r, start, end)
        })
        .collect()
}

/// The source refs of a layer record, in the order they were linked.
fn refs_of(r: &layer::Record) -> Vec<&str> {
    r.sources.iter().map(|s| s.source_ref.as_str()).collect()
}

/// The owner's sleep by hand with the real activity program and a fake `garmin` writer of nights
/// (ADR-0167 sections 4.2 and 10): a hand night and Garmin's night of one date are one record,
/// whichever comes first, showing the owner's interval and Garmin's measures; a nap is its own
/// record; `activity_sleep` answers both; a correction of the end is a revision that a re-scored
/// night does not undo; an overlapping second hand night is refused and files nothing.
#[test]
fn the_owners_sleep_by_hand_joins_garmins_night_and_shows_his_interval() {
    let (_scratch, settings) = install("sleep");
    let state = settings.state.clone();
    let dir = settings.dir.clone();
    copy_tree(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/activity"),
        &dir.join("activity"),
    );
    let garmin = dir.join("garmin");
    fs::create_dir_all(garmin.join("schema")).unwrap();
    fs::write(
        garmin.join("plugin.toml"),
        GARMIN_TOML.replace("type = \"weight\"", "type = \"sleep\""),
    )
    .unwrap();
    fs::write(
        garmin.join("schema/tools.json"),
        r#"{"any": {"type": "object"}}"#,
    )
    .unwrap();
    let host = Host::open(settings).unwrap();
    host.enable("garmin", "en").unwrap();
    host.enable("activity", "en").unwrap();
    let send = |night: Value| {
        host.call(
            "garmin",
            "fake_data",
            args(json!({"events": [{"name": "data.sleep", "payload": {"records": [night]}}]})),
            Face::Client,
            "en",
        )
        .unwrap();
        host.deliver_due(now() + 1);
    };
    let call = |tool: &str, a: Value| host.call("activity", tool, args(a), Face::Agent, "en");
    let log = |a: Value| {
        let logged = call("activity_sleep_log", a).unwrap();
        assert_eq!(logged["logged"]["id"], Value::Null);
        host.deliver_due(now() + 1);
    };
    let words = "went to bed at 1:30, got up at 9";

    // Garmin's night first, then the owner's: one record, his interval, Garmin's measures.
    send(garmin_night("2026-01-14", "01:47", "08:52", 80));
    log(json!({"kind": "night", "start": "01:30", "end": "2026-01-14 09:00", "words": words}));
    let sleeps = layer_sleeps(&state);
    assert_eq!(sleeps.len(), 1);
    let (night, start, end) = &sleeps[0];
    assert_eq!(
        refs_of(night),
        ["garmin:sleep:2026-01-14", "activity:hand:1"]
    );
    assert_eq!(
        (start.as_str(), end.as_str(), night.day.as_str()),
        ("2026-01-14 01:30", "2026-01-14 09:00", "2026-01-14")
    );
    assert_eq!(
        night.value,
        args(
            json!({"kind": "night", "asleep_s": 23_400, "deep_s": 5_400, "light_s": 12_600,
                    "rem_s": 5_400, "awake_s": 1_200, "score": 80})
        )
    );
    assert_eq!(night.sources[1].delivered["words"], json!(words));
    let night_id = night.id;

    // The owner's night first, then Garmin's: the same one record.
    log(
        json!({"kind": "night", "start": "23:40", "end": "2026-01-12 07:10",
               "words": "bed 23:40, up 7:10"}),
    );
    send(garmin_night("2026-01-12", "23:55", "07:00", 75));
    let sleeps = layer_sleeps(&state);
    let (early, start, end) = sleeps.iter().find(|(r, ..)| r.day == "2026-01-12").unwrap();
    assert_eq!(
        refs_of(early),
        ["activity:hand:2", "garmin:sleep:2026-01-12"]
    );
    assert_eq!(
        (start.as_str(), end.as_str()),
        ("2026-01-11 23:40", "2026-01-12 07:10")
    );
    assert_eq!(early.value["score"], json!(75));

    // A nap beside the night is its own record.
    log(json!({"kind": "nap", "start": "14:00", "end": "2026-01-14 14:40", "words": "napped"}));
    let sleeps = layer_sleeps(&state);
    assert_eq!(sleeps.len(), 3);
    let (nap, ..) = sleeps
        .iter()
        .find(|(r, ..)| r.value["kind"] == json!("nap"))
        .unwrap();
    assert_eq!(refs_of(nap), ["activity:hand:3"]);
    let nap_id = nap.id;

    // The view: last night by time and the day's nap.
    let view = call("activity_sleep", json!({"to": "2026-01-14", "days": 7})).unwrap();
    let last = &view["last_night"];
    assert_eq!(last["id"], json!(night_id));
    assert_eq!(
        (&last["start_local"], &last["end_local"], &last["score"]),
        (
            &json!("2026-01-14 01:30"),
            &json!("2026-01-14 09:00"),
            &json!(80)
        )
    );
    assert_eq!(last["detail"], json!("Garmin + by hand · score 80"));
    assert_eq!(last["sources"][1]["words"], json!(words));
    assert_eq!(view["last"]["value"], json!(7.5));
    let naps: Vec<&Value> = view["naps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| &n["id"])
        .collect();
    assert_eq!(naps, [&json!(nap_id)]);
    assert_eq!(view["count"], json!(3));

    // A second hand night over the first is refused and nothing is filed.
    let twin = call(
        "activity_sleep_log",
        json!({"kind": "night", "start": "02:00", "end": "2026-01-14 08:30"}),
    )
    .unwrap_err();
    assert_eq!(twin.code, RefusalCode::Duplicate);
    assert!(
        twin.message.contains(&format!("sleep {night_id}")),
        "{}",
        twin.message
    );
    host.deliver_due(now() + 1);
    let sleeps = layer_sleeps(&state);
    assert_eq!(sleeps.len(), 3);
    assert_eq!(
        sleeps.iter().map(|(r, ..)| r.sources.len()).sum::<usize>(),
        5
    );

    // The owner corrects the end; Garmin's night scored again changes the score, not his times.
    let fixed = call(
        "activity_sleep_correct",
        json!({"id": night_id, "end": "09:20", "reason": "got up at 9:20"}),
    )
    .unwrap();
    assert_eq!(
        (
            &fixed["sleep"]["end_local"],
            &fixed["sleep"]["corrected"],
            &fixed["sleep"]["revision"]
        ),
        (&json!("2026-01-14 09:20"), &json!(true), &json!(3))
    );
    send(garmin_night("2026-01-14", "01:47", "08:52", 84));
    let sleeps = layer_sleeps(&state);
    let (night, start, end) = sleeps.iter().find(|(r, ..)| r.id == night_id).unwrap();
    assert_eq!(
        (start.as_str(), end.as_str()),
        ("2026-01-14 01:30", "2026-01-14 09:20")
    );
    assert_eq!(night.value["score"], json!(84));
    let layer = Layer::open(&state.join("data.sqlite"), 120).unwrap();
    let causes: Vec<Cause> = layer
        .revisions(night_id)
        .unwrap()
        .into_iter()
        .map(|r| r.cause)
        .collect();
    assert_eq!(
        causes,
        [
            Cause::SourceAdded,
            Cause::OwnerCorrected,
            Cause::SourceChanged
        ]
    );
}
