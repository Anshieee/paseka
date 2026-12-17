//! The plugins' days (ADR-0187 section 2): the client op `days` asks the `[days]` tool of every
//! enabled plugin with the range and the logical today and answers in name order; a plugin that
//! is off or has no `[days]` is not asked; one whose run fails, or that answers another range,
//! gets its entry's refusal and one audit line while the others answer; a range backwards, of
//! more than 42 days, of a text that is no date or without an end is refused `invalid`. A
//! `[days]` that names no read tool of the plugin is refused at load. Fixture packages run by the
//! scripted `paseka-plugin-fake`. Fictional data only.

#![allow(missing_docs, clippy::unwrap_used)]

mod common;

use std::fs;

use common::Scratch;
use common::packages::{audit, head, settings, tool, write_package};
use paseka_contracts::generated::c12::{DayState, RefusalCode};
use paseka_contracts::plugin_client::{ClientRequest, ClientResponse, DaysAnswer};
use paseka_core::plugins::host::now;
use paseka_core::plugins::manifest::Package;
use paseka_core::plugins::{Host, client};
use serde_json::{Value, json};

/// A product `name` of C12 1.2.0 with the read tools `fake_days` and `fake_refuse` and the write
/// tool `fake_keep`, its `[days]` naming `days` when given.
fn product(name: &str, days: Option<&str>) -> String {
    let toml = head(name, "product").replace("contract = \"1.0.0\"", "contract = \"1.2.0\"")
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
    assert_eq!(names, ["alpha", "delta", "gamma"]);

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
fn an_answer_that_is_not_c12_days_is_the_entrys_refusal() {
    let scratch = Scratch::new();
    let host = host(&scratch, &[("alpha", Some("fake_days"), true)]);
    stage_days(&scratch, "alpha", &json!({"days": []}));
    let answer = host.days("2026-12-17", "2026-12-17", "en");
    assert_eq!(answer.plugins.len(), 1);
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
fn without_an_enabled_plugin_with_days_the_answer_is_empty() {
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
    assert_eq!(answer.result, Some(json!({"plugins": []})));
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
