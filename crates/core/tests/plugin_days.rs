//! The plugins' days (ADR-0187 section 2): the client op `days` asks the `[days]` tool of every
//! enabled plugin with the range and the logical today and answers in name order; a plugin that
//! is off or has no `[days]` is not asked; one whose run fails, or that answers another range,
//! gets its entry's refusal and one audit line while the others answer; a range backwards, of
//! more than 42 days, of a text that is no date or without an end is refused `invalid`. A
//! `[days]` that names no read tool of the plugin is refused at load. Fixture packages run by the
//! scripted `paseka-plugin-fake`. With `garden.socket` set, the core's own entry `garden` follows
//! the plugins', the layer `important` of a fake garden's C7 `dated` (ADR-0190), or the refusal
//! its call met. The core's entry `goals` comes last (ADR-0189). Fictional data only.

#![allow(missing_docs, clippy::unwrap_used)]

mod common;

use std::fs;
use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::thread::{self, JoinHandle};

use common::Scratch;
use common::packages::{audit, head, settings, tool, write_package};
use paseka_contracts::generated::c12::{DayState, RefusalCode};
use paseka_contracts::plugin_client::{ClientRequest, ClientResponse, DaysAnswer};
use paseka_core::plugins::host::now;
use paseka_core::plugins::manifest::Package;
use paseka_core::plugins::{Host, Settings, client};
use serde_json::{Value, json};

/// A product `name` of C12 1.4.0 with the read tools `fake_days` and `fake_refuse` and the write
/// tool `fake_keep`, its `[days]` naming `days` when given.
fn product(name: &str, days: Option<&str>) -> String {
    let toml = head(name, "product").replace("contract = \"1.0.0\"", "contract = \"1.4.0\"")
        + &tool("fake_days", "read")
        + &tool("fake_refuse", "read")
        + &tool("fake_keep", "write");
    match days {
        Some(days) => toml + &format!("\n[days]\ntool = \"{days}\"\n"),
        None => toml,
    }
}

/// A host over `packages` (name, `[days]` tool, on) in `scratch`.
fn host(scratch: &Scratch, packages: &[(&str, Option<&str>, bool)]) -> Host {
    let settings = settings(scratch);
    for (name, days, _) in packages {
        write_package(&settings.dir, name, &product(name, *days));
    }
    let host = Host::open(settings).unwrap();
    for (name, _, on) in packages {
        if *on {
            host.enable(name, "en").unwrap();
        }
    }
    host
}

/// `plugin`'s store in `scratch` holds `days`, the answer of its `fake_days`.
fn stage_days(scratch: &Scratch, plugin: &str, days: &Value) {
    let store = scratch.0.join("state").join(plugin);
    fs::create_dir_all(&store).unwrap();
    fs::write(store.join("days.json"), days.to_string()).unwrap();
}

/// The host's answer to the client request `request`.
fn ask(host: &Host, request: &Value) -> ClientResponse {
    let request: ClientRequest = serde_json::from_value(request.clone()).unwrap();
    client::handle(host, &request)
}

/// The audit lines of `plugin` about its days.
fn days_lines(host: &Host, plugin: &str) -> Vec<String> {
    audit(host, plugin)
        .into_iter()
        .filter(|line| line.starts_with("days "))
        .collect()
}

#[test]
fn days_answers_each_enabled_plugin_with_days_in_name_order_and_a_failure_as_its_entry() {
    let scratch = Scratch::new();
    let host = host(
        &scratch,
        &[
            ("alpha", Some("fake_days"), true),
            ("beta", Some("fake_days"), false),
            ("delta", Some("fake_days"), true),
            ("gamma", Some("fake_refuse"), true),
            ("plain", None, true),
        ],
    );
    stage_days(
        &scratch,
        "delta",
        &json!({"from": "2026-12-01", "to": "2026-12-07", "layers": []}),
    );
    let today = host.day_of(now());

    let answer = ask(
        &host,
        &json!({"op": "days", "from": "2026-12-11", "to": "2026-12-17"}),
    );
    assert!(answer.ok, "{:?}", answer.refusal);
    let answer: DaysAnswer = serde_json::from_value(answer.result.unwrap()).unwrap();
    let names: Vec<&str> = answer.plugins.iter().map(|e| e.plugin.as_str()).collect();
    assert_eq!(names, ["alpha", "delta", "gamma", "goals"]);

    let alpha = &answer.plugins[0];
    assert_eq!(alpha.title, "alpha");
    assert_eq!(alpha.refusal, None);
    let days = alpha.days.as_ref().unwrap();
    assert_eq!(
        (days.from.as_str(), days.to.as_str()),
        ("2026-12-11", "2026-12-17")
    );
    assert_eq!(days.layers.len(), 1);
    assert_eq!(days.layers[0].id, "fake");
    assert_eq!(days.layers[0].days.len(), 1);
    assert_eq!(days.layers[0].label, format!("today {today}"));
    assert_eq!(days.layers[0].days[0].day, "2026-12-17");
    assert_eq!(days.layers[0].days[0].state, DayState::Open);
    assert_eq!(days_lines(&host, "alpha"), Vec::<String>::new());

    let delta = &answer.plugins[1];
    assert_eq!(delta.days, None);
    let refused = delta.refusal.as_ref().unwrap();
    assert_eq!(refused.code, RefusalCode::Internal);
    assert_eq!(
        refused.message,
        "asked for 2026-12-11 to 2026-12-17, answered 2026-12-01 to 2026-12-07"
    );
    assert_eq!(
        days_lines(&host, "delta"),
        [
            "days 2026-12-11 to 2026-12-17 of fake_days failed: asked for 2026-12-11 to \
          2026-12-17, answered 2026-12-01 to 2026-12-07"
        ]
    );

    let gamma = &answer.plugins[2];
    assert_eq!(gamma.title, "gamma");
    assert_eq!(gamma.days, None);
    let refused = gamma.refusal.as_ref().unwrap();
    assert_eq!(refused.code, RefusalCode::Unavailable);
    assert_eq!(refused.message, "the fake refuses");
    assert_eq!(
        days_lines(&host, "gamma"),
        ["days 2026-12-11 to 2026-12-17 of fake_refuse failed: the fake refuses"]
    );
}

#[test]
fn a_days_goal_passes_unchanged_and_a_malformed_one_is_the_entrys_refusal() {
    let scratch = Scratch::new();
    let host = host(
        &scratch,
        &[
            ("alpha", Some("fake_days"), true),
            ("beta", Some("fake_days"), true),
            ("delta", Some("fake_days"), true),
        ],
    );
    let staged = |goal: Value| {
        json!({"from": "2026-12-16", "to": "2026-12-17", "layers": [
            {"id": "sleep", "label": "Sleep", "unit": "h", "days": [
                {"day": "2026-12-16", "state": "met", "value": 7.5, "text": "7:30", "goal": goal},
                {"day": "2026-12-17", "state": "no_data", "goal": goal}
            ]}
        ]})
    };
    let good = staged(json!({"min": 7.25, "max": 9.5, "text": "7:15–9:30"}));
    stage_days(&scratch, "alpha", &good);
    stage_days(&scratch, "beta", &staged(json!({"text": "7:15"})));
    stage_days(&scratch, "delta", &staged(json!({"min": 7.25})));

    let answer = ask(
        &host,
        &json!({"op": "days", "from": "2026-12-16", "to": "2026-12-17"}),
    );
    assert!(answer.ok, "{:?}", answer.refusal);
    let answer = answer.result.unwrap();
    let plugins = &answer["plugins"];
    assert_eq!(plugins[0]["days"], good);
    for (n, needle) in [(1, "the goal has no bound"), (2, "not a C12 Days")] {
        assert_eq!(plugins[n]["days"], Value::Null, "{needle}");
        let message = plugins[n]["refusal"]["message"].as_str().unwrap();
        assert!(message.contains(needle), "{message}");
    }
}

#[test]
fn an_answer_that_is_not_c12_days_is_the_entrys_refusal() {
    let scratch = Scratch::new();
    let host = host(&scratch, &[("alpha", Some("fake_days"), true)]);
    stage_days(&scratch, "alpha", &json!({"days": []}));
    let answer = host.days("2026-12-17", "2026-12-17", "en");
    assert_eq!(answer.plugins.len(), 2, "alpha and the core's goals");
    let refused = answer.plugins[0].refusal.as_ref().unwrap();
    assert_eq!(refused.code, RefusalCode::Internal);
    assert!(
        refused.message.starts_with("not a C12 Days"),
        "{}",
        refused.message
    );
    assert_eq!(answer.plugins[0].days, None);
}

#[test]
fn a_goals_store_that_cannot_be_read_is_the_goals_entrys_refusal_and_the_plugins_still_answer() {
    let scratch = Scratch::new();
    let host = host(&scratch, &[("alpha", Some("fake_days"), true)]);
    rusqlite::Connection::open(host.settings().state.join("aims.sqlite"))
        .unwrap()
        .execute_batch("ALTER TABLE aim RENAME TO kept")
        .unwrap();
    let answer = host.days("2026-12-11", "2026-12-17", "en");
    let names: Vec<(&str, bool)> = answer
        .plugins
        .iter()
        .map(|e| (e.plugin.as_str(), e.core))
        .collect();
    assert_eq!(names, [("alpha", false), ("goals", true)]);
    assert!(answer.plugins[0].days.is_some());
    assert_eq!(answer.plugins[0].refusal, None);
    assert_eq!(answer.plugins[1].days, None);
    let refused = answer.plugins[1].refusal.as_ref().unwrap();
    assert_eq!(refused.code, RefusalCode::Internal);
    assert!(
        refused.message.contains("no such table: aim"),
        "{}",
        refused.message
    );
}

#[test]
fn without_an_enabled_plugin_with_days_only_the_cores_goals_answer() {
    let scratch = Scratch::new();
    let host = host(
        &scratch,
        &[("alpha", Some("fake_days"), false), ("plain", None, true)],
    );
    let answer = ask(
        &host,
        &json!({"op": "days", "from": "2026-12-17", "to": "2026-12-17"}),
    );
    assert!(answer.ok, "{:?}", answer.refusal);
    let answer: DaysAnswer = serde_json::from_value(answer.result.unwrap()).unwrap();
    let names: Vec<(&str, bool)> = answer
        .plugins
        .iter()
        .map(|e| (e.plugin.as_str(), e.core))
        .collect();
    assert_eq!(names, [("goals", true)]);
}

#[test]
fn a_range_backwards_over_42_days_not_of_dates_or_without_an_end_is_invalid() {
    let scratch = Scratch::new();
    let host = host(&scratch, &[("alpha", Some("fake_days"), true)]);
    for (asked, needle) in [
        (
            json!({"op": "days", "from": "2026-12-17", "to": "2026-12-16"}),
            "`to` 2026-12-16 is before `from` 2026-12-17",
        ),
        (
            json!({"op": "days", "from": "2026-11-05", "to": "2026-12-17"}),
            "2026-11-05 to 2026-12-17 is more than 42 days",
        ),
        (
            json!({"op": "days", "from": "2026-12-17", "to": "2026-12-32"}),
            "`to` is not a date YYYY-MM-DD",
        ),
        (
            json!({"op": "days", "to": "2026-12-17"}),
            "this op needs `from`",
        ),
        (
            json!({"op": "days", "from": "2026-12-17"}),
            "this op needs `to`",
        ),
    ] {
        let answer = ask(&host, &asked);
        assert!(!answer.ok, "{asked}");
        let refused = answer.refusal.unwrap();
        assert_eq!(refused.code, RefusalCode::Invalid, "{asked}");
        assert!(
            refused.message.contains(needle),
            "{asked}: {}",
            refused.message
        );
    }
    assert_eq!(days_lines(&host, "alpha"), Vec::<String>::new());
    // 42 days, the month grid of six weeks, is the longest range.
    let longest = ask(
        &host,
        &json!({"op": "days", "from": "2026-11-06", "to": "2026-12-17"}),
    );
    assert!(longest.ok, "{:?}", longest.refusal);
}

#[test]
fn days_naming_a_write_tool_or_no_tool_of_the_plugin_is_refused() {
    let scratch = Scratch::new();
    let dir = scratch.0.join("plugins");
    for (days, needle) in [
        (
            "fake_keep",
            "[days] tool fake_keep is not a read tool of the plugin",
        ),
        (
            "fake_missing",
            "[days] tool fake_missing is not a read tool of the plugin",
        ),
    ] {
        write_package(&dir, "bad", &product("bad", Some(days)));
        let error = Package::load(&dir.join("bad")).unwrap_err();
        assert!(error.contains(needle), "{error}");
    }
    write_package(&dir, "good", &product("good", Some("fake_days")));
    let good = Package::load(&dir.join("good")).unwrap();
    assert_eq!(good.manifest.days.unwrap().tool, "fake_days");
}

/// A garden on `socket` that answers one request with `status` and `body`, then closes; joins to
/// the request it read, head and body.
fn fake_garden(socket: PathBuf, status: u16, body: &Value) -> JoinHandle<String> {
    let listener = UnixListener::bind(socket).unwrap();
    let payload = body.to_string();
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let n = stream.read(&mut chunk).unwrap();
            request.extend_from_slice(&chunk[..n]);
            let text = String::from_utf8_lossy(&request).into_owned();
            if let Some((head, rest)) = text.split_once("\r\n\r\n") {
                let length = head
                    .lines()
                    .find_map(|l| l.strip_prefix("Content-Length: "))
                    .map_or(0, |v| v.trim().parse::<usize>().unwrap());
                if rest.len() >= length {
                    break;
                }
            }
            assert!(n > 0, "the request ended early");
        }
        write!(
            stream,
            "HTTP/1.1 {status} Answer\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        )
        .unwrap();
        String::from_utf8(request).unwrap()
    })
}

/// A host in `scratch` over `packages` asking the garden at `socket`.
fn host_with_garden(
    scratch: &Scratch,
    packages: &[(&str, Option<&str>, bool)],
    socket: PathBuf,
) -> Host {
    let plain = settings(scratch);
    for (name, days, _) in packages {
        write_package(&plain.dir, name, &product(name, *days));
    }
    let host = Host::open(Settings {
        garden: Some(socket),
        ..plain
    })
    .unwrap();
    for (name, _, on) in packages {
        if *on {
            host.enable(name, "en").unwrap();
        }
    }
    host
}

#[test]
fn the_gardens_dated_facts_are_the_cores_own_entry_of_important_days() {
    let scratch = Scratch::new();
    let socket = scratch.0.join("garden.sock");
    let garden = fake_garden(
        socket.clone(),
        200,
        &json!({"items": [
            {"day": "2026-12-14", "kind": "birthday", "entity": "p-ada", "name": "Ada Example",
             "fact": "f-1", "text": "Ada Example was born on 14 December 1990.", "year": 1990},
            {"day": "2026-12-16", "kind": "event", "entity": "e-launch",
             "name": "Launch of the example app", "fact": "f-2",
             "text": "The example app launches on 16 December."},
            {"day": "2026-12-16", "kind": "event", "entity": "e-dinner", "name": "Team dinner",
             "fact": "f-3", "text": "The team dinner is on 16 December."}
        ]}),
    );
    let host = host_with_garden(&scratch, &[], socket);

    let answer = ask(
        &host,
        &json!({"op": "days", "from": "2026-12-14", "to": "2026-12-17"}),
    );
    assert!(answer.ok, "{:?}", answer.refusal);
    let wire = answer.result.unwrap();
    assert_eq!(wire["plugins"][0]["core"], json!(true));
    let answer: DaysAnswer = serde_json::from_value(wire).unwrap();
    let request = garden.join().unwrap();
    assert!(
        request.starts_with("POST /v1/dated HTTP/1.1\r\n"),
        "{request}"
    );
    assert!(
        request.ends_with(r#"{"from":"2026-12-14","to":"2026-12-17"}"#),
        "{request}"
    );

    assert_eq!(answer.plugins.len(), 2, "the garden and the core's goals");
    let entry = &answer.plugins[0];
    assert_eq!(
        (entry.plugin.as_str(), entry.title.as_str(), entry.core),
        ("garden", "Garden", true)
    );
    assert_eq!(entry.refusal, None);
    let days = entry.days.as_ref().unwrap();
    assert_eq!(days.layers.len(), 1);
    let layer = &days.layers[0];
    assert_eq!(
        (layer.id.as_str(), layer.label.as_str()),
        ("important", "Important days")
    );
    let cells: Vec<(&str, DayState, Option<&str>, Vec<String>)> = layer
        .days
        .iter()
        .map(|c| {
            (
                c.day.as_str(),
                c.state,
                c.text.as_deref(),
                c.lines.clone().unwrap_or_default(),
            )
        })
        .collect();
    assert_eq!(
        cells,
        vec![
            (
                "2026-12-14",
                DayState::Open,
                Some("Ada Example 🎂"),
                vec!["Ada Example 🎂".to_owned()]
            ),
            ("2026-12-15", DayState::NoData, None, vec![]),
            (
                "2026-12-16",
                DayState::Open,
                Some("Launch of the example app +1"),
                vec![
                    "Launch of the example app".to_owned(),
                    "Team dinner".to_owned()
                ]
            ),
            ("2026-12-17", DayState::NoData, None, vec![]),
        ]
    );
}

#[test]
fn a_garden_that_refuses_is_the_entrys_refusal_and_the_plugins_still_answer() {
    let scratch = Scratch::new();
    let socket = scratch.0.join("garden.sock");
    let garden = fake_garden(
        socket.clone(),
        503,
        &json!({"code": "busy", "message": "the store is busy"}),
    );
    let host = host_with_garden(&scratch, &[("alpha", Some("fake_days"), true)], socket);
    let answer = host.days("2026-12-11", "2026-12-17", "en");
    garden.join().unwrap();
    let names: Vec<(&str, bool)> = answer
        .plugins
        .iter()
        .map(|e| (e.plugin.as_str(), e.core))
        .collect();
    assert_eq!(names, [("alpha", false), ("garden", true), ("goals", true)]);
    assert!(answer.plugins[0].days.is_some());
    let refused = answer.plugins[1].refusal.as_ref().unwrap();
    assert_eq!(refused.code, RefusalCode::Unavailable);
    assert_eq!(
        refused.message,
        "the garden's dated facts: status 503: busy the store is busy"
    );
    assert_eq!(answer.plugins[1].days, None);
}

#[test]
fn a_garden_that_is_not_there_is_the_entrys_refusal() {
    let scratch = Scratch::new();
    let socket = scratch.0.join("no-garden.sock");
    let host = host_with_garden(&scratch, &[], socket.clone());
    let answer = host.days("2026-12-17", "2026-12-17", "ru");
    assert_eq!(answer.plugins.len(), 2, "the garden and the core's goals");
    let entry = &answer.plugins[0];
    assert!(entry.core);
    assert_ne!(entry.title, "Garden", "the title in the asked language");
    let refused = entry.refusal.as_ref().unwrap();
    assert_eq!(refused.code, RefusalCode::Unavailable);
    assert!(
        refused
            .message
            .starts_with(&format!("the garden's dated facts: {}", socket.display())),
        "{}",
        refused.message
    );
}
