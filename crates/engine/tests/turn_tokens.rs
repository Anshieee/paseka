//! The turn-context token counter `turn-tokens`: its report on the committed synthetic inputs,
//! the same bytes on a second run, each part following what the engine puts in the turn, the
//! counted request against the first one the loop sends, and its refusal of bad input.

#![allow(missing_docs, clippy::unwrap_used)]

mod agent_setup;
mod fake_gateway;
mod turn_inputs;

use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use std::time::Duration;

use agent_setup::agent;
use fake_gateway::{FakeGateway, Scratch, request, text_step, turns};
use paseka_contracts::generated::c4g::Role;
use paseka_engine::agent::{Agent, Template, ThreadSleeper, text_message};
use paseka_engine::gateway::Client;
use paseka_engine::policy::{Chain, Origin};
use paseka_engine::prompt::garden::render_recall;
use paseka_engine::tools::Interrupt;
use paseka_engine::turn_tokens::{Setup, inputs};
use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_turn-tokens");

fn turn_tokens(args: &[&Path]) -> Output {
    Command::new(BIN).args(args).output().unwrap()
}

fn report(inputs: &Path, out: &Path) -> Output {
    turn_tokens(&[Path::new("--inputs"), inputs, Path::new("--out"), out])
}

/// The parts of an entry in the order the report writes them.
const PARTS: [&str; 5] = ["system", "tools", "memory", "history", "message"];

fn part(entry: &Value, name: &str) -> u64 {
    entry["parts"][name].as_u64().unwrap()
}

#[test]
fn the_committed_inputs_report_parts_that_add_up_and_a_second_run_prints_the_same_bytes() {
    let scratch = Scratch::new();
    let (first, second) = (scratch.path("first.json"), scratch.path("second.json"));
    for out in [&first, &second] {
        let run = report(Path::new(turn_inputs::FIXTURE), out);
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
    }
    let bytes = fs::read(&first).unwrap();
    assert_eq!(bytes, fs::read(&second).unwrap());

    let text = String::from_utf8(bytes).unwrap();
    assert!(
        text.starts_with(
            "{\"kind\": \"turn-context-tokens\", \"version\": 1, \"estimator\": \
             \"request_tokens_rough\", \"inputs\": [{\"id\": \"history-en\", \"tokens\": "
        ),
        "{text}"
    );
    let report: Value = serde_json::from_str(&text).unwrap();
    let entries = report["inputs"].as_array().unwrap();
    let ids: Vec<&str> = entries.iter().map(|e| e["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["history-en", "memory-ru", "short-en", "short-ru"]);
    for entry in entries {
        let parts = entry["parts"].as_object().unwrap();
        assert_eq!(parts.len(), PARTS.len(), "{entry}");
        let layout = PARTS
            .map(|name| format!("\"{name}\": {}", part(entry, name)))
            .join(", ");
        let written = format!(
            "{{\"id\": {}, \"tokens\": {}, \"parts\": {{{layout}}}}}",
            entry["id"], entry["tokens"]
        );
        assert!(text.contains(&written), "{written} in {text}");
        let sum: u64 = parts.values().map(|v| v.as_u64().unwrap()).sum();
        assert_eq!(entry["tokens"].as_u64(), Some(sum), "{entry}");
        for name in ["system", "tools", "message"] {
            assert!(part(entry, name) > 0, "{entry}");
        }
        assert_eq!(part(entry, "system"), part(&entries[0], "system"));
        assert_eq!(part(entry, "tools"), part(&entries[0], "tools"));
        let id = entry["id"].as_str().unwrap();
        assert_eq!(part(entry, "history") > 0, id == "history-en", "{entry}");
        assert_eq!(part(entry, "memory") > 0, id == "memory-ru", "{entry}");
    }
}

#[test]
fn an_archive_a_bot_name_or_a_longer_soul_moves_the_count_by_its_own_part() {
    let scratch = Scratch::new();
    let dir = turn_inputs::committed(&scratch, "inputs");
    let input = turn_inputs::read(&dir, "short-en");
    let before = Setup::read(&dir).unwrap().count(&input);
    let settings = dir.join("paseka.toml");
    let committed = fs::read_to_string(&settings).unwrap();

    let archive = format!("{committed}\n[memory]\nsocket = \"/run/paseka/memory.sock\"\n");
    fs::write(&settings, archive).unwrap();
    let archived = Setup::read(&dir).unwrap().count(&input);
    assert!(archived.tools > before.tools, "{before:?} {archived:?}");
    assert_eq!(
        archived.tokens - before.tokens,
        u64::try_from(archived.tools - before.tools).unwrap()
    );
    assert_eq!(archived.system, before.system);

    fs::write(
        &settings,
        format!("{committed}\n[engine]\nbot_name = \"Wren\"\n"),
    )
    .unwrap();
    let named = Setup::read(&dir).unwrap().count(&input);
    assert!(named.system > before.system, "{before:?} {named:?}");
    assert_eq!(
        named.tokens - before.tokens,
        u64::try_from(named.system - before.system).unwrap()
    );
    assert_eq!(named.tools, before.tools);

    fs::write(&settings, committed).unwrap();
    let soul = dir.join("SOUL.md");
    let mut text = fs::read_to_string(&soul).unwrap();
    text.push_str("Keep every answer under three sentences unless the owner asks for more.\n");
    fs::write(&soul, text).unwrap();
    let longer = Setup::read(&dir).unwrap().count(&input);
    assert!(longer.system > before.system, "{before:?} {longer:?}");
    assert_eq!(
        longer.tokens - before.tokens,
        u64::try_from(longer.system - before.system).unwrap()
    );
    assert_eq!(longer.tools, before.tools);
}

#[test]
fn a_recalled_fact_counts_as_memory_and_an_earlier_message_as_history() {
    let scratch = Scratch::new();
    let dir = turn_inputs::committed(&scratch, "inputs");
    let setup = Setup::read(&dir).unwrap();
    let mut input = turn_inputs::input("When is the plumber coming?");
    turn_inputs::write(&dir, "plain", &input.to_string());
    input["memory"] = json!([turn_inputs::fact(
        "The plumber comes on Monday at 10:00.",
        "plumber"
    )]);
    turn_inputs::write(&dir, "recalled", &input.to_string());
    input["memory"] = json!([]);
    input["history"] = json!([{
        "role": "assistant",
        "content": [{"type": "text", "text": "The plumber comes on Monday at 10:00."}],
    }]);
    turn_inputs::write(&dir, "followed", &input.to_string());

    let plain = setup.count(&turn_inputs::read(&dir, "plain"));
    assert_eq!((plain.memory, plain.history), (0, 0));
    let recalled = setup.count(&turn_inputs::read(&dir, "recalled"));
    assert!(recalled.memory > 0);
    assert_eq!(
        (recalled.message, recalled.history),
        (plain.message, plain.history)
    );
    let followed = setup.count(&turn_inputs::read(&dir, "followed"));
    assert!(followed.history > 0);
    assert_eq!(
        (followed.message, followed.memory),
        (plain.message, plain.memory)
    );
}

#[test]
fn the_counted_request_is_the_first_request_the_loop_sends() {
    let scratch = Scratch::new();
    let dir = turn_inputs::committed(&scratch, "inputs");
    let setup = Setup::read(&dir).unwrap();
    for input in inputs(&dir).unwrap() {
        let fake = FakeGateway::start(vec![text_step("Done.")]);
        let client = Client::new(
            fake.socket(),
            Duration::from_secs(2),
            Duration::from_secs(2),
        );
        let template = Template {
            route: "main".into(),
            system: Some(setup.system.clone()),
            max_tokens: 1024,
            effort: None,
            session_key: None,
            cache: None,
        };
        let mut history = input.history.clone();
        history.push(text_message(Role::User, &input.message));
        let context = render_recall(&input.memory);
        let mut chain = Chain::default();
        let outcome = Agent {
            batch_timeout: None,
            origin: Origin::TopLevelOwner,
            context: context.as_deref(),
            ..agent(&client, &setup.tools, &mut chain, &scratch.0, &template)
        }
        .run(
            &history,
            &|step: usize| format!("step-{step}"),
            &Interrupt::new(),
            4,
            &mut ThreadSleeper,
        );
        assert_eq!(outcome.answer().as_deref(), Some("Done."), "{}", input.id);
        let sent = request(&turns(&fake)[0]);
        let counted = setup.request(&input);
        assert_eq!(
            (sent.system, sent.messages, sent.tools),
            (counted.system, counted.messages, counted.tools),
            "{}",
            input.id
        );
    }
}

/// Spoils a copy of the committed inputs directory.
type Spoil = Box<dyn Fn(&Path)>;

/// Each bad input: its name, how it spoils a copy of the committed inputs and the words its
/// error line holds.
fn bad_inputs() -> Vec<(&'static str, Spoil, &'static str)> {
    vec![
        (
            "missing",
            Box::new(|dir: &Path| fs::remove_dir_all(dir).unwrap()),
            "missing: No such file or directory",
        ),
        (
            "no-inputs",
            Box::new(|dir: &Path| {
                for entry in fs::read_dir(dir).unwrap() {
                    let path = entry.unwrap().path();
                    if path.extension().is_some_and(|e| e == "json") {
                        fs::remove_file(path).unwrap();
                    }
                }
            }),
            "no-inputs: no *.json input",
        ),
        (
            "not-json",
            Box::new(|dir: &Path| turn_inputs::write(dir, "broken", "{\"message\": ")),
            "broken.json: EOF while parsing",
        ),
        (
            "no-memory",
            Box::new(|dir: &Path| {
                let input = json!({"message": "Hello?", "history": []});
                turn_inputs::write(dir, "short", &input.to_string());
            }),
            "short.json: no `memory`",
        ),
        (
            "unknown-key",
            Box::new(|dir: &Path| {
                let mut input = turn_inputs::input("Hello?");
                input["images"] = json!([]);
                turn_inputs::write(dir, "extra", &input.to_string());
            }),
            "extra.json: unknown key `images`",
        ),
        (
            "blank-message",
            Box::new(|dir: &Path| {
                turn_inputs::write(dir, "blank", &turn_inputs::input(" \n").to_string());
            }),
            "blank.json: `message` is not a non-blank string",
        ),
        (
            "bad-history",
            Box::new(|dir: &Path| {
                let mut input = turn_inputs::input("Hello?");
                input["history"] = json!([{"role": "owner", "content": []}]);
                turn_inputs::write(dir, "history", &input.to_string());
            }),
            "history.json: `history`: unknown variant `owner`",
        ),
        (
            "unfit-memory",
            Box::new(|dir: &Path| {
                let mut input = turn_inputs::input("Hello?");
                let long = "x".repeat(400);
                input["memory"] = json!([turn_inputs::fact(&long, "someone")]);
                turn_inputs::write(dir, "long", &input.to_string());
            }),
            "long.json: no fact of `memory` fits the recall",
        ),
        (
            "no-soul",
            Box::new(|dir: &Path| fs::remove_file(dir.join("SOUL.md")).unwrap()),
            "system prompt: SOUL.md",
        ),
        (
            "no-host",
            Box::new(|dir: &Path| fs::remove_file(dir.join("host.txt")).unwrap()),
            "host.txt: No such file or directory",
        ),
        (
            "bad-host",
            Box::new(|dir: &Path| {
                fs::write(
                    dir.join("host.txt"),
                    "system: Linux (6.8.0)\nhome: /srv/owner\n",
                )
                .unwrap();
            }),
            "host.txt: no `cwd`",
        ),
        (
            "bad-settings",
            Box::new(|dir: &Path| {
                fs::write(dir.join("paseka.toml"), "[engine]\nlanguage = \"xx\"\n").unwrap();
            }),
            "paseka.toml: ",
        ),
    ]
}

#[test]
fn bad_input_exits_1_with_one_line_naming_it_and_writes_no_report() {
    let scratch = Scratch::new();
    let out = scratch.path("report.json");
    for (name, spoil, expected) in bad_inputs() {
        let dir = turn_inputs::committed(&scratch, name);
        spoil(&dir);
        let run = report(&dir, &out);
        let stderr = String::from_utf8(run.stderr).unwrap();
        assert_eq!(run.status.code(), Some(1), "{name}: {stderr}");
        assert!(stderr.starts_with("turn-tokens: "), "{name}: {stderr}");
        assert!(stderr.contains(expected), "{name}: {stderr}");
        assert_eq!(stderr.lines().count(), 1, "{name}: {stderr}");
        assert!(!out.exists(), "{name}");
    }
}

#[test]
fn a_missing_or_repeated_flag_is_a_usage_error() {
    let scratch = Scratch::new();
    let out = scratch.path("report.json");
    let fixture = Path::new(turn_inputs::FIXTURE);
    for args in [
        vec![],
        vec![Path::new("--inputs"), fixture],
        vec![
            Path::new("--inputs"),
            fixture,
            Path::new("--inputs"),
            fixture,
            Path::new("--out"),
            out.as_path(),
        ],
    ] {
        let run = turn_tokens(&args);
        assert_eq!(run.status.code(), Some(2), "{args:?}");
        assert!(
            String::from_utf8_lossy(&run.stderr).starts_with("usage: turn-tokens"),
            "{args:?}"
        );
        assert!(!out.exists());
    }
}
