//! `paseka-plugin-fake`: the tests' scripted plugin program (C12), not released. It answers
//! `migrate` and `seed` with `{}`, `fake_context` with the request's context, face,
//! `on_behalf_of`, broker, secrets and subscribed types, `fake_call`
//! (`{"tool": ..., "args": {...}}`) by writing one `Call` line and answering the host's
//! `CallResult` as its result (without `args.tool`, the call of `call.json` in its store, its
//! `CallResult` added to `answers` there, or none without that file), `fake_emit` (`{"days": n}`)
//! with one `data.steps_day` event of 1000 steps per day, `fake_connect` (`{"connect": "host:port"}`) with the run's broker's
//! reply line, `fake_touch` by adding a line to `touched` in its store, `fake_keep` by adding the
//! line `{face, args, event}` to `kept` in its store, `fake_data` with the events of
//! `args.events` (without them, those of `events.json` in its store, or none without that file),
//! a `<name>_waiting` with the open questions of `waiting.json` in its store (none without that
//! file), `fake_days` (`{"from", "to", "today"}`) with the `days.json` in its store or, without
//! that file, C12 `Days` of `from` to `to` with one layer `fake` labelled `today <today>` whose one
//! cell is `to`'s, `fake_goals` (`{"day"}`) with C12 `GoalState` of `day` holding the items of
//! `goals.json` in its store (none without that file), and `fake_refuse` with a refusal.

#![forbid(unsafe_code)]

use std::fs::OpenOptions;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::ExitCode;

use serde_json::{Value, json};

fn main() -> ExitCode {
    let stdin = io::stdin();
    let mut lines = stdin.lock().lines();
    let Some(Ok(line)) = lines.next() else {
        return ExitCode::from(1);
    };
    let Ok(request) = serde_json::from_str::<Value>(&line) else {
        return ExitCode::from(1);
    };
    let mut out = io::stdout().lock();
    let tool = request["tool"].as_str().unwrap_or_default();
    let answered = match (request["op"].as_str(), tool) {
        (Some("call"), "fake_data") => match events_of(&request) {
            Ok(events) => Some(json!({
                "type": "response", "ok": true, "result": {}, "events": events,
            })),
            Err(_) => return ExitCode::from(1),
        },
        (Some("call"), "fake_refuse") => Some(json!({
            "type": "response", "ok": false,
            "refusal": {"code": "unavailable", "message": "the fake refuses"},
        })),
        _ => None,
    };
    if let Some(response) = answered {
        return match writeln!(out, "{response}").and_then(|()| out.flush()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::from(1),
        };
    }
    if (request["op"].as_str(), tool) == (Some("call"), "fake_emit") {
        let days = request["args"]["days"].as_u64().unwrap_or(0).min(366);
        let events: Vec<Value> = (0..days)
            .map(|i| {
                let day = format!("2025-{:02}-{:02}", i / 28 + 1, i % 28 + 1);
                let record =
                    json!({"source_ref": format!("fake:steps:{day}"), "day": day, "steps": 1_000});
                json!({"name": "data.steps_day", "day": day, "payload": {"records": [record]}})
            })
            .collect();
        let response = json!({"type": "response", "ok": true, "result": {}, "events": events});
        return match writeln!(out, "{response}").and_then(|()| out.flush()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::from(1),
        };
    }
    let result = match (request["op"].as_str(), tool) {
        (Some("call"), "fake_context") => context_of(&request),
        (Some("call"), "fake_connect") => broker_reply(&request),
        (Some("call"), "fake_touch") => {
            let path = Path::new(request["store"].as_str().unwrap_or_default()).join("touched");
            let touched = OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .and_then(|mut f| writeln!(f, "{}", request["face"]));
            if touched.is_err() {
                return ExitCode::from(1);
            }
            json!({})
        }
        (Some("call"), "fake_keep") => {
            let path = Path::new(request["store"].as_str().unwrap_or_default()).join("kept");
            let line = json!({
                "face": request["face"],
                "args": request["args"],
                "event": request["event"],
            });
            let kept = OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .and_then(|mut f| writeln!(f, "{line}"));
            if kept.is_err() {
                return ExitCode::from(1);
            }
            json!({})
        }
        (Some("call"), "fake_call") => match relay(&request, &mut out, &mut lines) {
            Ok(answer) => answer,
            Err(_) => return ExitCode::from(1),
        },
        (Some("call"), "fake_days") => match days_of(&request) {
            Ok(days) => days,
            Err(_) => return ExitCode::from(1),
        },
        (Some("call"), "fake_goals") => match goals_of(&request) {
            Ok(items) => json!({"day": request["args"]["day"], "items": items}),
            Err(_) => return ExitCode::from(1),
        },
        (Some("call"), t) if t.ends_with("_waiting") => match waiting_of(&request) {
            Ok(open) => json!({"open": open}),
            Err(_) => return ExitCode::from(1),
        },
        _ => json!({}),
    };
    let response = json!({"type": "response", "ok": true, "result": result});
    match writeln!(out, "{response}").and_then(|()| out.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::from(1),
    }
}

/// The events `fake_data` answers: `args.events`, else those of `events.json` in the store.
fn events_of(request: &Value) -> io::Result<Value> {
    if !request["args"]["events"].is_null() {
        return Ok(request["args"]["events"].clone());
    }
    let store = Path::new(request["store"].as_str().unwrap_or_default());
    match std::fs::read_to_string(store.join("events.json")) {
        Ok(text) => Ok(serde_json::from_str(&text)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Value::Null),
        Err(e) => Err(e),
    }
}

/// The open questions a `<name>_waiting` answers: those of `waiting.json` in the store, or none
/// without that file.
fn waiting_of(request: &Value) -> io::Result<Value> {
    let store = Path::new(request["store"].as_str().unwrap_or_default());
    match std::fs::read_to_string(store.join("waiting.json")) {
        Ok(text) => Ok(serde_json::from_str(&text)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(json!([])),
        Err(e) => Err(e),
    }
}

/// The goal items `fake_goals` answers: those of `goals.json` in the store, or none without that
/// file.
fn goals_of(request: &Value) -> io::Result<Value> {
    let store = Path::new(request["store"].as_str().unwrap_or_default());
    match std::fs::read_to_string(store.join("goals.json")) {
        Ok(text) => Ok(serde_json::from_str(&text)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(json!([])),
        Err(e) => Err(e),
    }
}

/// The answer of `fake_days`: the `days.json` in the store, or without that file the days of
/// `args.from` to `args.to` with one layer `fake` holding one `open` cell of `args.today`.
fn days_of(request: &Value) -> io::Result<Value> {
    let store = Path::new(request["store"].as_str().unwrap_or_default());
    match std::fs::read_to_string(store.join("days.json")) {
        Ok(text) => Ok(serde_json::from_str(&text)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let args = &request["args"];
            let cell = json!({"day": args["to"], "state": "open"});
            let label = format!("today {}", args["today"].as_str().unwrap_or_default());
            let layer = json!({"id": "fake", "label": label, "unit": "", "days": [cell]});
            Ok(json!({"from": args["from"], "to": args["to"], "layers": [layer]}))
        }
        Err(e) => Err(e),
    }
}

/// The result of `fake_call`: the `CallResult` of the call of `args`, or of `call.json` in the
/// store (then also added to `answers` there), or `{}` without that file.
fn relay(
    request: &Value,
    out: &mut impl Write,
    lines: &mut impl Iterator<Item = io::Result<String>>,
) -> io::Result<Value> {
    let store = Path::new(request["store"].as_str().unwrap_or_default());
    let scripted = if request["args"]["tool"].is_string() {
        None
    } else {
        let Ok(text) = std::fs::read_to_string(store.join("call.json")) else {
            return Ok(json!({}));
        };
        Some(serde_json::from_str::<Value>(&text)?)
    };
    let asked = scripted.as_ref().unwrap_or(&request["args"]);
    let call = json!({"type": "call", "tool": asked["tool"], "args": asked["args"]});
    writeln!(out, "{call}")?;
    out.flush()?;
    let line = lines
        .next()
        .ok_or_else(|| io::Error::other("no CallResult"))??;
    let answer: Value = serde_json::from_str(&line)?;
    if scripted.is_some() {
        let mut kept = OpenOptions::new()
            .create(true)
            .append(true)
            .open(store.join("answers"))?;
        writeln!(kept, "{answer}")?;
    }
    Ok(answer)
}

/// The answer of `fake_context`: the request's fields a test reads back.
fn context_of(request: &Value) -> Value {
    json!({
        "context": request["context"],
        "face": request["face"],
        "on_behalf_of": request["on_behalf_of"],
        "event": request["event"],
        "broker": request["broker"],
        "secrets": request["secrets"],
        "subscribed": request["subscribed"],
    })
}

/// The reply line of the run's broker to `{"connect": args.connect}`, or the error as text.
fn broker_reply(request: &Value) -> Value {
    let Some(path) = request["broker"].as_str() else {
        return json!("no broker");
    };
    let asked = json!({"connect": request["args"]["connect"]});
    let reply = UnixStream::connect(path).and_then(|mut stream| {
        writeln!(stream, "{asked}")?;
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line)?;
        Ok(line)
    });
    match reply {
        Ok(line) => serde_json::from_str(&line).unwrap_or(Value::String(line)),
        Err(e) => json!(e.to_string()),
    }
}
