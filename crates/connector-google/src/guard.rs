//! The read-only guard (ADR-0191 section 6). The owner's grant reaches further than reading
//! (Gmail's scope is `gmail.modify`), so the connectors' only client is [`ReadOnly`]: it sends the
//! token refresh and the reads [`allowed`] lists, and refuses every other method, host or path
//! before a byte is sent.

use paseka_https::{Client, Dial, Https, Reply};

use crate::{gmail, google};

/// The name the connectors give themselves in `User-Agent`.
const AGENT: &str = "paseka-connector-google";

/// The connectors' HTTPS client: a [`Client`] over `D` behind the read-only rule.
pub struct ReadOnly<D: Dial> {
    client: Client<D>,
}

impl<D: Dial> std::fmt::Debug for ReadOnly<D> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReadOnly").finish_non_exhaustive()
    }
}

impl<D: Dial> ReadOnly<D> {
    /// The read-only client opening its connections through `dial`.
    pub fn new(dial: D) -> Self {
        Self {
            client: Client::new(dial, AGENT),
        }
    }
}

impl<D: Dial> Https for ReadOnly<D> {
    fn request(
        &mut self,
        method: &str,
        host: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<Reply, String> {
        if !allowed(method, host, path) {
            let route = path.split_once('?').map_or(path, |(route, _)| route);
            return Err(format!(
                "the read-only guard refused {method} {host}{route}"
            ));
        }
        self.client.request(method, host, path, headers, body)
    }
}

/// Whether `method` on `host` and `path` (with its query) is a call the connectors may send:
/// `POST` of the registry's token endpoint, and `GET` of Gmail's message list or of one message
/// by its id.
pub fn allowed(method: &str, host: &str, path: &str) -> bool {
    let route = path.split_once('?').map_or(path, |(route, _)| route);
    match method {
        "POST" => google::registry()
            .is_ok_and(|(connector, oauth)| host == connector.host() && route == oauth.token_path),
        "GET" => {
            host == gmail::HOST
                && (route == gmail::MESSAGES
                    || route
                        .strip_prefix(gmail::MESSAGES)
                        .and_then(|rest| rest.strip_prefix('/'))
                        .is_some_and(gmail::is_message_id))
        }
        _ => false,
    }
}
