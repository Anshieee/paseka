//! The read-only rule of a custom connector (ADR-0193 section 4): the one place that decides
//! whether the wrapper may call the user's source.

use paseka_contracts::generated::c11::Error;
use serde_json::Value;

use crate::internal;

/// The widenings of the owner's record that give a cli program the network or a write path
/// beyond its temporary directory.
const WIDENINGS: [&str; 4] = ["network", "write", "allow", "landlock"];

/// A call the wrapper is about to make to the user's source.
pub(crate) enum Call<'a> {
    /// `tools/call` of `tool` on a server whose live `tools/list` answered `tools`.
    Tool { tool: &'a str, tools: &'a [Value] },
    /// A run of the cli `program` under the owner's widenings `granted`, none when argv names
    /// none.
    Command {
        program: &'a str,
        granted: Option<&'a [String]>,
    },
}

/// Allows `call` only when it can do nothing but read: a tool the server's `tools/list`
/// annotates `readOnlyHint` true and not `destructiveHint` true, or a program the owner's record
/// gives neither the network nor a write path beyond its temporary directory.
///
/// # Errors
/// An `internal` C11 `Error` that names the refused tool or program and why.
pub(crate) fn read_only(call: &Call<'_>) -> Result<(), Error> {
    match call {
        Call::Tool { tool, tools } => {
            let Some(listed) = tools.iter().find(|t| t["name"] == *tool) else {
                return Err(internal(format!(
                    "refused tool {tool}: the server's tools/list does not name it"
                )));
            };
            let hints = &listed["annotations"];
            if hints["readOnlyHint"] == true && hints["destructiveHint"] != true {
                return Ok(());
            }
            Err(internal(format!(
                "refused tool {tool}: the server's tools/list does not annotate it readOnlyHint \
                 true without destructiveHint true, so it may write, send or delete"
            )))
        }
        Call::Command { program, granted } => {
            let Some(granted) = granted else {
                return Err(internal(format!(
                    "refused command {program}: argv names no --granted, so the owner's record \
                     is unknown"
                )));
            };
            let widened: Vec<&str> = granted
                .iter()
                .map(String::as_str)
                .filter(|key| WIDENINGS.contains(key))
                .collect();
            if widened.is_empty() {
                return Ok(());
            }
            Err(internal(format!(
                "refused command {program}: the owner's record grants {}; a cli source runs with \
                 no network and no write path beyond its temporary directory, so register one \
                 that needs the network as an MCP server",
                widened.join(", ")
            )))
        }
    }
}
