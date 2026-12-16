//! `paseka-tg connector NAME`: the live check of one connector of the registry (ADR-0159
//! section 6), its secret read from the stash and sent only in the check's header, or an OAuth
//! connector's refresh (`crate::oauth`); no outcome text carries a secret.

use std::time::Duration;

use paseka_stash::connectors::{Check, Connector, Header};
use paseka_stash::{Store, StoreError};

use crate::tg::r2::Reason;

/// Bound of the connect.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Bound of the whole call.
const CALL_TIMEOUT: Duration = Duration::from_secs(20);
/// Under the `connector-loopback-http` test switch, an `http://` base URL on a loopback address
/// that replaces `https://<host>` of every check.
#[cfg(feature = "connector-loopback-http")]
pub const TEST_BASE_URL_ENV: &str = "PASEKA_CONNECTOR_TEST_URL";

/// What one check found, as one line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The stash lacks the secret the check sends.
    NotConnected(String),
    /// The call answered 2xx.
    Passed(String),
    /// The service did not answer usably: HTTP 429, a 5xx or a transport error.
    Unavailable(String),
    /// The stash could not be read, or the call answered another status, such as 401 or 403 for
    /// a refused key.
    Failed(String),
    /// The service refused an OAuth connector's stored grant: the owner consents again.
    Ungranted(String),
}

/// Runs the check of `connector` with its credential from `store`.
pub fn check(connector: &Connector, store: &Store) -> Outcome {
    match &connector.check {
        Check::Header(header) => header_check(connector, header, store),
        Check::OAuth(oauth) => crate::oauth::token(connector, oauth, store, None),
    }
}

/// The header check `header` of `connector`: its first secret sent in the header; a service
/// whose tokens an account may own (`AccountTokens`) is checked by the R2 setup's verification,
/// which picks the user's or the account's path by the token's prefix.
fn header_check(connector: &Connector, header: &Header, store: &Store) -> Outcome {
    let secret = connector.secret();
    let value = match store.get(secret) {
        Ok(Some(value)) => value,
        Ok(None) => {
            return Outcome::NotConnected(format!("not connected: no {secret} in the stash"));
        }
        Err(e) => return unreadable(&e),
    };
    let call = format!("{} at {}", header.what, connector.host());
    if header.account.is_some() {
        return match crate::tg::r2::verify(&value) {
            // A 2xx verification without a usable token id still verified the token.
            Ok(_) | Err(Reason::TokenId) => {
                Outcome::Passed(format!("connected: {call} answered HTTP 200"))
            }
            Err(Reason::Verify(status) | Reason::Accounts(status)) => {
                let line = format!("{call} answered HTTP {status}");
                if status == 429 || status >= 500 {
                    Outcome::Unavailable(line)
                } else {
                    Outcome::Failed(line)
                }
            }
            Err(Reason::Unreachable(error)) => {
                Outcome::Unavailable(format!("{call} failed: {error}"))
            }
            Err(_) => Outcome::Failed(format!("{call}: no account verified the token")),
        };
    }
    let mut request = ureq::http::Request::builder()
        .method(header.method)
        .uri(format!("{}{}", base_url(connector.host()), header.path))
        .header("Accept", header.accept)
        .header(header.header, format!("{}{value}", header.prefix));
    if !header.body.is_empty() {
        request = request.header("Content-Type", "application/json");
    }
    let request = request.body(header.body.as_bytes());
    let Ok(request) = request else {
        return Outcome::Failed(format!("{call}: the request could not be built"));
    };
    match agent().run(request) {
        Ok(response) if response.status().is_success() => Outcome::Passed(format!(
            "connected: {call} answered HTTP {}",
            response.status().as_u16()
        )),
        Ok(response) => refused(
            response.status(),
            format!("{call} answered HTTP {}", response.status().as_u16()),
        ),
        Err(e) => unreachable(&call, e),
    }
}

/// The outcome of a call that answered the non-2xx `status`, said by `line`: unavailable for 429
/// or a 5xx, else failed.
pub(crate) fn refused(status: ureq::http::StatusCode, line: String) -> Outcome {
    if status.is_server_error() || status == ureq::http::StatusCode::TOO_MANY_REQUESTS {
        Outcome::Unavailable(line)
    } else {
        Outcome::Failed(line)
    }
}

/// The outcome of a stash that could not be read with `error`.
pub(crate) fn unreadable(error: &StoreError) -> Outcome {
    Outcome::Failed(format!("stash: {error}"))
}

/// The outcome of `call` that failed before an answer with `error`.
pub(crate) fn unreachable(call: &str, error: ureq::Error) -> Outcome {
    Outcome::Unavailable(format!(
        "{call} failed: {}",
        crate::bot_api::transport(error).1
    ))
}

/// The agent of a connector's calls: HTTPS only, no redirect, every status an answer, bounded.
pub(crate) fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .tls_config(crate::bot_api::tls())
        .https_only(!cfg!(feature = "connector-loopback-http"))
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_global(Some(CALL_TIMEOUT))
        .user_agent(format!("paseka-tg/{}", paseka_contracts::BUILD_VERSION))
        .build()
        .new_agent()
}

/// `https://<host>`; under the test switch the loopback URL of `TEST_BASE_URL_ENV` when it is
/// set.
pub(crate) fn base_url(host: &str) -> String {
    #[cfg(feature = "connector-loopback-http")]
    if let Some(url) = std::env::var(TEST_BASE_URL_ENV)
        .ok()
        .filter(|url| is_loopback_http(url))
    {
        return url;
    }
    format!("https://{host}")
}

/// Whether `url` is `http://<loopback address literal>:<port>` with no path.
#[cfg(feature = "connector-loopback-http")]
fn is_loopback_http(url: &str) -> bool {
    url.strip_prefix("http://")
        .and_then(|authority| authority.parse::<std::net::SocketAddr>().ok())
        .is_some_and(|addr| addr.ip().is_loopback())
}
