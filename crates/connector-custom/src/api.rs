//! One page of an api source (ADR-0193 section 10): a `GET` of the recipe's path with the cursor
//! and the limit as query parameters, or for its exploration one `GET` of its explore path, sent
//! to the registered host as a C11 `BrokerCall` on the run's broker, whose holder adds the
//! owner's key; the wrapper never holds the key.

use std::fmt::Write as _;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;

use paseka_contracts::generated::c11::{
    BrokerCall, BrokerCallError, BrokerCallReply, Error, ErrorCode, Request,
};
use serde_json::Value;

use crate::read_only::{Call, read_only};
use crate::recipe::{HTTPS, Recipe};
use crate::{error, internal, unavailable};

/// The owner's registration beside the recipe, which names the host.
const API: &str = "api.json";
/// The path an exploration reads when the registration names none.
const ROOT: &str = "/";
/// The longest answer line the broker sends, newline included.
const MAX_ANSWER: u64 = 4096;
/// The most bytes of a response body, C11 `BrokerCallReply.length`.
const MAX_BODY: u64 = 16 * 1024 * 1024;

/// An api source: its registered host and explore path, and the run's broker.
pub(crate) struct Api {
    host: String,
    explore: String,
    reader: BufReader<UnixStream>,
    writer: UnixStream,
}

/// A response the broker relayed.
struct Response {
    status: u16,
    body: Vec<u8>,
}

/// Why the broker relayed no response: its code and message.
struct Refused {
    code: BrokerCallError,
    message: String,
}

impl Api {
    /// The api source registered beside `recipe`, read through `broker`.
    ///
    /// # Errors
    /// Its `api.json` cannot be read, names no host or an `explore` that is not a string, or the
    /// broker cannot be shared.
    pub(crate) fn open(recipe: &Path, broker: UnixStream) -> Result<Self, String> {
        let path = recipe.with_file_name(API);
        let bytes = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let registration: Value = serde_json::from_slice(&bytes)
            .map_err(|e| format!("{} is not JSON: {e}", path.display()))?;
        let host = registration["host"]
            .as_str()
            .filter(|host| !host.is_empty())
            .ok_or_else(|| format!("{} names no host", path.display()))?
            .to_owned();
        let explore = match &registration["explore"] {
            Value::Null => ROOT.to_owned(),
            Value::String(explore) => explore.clone(),
            _ => return Err(format!("{}: explore is not a string", path.display())),
        };
        let writer = broker.try_clone().map_err(|e| format!("broker: {e}"))?;
        Ok(Self {
            host,
            explore,
            reader: BufReader::new(broker),
            writer,
        })
    }

    /// The call that read the page, as `GET host/path`, and its JSON answer for the entries
    /// after the request's cursor.
    ///
    /// # Errors
    /// The read-only rule's refusal before the call is sent; the broker's refusal; `auth_failed`
    /// for HTTP 401 and 403, `source_unavailable` for another status than 2xx or an answer that
    /// is not JSON.
    pub(crate) fn list(
        &mut self,
        recipe: &Recipe,
        request: &Request,
    ) -> Result<(String, Value), Error> {
        let path = (recipe.path.as_deref())
            .ok_or_else(|| internal("the recipe names no path to read".to_owned()))?;
        let (host, mut target) = match path.strip_prefix(HTTPS) {
            Some(url) => {
                let (host, rest) = url.split_at(url.find(['/', '?']).unwrap_or(url.len()));
                let rest = if rest.starts_with('/') {
                    rest.to_owned()
                } else {
                    format!("/{rest}")
                };
                (host.to_owned(), rest)
            }
            None => (self.host.clone(), path.to_owned()),
        };
        read_only(&Call::Http {
            method: "GET",
            host: &host,
            registered: &self.host,
        })?;
        let mut separator = if target.contains('?') { '&' } else { '?' };
        if let Some(cursor) = &request.cursor {
            let _ = write!(
                target,
                "{separator}{}={}",
                encode(&recipe.after),
                encode(cursor)
            );
            separator = '&';
        }
        if let Some(limit) = &recipe.limit {
            let _ = write!(target, "{separator}{}={}", encode(limit), request.limit);
        }
        let route = target.split_once('?').map_or(target.as_str(), |(r, _)| r);
        let from = format!("GET {host}{route}");
        let call = BrokerCall {
            method: "GET".to_owned(),
            host,
            path: target,
            body: None,
            turn: None,
            confirm: None,
        };
        let response = self.call(&call).map_err(|r| refusal(&from, &r))?;
        if !(200..300).contains(&response.status) {
            let code = match response.status {
                401 | 403 => ErrorCode::AuthFailed,
                _ => ErrorCode::SourceUnavailable,
            };
            return Err(error(
                code,
                format!("{from} answered HTTP {}", response.status),
            ));
        }
        let content = serde_json::from_slice(&response.body)
            .map_err(|_| unavailable(format!("{from} answered no JSON")))?;
        Ok((from, content))
    }

    /// The call of the registration's explore path, as `GET host/path`, and the status and body
    /// the broker relayed for it.
    ///
    /// # Errors
    /// The read-only rule's refusal before the call is sent, or the broker's refusal.
    pub(crate) fn explore(&mut self) -> Result<(String, u16, Vec<u8>), Error> {
        read_only(&Call::Http {
            method: "GET",
            host: &self.host,
            registered: &self.host,
        })?;
        let from = format!("GET {}{}", self.host, self.explore);
        let call = BrokerCall {
            method: "GET".to_owned(),
            host: self.host.clone(),
            path: self.explore.clone(),
            body: None,
            turn: None,
            confirm: None,
        };
        let response = self.call(&call).map_err(|r| refusal(&from, &r))?;
        Ok((from, response.status, response.body))
    }

    /// The broker's relay of `call`, or its refusal; `internal` when the broker cannot be asked
    /// or its answer is not C11.
    fn call(&mut self, call: &BrokerCall) -> Result<Response, Refused> {
        let broken = |e: &dyn std::fmt::Display| Refused {
            code: BrokerCallError::Internal,
            message: format!("broker: {e}"),
        };
        let mut line = serde_json::to_vec(call).map_err(|e| broken(&e))?;
        line.push(b'\n');
        self.writer.write_all(&line).map_err(|e| broken(&e))?;
        let mut answer = Vec::new();
        (self.reader.by_ref())
            .take(MAX_ANSWER)
            .read_until(b'\n', &mut answer)
            .map_err(|e| broken(&e))?;
        let answer = answer
            .strip_suffix(b"\n")
            .ok_or_else(|| broken(&"no answer line"))?;
        let answer: BrokerCallReply = serde_json::from_slice(answer).map_err(|e| broken(&e))?;
        match (answer.status, answer.length, answer.error, answer.message) {
            (None, None, Some(code), Some(message)) => Err(Refused { code, message }),
            (Some(status), Some(length), None, None) if length <= MAX_BODY => {
                let status = u16::try_from(status).map_err(|e| broken(&e))?;
                let mut body = vec![0; usize::try_from(length).map_err(|e| broken(&e))?];
                self.reader.read_exact(&mut body).map_err(|e| broken(&e))?;
                Ok(Response { status, body })
            }
            _ => Err(broken(&"an answer that is neither a response nor an error")),
        }
    }
}

/// The C11 `Error` of the broker's refusal of the call `from`: `auth_failed`, `key_unreadable`
/// and `source_unavailable` keep their code, an answer over the cap is `source_unavailable`, and
/// a call the broker does not send for this run is `internal`.
fn refusal(from: &str, refused: &Refused) -> Error {
    let code = match refused.code {
        BrokerCallError::AuthFailed => ErrorCode::AuthFailed,
        BrokerCallError::KeyUnreadable => ErrorCode::KeyUnreadable,
        BrokerCallError::SourceUnavailable | BrokerCallError::TooLarge => {
            ErrorCode::SourceUnavailable
        }
        BrokerCallError::NotDeclared
        | BrokerCallError::Refused
        | BrokerCallError::Gated
        | BrokerCallError::Internal => ErrorCode::Internal,
    };
    error(code, format!("{from}: {}", refused.message))
}

/// `text` percent-encoded for a query (RFC 3986): each byte but the unreserved ones as `%XX`.
fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}
