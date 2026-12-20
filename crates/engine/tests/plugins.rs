//! The product plugins for the agent (ADR-0129, amendment of 2026-12-06), on the layer the owner's
//! channel reads: `paseka-engine serve` with a fake plugin host, its client socket on
//! `plugins.socket` and its MCP server `plugins` listing the tools of the plugins that are on.
//! `plugin_enable` turns a plugin on without the dashboard and its tools reach the next turn
//! without a restart; the plugins that are off are in the prompt's catalog and their tools are
//! not in the tool list; `plugin_disable` of an offered plugin records the owner's no and the
//! catalog drops it; only the owner's own chat turns a plugin on. With the host's `skill_manage`
//! offered (its server and `engine.skills_dir`), an owner turn after one of ten tool steps
//! carries the hint to save it as a skill in its ephemeral context (ADR-0195 section 2).

#![allow(missing_docs, clippy::unwrap_used)]

mod c6_wire;
mod fake_gateway;
mod fake_host;
mod fake_mcp;

use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use c6_wire::{Engine, OWNER, ended, start, submit};
use fake_gateway::{
    FakeGateway, Scratch, call, last_user_texts, request, text_step, tool_step, turns,
};
use fake_host::FakeHost;
use fake_mcp::{FakeMcp, Spec};
use paseka_contracts::generated::c4g::TurnRequest;
use serde_json::{Value, json};

const CATALOG: &str = "# Plugins you can turn on";

/// A plugin host: its client socket answers `plugins` from its entries and `toggle` changes them
/// (off also records the owner's no, on clears it), and its MCP server lists the tools of the
/// plugins that are on.
struct Host {
    client: FakeHost,
    mcp: FakeMcp,
}

impl Host {
    /// A host at `dir/plugins.sock` with the plugins `food` (tool `food_log`) and `money` (tool
    /// `money_log`), both off.
    fn start(dir: &Path) -> Self {
        let entries = Mutex::new(vec![
            entry(
                "food",
                "Food journal",
                "Keeps a fictional food journal. Totals by day.",
            ),
            entry("money", "Money journal", "Keeps a fictional money journal."),
        ]);
        let listed = Arc::new(Mutex::new(Vec::new()));
        let mcp = FakeMcp::start(Spec {
            capabilities: json!({"tools": {}}),
            live: Some(Arc::clone(&listed)),
            ..Spec::new(Vec::new())
        });
        let client = FakeHost::start(
            dir,
            Duration::ZERO,
            Box::new(move |asked, _| {
                let mut entries = entries.lock().unwrap();
                Some(match asked["op"].as_str() {
                    Some("plugins") => json!({"ok": true, "result": *entries}),
                    Some("toggle") => {
                        match entries.iter().position(|e| e["name"] == asked["plugin"]) {
                            Some(at) => {
                                toggle(&mut entries[at], asked["enabled"] == true);
                                *listed.lock().unwrap() = entries
                                    .iter()
                                    .filter(|e| e["enabled"] == true)
                                    .map(|e| tool(&format!("{}_log", e["name"].as_str().unwrap())))
                                    .collect();
                                json!({"ok": true, "result": entries[at]})
                            }
                            None => json!({"ok": false, "refusal": {
                                "code": "unknown_plugin", "message": "no such plugin"}}),
                        }
                    }
                    Some("goals_context") => json!({"ok": true, "result": {"none": "no_gaps"}}),
                    _ => json!({"ok": false, "refusal": {"code": "invalid", "message": "op"}}),
                })
            }),
        );
        Self { client, mcp }
    }

    /// The `toggle` requests the host got, in order.
    fn toggles(&self) -> Vec<Value> {
        self.client
            .requests()
            .into_iter()
            .filter(|r| r["op"] == "toggle")
            .collect()
    }
}

/// `entry` on or off as the host's `toggle` leaves it: off records the owner's no, on clears it.
fn toggle(entry: &mut Value, on: bool) {
    entry["enabled"] = json!(on);
    if on {
        entry.as_object_mut().unwrap().remove("declined");
    } else {
        entry["declined"] = json!(true);
    }
}

/// A C12 `PluginEntry` of a product plugin that is off.
fn entry(name: &str, title: &str, summary: &str) -> Value {
    json!({"name": name, "version": "0.1.0", "class": "product", "enabled": false,
           "title": title, "summary": summary, "has_program": true, "tabs": [],
           "settings_count": 0, "reads": [], "writes": []})
}

/// An `agent` tool of a plugin as the host's MCP face lists it.
fn tool(name: &str) -> Value {
    json!({"name": name, "description": "Logs one fictional entry.",
           "inputSchema": {"type": "object", "properties": {}}})
}

/// `serve` against `fake` in `dir` with `engine.main_channel = "telegram"`, the host's MCP
/// server as `plugins` and its client socket as `plugins.socket`.
fn serve(fake: &FakeGateway, dir: &Scratch, host: &Host) -> Engine {
    let config = c6_wire::config(&dir.0, fake.socket(), &dir.path("c6.sock"));
    let text = format!(
        "{}main_channel = \"telegram\"\nmcp_servers = \"plugins\"\n\n[engine.mcp.plugins]\n\
         url = \"{}\"\n\n[plugins]\nsocket = \"{}\"\n",
        fs::read_to_string(&config).unwrap(),
        host.mcp.url(),
        host.client.socket.display()
    );
    fs::write(&config, text).unwrap();
    start(&dir.0, &config)
}

/// The owner's `prompt` on `channel`, run to its end.
fn owner_turn(engine: &Engine, prompt: &str, channel: &str) {
    let submitted = submit(
        &engine.socket,
        &json!({"session": OWNER, "prompt": prompt, "channel": channel}),
    );
    assert!(submitted.accepted);
    ended(&engine.socket, OWNER, &submitted.turn.unwrap());
}

/// The `n`-th model request.
fn sent(fake: &FakeGateway, n: usize) -> TurnRequest {
    request(&turns(fake)[n])
}

/// The names of the tools the request offered.
fn tool_names(request: &TurnRequest) -> Vec<String> {
    request
        .tools
        .iter()
        .flatten()
        .map(|t| t.name.clone())
        .collect()
}

#[test]
fn plugin_enable_brings_the_plugins_tools_next_turn_and_a_declined_plugin_leaves_the_catalog() {
    let fake = FakeGateway::start(vec![
        tool_step(vec![call("c1", "plugin_enable", json!({"plugin": "food"}))]),
        text_step("Food journal is on."),
        text_step("Logged."),
        tool_step(vec![call(
            "c2",
            "plugin_disable",
            json!({"plugin": "money"}),
        )]),
        text_step("I will not offer it again."),
        text_step("You are welcome."),
    ]);
    let dir = Scratch::new();
    let host = Host::start(&dir.0);
    let engine = serve(&fake, &dir, &host);

    // Fresh: both plugins off, both in the catalog, none of their tools offered.
    owner_turn(&engine, "Yes, turn on the food journal.", "telegram");
    let first = sent(&fake, 0);
    let names = tool_names(&first);
    for own in ["plugins_list", "plugin_enable", "plugin_disable"] {
        assert!(names.contains(&own.to_owned()), "{own}: {names:?}");
    }
    assert!(
        !names.iter().any(|n| n.starts_with("mcp__plugins__")),
        "{names:?}"
    );
    let system = first.system.unwrap();
    assert!(system.contains(CATALOG), "{system}");
    assert!(
        system.contains("\n- food (Food journal): Keeps a fictional food journal.\n"),
        "{system}"
    );
    assert!(system.contains("\n- money (Money journal): "), "{system}");
    assert_eq!(
        host.toggles(),
        [json!({"op": "toggle", "plugin": "food", "enabled": true})],
        "the console's own operation, no dashboard"
    );
    let result = String::from_utf8(turns(&fake)[1].clone()).unwrap();
    assert!(
        result.contains("its tools reach you from the owner's next message"),
        "{result}"
    );

    // The next turn: food's tool is offered without a restart and food left the catalog.
    owner_turn(&engine, "Log my lunch.", "telegram");
    let second = sent(&fake, 2);
    let names = tool_names(&second);
    assert!(
        names.contains(&"mcp__plugins__food_log".to_owned()),
        "{names:?}"
    );
    assert!(
        !names.contains(&"mcp__plugins__money_log".to_owned()),
        "{names:?}"
    );
    let system = second.system.unwrap();
    assert!(!system.contains("- food ("), "{system}");
    assert!(system.contains("\n- money (Money journal): "), "{system}");

    // The owner says no to money: plugin_disable records it and the catalog is gone.
    owner_turn(&engine, "No money tracking for me.", "telegram");
    assert_eq!(
        host.toggles()[1],
        json!({"op": "toggle", "plugin": "money", "enabled": false})
    );
    owner_turn(&engine, "Thanks.", "telegram");
    let last = sent(&fake, 5);
    assert!(!last.system.as_deref().unwrap().contains(CATALOG));
    let names = tool_names(&last);
    assert!(
        names.contains(&"mcp__plugins__food_log".to_owned()),
        "{names:?}"
    );
    assert!(
        !names.contains(&"mcp__plugins__money_log".to_owned()),
        "{names:?}"
    );
}

#[test]
fn only_the_owners_own_chat_turns_a_plugin_on_and_no_tools_without_the_mcp_server() {
    let fake = FakeGateway::start(vec![
        tool_step(vec![call("c1", "plugin_enable", json!({"plugin": "food"}))]),
        text_step("Not from here."),
        text_step("Plain."),
    ]);
    let dir = Scratch::new();
    let host = Host::start(&dir.0);
    let engine = serve(&fake, &dir, &host);
    owner_turn(&engine, "Turn on the food journal.", "web");
    assert!(host.toggles().is_empty(), "{:?}", host.toggles());
    let result = String::from_utf8(turns(&fake)[1].clone()).unwrap();
    assert!(
        result.contains("only the owner's own chat turns a plugin on or off"),
        "{result}"
    );
    assert!(
        !sent(&fake, 0).system.unwrap().contains(CATALOG),
        "a turn outside the owner's chat leaves the catalog as it is"
    );
    drop(engine);

    // The client socket alone: a plugin turned on would bring no tools, so none is offered.
    let dir = Scratch::new();
    let config = c6_wire::config(&dir.0, fake.socket(), &dir.path("c6.sock"));
    let text = format!(
        "{}main_channel = \"telegram\"\n\n[plugins]\nsocket = \"{}\"\n",
        fs::read_to_string(&config).unwrap(),
        host.client.socket.display()
    );
    fs::write(&config, text).unwrap();
    let engine = start(&dir.0, &config);
    owner_turn(&engine, "Hello.", "telegram");
    let plain = sent(&fake, 2);
    assert!(
        !tool_names(&plain).iter().any(|n| n.starts_with("plugin")),
        "{:?}",
        tool_names(&plain)
    );
    assert!(!plain.system.unwrap().contains(CATALOG));
}

/// The trailing user texts of the first request whose owner input is `input`.
fn context_of(fake: &FakeGateway, input: &str) -> Vec<String> {
    (0..turns(fake).len())
        .map(|n| last_user_texts(fake, n))
        .find(|texts| texts.first().is_some_and(|t| t == input))
        .unwrap()
}

#[test]
fn an_owner_turn_after_ten_tool_steps_carries_the_hint_to_save_a_skill() {
    let mut steps: Vec<_> = (0..10)
        .map(|i| tool_step(vec![call(&format!("c{i}"), "plugins_list", json!({}))]))
        .collect();
    steps.extend([
        text_step("Both plugins are off."),
        text_step("You are welcome."),
        text_step("Bye."),
    ]);
    let fake = FakeGateway::start(steps);
    let dir = Scratch::new();
    let host = Host::start(&dir.0);
    let engine = serve(&fake, &dir, &host);
    let hint = "The previous task took 10 tool steps. If it worked out a reusable way of doing \
                something, offer the owner to record it with skill_manage for future reuse.";

    owner_turn(&engine, "Check my plugins ten times.", "telegram");
    let first = context_of(&fake, "Check my plugins ten times.");
    assert!(!first.iter().any(|t| t.contains("tool steps")), "{first:?}");
    let system = sent(&fake, 0).system.unwrap();
    assert!(
        system.contains("record it with skill_manage for future reuse"),
        "the skills guidance comes with the tool: {system}"
    );

    owner_turn(&engine, "Thanks.", "telegram");
    let second = context_of(&fake, "Thanks.");
    assert!(second.iter().any(|t| t.contains(hint)), "{second:?}");

    // The turn before had no tool step: no hint, and none was journaled.
    owner_turn(&engine, "Good night.", "telegram");
    let third = context_of(&fake, "Good night.");
    assert!(!third.iter().any(|t| t.contains("tool steps")), "{third:?}");
    let request = sent(&fake, turns(&fake).len() - 1);
    assert!(
        !request
            .messages
            .iter()
            .flat_map(|m| &m.content)
            .any(|b| b.text.as_deref().is_some_and(|t| t.contains(hint))),
        "the hint never reaches the journal"
    );
}
