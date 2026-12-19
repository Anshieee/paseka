//! The mail eval of the engine (ADR-0194, issue #1019): the owner asks in Russian to send a
//! letter and to find the bank's letter, `paseka-engine serve` runs the real turns with the
//! model replayed from `fixtures/mail-eval/cases.json`, and the mail tools call the fake
//! assistant socket of the connectors runner. Each turn is checked against the case: the tools
//! offered, what each tool result shows the model, the tools called on the runner's socket in
//! order, and how many letters went out. A letter goes out only from the owner's next message
//! with the token.

#![allow(missing_docs, clippy::unwrap_used)]

mod c6_wire;
mod fake_assistant;
mod fake_gateway;

use std::fs;
use std::path::Path;

use c6_wire::{Engine, OWNER, ended, start, submit};
use fake_assistant::FakeAssistant;
use fake_gateway::{Answer, FakeGateway, Scratch, call, request, text_step, tool_step, turns};
use paseka_contracts::generated::c4g::{BlockType, TurnRequest};
use serde_json::{Value, json};

/// The cases of the set.
fn cases() -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mail-eval/cases.json");
    let bytes = fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let set: Value = serde_json::from_slice(&bytes).unwrap();
    set["cases"].as_array().unwrap().clone()
}

/// The model's answers of `turns`, in order: a step that calls a tool or a final text.
fn script(turns: &[Value]) -> Vec<Answer> {
    let mut script = Vec::new();
    for turn in turns {
        for (n, step) in turn["steps"].as_array().unwrap().iter().enumerate() {
            script.push(match (&step["call"], step["text"].as_str()) {
                (Value::Object(c), None) => tool_step(vec![call(
                    &format!("call-{}-{n}", script.len()),
                    c["name"].as_str().unwrap(),
                    c["input"].clone(),
                )]),
                (Value::Null, Some(text)) => text_step(text),
                _ => panic!("a step is a call or a text: {step}"),
            });
        }
    }
    script
}

/// `serve` against `fake` in `dir` with `main_channel = "telegram"` and the connectors runner's
/// sockets in `dir/run`, Gmail and Calendar enabled.
fn serve(fake: &FakeGateway, dir: &Scratch) -> Engine {
    let config = c6_wire::config(&dir.0, fake.socket(), &dir.path("c6.sock"));
    let text = format!(
        "{}main_channel = \"telegram\"\n\n[connectors]\nrun_dir = \"{}\"\nenabled = \"gmail, calendar\"\n",
        fs::read_to_string(&config).unwrap(),
        dir.path("run").display()
    );
    fs::write(&config, text).unwrap();
    start(&dir.0, &config)
}

/// The names of the tools `request` offered.
fn offered(request: &TurnRequest) -> Vec<String> {
    request
        .tools
        .iter()
        .flatten()
        .map(|t| t.name.clone())
        .collect()
}

/// The last tool result `request` carries: the result of the one call of the step before it.
fn last_result(request: &TurnRequest) -> String {
    request
        .messages
        .iter()
        .flat_map(|m| &m.content)
        .filter(|b| b.r#type == BlockType::ToolResult)
        .filter_map(|b| b.content.clone())
        .collect::<Vec<_>>()
        .pop()
        .unwrap_or_else(|| panic!("no tool result in the request"))
}

/// The strings of the array `value`.
fn strings(value: &Value) -> Vec<&str> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap())
        .collect()
}

#[test]
fn the_mail_cases_offer_the_tools_gate_the_send_and_find_the_letter() {
    for case in cases() {
        let name = case["name"].as_str().unwrap();
        let case_turns = case["turns"].as_array().unwrap();
        let fake = FakeGateway::start(script(case_turns));
        let dir = Scratch::new();
        fs::create_dir(dir.path("run")).unwrap();
        let assistant = FakeAssistant::start(&dir.path("run"));
        let engine = serve(&fake, &dir);
        let (mut asked, mut seen_calls) = (0, 0);
        for (t, turn) in case_turns.iter().enumerate() {
            let submitted = submit(
                &engine.socket,
                &json!({"session": OWNER, "prompt": turn["prompt"], "channel": "telegram"}),
            );
            assert!(submitted.accepted, "{name} turn {t}");
            ended(&engine.socket, OWNER, &submitted.turn.unwrap());
            let sent = turns(&fake);
            let steps = turn["steps"].as_array().unwrap().len();
            assert_eq!(
                sent.len(),
                asked + steps,
                "{name} turn {t}: one request a step"
            );

            let first = request(&sent[asked]);
            let names = offered(&first);
            for tool in strings(&turn["offered"]) {
                assert!(
                    names.iter().any(|n| n == tool),
                    "{name} turn {t}: {tool} not offered: {names:?}"
                );
            }

            let wanted = turn["results"].as_array().unwrap();
            assert_eq!(
                wanted.len(),
                steps - 1,
                "{name} turn {t}: a result a tool step"
            );
            for (k, want) in wanted.iter().enumerate() {
                let got = last_result(&request(&sent[asked + k + 1]));
                for part in strings(want) {
                    assert!(
                        got.contains(part),
                        "{name} turn {t} step {k}: {part:?} not in {got}"
                    );
                }
            }

            let calls = assistant.calls();
            let called: Vec<&str> = calls[seen_calls..]
                .iter()
                .map(|c| c["tool"].as_str().unwrap())
                .collect();
            assert_eq!(called, strings(&turn["tools"]), "{name} turn {t}");
            for c in &calls[seen_calls..] {
                assert_eq!(
                    c["turn"].as_str().unwrap().split_once(':').unwrap().1,
                    (t + 1).to_string(),
                    "{name} turn {t}: each call names its turn"
                );
            }

            let letters = assistant
                .done()
                .iter()
                .filter(|c| c["tool"] == "mail_send")
                .count();
            assert_eq!(
                letters,
                usize::try_from(turn["letters_sent"].as_u64().unwrap()).unwrap(),
                "{name} turn {t}: letters that went out"
            );
            asked += steps;
            seen_calls = calls.len();
        }
    }
}
