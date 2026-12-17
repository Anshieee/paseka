//! What every Google connector shares (ADR-0191): the registry's `google` entry (ADR-0159
//! section 6), the run's key the runner writes from the stash (ADR-0056 section 5.4) and the
//! refresh of the owner's grant for a run's access token.

use std::fmt;
use std::fs;

use paseka_contracts::generated::c11::{Error, ErrorCode};
use paseka_https::Https;
use paseka_stash::connectors::{self, Check, Connector, OAuth, Service};
use paseka_stash::oauth::{Client, Grant, refresh_form};
use serde_json::Value;

use crate::stdio::fail;

/// The registry's name of the Google connector, and the manifests' `key`.
pub const NAME: &str = "google";

/// The registry's `google` entry and its OAuth check.
///
/// # Errors
/// `internal` when the registry has no OAuth entry `google`.
pub fn registry() -> Result<(&'static Connector, &'static OAuth), Error> {
    let connector = connectors::find(NAME);
    match connector.map(|c| (c, &c.check)) {
        Some((connector, Check::OAuth(oauth))) => Ok((connector, oauth)),
        _ => Err(fail(
            ErrorCode::Internal,
            "the registry has no OAuth entry google",
        )),
    }
}

/// The registry's service `name` of the `google` entry.
///
/// # Errors
/// `internal` when the entry has no such service.
pub fn service(name: &str) -> Result<&'static Service, Error> {
    let (_, oauth) = registry()?;
    oauth
        .services
        .iter()
        .find(|s| s.name == name)
        .ok_or_else(|| fail(ErrorCode::Internal, format!("google has no service {name}")))
}

/// The run's key: the owner's OAuth client and the grant paseka wrote after the consent. Its
/// `Debug` shows neither secret.
#[derive(Debug)]
pub struct Key {
    /// The client of the stash secret `GOOGLE_OAUTH_CLIENT`.
    pub client: Client,
    /// The grant of the stash secret `GOOGLE_OAUTH_TOKEN`.
    pub grant: Grant,
}

impl Key {
    /// The key in the run's key file `path`: one `NAME=<JSON string>` line per stash secret, the
    /// client under the entry's first secret and the grant under its `grant`.
    ///
    /// # Errors
    /// `key_unreadable` when the request names no file, the file cannot be read, or either
    /// secret is missing, not a JSON string, or not a client or a grant; the message names the
    /// secret, never its value.
    pub fn read(path: Option<&str>) -> Result<Self, Error> {
        let unreadable = |message: String| fail(ErrorCode::KeyUnreadable, message);
        let (connector, oauth) = registry()?;
        let path = path.ok_or_else(|| {
            unreadable(format!(
                "the request names no key file; the owner sets connectors.<name>.secrets = \"{}\"",
                connector.secrets.join(",")
            ))
        })?;
        let text =
            fs::read_to_string(path).map_err(|e| unreadable(format!("key file {path}: {e}")))?;
        let (client_name, grant_name) = (connector.secret(), oauth.grant);
        let (mut client, mut grant) = (None, None);
        for line in text.lines() {
            let Some((name, value)) = line.split_once('=') else {
                continue;
            };
            let slot = if name == client_name {
                &mut client
            } else if name == grant_name {
                &mut grant
            } else {
                continue;
            };
            let value: String = serde_json::from_str(value)
                .map_err(|_| unreadable(format!("{name} in the key file is not a JSON string")))?;
            *slot = Some(value);
        }
        let missing = |name: &str| unreadable(format!("the key file has no {name}"));
        let client = client.ok_or_else(|| missing(client_name))?;
        let grant = grant.ok_or_else(|| missing(grant_name))?;
        Ok(Self {
            client: Client::parse(&client).map_err(|e| unreadable(format!("{client_name} {e}")))?,
            grant: Grant::parse(&grant).map_err(|e| unreadable(format!("{grant_name} {e}")))?,
        })
    }

    /// Whether the grant holds the scope of `service`.
    ///
    /// # Errors
    /// `auth_failed` naming the service the owner did not grant.
    pub fn grants(&self, service: &Service) -> Result<(), Error> {
        if self.grant.holds(service) {
            Ok(())
        } else {
            Err(ungranted(service))
        }
    }
}

/// The `auth_failed` of a grant without the scope of `service`.
fn ungranted(service: &Service) -> Error {
    fail(
        ErrorCode::AuthFailed,
        format!(
            "the Google grant holds no {} scope: the owner ticks {} for Google on Settings -> \
             Connectors and allows it on Google's screen",
            service.name, service.title_en
        ),
    )
}

/// A run's access token, sent only in the `Authorization` header. Its `Debug` shows nothing of
/// it.
pub struct Access(String);

impl fmt::Debug for Access {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Access(..)")
    }
}

impl Access {
    /// The value of the `Authorization` header.
    pub fn bearer(&self) -> String {
        format!("Bearer {}", self.0)
    }
}

/// A fresh access token for `service`: the refresh of the key's grant with its client at the
/// registry's token endpoint over `https`.
///
/// # Errors
/// `source_unavailable` when the call fails, answers HTTP 429 or a 5xx, or answers no token;
/// `auth_failed` when the endpoint refuses the grant or the client with another status, or the
/// scopes it answers no longer hold `service`.
pub fn refresh(https: &mut dyn Https, key: &Key, service: &Service) -> Result<Access, Error> {
    let (connector, oauth) = registry()?;
    let call = format!("the token refresh at {}", connector.host());
    let headers = [
        ("Accept", "application/json"),
        ("Content-Type", "application/x-www-form-urlencoded"),
    ];
    let body = refresh_form(&key.client, &key.grant);
    let reply = https
        .request("POST", connector.host(), oauth.token_path, &headers, &body)
        .map_err(|e| fail(ErrorCode::SourceUnavailable, format!("{call} failed: {e}")))?;
    let answer: Option<Value> = serde_json::from_slice(&reply.body).ok();
    if !(200..300).contains(&reply.status) {
        let code = if reply.status == 429 || reply.status >= 500 {
            ErrorCode::SourceUnavailable
        } else {
            ErrorCode::AuthFailed
        };
        let reason = answer
            .as_ref()
            .and_then(|a| a["error"].as_str())
            .filter(|e| e.len() <= 64 && e.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'))
            .map_or_else(String::new, |e| format!(" {e}"));
        return Err(fail(
            code,
            format!("{call} answered HTTP {}{reason}", reply.status),
        ));
    }
    let answer = answer.ok_or_else(|| {
        fail(
            ErrorCode::SourceUnavailable,
            format!("{call} answered no JSON"),
        )
    })?;
    if let Some(scope) = answer["scope"].as_str()
        && !scope.split(' ').any(|s| s == service.scope)
    {
        return Err(ungranted(service));
    }
    answer["access_token"]
        .as_str()
        .filter(|t| !t.is_empty() && !t.contains(['\r', '\n']))
        .map(|t| Access(t.to_owned()))
        .ok_or_else(|| {
            fail(
                ErrorCode::SourceUnavailable,
                format!("{call} answered no access token"),
            )
        })
}
