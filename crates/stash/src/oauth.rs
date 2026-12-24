//! An OAuth connector's values (ADR-0159 section 6): the client the owner sends with /secret, the
//! grant paseka writes after the owner's consent, the consent page and the form encoding of the
//! token calls. No error and no `Debug` output holds a secret, a token or a code.

use std::fmt;

use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Value, json};

use crate::connectors::{OAuth, Service};
use crate::hex;

/// Random bytes of a consent's `state`.
const STATE_BYTES: usize = 32;

/// A Web application OAuth client: `{"web": {"client_id", "client_secret", ...}}` as Google Cloud
/// Console downloads it.
#[derive(Clone, PartialEq, Eq)]
pub struct Client {
    /// The client id, which the consent page carries.
    pub id: String,
    /// The client secret, sent only in the token calls' bodies.
    pub secret: String,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl Client {
    /// The client of the stash value `value`.
    ///
    /// # Errors
    /// [`NOT_A_WEB_CLIENT`] when `value` is not the JSON of a Web application client.
    pub fn parse(value: &str) -> Result<Self, &'static str> {
        let json: Value = serde_json::from_slice(value.as_bytes()).map_err(|_| NOT_A_WEB_CLIENT)?;
        let text = |key: &str| {
            json["web"][key]
                .as_str()
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
                .ok_or(NOT_A_WEB_CLIENT)
        };
        Ok(Self {
            id: text("client_id")?,
            secret: text("client_secret")?,
        })
    }
}

/// Why a stash value is not a client, after its name; none of the value.
pub const NOT_A_WEB_CLIENT: &str =
    "is not the JSON of a Web application OAuth client from Google Cloud Console";

/// What a consent granted, the value paseka writes under the connector's grant: the refresh token
/// and the granted scopes as the token endpoint's `scope` last named them, space-separated.
#[derive(Clone, PartialEq, Eq)]
pub struct Grant {
    /// The refresh token.
    pub refresh_token: String,
    /// The granted scopes, space-separated.
    pub scope: String,
}

impl fmt::Debug for Grant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Grant")
            .field("scope", &self.scope)
            .finish_non_exhaustive()
    }
}

impl Grant {
    /// The grant of the stash value `value`.
    ///
    /// # Errors
    /// `value` is not the JSON object of [`Grant::to_json`].
    pub fn parse(value: &str) -> Result<Self, &'static str> {
        const BAD: &str = "is not the grant paseka writes";
        let json: Value = serde_json::from_slice(value.as_bytes()).map_err(|_| BAD)?;
        match (json["refresh_token"].as_str(), json["scope"].as_str()) {
            (Some(refresh_token), Some(scope)) if !refresh_token.is_empty() => Ok(Self {
                refresh_token: refresh_token.to_owned(),
                scope: scope.to_owned(),
            }),
            _ => Err(BAD),
        }
    }

    /// The stash value: `{"refresh_token", "scope"}`.
    pub fn to_json(&self) -> String {
        json!({"refresh_token": self.refresh_token, "scope": self.scope}).to_string()
    }

    /// Whether this grant holds the scope of `service`.
    pub fn holds(&self, service: &Service) -> bool {
        self.scope.split(' ').any(|s| s == service.scope)
    }
}

/// A fresh consent `state`: 256 random bits in hex.
///
/// # Errors
/// The system's random source failed.
pub fn state() -> Result<String, String> {
    let mut bytes = [0_u8; STATE_BYTES];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "the system random source failed".to_owned())?;
    Ok(hex(&bytes))
}

/// The consent page of `oauth` for the client `client_id`: every service's scope at once, offline
/// access, the scopes granted before included, the consent screen forced so a refresh token comes
/// back, `redirect_uri` and `state`.
pub fn authorize_url(oauth: &OAuth, client_id: &str, redirect_uri: &str, state: &str) -> String {
    let scope: Vec<&str> = oauth.services.iter().map(|s| s.scope).collect();
    let query = form(&[
        ("client_id", client_id),
        ("redirect_uri", redirect_uri),
        ("response_type", "code"),
        ("scope", &scope.join(" ")),
        ("access_type", "offline"),
        ("include_granted_scopes", "true"),
        ("prompt", "consent"),
        ("state", state),
    ]);
    format!("{}?{}", oauth.authorize, String::from_utf8_lossy(&query))
}

/// The form body of the refresh of `grant` with `client` at the token endpoint, which answers a
/// fresh access token and the scopes still granted.
pub fn refresh_form(client: &Client, grant: &Grant) -> Vec<u8> {
    form(&[
        ("grant_type", "refresh_token"),
        ("client_id", &client.id),
        ("client_secret", &client.secret),
        ("refresh_token", &grant.refresh_token),
    ])
}

/// `pairs` as `application/x-www-form-urlencoded`: each name as it is, a literal of `a-z` and `_`,
/// each value with every byte outside `A-Z a-z 0-9 - . _ ~` as `%XX`, so the same text serves a
/// query and a form body.
pub fn form(pairs: &[(&str, &str)]) -> Vec<u8> {
    let mut out = Vec::new();
    for (name, value) in pairs {
        if !out.is_empty() {
            out.push(b'&');
        }
        out.extend_from_slice(name.as_bytes());
        out.push(b'=');
        for &byte in value.as_bytes() {
            if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
                out.push(byte);
            } else {
                out.extend_from_slice(&[
                    b'%',
                    DIGITS[usize::from(byte >> 4)],
                    DIGITS[usize::from(byte & 0xf)],
                ]);
            }
        }
    }
    out
}

/// The upper-case hex digits of `%XX`.
const DIGITS: &[u8; 16] = b"0123456789ABCDEF";

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::connectors::{Check, find};

    fn google() -> OAuth {
        match find("google").unwrap().check {
            Check::OAuth(oauth) => oauth,
            Check::Header(_) => panic!("google is an OAuth connector"),
        }
    }

    #[test]
    fn a_web_client_parses_and_its_secret_stays_out_of_debug() {
        let client = Client::parse(
            r#"{"web": {"client_id": "id-0000.apps.googleusercontent.com",
                "client_secret": "client-secret-0000", "redirect_uris": []}}"#,
        )
        .unwrap();
        assert_eq!(client.id, "id-0000.apps.googleusercontent.com");
        assert_eq!(client.secret, "client-secret-0000");
        assert!(!format!("{client:?}").contains("client-secret-0000"));
    }

    #[test]
    fn a_value_that_is_not_a_web_client_says_what_to_send_without_echoing_it() {
        for value in [
            "client-secret-0000",
            r#"{"installed": {"client_id": "a", "client_secret": "client-secret-0000"}}"#,
            r#"{"client_secret": "client-secret-0000"}"#,
            r#"{"web": {"client_secret": "client-secret-0000"}}"#,
            r#"{"web": {"client_id": "a", "client_secret": ""}}"#,
        ] {
            assert_eq!(Client::parse(value), Err(NOT_A_WEB_CLIENT), "{value}");
        }
    }

    #[test]
    fn a_grant_round_trips_and_names_the_services_its_scope_grants() {
        let grant = Grant {
            refresh_token: "refresh-0000".to_owned(),
            scope: "https://www.googleapis.com/auth/calendar https://www.googleapis.com/auth/gmail.modify"
                .to_owned(),
        };
        let back = Grant::parse(&grant.to_json()).unwrap();
        assert_eq!(back, grant);
        assert!(!format!("{back:?}").contains("refresh-0000"));
        let oauth = google();
        let granted: Vec<&str> = oauth
            .services
            .iter()
            .filter(|s| back.holds(s))
            .map(|s| s.name)
            .collect();
        assert_eq!(granted, ["gmail", "calendar"]);
        assert!(Grant::parse(r#"{"scope": ""}"#).is_err());
    }

    #[test]
    fn the_refresh_form_carries_the_grant_and_the_client_encoded() {
        let client = Client {
            id: "id-0000.apps.googleusercontent.com".to_owned(),
            secret: "s/0".to_owned(),
        };
        let grant = Grant {
            refresh_token: "r+0".to_owned(),
            scope: String::new(),
        };
        assert_eq!(
            String::from_utf8(refresh_form(&client, &grant)).unwrap(),
            "grant_type=refresh_token&client_id=id-0000.apps.googleusercontent.com\
             &client_secret=s%2F0&refresh_token=r%2B0"
        );
    }

    #[test]
    fn the_consent_page_asks_every_scope_offline_with_the_granted_ones_and_a_forced_consent() {
        let oauth = google();
        let url = authorize_url(
            &oauth,
            "id-0000.apps.googleusercontent.com",
            "http://127.0.0.1:8760/api/connectors/google/callback",
            "abc",
        );
        let scope = oauth
            .services
            .iter()
            .map(|s| s.scope.replace(':', "%3A").replace('/', "%2F"))
            .collect::<Vec<_>>()
            .join("%20");
        assert_eq!(
            url,
            format!(
                "https://accounts.google.com/o/oauth2/v2/auth?client_id=id-0000.apps.googleusercontent.com\
                 &redirect_uri=http%3A%2F%2F127.0.0.1%3A8760%2Fapi%2Fconnectors%2Fgoogle%2Fcallback\
                 &response_type=code&scope={scope}&access_type=offline&include_granted_scopes=true\
                 &prompt=consent&state=abc"
            )
        );
    }

    #[test]
    fn each_state_is_fresh_and_of_256_bits() {
        let (a, b) = (state().unwrap(), state().unwrap());
        assert_ne!(a, b);
        assert_eq!(a.len(), 64);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn debug_names_the_type_and_the_public_part_without_the_secret() {
        let client = Client {
            id: "id-0000".to_owned(),
            secret: "client-secret-0000".to_owned(),
        };
        let shown = format!("{client:?}");
        assert!(shown.starts_with("Client"), "{shown}");
        assert!(shown.contains("id-0000"), "{shown}");
        assert!(!shown.contains("client-secret-0000"), "{shown}");
        let grant = Grant {
            refresh_token: "refresh-0000".to_owned(),
            scope: "scope-0000".to_owned(),
        };
        let shown = format!("{grant:?}");
        assert!(shown.starts_with("Grant"), "{shown}");
        assert!(shown.contains("scope-0000"), "{shown}");
        assert!(!shown.contains("refresh-0000"), "{shown}");
    }

    #[test]
    fn a_grant_with_an_empty_refresh_token_is_refused() {
        assert_eq!(
            Grant::parse(r#"{"refresh_token": "", "scope": "scope-0000"}"#),
            Err("is not the grant paseka writes")
        );
    }
}
