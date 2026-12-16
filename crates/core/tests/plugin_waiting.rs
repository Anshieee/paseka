//! Home's "Waiting for you" carries a plugin's link and copy text (ADR-0177 section 19): the
//! host's `waiting` op, the one the dashboard asks, passes an open item's `url` (an `https://`
//! link of at most 2,048 characters) and `copy` (at most 1,000 characters) on unchanged, drops
//! one that breaks its rule and keeps the rest of the entry, and gives an item without them
//! neither field. The package is run by the scripted `paseka-plugin-fake`, which answers its
//! `<name>_waiting` with the `waiting.json` of its store. Fictional data only.

#![allow(missing_docs, clippy::unwrap_used)]

mod common;

use std::fs;

use common::Scratch;
use common::packages::{settings, write_package};
use paseka_contracts::generated::c12::WaitingEntry;
use paseka_contracts::plugin_client::ClientRequest;
use paseka_core::plugins::{Host, client};
use serde_json::{Value, json};

const NOTES_TOML: &str = r#"name = "notes"
version = "0.1.0"
contract = "1.0.0"
class = "product"
default_enabled = false
title_en = "Notes"
summary_en = "A test package with open questions."
program = "paseka-plugin-fake"

[[tool]]
name = "notes_waiting"
kind = "write"
faces = ["client"]
description_en = "Its open questions."
input = "schema/tools.json#/any"
"#;

/// When the test's questions were asked, Unix seconds.
const ASKED: u64 = 1_768_440_600;

/// A host over the package `notes`, enabled, whose `notes_waiting` answers the items `open`.
fn host_with(scratch: &Scratch, open: &Value) -> Host {
    write_package(&scratch.0.join("plugins"), "notes", NOTES_TOML);
    let host = Host::open(settings(scratch)).unwrap();
    host.enable("notes", "en").unwrap();
    let store = host.store_dir("notes");
    fs::create_dir_all(&store).unwrap();
    fs::write(store.join("waiting.json"), open.to_string()).unwrap();
    host
}

/// The waiting list as the dashboard gets it: the JSON answer of the client op `waiting`, each
/// entry also a C12 `WaitingEntry` equal to the host's own.
fn waiting(host: &Host) -> Vec<Value> {
    let request: ClientRequest =
        serde_json::from_value(json!({"op": "waiting", "lang": "en"})).unwrap();
    let answer = client::handle(host, &request);
    assert!(answer.ok, "{:?}", answer.refusal);
    let list = answer.result.unwrap();
    let typed: Vec<WaitingEntry> = serde_json::from_value(list.clone()).unwrap();
    assert_eq!(typed, host.waiting("en"));
    match list {
        Value::Array(entries) => entries,
        other => panic!("not a list: {other}"),
    }
}

/// An open item `id` as the plugin answers it, with the fields of `more`.
fn item(id: &str, more: &Value) -> Value {
    let mut item = json!({
        "id": id,
        "question": format!("Question {id}?"),
        "options": ["yes", "no"],
        "created_at": ASKED,
    });
    for (key, value) in more.as_object().unwrap() {
        item[key] = value.clone();
    }
    item
}

/// The waiting entry of the item `id` with the kept fields of `more`.
fn entry(id: &str, more: &Value) -> Value {
    let mut entry = item(id, more);
    entry["plugin"] = json!("notes");
    entry
}

#[test]
fn a_waiting_entry_carries_the_url_and_copy_of_its_open_item() {
    let scratch = Scratch::new();
    let both = json!({
        "url": "https://example.invalid/invoices/1?view=full&lang=en#total",
        "copy": "Invoice 1: 120.50 \u{20ac}\nIBAN XX00 0000 0000 0000",
    });
    let host = host_with(&scratch, &json!([item("1", &both), item("2", &json!({}))]));
    let list = waiting(&host);
    assert_eq!(list, [entry("1", &both), entry("2", &json!({}))]);
    // An item without them gets neither field, not a null.
    let plain = list[1].as_object().unwrap();
    assert!(
        !plain.contains_key("url") && !plain.contains_key("copy"),
        "{plain:?}"
    );
}

#[test]
fn a_url_or_copy_that_breaks_its_rule_is_dropped_and_the_rest_of_the_entry_stays() {
    let scratch = Scratch::new();
    let base = "https://example.invalid/";
    // A url of `chars` characters: `base` and then `fill`.
    let url_of = |chars: usize, fill: char| {
        let tail: String = std::iter::repeat_n(fill, chars - base.len()).collect();
        format!("{base}{tail}")
    };
    let wide = '\u{e9}'; // two bytes in UTF-8
    let wider = '\u{20ac}'; // three bytes in UTF-8
    let copy_of = |chars: usize| -> String { std::iter::repeat_n(wider, chars).collect() };
    // Each item: what the plugin answers, and what of it the entry keeps.
    let cases = [
        (
            "http",
            json!({"url": "http://example.invalid/1", "copy": "kept"}),
            json!({"copy": "kept"}),
        ),
        (
            "script",
            json!({"url": "javascript:alert(1)", "copy": "kept"}),
            json!({"copy": "kept"}),
        ),
        (
            "upper",
            json!({"url": "HTTPS://example.invalid/1"}),
            json!({}),
        ),
        (
            "long_url",
            json!({"url": url_of(2_049, 'a'), "copy": "kept"}),
            json!({"copy": "kept"}),
        ),
        (
            "longest_url",
            json!({"url": url_of(2_048, 'a')}),
            json!({"url": url_of(2_048, 'a')}),
        ),
        // The schema's `maxLength` counts characters: 2,048 of them are kept at any byte length.
        (
            "longest_wide_url",
            json!({"url": url_of(2_048, wide)}),
            json!({"url": url_of(2_048, wide)}),
        ),
        (
            "long_wide_url",
            json!({"url": url_of(2_049, wide), "copy": "kept"}),
            json!({"copy": "kept"}),
        ),
        (
            "long_copy",
            json!({"url": "https://example.invalid/2", "copy": copy_of(1_001)}),
            json!({"url": "https://example.invalid/2"}),
        ),
        (
            "longest_copy",
            json!({"copy": copy_of(1_000)}),
            json!({"copy": copy_of(1_000)}),
        ),
        ("not_text", json!({"url": 7, "copy": ["kept"]}), json!({})),
    ];
    let open: Vec<Value> = cases.iter().map(|(id, given, _)| item(id, given)).collect();
    let host = host_with(&scratch, &Value::Array(open));
    let list = waiting(&host);
    assert_eq!(list.len(), cases.len(), "{list:?}");
    for ((id, _, kept), got) in cases.iter().zip(&list) {
        assert_eq!(got, &entry(id, kept), "{id}");
    }
}
