//! The engine's C6 socket for the core's prompts (ADR-0138), over the transport of
//! [`unix_http`].

use std::path::{Path, PathBuf};

use paseka_contracts::generated::c6::Error as WireError;
use serde_json::Value;

use crate::host::Refusal;
use crate::unix_http;

/// What sends one C6 request to the engine: the socket, or a stand-in in tests.
pub trait Engine: Send + Sync {
    /// The engine's answer to C6 method `method` with input `body`.
    ///
    /// # Errors
    /// The engine's error as a refusal (`unknown_prompt`, `invalid` or `internal`), or
    /// `unavailable` when it does not answer.
    fn call(&self, method: &str, body: &Value) -> Result<Value, Refusal>;
}

/// The engine at a socket path.
#[derive(Debug, Clone)]
pub struct Socket {
    path: PathBuf,
}

impl Socket {
    /// The engine listening at `path`.
    pub fn new(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
        }
    }
}

impl Engine for Socket {
    fn call(&self, method: &str, body: &Value) -> Result<Value, Refusal> {
        decode(&unix_http::post(&self.path, "engine", method, body)?)
    }
}

/// The JSON body of a `200` answer, or the refusal of a C6 `Error` answer.
///
/// # Errors
/// `unknown_prompt` for `not_found`, `invalid` for `bad_request`, `internal` for any other error
/// or an answer that is not C6.
pub fn decode(answer: &[u8]) -> Result<Value, Refusal> {
    let bad = || Refusal::new("internal", "the engine's answer is not C6");
    let (status, body) = unix_http::parse(answer).ok_or_else(bad)?;
    if status == 200 {
        return Ok(body);
    }
    let error: WireError = serde_json::from_value(body).map_err(|_| bad())?;
    let code = match error.code.as_str() {
        "not_found" => "unknown_prompt",
        "bad_request" => "invalid",
        _ => "internal",
    };
    Err(Refusal::new(code, error.message))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_and_errors_are_decoded() {
        let ok = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"prompts\": []}";
        assert_eq!(decode(ok).unwrap(), serde_json::json!({"prompts": []}));
        let missing = b"HTTP/1.1 404 Not Found\r\n\r\n{\"code\": \"not_found\", \"message\": \"no core prompt has the id x\"}";
        let refused = decode(missing).unwrap_err();
        assert_eq!(refused.code, "unknown_prompt");
        assert_eq!(refused.status(), 404);
        let invalid = b"HTTP/1.1 400 Bad Request\r\n\r\n{\"code\": \"bad_request\", \"message\": \"the text is blank\"}";
        assert_eq!(decode(invalid).unwrap_err().status(), 400);
        assert_eq!(decode(b"garbage").unwrap_err().code, "internal");
    }
}
