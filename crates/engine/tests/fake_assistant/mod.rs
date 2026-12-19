//! A fake of the connectors runner's assistant socket (ADR-0194) for the engine's tests: it
//! reads one C11 `AssistantCall` a connection, records it, and answers like the runner with a
//! fictional mailbox, a gate and its one fixed token.

#![allow(dead_code, missing_docs, clippy::unwrap_used)]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;

use serde_json::{Value, json};

/// The token every gated answer carries.
pub(crate) const TOKEN: &str = "0123456789abcdef0123456789abcdef";
/// The subject of the bank's letter.
pub(crate) const BANK_SUBJECT: &str = "Your December statement";

#[derive(Default)]
struct State {
    calls: Vec<Value>,
    /// The tool, arguments and turn the gate holds.
    pending: Option<(String, Value, String)>,
    done: Vec<Value>,
}

/// The fake on `dir/assistant.sock`.
pub(crate) struct FakeAssistant {
    pub(crate) socket: PathBuf,
    state: Arc<Mutex<State>>,
}

impl FakeAssistant {
    pub(crate) fn start(dir: &Path) -> Self {
        let socket = dir.join("assistant.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let state = Arc::new(Mutex::new(State::default()));
        let shared = Arc::clone(&state);
        thread::spawn(move || {
            for conn in listener.incoming().flatten() {
                let mut line = String::new();
                if BufReader::new(&conn).read_line(&mut line).unwrap_or(0) == 0 {
                    continue;
                }
                let call: Value = serde_json::from_str(&line).unwrap();
                let reply = answer(&mut shared.lock().unwrap(), &call);
                let _ = writeln!(&conn, "{reply}");
            }
        });
        Self { socket, state }
    }

    /// Every call line read, in order.
    pub(crate) fn calls(&self) -> Vec<Value> {
        self.state.lock().unwrap().calls.clone()
    }

    /// The gated calls that went through.
    pub(crate) fn done(&self) -> Vec<Value> {
        self.state.lock().unwrap().done.clone()
    }
}

/// The runner's answer to `call`.
fn answer(state: &mut State, call: &Value) -> Value {
    state.calls.push(call.clone());
    let tool = call["tool"].as_str().unwrap().to_owned();
    let (args, turn) = (
        call["args"].clone(),
        call["turn"].as_str().unwrap().to_owned(),
    );
    if args["id"] == "refused" {
        return json!({"error": "the assistant may not make gmail.messages.get (read)"});
    }
    let result = match tool.as_str() {
        "mail_search" => {
            return json!({"untrusted": true, "result": {"messages": [{
                "id": "m1", "from": "Example Bank <statements@bank.example.invalid>",
                "subject": BANK_SUBJECT, "snippet": "Your statement is ready"}]}});
        }
        "mail_read" => {
            return json!({"untrusted": true, "result": {"id": "m1", "subject": BANK_SUBJECT,
                "text": "Balance: 100.00", "attachments": ["statement.pdf"]}});
        }
        "mail_draft" => json!({"success": true, "draft_id": "r1", "sent": false}),
        "mail_label" => json!({"success": true, "id": args["id"]}),
        "calendar_events" => return json!({"untrusted": true, "result": {"events": []}}),
        "calendar_add" => json!({"success": true, "event_id": "e1"}),
        "mail_send" | "mail_trash" | "calendar_delete" => {
            let held = (tool.clone(), args.clone());
            let passes = call["confirm"] == TOKEN
                && state
                    .pending
                    .as_ref()
                    .is_some_and(|(t, a, at)| (t, a) == (&held.0, &held.1) && *at != turn);
            if passes {
                state.pending = None;
                state.done.push(call.clone());
                json!({"success": true, "sent": true, "message_id": "s1"})
            } else {
                state.pending = Some((tool, args.clone(), turn));
                json!({"success": false, "status": "awaiting_confirmation", "sent": false,
                       "confirm": TOKEN, "preview": args,
                       "note": "Nothing was sent or changed: this needs the owner's confirmation."})
            }
        }
        other => return json!({"error": format!("no tool {other}")}),
    };
    json!({"result": result})
}
