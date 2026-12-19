//! A registered api source (ADR-0193 section 10): the owner's registration in `api.json` of the
//! custom connector's directory, and the two operations it declares, which this code fixes.

use std::fs;
use std::io;
use std::net::IpAddr;
use std::path::Path;

use paseka_stash::connectors::Tag;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::broker::labels;
use super::manifest::json_fault;

/// The registration's file name in a custom connector's directory.
pub(crate) const API: &str = "api.json";
/// The header that carries the key when the registration names none.
const DEFAULT_HEADER: &str = "Authorization";
/// The text before the key when the registration names none.
const DEFAULT_PREFIX: &str = "Bearer ";
/// The path an exploration reads when the registration names none.
const DEFAULT_EXPLORE: &str = "/";
/// The holder's service of an api source's calls.
pub(crate) const SERVICE: &str = "api";
/// The tag of both operations.
pub(crate) const TAG: Tag = Tag::Read;
/// The operations every api source declares, as method and name: `GET` and `HEAD` of any path on
/// its one host.
const OPERATIONS: [(&str, &str); 2] = [("GET", "api.get"), ("HEAD", "api.head")];
/// The values a registration takes.
const VALUES: [&str; 5] = ["host", "header", "prefix", "secret", "explore"];
/// Headers the holder's request head sets itself.
const FRAMING: [&str; 4] = ["host", "content-length", "transfer-encoding", "connection"];

/// An HTTPS source the owner reads with a key from the stash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Api {
    /// The one host it reaches at port 443, a lowercase DNS name.
    pub host: String,
    /// The header that carries the key.
    pub header: String,
    /// The text before the key in that header.
    pub prefix: String,
    /// The name of the stash secret that holds the key.
    pub secret: String,
    /// The absolute path, with its query, of the one `GET` that explores the source while it has
    /// no recipe.
    #[serde(default = "default_explore")]
    pub explore: String,
}

impl Api {
    /// The registration of the client request's `args`: `host` and `secret`, and `header`,
    /// `prefix` and `explore`, by default `Authorization`, `Bearer ` and `/`.
    ///
    /// # Errors
    /// An unknown value, a missing `host` or `secret`, or a value that is not a string.
    pub fn from_args(args: &Map<String, Value>) -> Result<Self, String> {
        if let Some(unknown) = args.keys().find(|key| !VALUES.contains(&key.as_str())) {
            return Err(format!("an api source takes no {unknown}"));
        }
        let text = |key: &str, default: Option<&str>| match args.get(key) {
            Some(Value::String(text)) => Ok(text.clone()),
            Some(_) => Err(format!("{key} is not a string")),
            None => default
                .map(str::to_owned)
                .ok_or_else(|| format!("an api source needs {key}")),
        };
        Ok(Self {
            host: text("host", None)?,
            header: text("header", Some(DEFAULT_HEADER))?,
            prefix: text("prefix", Some(DEFAULT_PREFIX))?,
            secret: text("secret", None)?,
            explore: text("explore", Some(DEFAULT_EXPLORE))?,
        })
    }

    /// Checks the registration: the host a lowercase DNS name of two labels or more without a
    /// port or path, never an IP literal or `localhost`; the header an RFC 9110 token the request
    /// head does not set itself; the prefix visible ASCII and spaces; the secret a stash name;
    /// the explore path absolute and of visible ASCII.
    ///
    /// # Errors
    /// The first value that fails, named.
    pub fn check(&self) -> Result<(), String> {
        let host = self.host.as_str();
        let bare = host.trim_start_matches('[').trim_end_matches(']');
        let last = host.rsplit('.').next().unwrap_or(host);
        if bare.parse::<IpAddr>().is_ok()
            || (!last.is_empty() && last.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err(format!("host {host:?} is an IP literal"));
        }
        if host == "localhost" || host.ends_with(".localhost") {
            return Err(format!("host {host:?} is localhost"));
        }
        if host.contains(':') {
            return Err(format!(
                "host {host:?} has a port; an api source is reached at 443"
            ));
        }
        if host.contains(['/', '?', '#']) {
            return Err(format!("host {host:?} has a path"));
        }
        let dns = labels(host).is_some_and(|count| count >= 2)
            && host.len() <= 253
            && !host.bytes().any(|b| b.is_ascii_uppercase())
            && host
                .split('.')
                .all(|label| label.len() <= 63 && !label.starts_with('-') && !label.ends_with('-'));
        if !dns {
            return Err(format!("host {host:?} is not a lowercase DNS name"));
        }
        let header = self.header.as_str();
        if header.is_empty() || !header.bytes().all(is_tchar) {
            return Err(format!("header {header:?} is not an RFC 9110 token"));
        }
        if FRAMING.iter().any(|set| set.eq_ignore_ascii_case(header)) {
            return Err(format!("header {header} is one the request sets itself"));
        }
        if !self
            .prefix
            .bytes()
            .all(|b| b == b' ' || b.is_ascii_graphic())
        {
            return Err("prefix holds a character other than visible ASCII and spaces".to_owned());
        }
        if !paseka_stash::valid_name(&self.secret) {
            return Err(format!(
                "secret {:?} is not a stash secret name",
                self.secret
            ));
        }
        let explore = self.explore.as_str();
        if !explore.starts_with('/') {
            return Err(format!("explore {explore:?} is not an absolute path"));
        }
        if !explore.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(format!(
                "explore {explore:?} holds a space, a control character or other than ASCII"
            ));
        }
        Ok(())
    }

    /// The registration of the custom connector in `dir`; none when `dir` holds no [`API`].
    ///
    /// # Errors
    /// The file cannot be read, is no registration, or fails [`Api::check`].
    pub(crate) fn read(dir: &Path) -> Result<Option<Self>, String> {
        let bytes = match fs::read(dir.join(API)) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("{API}: {e}")),
        };
        let api: Self = serde_json::from_slice(&bytes)
            .map_err(|e| format!("{API} is no api registration: {}", json_fault(&e)))?;
        api.check().map_err(|e| format!("{API}: {e}"))?;
        Ok(Some(api))
    }

    /// The name of the operation that `method` of `route` on `host` makes: `GET` or `HEAD` of a
    /// path on the registered host; none for any other call.
    pub(crate) fn operation(&self, method: &str, host: &str, route: &str) -> Option<&'static str> {
        if host != self.host || !route.starts_with('/') {
            return None;
        }
        OPERATIONS
            .iter()
            .find(|(declared, _)| *declared == method)
            .map(|(_, name)| *name)
    }
}

/// The explore path of a registration that names none.
fn default_explore() -> String {
    DEFAULT_EXPLORE.to_owned()
}

/// Whether `b` is a `tchar` of an RFC 9110 token.
fn is_tchar(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}
