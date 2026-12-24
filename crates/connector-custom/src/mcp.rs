//! The session with the user's MCP server: a child over stdio with a cleared environment,
//! initialized with its tools listed once, then one `tools/call` of the recipe's tool per page.

use std::io::{BufRead, BufReader, Read as _};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};

use paseka_contracts::generated::c11::{Error, Request};
use serde_json::{Map, Value, json};

use crate::read_only::{Call, read_only};
use crate::recipe::Recipe;
use crate::{Args, MAX_MESSAGE, NAME, PROTOCOL, VERSION, internal, rpc_error, unavailable};

/// Most pages of the server's `tools/list` read.
const MAX_TOOL_PAGES: usize = 64;

/// The wrapped server, a child over its stdin and stdout; dropping it kills it.
pub(crate) struct Wrapped {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    last_id: u64,
    /// The tools its `tools/list` answered in this session.
    tools: Vec<Value>,
}

impl Drop for Wrapped {
    fn drop(&mut self) {
        // Already exited is the only failure, and the wait reaps it either way.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Wrapped {
    /// Starts the server `program` with the arguments of `args`, initializes it and lists its
    /// tools.
    ///
    /// # Errors
    /// `internal` when it does not start, `source_unavailable` when it answers amiss.
    pub(crate) fn start(program: &str, args: &Args) -> Result<Self, Error> {
        let mut child = crate::child(program, &args.argv)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| internal(format!("{program}: {e}")))?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(internal("no pipes to the wrapped server".into()));
        };
        let mut wrapped = Self {
            child,
            stdin,
            stdout: BufReader::new(stdout),
            last_id: 0,
            tools: Vec::new(),
        };
        let initialize = json!({
            "protocolVersion": PROTOCOL,
            "capabilities": {},
            "clientInfo": {"name": NAME, "version": VERSION},
        });
        wrapped.call("initialize", &initialize)?;
        wrapped.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))?;
        wrapped.tools = wrapped.list_tools()?;
        Ok(wrapped)
    }

    /// Every tool of the server's `tools/list`, page after page.
    fn list_tools(&mut self) -> Result<Vec<Value>, Error> {
        let mut tools = Vec::new();
        let mut params = json!({});
        for _ in 0..MAX_TOOL_PAGES {
            let mut result = self.call("tools/list", &params)?;
            let Some(page) = result.get_mut("tools").and_then(Value::as_array_mut) else {
                return Err(unavailable(
                    "the wrapped server answered tools/list with no tools array".to_owned(),
                ));
            };
            tools.append(page);
            match result["nextCursor"].as_str() {
                Some(next) => params = json!({"cursor": next}),
                None => return Ok(tools),
            }
        }
        Err(unavailable(format!(
            "the wrapped server's tools/list runs past {MAX_TOOL_PAGES} pages"
        )))
    }

    /// The content of the recipe's tool's answer for the entries after the request's cursor:
    /// its `structuredContent`, else the JSON of its first text content.
    ///
    /// # Errors
    /// The read-only rule's refusal before any byte of the call is sent, a failed call, or an
    /// answer with neither.
    pub(crate) fn list(&mut self, recipe: &Recipe, request: &Request) -> Result<Value, Error> {
        let tool = recipe
            .tool
            .as_deref()
            .ok_or_else(|| internal("the recipe names no tool to call".to_owned()))?;
        let mut arguments = Map::new();
        arguments.insert(recipe.after.clone(), request.cursor.clone().into());
        if let Some(limit) = &recipe.limit {
            arguments.insert(limit.clone(), request.limit.into());
        }
        content(tool, self.call_tool(tool, &Value::Object(arguments))?)
    }

    /// The tools the server's `tools/list` answered in this session.
    pub(crate) fn tools(&self) -> &[Value] {
        &self.tools
    }

    /// The result of `tools/call` of `tool` with `arguments`.
    ///
    /// # Errors
    /// The read-only rule's refusal before any byte of the call is sent, or a failed call.
    pub(crate) fn call_tool(&mut self, tool: &str, arguments: &Value) -> Result<Value, Error> {
        read_only(&Call::Tool {
            tool,
            tools: &self.tools,
        })?;
        self.call("tools/call", &json!({"name": tool, "arguments": arguments}))
    }

    /// Sends request `method` and reads until its result, answering the server's own requests.
    fn call(&mut self, method: &str, params: &Value) -> Result<Value, Error> {
        self.last_id += 1;
        let id = self.last_id;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
        loop {
            let mut message = self.read(method)?;
            if message.get("method").is_some() {
                if let Some(asked) = message.get("id") {
                    self.send(&rpc_error(asked, -32601, "Method not found"))?;
                }
                continue;
            }
            if message["jsonrpc"] != "2.0" || message["id"] != id {
                return Err(unavailable(format!(
                    "the wrapped server's answer to {method} is not the JSON-RPC 2.0 response to id {id}"
                )));
            }
            if let Some(e) = message.get("error") {
                return Err(unavailable(format!(
                    "the wrapped server answered {method} with JSON-RPC error {}: {}",
                    e["code"], e["message"]
                )));
            }
            return message.get_mut("result").map(Value::take).ok_or_else(|| {
                unavailable(format!(
                    "the wrapped server answered {method} with no result"
                ))
            });
        }
    }

    /// The next message of the server, skipping blank lines.
    fn read(&mut self, method: &str) -> Result<Value, Error> {
        loop {
            let mut line = String::new();
            let read = (&mut self.stdout).take(MAX_MESSAGE).read_line(&mut line);
            match read {
                Ok(0) => {
                    return Err(unavailable(format!(
                        "the wrapped server ended its stdout before it answered {method}"
                    )));
                }
                Ok(_) if !line.ends_with('\n') && line.len() as u64 == MAX_MESSAGE => {
                    return Err(unavailable(format!(
                        "the wrapped server's answer to {method} is over {MAX_MESSAGE} bytes"
                    )));
                }
                Ok(_) if line.trim().is_empty() => {}
                Ok(_) => {
                    return serde_json::from_str(&line).map_err(|e| {
                        unavailable(format!(
                            "the wrapped server's answer to {method} is not JSON: {e}"
                        ))
                    });
                }
                Err(e) => return Err(unavailable(format!("the wrapped server's stdout: {e}"))),
            }
        }
    }

    fn send(&mut self, message: &Value) -> Result<(), Error> {
        crate::send(&mut self.stdin, message)
            .map_err(|e| unavailable(format!("the wrapped server's stdin: {e}")))
    }
}

/// The content of `result`, the answer of `tool`: its `structuredContent`, else the JSON of its first
/// text content.
///
/// # Errors
/// The source's own error of an `isError` result, or `internal` for a result with neither.
pub(crate) fn content(tool: &str, mut result: Value) -> Result<Value, Error> {
    if result["isError"] == true {
        return Err(
            match serde_json::from_value::<Error>(result["structuredContent"].clone()) {
                Ok(passed) if passed.retry_after != Some(0) => passed,
                _ => unavailable(format!("{tool} answered an error: {}", text(&result))),
            },
        );
    }
    if let Some(content) = result.get_mut("structuredContent") {
        return Ok(content.take());
    }
    serde_json::from_str(text(&result)).map_err(|_| {
        internal(format!(
            "{tool} answered neither structuredContent nor JSON text"
        ))
    })
}

/// The first text content of a tool result.
fn text(result: &Value) -> &str {
    result["content"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|block| block["text"].as_str())
        .unwrap_or("no text")
}
