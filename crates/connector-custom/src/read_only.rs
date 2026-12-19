//! The read-only rule of a custom connector (ADR-0193 section 4): the one place that decides
//! whether the wrapper may call the user's source.

use paseka_contracts::generated::c11::Error;
use serde_json::Value;

use crate::internal;

/// The widenings of the owner's record that give a cli program the network or a write path
/// beyond its temporary directory.
const WIDENINGS: [&str; 4] = ["network", "write", "allow", "landlock"];
/// The methods an api source may send: the ones that only read.
const READS: [&str; 2] = ["GET", "HEAD"];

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
    /// An HTTPS call `method` to `host` of an api source whose owner registered the host
    /// `registered`.
    Http {
        method: &'a str,
        host: &'a str,
        registered: &'a str,
    },
}

/// Allows `call` only when it can do nothing but read: a tool the server's `tools/list`
/// annotates `readOnlyHint` true and not `destructiveHint` true, a program the owner's record
/// gives neither the network nor a write path beyond its temporary directory, or a `GET` or
/// `HEAD` to the registered host.
///
/// # Errors
/// An `internal` C11 `Error` that names the refused tool, program, or method and host, and why.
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
        Call::Http {
            method,
            host,
            registered,
        } => {
            if READS.contains(method) && host == registered {
                return Ok(());
            }
            Err(internal(format!(
                "refused {method} {host}: an api source sends only GET or HEAD, and only to its \
                 registered host {registered}"
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_api_source_reads_its_registered_host_and_nothing_else() {
        let call = |method, host| Call::Http {
            method,
            host,
            registered: "api.example.test",
        };
        for method in ["GET", "HEAD"] {
            assert_eq!(
                read_only(&call(method, "api.example.test")),
                Ok(()),
                "{method}"
            );
        }
        for (method, host) in [
            ("POST", "api.example.test"),
            ("PUT", "api.example.test"),
            ("PATCH", "api.example.test"),
            ("DELETE", "api.example.test"),
            ("get", "api.example.test"),
            ("GET", "other.example.test"),
            ("GET", "api.example.test.other.example"),
        ] {
            let refused = read_only(&call(method, host)).expect_err(method);
            assert_eq!(
                refused.message,
                format!(
                    "refused {method} {host}: an api source sends only GET or HEAD, and only to \
                     its registered host api.example.test"
                ),
            );
        }
    }
}
