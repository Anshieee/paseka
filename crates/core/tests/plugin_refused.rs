//! Refused packages (ADR-0177 section 2): a key C12 removed is refused at load, at enable and by
//! `paseka plugin check` with one line naming it and its replacement, in any contract version; a
//! refused package is listed off with its line by the host, the client `plugins` op, the console
//! and the doctor while the other packages run, and comes back as it was once fixed. Fixture
//! packages run by the scripted `paseka-plugin-fake`. Fictional data only.

#![allow(missing_docs, clippy::unwrap_used)]

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use common::packages::{config, head, settings, tool, write_package};
use common::{Scratch, text};
use paseka_contracts::generated::c12::{Face, RefusalCode};
use paseka_contracts::plugin_client::ClientRequest;
use paseka_core::doctor;
use paseka_core::plugins::manifest::CONTRACT;
use paseka_core::plugins::{Host, client};
use serde_json::{Map, Value, json};

const BUDGET: &str = "`[budget]` is removed in C12 1.0; delete it";
const INPUT: &str = "`[[input]]` is removed in C12 1.0; describe inputs in the tool descriptions";
const EVENTS: &str = "`[[uses]] events` went with `[[on]]`; delete it";
const EVENING: &str = "`[evening]` is removed in C12 1.0; use a `[[schedule]]` with \
    `evening = true` naming a read tool whose run emits one `notify`";
const PROMPT: &str = "`[[prompt]]` is removed in C12 1.0; use a `[[setting]]` of type `text_long`";
const EVENT: &str = "`[[event]]` is removed in C12 1.0; use an own type `x.<author>.<type>` \
    written by one package and read with `[[reads]]`, its change event `data.<type>`";
const ON: &str = "`[[on]]` is removed in C12 1.0; read an own type's change event \
    `data.<type>` with `[[reads]]`";

const BUDGET_TABLE: &str = "\n[budget]\nmodel_calls_per_day = 5\n";
const INPUT_TABLE: &str = "\n[[input]]\nname = \"photo\"\n";
const USES_EVENTS: &str = "\n[[uses]]\nplugin = \"notes\"\nversion = \"^0.1\"\n\
    required = false\nevents = [\"notes.done\"]\n";
const EVENING_TABLE: &str = "\n[evening]\ntool = \"fake_context\"\n";
const PROMPT_TABLE: &str = "\n[[prompt]]\nid = \"reply\"\nfile = \"prompts/reply.md\"\n";
const EVENT_TABLE: &str = "\n[[event]]\nname = \"notes.done\"\n";
const ON_TABLE: &str = "\n[[on]]\nevent = \"data.weight\"\ntool = \"fake_context\"\n";

/// A product package `name` with a context tool for the client and a log tool for the agent.
fn product(name: &str) -> String {
    head(name, "product")
        + &tool("fake_context", "read")
        + &tool(&format!("{name}_log"), "write").replace("[\"client\"]", "[\"agent\", \"client\"]")
}

/// The line of the package `name` in `dir` refused with `line`.
fn refused_line(dir: &Path, name: &str, line: &str) -> String {
    format!("{}: {line}", dir.join(name).join("plugin.toml").display())
}

/// The output of the built `paseka-plugins` with `args`, no config from the environment.
fn console(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_paseka-plugins"))
        .args(args)
        .env_remove("PASEKA_CONFIG")
        .output()
        .unwrap()
}

/// The names of the agent tools the host serves.
fn agent_tools(host: &Host) -> Vec<String> {
    host.agent_tools()
        .into_iter()
        .map(|(_, tool)| tool.name)
        .collect()
}

#[test]
fn a_removed_key_is_refused_at_load_and_enable_with_its_line_in_any_contract_version() {
    let scratch = Scratch::new();
    let settings = settings(&scratch);
    let dir = settings.dir.clone();
    let host = Host::open(settings).unwrap();
    let cases = [
        (BUDGET_TABLE.to_owned(), BUDGET),
        (INPUT_TABLE.to_owned(), INPUT),
        (USES_EVENTS.to_owned(), EVENTS),
        (format!("{INPUT_TABLE}{BUDGET_TABLE}"), INPUT),
        (EVENING_TABLE.to_owned(), EVENING),
        (PROMPT_TABLE.to_owned(), PROMPT),
        (EVENT_TABLE.to_owned(), EVENT),
        (ON_TABLE.to_owned(), ON),
    ];
    for (removed, line) in cases {
        for contract in ["0.5.0", "1.0.0", "7.3.0"] {
            let toml = (product("old") + &removed).replace(
                "contract = \"1.0.0\"",
                &format!("contract = \"{contract}\""),
            );
            write_package(&dir, "old", &toml);
            let want = refused_line(&dir, "old", line);
            assert_eq!(host.package("old").unwrap_err().message, want);
            let enabled = host.enable("old", "en").unwrap_err();
            assert_eq!(enabled.code, RefusalCode::Invalid, "{contract} {removed}");
            assert_eq!(enabled.message, want);
        }
    }
}

#[test]
fn a_refused_package_is_listed_off_with_its_line_and_the_others_run() {
    let scratch = Scratch::new();
    let settings = settings(&scratch);
    let dir = settings.dir.clone();
    write_package(&dir, "notes", &product("notes"));
    write_package(&dir, "old", &(product("old") + BUDGET_TABLE));
    let host = Host::open(settings).unwrap();
    host.enable("notes", "en").unwrap();
    let want = refused_line(&dir, "old", BUDGET);

    let entries = host.entries("en");
    let listed: Vec<(&str, bool, Option<&str>)> = entries
        .iter()
        .map(|e| (e.name.as_str(), e.enabled, e.refused.as_deref()))
        .collect();
    assert_eq!(
        listed,
        [("notes", true, None), ("old", false, Some(want.as_str()))]
    );

    let request: ClientRequest = serde_json::from_value(json!({"op": "plugins"})).unwrap();
    let answer = client::handle(&host, &request);
    assert!(answer.ok, "{:?}", answer.refusal);
    let plugins = answer.result.unwrap();
    assert_eq!(plugins[0]["name"], "notes");
    assert_eq!(plugins[0].get("refused"), None);
    assert_eq!(plugins[1]["name"], "old");
    assert_eq!(plugins[1]["enabled"], false);
    assert_eq!(plugins[1]["refused"], Value::from(want));

    host.call("notes", "fake_context", Map::new(), Face::Client, "en")
        .unwrap();
    assert_eq!(agent_tools(&host), ["notes_log"]);
}

#[test]
fn a_refused_package_that_was_on_loads_no_tool_and_comes_back_on_once_fixed() {
    let scratch = Scratch::new();
    let settings = settings(&scratch);
    let dir = settings.dir.clone();
    write_package(&dir, "old", &product("old"));
    let host = Host::open(settings).unwrap();
    host.enable("old", "en").unwrap();
    assert_eq!(agent_tools(&host), ["old_log"]);

    write_package(&dir, "old", &(product("old") + BUDGET_TABLE));
    assert_eq!(agent_tools(&host), Vec::<String>::new());
    let entries = host.entries("en");
    assert_eq!(entries.len(), 1);
    assert!(!entries[0].enabled);
    assert_eq!(
        entries[0].refused.as_deref(),
        Some(refused_line(&dir, "old", BUDGET).as_str())
    );
    assert!(
        host.call("old", "fake_context", Map::new(), Face::Client, "en")
            .is_err()
    );

    write_package(&dir, "old", &product("old"));
    let entries = host.entries("en");
    assert!(entries[0].enabled);
    assert_eq!(entries[0].refused, None);
    assert_eq!(agent_tools(&host), ["old_log"]);
}

#[test]
fn the_console_lists_a_refused_package_off_with_its_line_and_refuses_to_enable_it() {
    let scratch = Scratch::new();
    let dir = settings(&scratch).dir;
    write_package(&dir, "notes", &product("notes"));
    write_package(&dir, "old", &(product("old") + BUDGET_TABLE));
    let config = config(&scratch);
    let config = config.to_str().unwrap();
    let want = refused_line(&dir, "old", BUDGET);

    let listed = console(&["list", "--config", config]);
    assert!(listed.status.success(), "{}", text(&listed.stderr));
    assert_eq!(
        text(&listed.stdout),
        format!("notes 0.1.0 off notes\nold off refused: {want}\n")
    );

    let enabled = console(&["enable", "old", "--config", config]);
    assert_eq!(enabled.status.code(), Some(1));
    let said = text(&enabled.stderr);
    assert!(
        said.ends_with(&format!("paseka-plugins: invalid: {want}\n")),
        "{said}"
    );
}

#[test]
fn the_doctor_says_each_refused_package_in_an_ok_line() {
    let scratch = Scratch::new();
    let dir = settings(&scratch).dir;
    write_package(&dir, "notes", &product("notes"));
    write_package(&dir, "old", &(product("old") + BUDGET_TABLE));
    let lines = doctor::plugins(&dir);
    assert_eq!(lines.len(), 1);
    assert!(lines[0].ok);
    assert_eq!(
        lines[0].text,
        format!(
            "ok plugins: old is off, refused: {}",
            refused_line(&dir, "old", BUDGET)
        )
    );
}

/// The folder `name` in `scratch` holding the package `toml`.
fn folder(scratch: &Scratch, name: &str, toml: &str) -> PathBuf {
    write_package(&scratch.0, name, toml);
    scratch.0.join(name)
}

#[test]
fn check_accepts_a_valid_folder_whatever_its_name() {
    let scratch = Scratch::new();
    let package = folder(&scratch, "package", &product("notes"));
    let checked = console(&["check", package.to_str().unwrap()]);
    assert_eq!(checked.status.code(), Some(0), "{}", text(&checked.stderr));
    assert_eq!(text(&checked.stdout), "ok notes 0.1.0\n");
}

#[test]
fn check_refuses_a_removed_key_with_its_line() {
    let scratch = Scratch::new();
    let package = folder(&scratch, "package", &(product("notes") + BUDGET_TABLE));
    let checked = console(&["check", package.to_str().unwrap()]);
    assert_eq!(checked.status.code(), Some(1));
    assert_eq!(
        text(&checked.stdout),
        format!("{}\n", refused_line(&scratch.0, "package", BUDGET))
    );
}

#[test]
fn check_refuses_each_key_removed_in_one_zero_with_its_line() {
    let scratch = Scratch::new();
    for (removed, line) in [
        (EVENING_TABLE, EVENING),
        (PROMPT_TABLE, PROMPT),
        (EVENT_TABLE, EVENT),
        (ON_TABLE, ON),
    ] {
        let package = folder(&scratch, "package", &(product("notes") + removed));
        let checked = console(&["check", package.to_str().unwrap()]);
        assert_eq!(checked.status.code(), Some(1), "{removed}");
        assert_eq!(
            text(&checked.stdout),
            format!("{}\n", refused_line(&scratch.0, "package", line))
        );
    }
}

/// The package `notes` naming C12 `contract`.
fn under_contract(contract: &str) -> String {
    product("notes").replace(
        "contract = \"1.0.0\"",
        &format!("contract = \"{contract}\""),
    )
}

#[test]
fn check_accepts_the_previous_contract_in_its_window() {
    let scratch = Scratch::new();
    let package = folder(&scratch, "package", &under_contract("0.5.0"));
    let checked = console(&["check", package.to_str().unwrap()]);
    assert_eq!(checked.status.code(), Some(0), "{}", text(&checked.stderr));
    assert_eq!(text(&checked.stdout), "ok notes 0.1.0\n");
}

#[test]
fn check_refuses_another_contract_version_naming_both() {
    let scratch = Scratch::new();
    for contract in ["1.2.0", "2.0.0", "0.4.0"] {
        let package = folder(&scratch, "package", &under_contract(contract));
        let checked = console(&["check", package.to_str().unwrap()]);
        assert_eq!(checked.status.code(), Some(1), "{contract}");
        let line = format!("contract {contract} is not supported by C12 {CONTRACT}");
        assert_eq!(
            text(&checked.stdout),
            format!("{}\n", refused_line(&scratch.0, "package", &line))
        );
    }
}
