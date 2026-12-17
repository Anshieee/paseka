//! An OAuth connector's call at its token endpoint (ADR-0159 section 6): the live check's refresh
//! of the stored grant, or the exchange of a consent's code into that grant, a form POST with the
//! client from the stash. The client secret, the refresh token and the code travel only in the
//! request body; no outcome holds one.

use std::time::SystemTime;

use paseka_stash::connectors::{Connector, OAuth};
use paseka_stash::oauth::{Client, Grant, form, refresh_form};
use paseka_stash::{Secret, Store};
use serde_json::Value;

use crate::connector::{Outcome, agent, base_url, refused, unreachable, unreadable};

/// Most bytes of one token answer read.
const MAX_ANSWER_BYTES: u64 = 64 * 1024;

/// The token call of `connector`: with `consent`, its redirect URI and code, the exchange of the
/// code; without, the refresh of the stored grant. A 2xx answer naming the granted `scope` passes
/// and is stored as the grant, with the answer's refresh token or else the stored one.
pub fn token(
    connector: &Connector,
    oauth: &OAuth,
    store: &Store,
    consent: Option<(&str, &str)>,
) -> Outcome {
    let name = connector.secret();
    let client = match store.get(name).map(|v| v.map(|v| Client::parse(&v))) {
        Ok(Some(Ok(client))) => client,
        Ok(Some(Err(e))) => return Outcome::Failed(format!("{name} {e}")),
        Ok(None) => {
            return Outcome::NotConnected(format!(
                "not connected: no {name} in the stash, send the bot /secret {name} with {}",
                oauth.credential
            ));
        }
        Err(e) => return unreadable(&e),
    };
    let mut stored = None;
    let (what, body) = if let Some((redirect_uri, code)) = consent {
        (
            "the code exchange",
            form(&[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("client_id", &client.id),
                ("client_secret", &client.secret),
                ("redirect_uri", redirect_uri),
            ]),
        )
    } else {
        let grant = match store.get(oauth.grant).map(|v| v.map(|v| Grant::parse(&v))) {
            Ok(Some(Ok(grant))) => stored.insert(grant),
            Ok(Some(Err(e))) => return Outcome::Ungranted(format!("{} {e}", oauth.grant)),
            Ok(None) => {
                return Outcome::NotConnected(format!(
                    "not connected: no {} in the stash, tick a service on Settings -> \
                     Connectors and allow it on {}'s screen",
                    oauth.grant, connector.title_en
                ));
            }
            Err(e) => return unreadable(&e),
        };
        (oauth.what, refresh_form(&client, grant))
    };
    let call = format!("{what} at {}", connector.host());
    let (status, bytes) = match post(connector, oauth, &body) {
        Ok(answered) => answered,
        Err(e) => return unreachable(&call, e),
    };
    let answer: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let mut line = format!("{call} answered HTTP {}", status.as_u16());
    if !status.is_success() {
        return if matches!(status.as_u16(), 400 | 401) && answer["error"] == "invalid_grant" {
            line.push_str(" invalid_grant");
            Outcome::Ungranted(line)
        } else {
            refused(status, line)
        };
    }
    let refresh_token = answer["refresh_token"]
        .as_str()
        .filter(|t| !t.is_empty())
        .or(stored.as_ref().map(|g| g.refresh_token.as_str()));
    let (Some(refresh_token), Some(scope)) = (refresh_token, answer["scope"].as_str()) else {
        return Outcome::Failed(format!(
            "{line} without a refresh token and the granted scope"
        ));
    };
    let grant = Grant {
        refresh_token: refresh_token.to_owned(),
        scope: scope.to_owned(),
    };
    if stored.as_ref() != Some(&grant) {
        let secret = Secret {
            name: oauth.grant.to_owned(),
            comment: "OAuth refresh token and granted scopes, written by paseka".to_owned(),
            value: grant.to_json(),
        };
        let updated = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        if let Err(e) = store.put(&secret, updated) {
            return Outcome::Failed(format!("stash: {} not stored: {e}", oauth.grant));
        }
    }
    line.insert_str(0, "connected: ");
    Outcome::Passed(line)
}

/// One form POST of `body` to the token endpoint of `connector`; its status and at most
/// `MAX_ANSWER_BYTES` of its answer.
fn post(
    connector: &Connector,
    oauth: &OAuth,
    body: &[u8],
) -> Result<(ureq::http::StatusCode, Vec<u8>), ureq::Error> {
    let mut uri = base_url(connector.host());
    uri.push_str(oauth.token_path);
    let request = ureq::http::Request::builder()
        .method("POST")
        .uri(uri)
        .header("Accept", "application/json")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(body)?;
    let mut response = agent().run(request)?;
    let bytes = response
        .body_mut()
        .with_config()
        .limit(MAX_ANSWER_BYTES)
        .read_to_vec()?;
    Ok((response.status(), bytes))
}
