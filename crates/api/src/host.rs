//! The plugin host's client socket (ADR-0126 section 4, ADR-0129): one JSON request plus `\n`
//! per connection, one JSON answer plus `\n`, at most 1 MiB each way, within 30 s.
//!
//! The request is a `plugin_client::ClientRequest` and the answer a `ClientResponse`; its `result`
//! stays a JSON value, so the daemon passes the host's results through unchanged.

use std::io::{Read as _, Write as _};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use paseka_contracts::plugin_client::{ClientRequest, ClientResponse};
use serde_json::{Map, Value};

/// The most bytes of one answer.
pub const MAX_ANSWER: u64 = 1024 * 1024;
/// The longest one request may take.
pub const DEADLINE: Duration = Duration::from_secs(30);

/// A refusal of the host, the engine or the garden, or of this daemon on its behalf.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// `unknown_plugin`, `off`, `unknown_tool`, `face`, `invalid`, `not_found`, `unavailable`,
    /// `internal`, or the garden's own C7 code.
    pub code: String,
    /// Its words.
    pub message: String,
}

impl Refusal {
    /// A refusal of `code` with `message`.
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_owned(),
            message: message.into(),
        }
    }

    /// The HTTP status a client gets for it (ADR-0130 section 4).
    pub fn status(&self) -> u16 {
        match self.code.as_str() {
            "unknown_plugin" | "unknown_tool" | "unknown_prompt" | "not_found" => 404,
            "off" => 409,
            "face" => 403,
            "invalid" | "invalid_request" => 400,
            "unavailable" | "busy" => 503,
            _ => 502,
        }
    }

    /// The JSON body a client gets for it.
    pub fn body(&self) -> Value {
        serde_json::json!({"refusal": {"code": self.code, "message": self.message}})
    }
}

/// What sends one request to the host: the socket, or a stand-in in tests.
pub trait Host: Send + Sync {
    /// The host's `result` for `request`.
    ///
    /// # Errors
    /// The host's refusal, or `unavailable` when it does not answer.
    fn ask(&self, request: &ClientRequest) -> Result<Value, Refusal>;
}

/// The host at a socket path.
#[derive(Debug, Clone)]
pub struct Socket {
    path: PathBuf,
}

impl Socket {
    /// The host listening at `path`.
    pub fn new(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
        }
    }
}

impl Host for Socket {
    fn ask(&self, request: &ClientRequest) -> Result<Value, Refusal> {
        let unavailable = |e: std::io::Error| {
            Refusal::new(
                "unavailable",
                format!("the plugin host does not answer: {e}"),
            )
        };
        let mut stream = UnixStream::connect(&self.path).map_err(unavailable)?;
        stream
            .set_read_timeout(Some(DEADLINE))
            .map_err(unavailable)?;
        stream
            .set_write_timeout(Some(DEADLINE))
            .map_err(unavailable)?;
        let mut line = serde_json::to_vec(request)
            .map_err(|e| Refusal::new("internal", format!("the request: {e}")))?;
        line.push(b'\n');
        stream.write_all(&line).map_err(unavailable)?;
        let _ = stream.shutdown(std::net::Shutdown::Write);
        let mut answer = Vec::new();
        (&mut stream)
            .take(MAX_ANSWER + 2)
            .read_to_end(&mut answer)
            .map_err(unavailable)?;
        if u64::try_from(answer.len()).unwrap_or(u64::MAX) > MAX_ANSWER + 1 {
            return Err(Refusal::new(
                "internal",
                "the plugin host's answer is over 1 MiB",
            ));
        }
        decode(&answer)
    }
}

/// The `result` of one answer line, or its refusal.
///
/// # Errors
/// The answer's refusal, or `internal` for an answer that is not one.
pub fn decode(answer: &[u8]) -> Result<Value, Refusal> {
    let bad = || {
        Refusal::new(
            "internal",
            "the plugin host's answer is not a C12 client answer",
        )
    };
    let answer: ClientResponse = serde_json::from_slice(answer).map_err(|_| bad())?;
    match (answer.ok, answer.refusal) {
        (true, _) => Ok(answer.result.unwrap_or(Value::Null)),
        (false, Some(refusal)) => Err(Refusal {
            code: serde_json::to_value(refusal.code)
                .ok()
                .and_then(|c| c.as_str().map(str::to_owned))
                .ok_or_else(bad)?,
            message: refusal.message,
        }),
        (false, None) => Err(bad()),
    }
}

/// One client request: `op` and its fields, checked as a `ClientRequest`.
///
/// # Errors
/// `invalid` when the fields do not make one (a value of the wrong kind, an unknown op).
pub fn request(op: &str, fields: &[(&str, Value)]) -> Result<ClientRequest, Refusal> {
    let mut object = Map::new();
    object.insert("op".to_owned(), Value::String(op.to_owned()));
    for (name, value) in fields {
        object.insert((*name).to_owned(), value.clone());
    }
    serde_json::from_value(Value::Object(object))
        .map_err(|e| Refusal::new("invalid", format!("not a C12 client request: {e}")))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use serde_json::json;

    #[test]
    fn answers_and_refusals() {
        assert_eq!(decode(br#"{"ok":true,"result":[1]}"#), Ok(json!([1])));
        let off = decode(br#"{"ok":false,"refusal":{"code":"off","message":"nutrition is off"}}"#)
            .unwrap_err();
        assert_eq!((off.code.as_str(), off.status()), ("off", 409));
        assert_eq!(decode(b"nonsense").unwrap_err().code, "internal");
        assert_eq!(decode(br#"{"ok":false}"#).unwrap_err().code, "internal");
        let view = request("view", &[("plugin", json!("nutrition"))]).unwrap();
        assert_eq!(
            serde_json::to_value(&view).unwrap(),
            json!({"op": "view", "plugin": "nutrition"})
        );
        let wrong = request(
            "settings_set",
            &[("plugin", json!("n")), ("value", json!(25))],
        );
        assert_eq!(wrong.unwrap_err().code, "invalid");
    }

    #[test]
    fn a_missing_socket_is_unavailable() {
        let host = Socket::new(Path::new("/nonexistent/paseka/plugins.sock"));
        let refusal = host.ask(&request("plugins", &[]).unwrap()).unwrap_err();
        assert_eq!(
            (refusal.code.as_str(), refusal.status()),
            ("unavailable", 503)
        );
    }
}
