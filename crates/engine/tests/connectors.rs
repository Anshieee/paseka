//! The assistant's mail and calendar tools (ADR-0194) over a fake of the connectors runner's
//! assistant socket: the `AssistantCall` line each writes with its turn, the untrusted frame of
//! what comes from the mailbox, the owner's gate with its one-time token from a later owner
//! turn, the refusal of a token outside the owner's own turn before anything connects, a
//! refusal reaching the model as an error, the error of a runner that is not running, and the
//! tools offered for each enabled connector.

#![allow(missing_docs, clippy::unwrap_used)]

mod fake_assistant;
mod fake_gateway;

use std::path::Path;

use fake_assistant::{BANK_SUBJECT, FakeAssistant, TOKEN};
use fake_gateway::Scratch;
use paseka_engine::journal::Turn;
use paseka_engine::policy::Origin;
use paseka_engine::tools::connectors::{self, Broker, Settings};
use paseka_engine::tools::{Context, Interrupt, Output, Registry};
use serde_json::{Value, json};

/// The tools of turn `number` of session 7 of `origin`, over `socket`.
fn tools(socket: &Path, number: u64, origin: Origin) -> Registry {
    let mut registry = Registry::new();
    let settings = Settings {
        socket: socket.to_path_buf(),
        gmail: true,
        calendar: true,
    };
    let turn = Turn { session: 7, number };
    connectors::register(
        &mut registry,
        &settings,
        &Broker::new(socket.to_path_buf(), turn, origin),
    )
    .unwrap();
    registry
}

/// Runs `name` with `input` from `registry`.
fn run(registry: &Registry, name: &str, input: Value) -> Output {
    let Value::Object(input) = input else {
        panic!("not an object")
    };
    let interrupt = Interrupt::new();
    let ctx = Context {
        cwd: Path::new("/"),
        interrupt: &interrupt,
    };
    registry.execute(name, &input, ctx)
}

/// The JSON of an output that is not framed.
fn parsed(output: &Output) -> Value {
    serde_json::from_str(&output.content).unwrap_or_else(|e| panic!("{e}: {}", output.content))
}

#[test]
fn a_read_goes_as_one_call_of_its_turn_and_comes_back_framed_untrusted() {
    let dir = Scratch::new();
    let fake = FakeAssistant::start(&dir.0);
    let registry = tools(&fake.socket, 3, Origin::TopLevelOwner);
    let output = run(
        &registry,
        "mail_search",
        json!({"query": "from:bank", "limit": 5}),
    );
    assert!(!output.is_error, "{}", output.content);
    assert!(
        output
            .content
            .starts_with("<untrusted_tool_result source=\"mail_search\">"),
        "{}",
        output.content
    );
    assert!(output.content.contains(BANK_SUBJECT), "{}", output.content);
    let output = run(&registry, "mail_read", json!({"id": "m1"}));
    assert!(
        output.content.contains("Balance: 100.00"),
        "{}",
        output.content
    );
    assert_eq!(
        fake.calls(),
        [
            json!({"tool": "mail_search", "args": {"query": "from:bank", "limit": 5}, "turn": "7:3"}),
            json!({"tool": "mail_read", "args": {"id": "m1"}, "turn": "7:3"}),
        ]
    );
}

#[test]
fn a_draft_is_not_framed_and_carries_its_letter() {
    let dir = Scratch::new();
    let fake = FakeAssistant::start(&dir.0);
    let letter = json!({"to": ["a@example.invalid"], "subject": "Hi", "text": "Hello"});
    let output = run(
        &tools(&fake.socket, 1, Origin::Other),
        "mail_draft",
        letter.clone(),
    );
    assert_eq!(parsed(&output)["draft_id"], "r1");
    assert_eq!(fake.calls()[0]["args"], letter);
}

#[test]
fn mail_send_is_gated_and_goes_once_with_the_token_from_the_owners_next_turn() {
    let dir = Scratch::new();
    let fake = FakeAssistant::start(&dir.0);
    let letter = json!({"to": ["ivan@example.invalid"], "subject": "Meeting", "text": "Friday."});
    let mut confirmed = letter.clone();
    confirmed["confirm"] = json!(TOKEN);

    let first = run(
        &tools(&fake.socket, 1, Origin::TopLevelOwner),
        "mail_send",
        letter.clone(),
    );
    assert!(!first.is_error, "{}", first.content);
    let first = parsed(&first);
    assert_eq!(first["status"], "awaiting_confirmation");
    assert_eq!(first["sent"], false);
    assert_eq!(first["confirm"], TOKEN);
    assert_eq!(first["preview"], letter);

    // The model cannot pass the token back in the turn that was gated.
    let same = run(
        &tools(&fake.socket, 1, Origin::TopLevelOwner),
        "mail_send",
        confirmed.clone(),
    );
    assert_eq!(parsed(&same)["status"], "awaiting_confirmation");
    assert_eq!(fake.done(), Vec::<Value>::new());

    let next = run(
        &tools(&fake.socket, 2, Origin::TopLevelOwner),
        "mail_send",
        confirmed,
    );
    assert_eq!(parsed(&next)["sent"], true);
    let calls = fake.calls();
    assert_eq!(
        calls[2],
        json!({"tool": "mail_send", "args": letter, "turn": "7:2", "confirm": TOKEN}),
        "confirm travels beside the arguments, not in them"
    );
    assert_eq!(fake.done().len(), 1);
}

#[test]
fn a_token_outside_the_owners_own_turn_is_refused_before_anything_connects() {
    let dir = Scratch::new();
    let fake = FakeAssistant::start(&dir.0);
    let input = json!({"id": "m1", "confirm": TOKEN});
    let output = run(&tools(&fake.socket, 2, Origin::Other), "mail_trash", input);
    assert!(output.is_error);
    assert!(
        output.content.contains("only on the owner's own message"),
        "{}",
        output.content
    );
    let bad = json!({"id": "m1", "confirm": "yes"});
    let output = run(
        &tools(&fake.socket, 2, Origin::TopLevelOwner),
        "mail_trash",
        bad,
    );
    assert!(output.is_error, "{}", output.content);
    assert_eq!(fake.calls(), Vec::<Value>::new());
}

#[test]
fn a_refusal_of_the_runner_reaches_the_model_as_an_error() {
    let dir = Scratch::new();
    let fake = FakeAssistant::start(&dir.0);
    let output = run(
        &tools(&fake.socket, 1, Origin::TopLevelOwner),
        "mail_read",
        json!({"id": "refused"}),
    );
    assert!(output.is_error);
    assert!(
        output.content.contains("may not make"),
        "{}",
        output.content
    );
}

#[test]
fn a_runner_that_is_not_running_is_named() {
    let dir = Scratch::new();
    let output = run(
        &tools(&dir.path("assistant.sock"), 3, Origin::TopLevelOwner),
        "calendar_events",
        json!({}),
    );
    assert!(output.is_error, "{}", output.content);
    assert!(
        output
            .content
            .contains("the connectors runner (paseka-connectors serve) is not running"),
        "{}",
        output.content
    );
}

#[test]
fn only_the_enabled_connectors_tools_are_offered_and_only_gated_ones_take_confirm() {
    let socket = Path::new("/nonexistent/assistant.sock");
    let broker = Broker::new(
        socket.to_path_buf(),
        Turn {
            session: 1,
            number: 1,
        },
        Origin::TopLevelOwner,
    );
    let definitions = |gmail, calendar| {
        let mut registry = Registry::new();
        let settings = Settings {
            socket: socket.to_path_buf(),
            gmail,
            calendar,
        };
        connectors::register(&mut registry, &settings, &broker).unwrap();
        registry.definitions()
    };
    let names = |gmail, calendar| -> Vec<String> {
        definitions(gmail, calendar)
            .into_iter()
            .map(|t| t.name)
            .collect()
    };
    assert_eq!(
        names(true, false),
        [
            "mail_search",
            "mail_read",
            "mail_draft",
            "mail_label",
            "mail_send",
            "mail_trash"
        ]
    );
    assert_eq!(
        names(false, true),
        ["calendar_events", "calendar_add", "calendar_delete"]
    );
    for tool in definitions(true, true) {
        let properties = tool.input_schema["properties"].as_object().unwrap();
        let gated = ["mail_send", "mail_trash", "calendar_delete"].contains(&tool.name.as_str());
        assert_eq!(properties.contains_key("confirm"), gated, "{}", tool.name);
        assert!(!properties.is_empty(), "{}", tool.name);
        for required in tool.input_schema["required"].as_array().unwrap() {
            assert!(
                properties.contains_key(required.as_str().unwrap()),
                "{}: {required}",
                tool.name
            );
        }
        assert!(!tool.description.is_empty(), "{}", tool.name);
    }
}
