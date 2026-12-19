//! The holder of a run's grant (ADR-0191): the process `paseka-connectors-https`, which the broker
//! starts for a run whose key is a grant of the registry or a registered api source (ADR-0193
//! section 10). It reads the grant's secrets once, refreshes an OAuth grant's access token and
//! sends each call the broker passed with it over TLS; the token and the key never leave this
//! process.

use std::collections::BTreeMap;
use std::io::{self, BufRead, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::process::ExitCode;
use std::time::Duration;

use paseka_contracts::generated::c11::{BrokerCallError, BrokerCallReply};
use paseka_https::{Client, Dial, Https, Reply, TIMEOUT, TOO_LARGE, Tls, TlsConfig};
use paseka_stash::connectors::{self, Check, Connector, OAuth, Service};
use paseka_stash::oauth::{self, Grant, refresh_form};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::api::Api;
use super::broker::{class, failed, route};

/// The holder's program, beside `paseka-connectors`.
pub const PROGRAM: &str = "paseka-connectors-https";
/// Under the test switch `connectors-loopback-http`, the variable naming the loopback `ip:port`
/// the holder sends every call to as plain HTTP.
pub const LOOPBACK: &str = "PASEKA_CONNECTORS_HTTPS_LOOPBACK";
/// The name the holder gives itself in `User-Agent`.
const AGENT: &str = "paseka-connectors-https";
/// How long one address may take to connect.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Bytes of a line from the broker, newline included: a call with its body (ADR-0194).
const MAX_LINE: u64 = super::broker::MAX_CALL_LINE + 4096;

/// The holder's first line: the registry entry of the grant, or the custom connector of an api
/// source with its registration, and the stash secrets by name.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Credential {
    pub(crate) entry: String,
    pub(crate) secrets: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) api: Option<Api>,
}

/// One call the broker passes on: the service of the operation it matched, and the request.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Held {
    pub(crate) service: String,
    pub(crate) method: String,
    pub(crate) host: String,
    pub(crate) path: String,
    /// The JSON body of a write, sent as `application/json` (ADR-0194 section 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) body: Option<serde_json::Map<String, Value>>,
}

/// A call's typed failure.
#[derive(Debug, Clone)]
struct Failure {
    code: BrokerCallError,
    message: String,
}

fn fail(code: BrokerCallError, message: impl Into<String>) -> Failure {
    Failure {
        code,
        message: message.into(),
    }
}

/// The grant's registry entry and its client and grant from the stash.
struct Key {
    connector: &'static Connector,
    oauth: &'static OAuth,
    client: oauth::Client,
    grant: Grant,
}

/// A fresh access token and the scopes the token endpoint answered with it.
struct Access {
    token: String,
    scope: Option<String>,
}

/// An api source's registration and the value of its secret.
struct ApiKey {
    api: Api,
    value: String,
}

/// What the holder sends a run's calls with.
enum Sender {
    /// A grant of the registry, with its access token once the first call refreshed it.
    Grant {
        key: Result<Key, Failure>,
        access: Option<Result<Access, Failure>>,
    },
    /// An api source's key.
    Api(Result<ApiKey, Failure>),
}

impl Sender {
    fn of(credential: &Credential) -> Self {
        match &credential.api {
            Some(api) => Self::Api(api_key(api, &credential.secrets)),
            None => Self::Grant {
                key: key(credential),
                access: None,
            },
        }
    }

    fn send(&mut self, https: &mut dyn Https, held: &Held) -> Result<Reply, Failure> {
        match self {
            Self::Grant { key, access } => send(key.as_ref(), access, https, held),
            Self::Api(key) => send_api(key.as_ref().map_err(Failure::clone)?, https, held),
        }
    }
}

/// One run of the holder on stdin and stdout, sending through TLS, or under the test switch
/// through the loopback address `loopback`.
pub fn main(loopback: Option<&str>) -> ExitCode {
    let dial = match loopback {
        Some(addr) => addr
            .parse()
            .map_err(|e| format!("{LOOPBACK} {addr:?}: {e}"))
            .and_then(Direct::loopback),
        None => Direct::tls(),
    };
    let ended = dial.and_then(|dial| {
        let mut https = Client::new(dial, AGENT);
        serve(
            &mut io::stdin().lock(),
            &mut io::stdout().lock(),
            &mut https,
        )
        .map_err(|e| e.to_string())
    });
    match ended {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{PROGRAM}: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Answers the calls on `input` through `https` until `input` ends: the first line is the
/// grant's credential, each later one a call the broker allowed, answered by one C11
/// `BrokerCallReply` line and the body that line announces.
///
/// # Errors
/// `input` or `output` fails, or a line is not one the broker writes.
pub fn serve(
    input: &mut impl BufRead,
    output: &mut impl Write,
    https: &mut dyn Https,
) -> io::Result<()> {
    let credential: Credential =
        read(input)?.ok_or_else(|| io::Error::other("no credential line"))?;
    let mut sender = Sender::of(&credential);
    while let Some(held) = read::<Held>(input)? {
        let (reply, body) = match sender.send(https, &held) {
            Ok(reply) => (
                BrokerCallReply {
                    status: Some(u64::from(reply.status)),
                    length: Some(u64::try_from(reply.body.len()).map_err(io::Error::other)?),
                    error: None,
                    message: None,
                    operation: None,
                    tag: None,
                    confirm: None,
                },
                reply.body,
            ),
            Err(failure) => (failed(failure.code, failure.message), Vec::new()),
        };
        let mut line = serde_json::to_vec(&reply)?;
        line.push(b'\n');
        output.write_all(&line)?;
        output.write_all(&body)?;
        output.flush()?;
    }
    Ok(())
}

/// The next line of `input` as a `T`; none at its end.
fn read<T: DeserializeOwned>(input: &mut impl BufRead) -> io::Result<Option<T>> {
    let mut line = Vec::new();
    if input.by_ref().take(MAX_LINE).read_until(b'\n', &mut line)? == 0 {
        return Ok(None);
    }
    let text = line
        .strip_suffix(b"\n")
        .ok_or_else(|| io::Error::other("a line without its newline or over 64 KiB"))?;
    // The error names no field: the credential line holds secrets.
    serde_json::from_slice(text)
        .map(Some)
        .map_err(|_| io::Error::other("a line that is not what the broker writes"))
}

/// The key of `credential`: its registry entry, the client of the entry's first secret and the
/// grant of its `grant` secret.
fn key(credential: &Credential) -> Result<Key, Failure> {
    let entry = connectors::find(&credential.entry);
    let Some((connector, Check::OAuth(oauth))) = entry.map(|c| (c, &c.check)) else {
        return Err(fail(
            BrokerCallError::Internal,
            format!("the registry has no grant {}", credential.entry),
        ));
    };
    let value = |name: &str| {
        credential.secrets.get(name).ok_or_else(|| {
            fail(
                BrokerCallError::KeyUnreadable,
                format!("the grant has no secret {name}"),
            )
        })
    };
    let unreadable =
        |name: &str, why: &str| fail(BrokerCallError::KeyUnreadable, format!("{name} {why}"));
    let (client_name, grant_name) = (connector.secret(), oauth.grant);
    let client =
        oauth::Client::parse(value(client_name)?).map_err(|e| unreadable(client_name, e))?;
    let grant = Grant::parse(value(grant_name)?).map_err(|e| unreadable(grant_name, e))?;
    Ok(Key {
        connector,
        oauth,
        client,
        grant,
    })
}

/// The response to `held`, sent with the access token, which the first call refreshes.
fn send(
    key: Result<&Key, &Failure>,
    access: &mut Option<Result<Access, Failure>>,
    https: &mut dyn Https,
    held: &Held,
) -> Result<Reply, Failure> {
    let key = key.map_err(Failure::clone)?;
    let service = (key.oauth.services.iter())
        .find(|s| s.name == held.service)
        .ok_or_else(|| {
            fail(
                BrokerCallError::Internal,
                format!("{} has no service {}", key.connector.name, held.service),
            )
        })?;
    if !key.grant.holds(service) {
        return Err(ungranted(key.connector, service));
    }
    let access = access
        .get_or_insert_with(|| refresh(https, key))
        .as_ref()
        .map_err(Failure::clone)?;
    if (access.scope.as_deref()).is_some_and(|scope| !scope.split(' ').any(|s| s == service.scope))
    {
        return Err(ungranted(key.connector, service));
    }
    let bearer = format!("Bearer {}", access.token);
    request(https, held, ("Authorization", &bearer))
}

/// The key of the api source `api`: the value of its secret in `secrets`.
fn api_key(api: &Api, secrets: &BTreeMap<String, String>) -> Result<ApiKey, Failure> {
    let value = secrets.get(&api.secret).ok_or_else(|| {
        fail(
            BrokerCallError::KeyUnreadable,
            format!("the registration has no secret {}", api.secret),
        )
    })?;
    Ok(ApiKey {
        api: api.clone(),
        value: value.clone(),
    })
}

/// The response to `held`, sent with the key in the registered header after its prefix; only a
/// call the registration declares goes out.
fn send_api(key: &ApiKey, https: &mut dyn Https, held: &Held) -> Result<Reply, Failure> {
    let api = &key.api;
    if api
        .operation(&held.method, &held.host, route(&held.path))
        .is_none()
    {
        return Err(fail(
            BrokerCallError::NotDeclared,
            format!(
                "the registration declares no {} {}{}",
                held.method,
                held.host,
                route(&held.path)
            ),
        ));
    }
    let keyed = format!("{}{}", api.prefix, key.value);
    request(https, held, (&api.header, &keyed))
}

/// The response to `held` with the credential header `credential`.
fn request(https: &mut dyn Https, held: &Held, credential: (&str, &str)) -> Result<Reply, Failure> {
    let call = format!("{} {}{}", held.method, held.host, route(&held.path));
    let body = match &held.body {
        Some(body) => serde_json::to_vec(body).map_err(|e| {
            fail(
                BrokerCallError::Internal,
                format!("{call}: the body does not encode: {e}"),
            )
        })?,
        None => Vec::new(),
    };
    let json = [
        ("Accept", "application/json"),
        credential,
        ("Content-Type", "application/json"),
    ];
    let headers = if held.body.is_some() {
        &json[..]
    } else {
        &json[..2]
    };
    https
        .request(&held.method, &held.host, &held.path, headers, &body)
        .map_err(|e| {
            if e.ends_with(TOO_LARGE) {
                fail(BrokerCallError::TooLarge, format!("{call}: {TOO_LARGE}"))
            } else {
                fail(
                    BrokerCallError::SourceUnavailable,
                    format!("{call} failed: {e}"),
                )
            }
        })
}

/// The `auth_failed` of a grant without the scope of `service`.
fn ungranted(connector: &Connector, service: &Service) -> Failure {
    fail(
        BrokerCallError::AuthFailed,
        format!(
            "the {} grant holds no {} scope: the owner ticks {} for {} on Settings -> \
             Connectors and allows it on {}'s screen",
            connector.title_en,
            service.name,
            service.title_en,
            connector.title_en,
            connector.title_en
        ),
    )
}

/// A fresh access token: the refresh of the key's grant with its client at the registry's token
/// endpoint.
///
/// # Errors
/// `source_unavailable` when the call fails, answers HTTP 429 or a 5xx, or answers no token;
/// `auth_failed` when the endpoint refuses the grant or the client with another status.
fn refresh(https: &mut dyn Https, key: &Key) -> Result<Access, Failure> {
    let host = key.connector.host();
    let call = format!("the token refresh at {host}");
    let headers = [
        ("Accept", "application/json"),
        ("Content-Type", "application/x-www-form-urlencoded"),
    ];
    let body = refresh_form(&key.client, &key.grant);
    let reply = https
        .request("POST", host, key.oauth.token_path, &headers, &body)
        .map_err(|e| {
            fail(
                BrokerCallError::SourceUnavailable,
                format!("{call} failed: {e}"),
            )
        })?;
    let answer: Option<Value> = serde_json::from_slice(&reply.body).ok();
    if !(200..300).contains(&reply.status) {
        let code = if reply.status == 429 || reply.status >= 500 {
            BrokerCallError::SourceUnavailable
        } else {
            BrokerCallError::AuthFailed
        };
        let reason = (answer.as_ref())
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
            BrokerCallError::SourceUnavailable,
            format!("{call} answered no JSON"),
        )
    })?;
    let token = answer["access_token"]
        .as_str()
        .filter(|t| !t.is_empty() && !t.contains(['\r', '\n']))
        .ok_or_else(|| {
            fail(
                BrokerCallError::SourceUnavailable,
                format!("{call} answered no access token"),
            )
        })?;
    Ok(Access {
        token: token.to_owned(),
        scope: answer["scope"].as_str().map(str::to_owned),
    })
}

/// How the holder reaches a host: TLS to `host:443` at public addresses only, or under the test
/// switch plain HTTP to one loopback address.
pub struct Direct {
    mode: Mode,
}

enum Mode {
    Tls(TlsConfig),
    Loopback(SocketAddr),
}

impl Direct {
    /// TLS with the bundled web roots.
    ///
    /// # Errors
    /// TLS cannot be configured.
    pub fn tls() -> Result<Self, String> {
        Ok(Self {
            mode: Mode::Tls(paseka_https::tls_config()?),
        })
    }

    /// Plain HTTP to `addr` for every host.
    ///
    /// # Errors
    /// `addr` is not a loopback address.
    pub fn loopback(addr: SocketAddr) -> Result<Self, String> {
        if addr.ip().is_loopback() {
            Ok(Self {
                mode: Mode::Loopback(addr),
            })
        } else {
            Err(format!("{addr} is not a loopback address"))
        }
    }
}

impl Dial for Direct {
    type Conn = Conn;

    fn dial(&mut self, host: &str) -> Result<Conn, String> {
        match &self.mode {
            Mode::Loopback(addr) => connect(&[*addr]).map(Conn::Plain),
            Mode::Tls(config) => {
                let addresses: Vec<SocketAddr> = (host, 443)
                    .to_socket_addrs()
                    .map_err(|e| format!("resolve {host}: {e}"))?
                    .collect();
                if let Some(kind) = addresses.iter().find_map(|a| class(a.ip())) {
                    return Err(format!("{host} resolves to a {kind} address"));
                }
                let tcp = connect(&addresses)?;
                paseka_https::tls(config, host, tcp).map(|tls| Conn::Tls(Box::new(tls)))
            }
        }
    }
}

/// A TCP connection to the first of `addresses` that answers within [`CONNECT_TIMEOUT`], with
/// the client's read and write timeouts.
fn connect(addresses: &[SocketAddr]) -> Result<TcpStream, String> {
    let mut last = "no address".to_owned();
    for address in addresses {
        match TcpStream::connect_timeout(address, CONNECT_TIMEOUT) {
            Ok(tcp) => {
                tcp.set_read_timeout(Some(TIMEOUT))
                    .and_then(|()| tcp.set_write_timeout(Some(TIMEOUT)))
                    .map_err(|e| format!("socket: {e}"))?;
                return Ok(tcp);
            }
            Err(e) => last = format!("connect {address}: {e}"),
        }
    }
    Err(last)
}

/// One connection of the holder.
pub enum Conn {
    /// TLS to the host.
    Tls(Box<Tls<TcpStream>>),
    /// Plain HTTP to the test switch's loopback address.
    Plain(TcpStream),
}

impl Read for Conn {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Tls(stream) => stream.read(buf),
            Self::Plain(stream) => stream.read(buf),
        }
    }
}

impl Write for Conn {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Tls(stream) => stream.write(buf),
            Self::Plain(stream) => stream.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Tls(stream) => stream.flush(),
            Self::Plain(stream) => stream.flush(),
        }
    }
}

#[cfg(test)]
pub(super) fn loopback_client(addr: SocketAddr) -> Client<Direct> {
    Client::new(Direct::loopback(addr).expect("loopback"), AGENT)
}

#[cfg(test)]
mod tests {
    use std::io::BufReader;

    use super::*;
    use crate::connectors::fake_google::{
        ACCESS_TOKEN, CALENDAR_SCOPE, FakeGoogle, GMAIL_SCOPE, MESSAGE, Seen, credential_line,
        message_body,
    };

    /// The reply lines and bodies of `calls` sent after `credential`, against `google`.
    fn answers(google: &FakeGoogle, credential: &str, calls: &[Held]) -> Vec<(Value, Vec<u8>)> {
        let mut input = format!("{credential}\n");
        for held in calls {
            input.push_str(&serde_json::to_string(held).expect("held"));
            input.push('\n');
        }
        let mut output = Vec::new();
        let mut https = loopback_client(google.addr);
        serve(
            &mut BufReader::new(input.as_bytes()),
            &mut output,
            &mut https,
        )
        .expect("serve");
        let mut rest = output.as_slice();
        let mut got = Vec::new();
        while let Some(end) = rest.iter().position(|&b| b == b'\n') {
            let reply: Value = serde_json::from_slice(&rest[..end]).expect("reply");
            let length = usize::try_from(reply["length"].as_u64().unwrap_or(0)).expect("length");
            got.push((reply, rest[end + 1..end + 1 + length].to_vec()));
            rest = &rest[end + 1 + length..];
        }
        got
    }

    fn raw(id: &str) -> Held {
        Held {
            service: "gmail".to_owned(),
            method: "GET".to_owned(),
            host: "gmail.googleapis.com".to_owned(),
            path: format!("{MESSAGE}/{id}?format=raw"),
            body: None,
        }
    }

    #[test]
    fn one_refresh_serves_every_call_and_each_answer_carries_its_body() {
        let google = FakeGoogle::start();
        let got = answers(
            &google,
            &credential_line(Some(GMAIL_SCOPE)),
            &[raw("18c0000000000001"), raw("18c0000000000002")],
        );
        let bodies: Vec<(Option<u64>, Vec<u8>)> = got
            .into_iter()
            .map(|(reply, body)| (reply["status"].as_u64(), body))
            .collect();
        assert_eq!(
            bodies,
            [
                (Some(200), message_body("18c0000000000001")),
                (Some(200), message_body("18c0000000000002")),
            ]
        );
        let bearer = format!("Bearer {ACCESS_TOKEN}");
        let seen = google.take_seen();
        assert_eq!(
            seen.iter().map(Seen::line).collect::<Vec<_>>(),
            [
                "POST /token".to_owned(),
                format!("GET {MESSAGE}/18c0000000000001?format=raw"),
                format!("GET {MESSAGE}/18c0000000000002?format=raw"),
            ]
        );
        assert!(
            seen[1..]
                .iter()
                .all(|s| s.authorization.as_deref() == Some(bearer.as_str())),
            "each call carries the refreshed access token"
        );
    }

    #[test]
    fn an_answer_over_the_cap_is_too_large_and_the_next_call_still_answers() {
        let google = FakeGoogle::start();
        google.oversize("18c0000000000001");
        let got = answers(
            &google,
            &credential_line(Some(GMAIL_SCOPE)),
            &[raw("18c0000000000001"), raw("18c0000000000002")],
        );
        assert_eq!(
            got[0].0,
            serde_json::json!({
                "error": "too_large",
                "message": format!("GET gmail.googleapis.com{MESSAGE}/18c0000000000001: {TOO_LARGE}"),
            })
        );
        assert_eq!(got[1].0["status"], 200);
    }

    #[test]
    fn a_grant_without_the_service_or_a_missing_secret_answers_before_any_request() {
        let google = FakeGoogle::start();
        let ungranted = "the Google grant holds no gmail scope: the owner ticks Gmail for Google \
                         on Settings -> Connectors and allows it on Google's screen";
        let cases = [
            (credential_line(Some(CALENDAR_SCOPE)), "auth_failed", ungranted.to_owned()),
            (
                credential_line(None),
                "key_unreadable",
                "the grant has no secret GOOGLE_OAUTH_TOKEN".to_owned(),
            ),
            (
                r#"{"entry":"google","secrets":{"GOOGLE_OAUTH_CLIENT":"{}","GOOGLE_OAUTH_TOKEN":"{}"}}"#
                    .to_owned(),
                "key_unreadable",
                format!("GOOGLE_OAUTH_CLIENT {}", oauth::NOT_A_WEB_CLIENT),
            ),
        ];
        for (credential, code, message) in cases {
            let got = answers(&google, &credential, &[raw("18c0000000000001")]);
            assert_eq!(
                got[0].0,
                serde_json::json!({"error": code, "message": message}),
                "{code}"
            );
        }
        assert_eq!(google.take_lines(), [] as [String; 0]);
    }

    #[test]
    fn a_refused_or_failed_refresh_answers_every_call_without_a_request() {
        let refresh = "the token refresh at oauth2.googleapis.com answered HTTP";
        let cases = [
            (
                400,
                r#"{"error": "invalid_grant", "error_description": "Token has been revoked."}"#,
                "auth_failed",
                format!("{refresh} 400 invalid_grant"),
            ),
            (503, "{}", "source_unavailable", format!("{refresh} 503")),
        ];
        for (status, body, code, message) in cases {
            let google = FakeGoogle::start();
            google.token_answer(status, body);
            let got = answers(
                &google,
                &credential_line(Some(GMAIL_SCOPE)),
                &[raw("18c0000000000001"), raw("18c0000000000002")],
            );
            let want = serde_json::json!({"error": code, "message": message});
            assert_eq!(
                got.iter()
                    .map(|(reply, _)| reply.clone())
                    .collect::<Vec<_>>(),
                [want.clone(), want]
            );
            assert_eq!(google.take_lines(), ["POST /token"]);
        }
    }

    #[test]
    fn an_api_key_goes_only_with_a_declared_read_of_its_host() {
        let google = FakeGoogle::start();
        let registration = serde_json::json!({"host": "api.example.test", "header": "X-Api-Key",
            "prefix": "", "secret": "NOTES_KEY"});
        let credential = |secrets: Value| {
            serde_json::json!({"entry": "notes", "secrets": secrets, "api": registration})
                .to_string()
        };
        let held = |method: &str, host: &str| Held {
            service: "api".to_owned(),
            method: method.to_owned(),
            host: host.to_owned(),
            path: MESSAGE.to_owned(),
            body: None,
        };
        let keyed = credential(serde_json::json!({"NOTES_KEY": "synthetic-key-one"}));
        let got = answers(
            &google,
            &keyed,
            &[
                held("POST", "api.example.test"),
                held("GET", "other.example.test"),
                held("GET", "api.example.test"),
            ],
        );
        let codes: Vec<Option<&str>> = got
            .iter()
            .map(|(reply, _)| reply["error"].as_str())
            .collect();
        assert_eq!(codes, [Some("not_declared"), Some("not_declared"), None]);
        assert_eq!(got[2].0["status"], 200);
        assert_eq!(google.take_lines(), [format!("GET {MESSAGE}")]);

        let unkeyed = credential(serde_json::json!({}));
        let got = answers(&google, &unkeyed, &[held("GET", "api.example.test")]);
        assert_eq!(
            got[0].0,
            serde_json::json!({"error": "key_unreadable",
                "message": "the registration has no secret NOTES_KEY"})
        );
        assert_eq!(google.take_lines(), [] as [String; 0]);
    }
}
