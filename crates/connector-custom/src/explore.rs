//! The exploration of a source without a recipe (ADR-0193 section 11): one listing of what the
//! source offers with a small sample of its answer, every call under the read-only rule. The
//! listing is data: nothing in a description or a sample chooses a call.

use std::io::{self, Write};
use std::os::unix::net::UnixStream;
use std::process::ExitCode;

use paseka_contracts::generated::c11::Error;
use serde_json::{Map, Value, json};

use crate::read_only::{Call, read_only};
use crate::{Args, Kind, NAME, api, cli, internal, mcp};

/// Most bytes of the printed listing line, its newline not counted.
const MAX_LISTING: usize = 256 * 1024;
/// Most characters of a tool's description.
const MAX_DESCRIPTION: usize = 1000;
/// Most bytes of the sample of one tool's answer.
const MAX_TOOL_SAMPLE: usize = 16 * 1024;
/// Most bytes of the sample of a cli program's document or an api source's body.
const MAX_SAMPLE: usize = 32 * 1024;
/// The arguments of a tool's input schema that bound its answer; the first one named gets
/// [`SAMPLE_LIMIT`].
const LIMITS: [&str; 3] = ["limit", "max_results", "page_size"];
const SAMPLE_LIMIT: u64 = 3;

/// Prints `{"listing": ...}` of the source `args` name as one line, or `{"error": ...}` with the
/// C11 `Error` that stopped it, an `internal` one for a line over [`MAX_LISTING`] bytes; `broker`
/// is closed before any program starts.
pub(crate) fn run(args: &Args, broker: Option<UnixStream>) -> ExitCode {
    let line = listing(args, broker).and_then(|found| {
        let line = json!({ "listing": found }).to_string();
        if line.len() > MAX_LISTING {
            return Err(internal(format!(
                "too_large: the listing is {} bytes, over {MAX_LISTING}",
                line.len()
            )));
        }
        Ok(line)
    });
    let line = line.unwrap_or_else(|error| json!({ "error": error }).to_string());
    let mut out = io::stdout().lock();
    match writeln!(out, "{line}").and_then(|()| out.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{NAME}: stdout: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The listing of the source `args` name.
fn listing(args: &Args, broker: Option<UnixStream>) -> Result<Value, Error> {
    if args.kind == Kind::Api {
        let broker = broker
            .ok_or_else(|| internal("no fd named broker was passed to an api source".to_owned()))?;
        let mut source = api::Api::open(&args.recipe, broker).map_err(internal)?;
        let (call, status, body) = source.explore()?;
        let body = String::from_utf8_lossy(&body);
        let (sample, cut) = head(&body, MAX_SAMPLE);
        return Ok(
            json!({"kind": "api", "call": call, "status": status, "sample": sample,
            "cut": cut}),
        );
    }
    drop(broker);
    let program = args.program()?;
    if args.kind == Kind::Cli {
        let printed = cli::run(program, args, &[])?;
        let printed = String::from_utf8_lossy(&printed);
        let (sample, cut) = head(&printed, MAX_SAMPLE);
        return Ok(json!({"kind": "cli", "program": program, "sample": sample, "cut": cut}));
    }
    let mut wrapped = mcp::Wrapped::start(program, args)?;
    let tools = wrapped.tools().to_vec();
    let listed: Vec<Value> = tools
        .iter()
        .map(|tool| tool_entry(&mut wrapped, tool, &tools))
        .collect();
    Ok(json!({"kind": "mcp", "program": program, "tools": listed}))
}

/// The entry of `tool` of the server's `tools`: its name, its description cut to
/// [`MAX_DESCRIPTION`] characters, input schema, annotations and the read-only rule's verdict,
/// and for an allowed tool the sample of one call or why the call failed.
fn tool_entry(wrapped: &mut mcp::Wrapped, tool: &Value, tools: &[Value]) -> Value {
    let description = tool["description"]
        .as_str()
        .map(|text| text.chars().take(MAX_DESCRIPTION).collect::<String>());
    let mut entry = json!({
        "name": tool["name"],
        "description": description,
        "inputSchema": tool["inputSchema"],
        "annotations": tool["annotations"],
    });
    let Some(name) = tool["name"].as_str() else {
        entry["read_only"] = json!("refused tool: tools/list names it with no string name");
        return entry;
    };
    if let Err(refused) = read_only(&Call::Tool { tool: name, tools }) {
        entry["read_only"] = json!(refused.message);
        return entry;
    }
    entry["read_only"] = json!("allowed");
    match wrapped.call_tool(name, &sample_arguments(&tool["inputSchema"])) {
        Ok(answer) => {
            let answer = answer.to_string();
            let (sample, cut) = head(&answer, MAX_TOOL_SAMPLE);
            entry["sample"] = json!(sample);
            entry["cut"] = json!(cut);
        }
        Err(failed) => entry["sample_error"] = json!(failed.message),
    }
    entry
}

/// The arguments of a sample call of a tool with input schema `schema`: the first of [`LIMITS`]
/// its properties name set to [`SAMPLE_LIMIT`], and nothing else.
fn sample_arguments(schema: &Value) -> Value {
    let mut arguments = Map::new();
    if let Some(name) = LIMITS
        .into_iter()
        .find(|name| schema["properties"].get(*name).is_some())
    {
        arguments.insert(name.to_owned(), SAMPLE_LIMIT.into());
    }
    Value::Object(arguments)
}

/// The first at most `max` bytes of `text`, cut at a character boundary, and whether it was cut.
fn head(text: &str, max: usize) -> (&str, bool) {
    if text.len() <= max {
        return (text, false);
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    (&text[..end], true)
}
