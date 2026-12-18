//! `paseka-connector-mcp-synthetic`, the synthetic ready MCP server and CLI program the wrapper's
//! tests and CI wrap. As a server it serves `tools/list` and the tool `list_records` with
//! arguments `after` and `limit` over stdio and answers `{"records": [...]}` as its
//! `structuredContent` and as JSON text; another tool's call gets an empty result.
//!
//! - `--calls FILE`: appends one line per request it gets to FILE: its method, and after a space
//!   the tool's name for `tools/call`.
//! - `--tools FILE`: its `tools/list` answers the JSON array in FILE, read at start; without it
//!   `list_records` annotated `readOnlyHint` and `send_message` annotated `destructiveHint`.
//! - `--count N`: records `n` from 1 to `N`, `{"id": "item-n", "seq": n, "body": "synthetic item
//!   n"}`, the same records as the test connector's items; `after` is the last `seq` delivered.
//! - `--entries FILE`: the JSON array in FILE, whole, whatever `after` and `limit` say.
//! - `--report`: one record whose `body` names its environment variables and its fds from 3.
//! - `--error FILE`: an `isError` result with the JSON in FILE as `structuredContent`.
//! - `--fail exit|garbage|rpc-error|tool-error`: its answer to `list_records` is an exit with
//!   status 3, a line that is not JSON, a JSON-RPC error or an `isError` result with text only.
//!
//! With `--cli` first it is a CLI program: `--cli [--calls FILE] --count N [--after A] [--limit L]`
//! appends `run` to FILE, prints the records after `A`, at most `L`, as one JSON document
//! `{"records": [...]}` and exits.

use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, Write};
use std::process::ExitCode;

use serde_json::{Value, json};

enum Records {
    Count(u64),
    Entries(Value),
    Report,
    Error(Value),
    ToolError,
}

/// What the server answers `list_records`.
enum Mode {
    Serve(Records),
    Fail(Fail),
}

/// An answer to `list_records` that is no result.
enum Fail {
    Exit,
    Garbage,
    RpcError,
}

/// The options both forms share.
struct Options {
    calls: Option<String>,
    tools: Value,
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (cli, args) = match args.split_first() {
        Some((first, rest)) if first == "--cli" => (true, rest),
        _ => (false, args.as_slice()),
    };
    let done = options(args).and_then(|(options, rest)| {
        if cli {
            print_records(&options, rest)
        } else {
            serve(&options, &mode(rest)?)
        }
    });
    match done {
        Ok(code) => code,
        Err(e) => {
            eprintln!("paseka-connector-mcp-synthetic: {e}");
            ExitCode::from(2)
        }
    }
}

/// The shared options at the start of `args` and the arguments after them.
fn options(mut args: &[String]) -> Result<(Options, &[String]), String> {
    let mut options = Options {
        calls: None,
        tools: json!([
            {"name": "list_records", "inputSchema": {"type": "object"},
                "annotations": {"readOnlyHint": true}},
            {"name": "send_message", "inputSchema": {"type": "object"},
                "annotations": {"destructiveHint": true}},
        ]),
    };
    loop {
        match args {
            [flag, file, rest @ ..] if flag == "--calls" => {
                options.calls = Some(file.clone());
                args = rest;
            }
            [flag, file, rest @ ..] if flag == "--tools" => {
                options.tools = read(file)?;
                args = rest;
            }
            _ => return Ok((options, args)),
        }
    }
}

fn read(path: &str) -> Result<Value, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("{path}: {e}"))
}

fn mode(args: &[String]) -> Result<Mode, String> {
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["--count", n] => n
            .parse()
            .map(|n| Mode::Serve(Records::Count(n)))
            .map_err(|e| format!("--count {n}: {e}")),
        ["--entries", path] => read(path).map(|v| Mode::Serve(Records::Entries(v))),
        ["--report"] => Ok(Mode::Serve(Records::Report)),
        ["--error", path] => read(path).map(|v| Mode::Serve(Records::Error(v))),
        ["--fail", "exit"] => Ok(Mode::Fail(Fail::Exit)),
        ["--fail", "garbage"] => Ok(Mode::Fail(Fail::Garbage)),
        ["--fail", "rpc-error"] => Ok(Mode::Fail(Fail::RpcError)),
        ["--fail", "tool-error"] => Ok(Mode::Serve(Records::ToolError)),
        _ => Err(format!("unknown arguments {args:?}")),
    }
}

/// Appends `line` to the calls file of `options`, when it names one.
fn record(options: &Options, line: &str) -> Result<(), String> {
    let Some(path) = &options.calls else {
        return Ok(());
    };
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut file| writeln!(file, "{line}"))
        .map_err(|e| format!("{path}: {e}"))
}

/// The CLI form: the records `args` select as one JSON document on stdout.
fn print_records(options: &Options, args: &[String]) -> Result<ExitCode, String> {
    record(options, "run")?;
    let mut count = None;
    let mut arguments = json!({"after": null, "limit": 100});
    let mut rest = args;
    while let [flag, value, tail @ ..] = rest {
        match flag.as_str() {
            "--count" => count = Some(value.parse().map_err(|e| format!("--count {value}: {e}"))?),
            "--after" => arguments["after"] = json!(value),
            "--limit" => {
                arguments["limit"] = json!(
                    value
                        .parse::<u64>()
                        .map_err(|e| format!("--limit {value}: {e}"))?
                );
            }
            _ => return Err(format!("unknown argument {flag}")),
        }
        rest = tail;
    }
    if !rest.is_empty() {
        return Err(format!("unknown arguments {rest:?}"));
    }
    let count = count.ok_or("--cli needs --count")?;
    let listed = list(&Records::Count(count), &arguments);
    let mut out = io::stdout().lock();
    writeln!(out, "{}", listed["structuredContent"])
        .and_then(|()| out.flush())
        .map_err(|e| format!("stdout: {e}"))?;
    Ok(ExitCode::SUCCESS)
}

/// The server form until stdin ends.
fn serve(options: &Options, mode: &Mode) -> Result<ExitCode, String> {
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let Ok(message) = line.map(|line| serde_json::from_str::<Value>(&line)) else {
            return Ok(ExitCode::FAILURE);
        };
        let Ok(message) = message else {
            return Ok(ExitCode::FAILURE);
        };
        let Some(id) = message.get("id") else {
            continue;
        };
        let params = &message["params"];
        let method = message["method"].as_str().unwrap_or_default();
        match (method, params["name"].as_str()) {
            ("tools/call", Some(tool)) => record(options, &format!("{method} {tool}"))?,
            _ => record(options, method)?,
        }
        let answer = match method {
            "initialize" => reply(
                id,
                &json!({
                    "protocolVersion": "2025-11-25",
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "synthetic", "version": "0.0.1"},
                }),
            ),
            "tools/list" => reply(id, &json!({"tools": options.tools})),
            "tools/call" if params["name"] == "list_records" => match mode {
                Mode::Fail(Fail::Exit) => return Ok(ExitCode::from(3)),
                Mode::Fail(Fail::Garbage) => "not json".to_owned(),
                Mode::Fail(Fail::RpcError) => rpc_error(id, -32603, "synthetic failure"),
                Mode::Serve(records) => reply(id, &list(records, &params["arguments"])),
            },
            "tools/call" => reply(id, &json!({"content": []})),
            _ => rpc_error(id, -32601, "Method not found"),
        };
        if writeln!(out, "{answer}")
            .and_then(|()| out.flush())
            .is_err()
        {
            return Ok(ExitCode::FAILURE);
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// The result of `list_records` with `arguments`.
fn list(records: &Records, arguments: &Value) -> Value {
    let entries = match records {
        Records::Count(count) => {
            let after = match &arguments["after"] {
                Value::Null => 0,
                Value::String(after) => match after.parse::<u64>() {
                    Ok(after) => after,
                    Err(_) => return tool_error("after is not a record number"),
                },
                _ => return tool_error("after is not a string"),
            };
            let limit = arguments["limit"].as_u64().unwrap_or(100);
            let last = after.saturating_add(limit).min(*count);
            (after + 1..=last)
                .map(|n| json!({"id": format!("item-{n}"), "seq": n, "body": format!("synthetic item {n}")}))
                .collect()
        }
        Records::Entries(entries) => entries.clone(),
        Records::Report => {
            let mut names: Vec<String> = std::env::vars_os()
                .map(|(name, _)| name.to_string_lossy().into_owned())
                .collect();
            names.sort();
            let fds: Vec<String> = (3..16)
                .filter_map(|fd| {
                    let target = fs::read_link(format!("/proc/self/fd/{fd}")).ok()?;
                    Some(format!("{fd} {}", target.display()))
                })
                .collect();
            json!([{"id": "report", "seq": 1,
                "body": format!("env {}; fds {}", names.join(","), fds.join(","))}])
        }
        Records::Error(error) => {
            return json!({
                "content": [{"type": "text", "text": "synthetic error"}],
                "structuredContent": error,
                "isError": true,
            });
        }
        Records::ToolError => return tool_error("upstream answered 503"),
    };
    let content = json!({"records": entries});
    json!({
        "content": [{"type": "text", "text": content.to_string()}],
        "structuredContent": content,
    })
}

fn tool_error(text: &str) -> Value {
    json!({"content": [{"type": "text", "text": text}], "isError": true})
}

fn reply(id: &Value, result: &Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string()
}

fn rpc_error(id: &Value, code: i64, message: &str) -> String {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}).to_string()
}
