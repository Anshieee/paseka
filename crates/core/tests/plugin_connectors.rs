//! The plugin host's client operations `connectors`, `connector_authorize` and `connector_grant`
//! (ADR-0159 section 6): `paseka-plugins serve` runs `paseka-tg connector NAME` for each connector
//! and `paseka-tg connector-grant google` beside it, built with the `connector-loopback-http` test
//! switch, against a loopback fake of the services; each state, its todo, the guide and Google's
//! services in the request's language, the consent page and its single-use state, and no secret
//! in any answer. Then `connector_custom_add`, with an api source's registration through the
//! client's answer, `connector_custom_remove` and `connector_custom_recipe`, which the copied
//! wrapper checks (ADR-0193 sections 2, 10 and 12), on an in-process host.

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use common::checks::{
    CALENDAR, Checks, GMAIL, KEYS, SECRETS, google_scope, put, put_google, put_keys, tg_beside,
};
use common::packages::settings;
use common::{Scratch, client_request};
use paseka_contracts::generated::c11::Transport;
use paseka_contracts::generated::c12::RefusalCode;
use paseka_contracts::plugin_client::{
    ClientOp, ClientRequest, ClientResponse, ConnectorAuthorization, ConnectorCapability,
    ConnectorEntry, ConnectorGrant, ConnectorGrantReason, ConnectorGuideStep, ConnectorService,
    ConnectorState, Lang,
};
use paseka_core::connectors::{Api, discover};
use paseka_core::plugins::client;
use paseka_core::plugins::{Host, Settings};

struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `paseka-plugins serve` on a config whose stash is `stash`, its checks sent to `url`.
fn serve(dir: &Path, stash: &Path, url: &str) -> (Daemon, std::path::PathBuf) {
    let exe = Path::new(env!("CARGO_BIN_EXE_paseka-plugins"));
    tg_beside(exe);
    let socket = dir.join("plugins.sock");
    let config = dir.join("paseka.toml");
    let plugins = dir.join("plugins");
    fs::create_dir_all(&plugins).expect("plugins dir");
    fs::write(
        &config,
        format!(
            "[plugins]\ndir = \"{}\"\nstate = \"{}\"\nsocket = \"{}\"\nlisten = \"127.0.0.1:0\"\n\n\
             [stash]\ndir = \"{}\"\n",
            plugins.display(),
            dir.join("state").display(),
            socket.display(),
            stash.display(),
        ),
    )
    .expect("config");
    let child = Command::new(exe)
        .args(["serve", "--config"])
        .arg(&config)
        .env("PASEKA_CONNECTOR_TEST_URL", url)
        .env_remove("PASEKA_CONFIG")
        .stdin(Stdio::null())
        .spawn()
        .expect("spawn paseka-plugins");
    let daemon = Daemon(child);
    let until = Instant::now() + Duration::from_secs(20);
    while std::os::unix::net::UnixStream::connect(&socket).is_err() {
        assert!(Instant::now() < until, "the host did not start");
        thread::sleep(Duration::from_millis(50));
    }
    (daemon, socket)
}

/// The dashboard address the requests name.
const DASHBOARD: &str = "http://127.0.0.1:8760";
/// Google's redirect URI under [`DASHBOARD`].
const REDIRECT: &str = "http://127.0.0.1:8760/api/connectors/google/callback";
/// The session the consents are asked for.
const SESSION: &str = "session-session-0000";

/// The host's answer to `request`, checked to hold no secret and no code.
fn ask(socket: &Path, request: &ClientRequest) -> ClientResponse {
    let answer = client::send(socket, request).expect("answer");
    let text = serde_json::to_string(&answer).expect("encode");
    for secret in SECRETS.iter().chain([&"code-code-0000"]) {
        assert!(!text.contains(secret), "a secret is in the answer: {text}");
    }
    answer
}

/// The host's `connectors` answer in `lang` under [`DASHBOARD`].
fn connectors_in(socket: &Path, lang: Lang) -> Vec<ConnectorEntry> {
    let mut asked = client_request(ClientOp::Connectors, None);
    asked.lang = Some(lang);
    asked.dashboard = Some(DASHBOARD.to_owned());
    let answer = ask(socket, &asked);
    assert!(answer.ok, "{answer:?}");
    serde_json::from_value(answer.result.expect("result")).expect("ConnectorEntry list")
}

/// The host's `connectors` answer in English with each guide checked and taken out, so that the
/// rest compares whole.
fn connectors(socket: &Path) -> Vec<ConnectorEntry> {
    let mut entries = connectors_in(socket, Lang::En);
    for entry in &mut entries {
        let guide = entry.guide.take();
        match GUIDES.iter().find(|(name, ..)| *name == entry.name) {
            Some(want) => checked_guide(&guide.expect("a guide"), want),
            None => assert_eq!(guide, None, "{}", entry.name),
        }
    }
    entries
}

/// A connector with a guide: its name, its secret, the steps counted from the last that name
/// `/secret` with it, and the links its guide opens, in order.
type Guided = (&'static str, &'static str, usize, &'static [&'static str]);

/// Each connector with a guide.
const GUIDES: [Guided; 3] = [
    (
        "github",
        "GITHUB_TOKEN",
        0,
        &[
            "https://github.com/settings/personal-access-tokens/new",
            "https://github.com/settings/tokens/new",
        ],
    ),
    (
        "cloudflare",
        "CLOUDFLARE_API_TOKEN",
        0,
        &["https://dash.cloudflare.com/?to=/:account/api-tokens"],
    ),
    (
        "google",
        "GOOGLE_OAUTH_CLIENT",
        1,
        &[
            "https://console.cloud.google.com/projectcreate",
            "https://console.cloud.google.com/apis/library/browse?filter=category:gsuite",
            "https://console.developers.google.com/auth/branding",
            "https://console.developers.google.com/auth/audience",
            "https://console.developers.google.com/auth/scopes",
            "https://console.developers.google.com/auth/clients",
        ],
    ),
];

/// Checks that `steps` open the links of `want` in its order and that its step that many from the
/// last names `/secret` with its secret.
fn checked_guide(steps: &[ConnectorGuideStep], want: &Guided) {
    let (name, secret, from_last, want) = *want;
    let links: Vec<&str> = steps
        .iter()
        .flat_map(|step| step.links.iter().flatten())
        .map(String::as_str)
        .collect();
    assert_eq!(links, want, "{name}: {steps:?}");
    let step = &steps[steps.len() - 1 - from_last].text;
    assert!(step.contains(&format!("/secret {secret}")), "{step}");
}

/// What each check calls, in registry order.
const CALLS: [&str; 5] = [
    "the key-for-token exchange at personal.connectapi.garmin.com",
    "the contents call of one page at api.exa.ai",
    "the model list at api.groq.com",
    "the signed-in user at api.github.com",
    "the token verification at api.cloudflare.com",
];

/// One entry per header connector in registry order, each in `state` with the line and todo
/// `line` gives for its index, then Google's `google`.
fn entries(
    state: ConnectorState,
    line: impl Fn(usize) -> (String, Option<String>),
    google: ConnectorEntry,
) -> Vec<ConnectorEntry> {
    let mut all: Vec<ConnectorEntry> = [
        ("garmin", "Garmin", ConnectorCapability::Source),
        ("exa", "Exa", ConnectorCapability::Tools),
        ("groq", "Groq", ConnectorCapability::Service),
        ("github", "GitHub", ConnectorCapability::Tools),
        ("cloudflare", "Cloudflare", ConnectorCapability::Tools),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (name, title, capability))| {
        let (observed, todo) = line(i);
        ConnectorEntry {
            name: name.to_owned(),
            title: title.to_owned(),
            capabilities: vec![capability],
            secret: KEYS[i].0.to_owned(),
            state,
            observed,
            todo,
            guide: None,
            services: None,
            redirect_uri: None,
        }
    })
    .collect();
    all.push(google);
    all
}

/// The English services of Google, those of `granted` on.
fn google_services(granted: &[&str]) -> Vec<ConnectorService> {
    [
        ("gmail", "Gmail"),
        ("calendar", "Calendar"),
        ("drive", "Drive"),
        ("sheets", "Sheets"),
        ("docs", "Docs"),
        ("contacts", "Contacts"),
        ("tasks", "Tasks"),
    ]
    .into_iter()
    .map(|(name, title)| ConnectorService {
        name: name.to_owned(),
        title: title.to_owned(),
        granted: granted.contains(&name),
    })
    .collect()
}

/// Google's English entry in `state` with `observed`, `todo` and the services `granted`.
fn google(
    state: ConnectorState,
    observed: &str,
    todo: Option<&str>,
    granted: &[&str],
) -> ConnectorEntry {
    ConnectorEntry {
        name: "google".to_owned(),
        title: "Google".to_owned(),
        capabilities: vec![ConnectorCapability::Tools],
        secret: "GOOGLE_OAUTH_CLIENT".to_owned(),
        state,
        observed: observed.to_owned(),
        todo: todo.map(str::to_owned),
        guide: None,
        services: Some(google_services(granted)),
        redirect_uri: Some(REDIRECT.to_owned()),
    }
}

/// Google without a client in the stash.
fn google_without_client() -> ConnectorEntry {
    google(
        ConnectorState::NotConnected,
        "not connected: no GOOGLE_OAUTH_CLIENT in the stash, send the bot /secret \
         GOOGLE_OAUTH_CLIENT with the JSON of a Web application OAuth client from Google Cloud \
         Console",
        None,
        &[],
    )
}

#[test]
fn connectors_gives_each_state_with_its_todo_and_never_the_key() {
    let dir = Scratch::new();
    let stash = dir.0.join("stash");
    let checks = Checks::start();
    let (_daemon, socket) = serve(&dir.0, &stash, &checks.url);

    assert_eq!(
        connectors(&socket),
        entries(
            ConnectorState::NotConnected,
            |i| (
                format!("not connected: no {} in the stash", KEYS[i].0),
                None
            ),
            google_without_client()
        )
    );
    assert!(
        checks
            .requests
            .recv_timeout(Duration::from_millis(200))
            .is_err()
    );

    put_keys(&stash, &KEYS.map(|(name, _)| name));

    assert_eq!(
        connectors(&socket),
        entries(
            ConnectorState::Connected,
            |i| (format!("connected: {} answered HTTP 200", CALLS[i]), None),
            google_without_client()
        )
    );
    checks.answer("401 Unauthorized");
    assert_eq!(
        connectors(&socket),
        entries(
            ConnectorState::Failing,
            |i| (
                format!("paseka-tg connector: {} answered HTTP 401", CALLS[i]),
                Some(format!(
                    "send the bot /secret with the name {} and a key that works",
                    KEYS[i].0
                ))
            ),
            google_without_client()
        )
    );
    checks.answer("503 Service Unavailable");
    assert_eq!(
        connectors(&socket),
        entries(
            ConnectorState::Failing,
            |i| (
                format!("paseka-tg connector: {} answered HTTP 503", CALLS[i]),
                Some(
                    "check again later: the service is limiting calls, failing or unreachable"
                        .to_owned()
                )
            ),
            google_without_client()
        )
    );
    let mut requests: Vec<String> = checks.requests.try_iter().collect();
    requests.sort();
    let mut want: Vec<String> = [
        "GET /client/v4/user/tokens/verify HTTP/1.1",
        "GET /openai/v1/models HTTP/1.1",
        "GET /user HTTP/1.1",
        "POST /contents HTTP/1.1",
        "POST /personalapitoken-service/personal-api/personal-api-key/token HTTP/1.1",
    ]
    .iter()
    .flat_map(|line| [line.to_string(), line.to_string(), line.to_string()])
    .collect();
    want.sort();
    assert_eq!(requests, want);
}

#[test]
fn connectors_gives_each_guide_in_the_request_language_with_the_same_links_per_step() {
    let dir = Scratch::new();
    let stash = dir.0.join("stash");
    let checks = Checks::start();
    let (_daemon, socket) = serve(&dir.0, &stash, &checks.url);

    let en = connectors_in(&socket, Lang::En);
    let ru = connectors_in(&socket, Lang::Ru);

    let guide = |entries: &[ConnectorEntry], name: &str| {
        entries
            .iter()
            .find(|entry| entry.name == name)
            .expect("in the answer")
            .guide
            .clone()
    };
    for name in ["garmin", "exa", "groq"] {
        assert_eq!(guide(&en, name), None, "{name}");
        assert_eq!(guide(&ru, name), None, "{name}");
    }
    for want in &GUIDES {
        let name = want.0;
        let en = guide(&en, name).expect("an English guide");
        let ru = guide(&ru, name).expect("a Russian guide");
        checked_guide(&en, want);
        checked_guide(&ru, want);
        assert_eq!(en.len(), ru.len(), "{name}");
        for (en, ru) in en.iter().zip(&ru) {
            assert_eq!(en.links, ru.links, "{name}");
            assert!(en.text.is_ascii(), "{}", en.text);
            assert!(
                ru.text
                    .chars()
                    .any(|c| ('\u{0400}'..='\u{04ff}').contains(&c)),
                "{}",
                ru.text
            );
        }
    }
}

/// Google's entry of the host's English `connectors` answer, checked to be the only entry with
/// services or a redirect URI.
fn google_now(socket: &Path) -> ConnectorEntry {
    let mut entries = connectors(socket);
    let google = entries.pop().expect("google is last");
    assert_eq!(google.name, "google");
    for entry in &entries {
        assert_eq!(entry.services, None, "{}", entry.name);
        assert_eq!(entry.redirect_uri, None, "{}", entry.name);
    }
    google
}

#[test]
fn google_gives_its_services_from_the_granted_scopes_and_its_redirect_uri_in_each_state() {
    let dir = Scratch::new();
    let stash = dir.0.join("stash");
    let checks = Checks::start();
    let (_daemon, socket) = serve(&dir.0, &stash, &checks.url);

    put_google(&stash, None);
    assert_eq!(
        google_now(&socket),
        google(
            ConnectorState::NotConnected,
            "not connected: no GOOGLE_OAUTH_TOKEN in the stash, tick a service on Settings -> \
             Connectors and allow it on Google's screen",
            None,
            &[]
        )
    );
    assert!(
        checks
            .requests
            .recv_timeout(Duration::from_millis(200))
            .is_err()
    );

    put_google(&stash, Some(GMAIL));
    checks.answer_with(
        "200 OK",
        &format!(r#"{{"access_token": "access-0000", "scope": "{GMAIL} {CALENDAR}"}}"#),
    );
    assert_eq!(
        google_now(&socket),
        google(
            ConnectorState::Connected,
            "connected: the token refresh at oauth2.googleapis.com answered HTTP 200",
            None,
            &["gmail", "calendar"]
        )
    );
    assert_eq!(google_scope(&stash), Some(format!("{GMAIL} {CALENDAR}")));

    checks.answer_with("400 Bad Request", r#"{"error": "invalid_grant"}"#);
    assert_eq!(
        google_now(&socket),
        google(
            ConnectorState::Failing,
            "paseka-tg connector: the token refresh at oauth2.googleapis.com answered HTTP 400 \
             invalid_grant",
            Some(
                "consent again: tick its services on Settings -> Connectors and allow them on \
                 Google's screen"
            ),
            &["gmail", "calendar"]
        )
    );

    put(
        &stash,
        "GOOGLE_OAUTH_CLIENT",
        r#"{"installed": {"client_id": "a"}}"#,
    );
    assert_eq!(
        google_now(&socket),
        google(
            ConnectorState::Failing,
            "paseka-tg connector: GOOGLE_OAUTH_CLIENT is not the JSON of a Web application \
             OAuth client from Google Cloud Console",
            Some(
                "send the bot /secret with the name GOOGLE_OAUTH_CLIENT and the JSON of a Web \
                 application OAuth client from Google Cloud Console"
            ),
            &["gmail", "calendar"]
        )
    );
    let requests: Vec<String> = checks.requests.try_iter().collect();
    assert_eq!(requests, ["POST /token HTTP/1.1", "POST /token HTTP/1.1"]);
}

#[test]
fn google_services_take_the_request_language() {
    let dir = Scratch::new();
    let stash = dir.0.join("stash");
    let checks = Checks::start();
    let (_daemon, socket) = serve(&dir.0, &stash, &checks.url);

    let services = |lang| {
        connectors_in(&socket, lang)
            .pop()
            .and_then(|google| google.services)
            .expect("google's services")
    };
    let (en, ru) = (services(Lang::En), services(Lang::Ru));
    assert_eq!(en, google_services(&[]));
    assert_eq!(en.len(), ru.len());
    for (en, ru) in en.iter().zip(&ru) {
        assert_eq!(en.name, ru.name);
        if en.name != "gmail" {
            assert!(
                ru.title
                    .chars()
                    .any(|c| ('\u{0400}'..='\u{04ff}').contains(&c)),
                "{}",
                ru.title
            );
        }
    }
}

/// The host's `connector_authorize` answer for google and `session`.
fn authorize(socket: &Path, session: &str) -> ConnectorAuthorization {
    let mut asked = client_request(ClientOp::ConnectorAuthorize, None);
    asked.connector = Some("google".to_owned());
    asked.dashboard = Some(DASHBOARD.to_owned());
    asked.session = Some(session.to_owned());
    let answer = ask(socket, &asked);
    assert!(answer.ok, "{answer:?}");
    serde_json::from_value(answer.result.expect("result")).expect("ConnectorAuthorization")
}

/// The host's `connector_grant` answer for google, `session`, `state` and the synthetic code.
fn grant(socket: &Path, session: &str, state: &str) -> ConnectorGrant {
    let mut asked = client_request(ClientOp::ConnectorGrant, None);
    asked.connector = Some("google".to_owned());
    asked.session = Some(session.to_owned());
    asked.state = Some(state.to_owned());
    asked.code = Some("code-code-0000".to_owned());
    let answer = ask(socket, &asked);
    assert!(answer.ok, "{answer:?}");
    serde_json::from_value(answer.result.expect("result")).expect("ConnectorGrant")
}

/// The query parameters of `url`, as sent.
fn query(url: &str) -> Vec<(String, String)> {
    url.split_once('?')
        .expect("a query")
        .1
        .split('&')
        .map(|pair| {
            let (name, value) = pair.split_once('=').expect("name=value");
            (name.to_owned(), value.to_owned())
        })
        .collect()
}

/// The state of the consent page `url`.
fn state_of(url: &str) -> String {
    query(url)
        .into_iter()
        .find_map(|(name, value)| (name == "state").then_some(value))
        .expect("a state")
}

const REFUSED_STATE: ConnectorGrant = ConnectorGrant {
    granted: false,
    reason: Some(ConnectorGrantReason::State),
};

#[test]
fn the_consent_page_asks_every_scope_offline_with_the_redirect_and_a_fresh_state() {
    let dir = Scratch::new();
    let stash = dir.0.join("stash");
    let checks = Checks::start();
    let (_daemon, socket) = serve(&dir.0, &stash, &checks.url);

    assert_eq!(
        authorize(&socket, SESSION),
        ConnectorAuthorization {
            url: None,
            todo: Some(
                "send the bot /secret with the name GOOGLE_OAUTH_CLIENT and the JSON of a Web \
                 application OAuth client from Google Cloud Console"
                    .to_owned()
            ),
        }
    );
    put(&stash, "GOOGLE_OAUTH_CLIENT", "not-json-0000");
    assert!(authorize(&socket, SESSION).todo.is_some());

    put_google(&stash, None);
    let first = authorize(&socket, SESSION).url.expect("a consent page");
    let second = authorize(&socket, SESSION).url.expect("a consent page");
    assert!(
        first.starts_with("https://accounts.google.com/o/oauth2/v2/auth?"),
        "{first}"
    );
    let scopes = [
        GMAIL,
        CALENDAR,
        "https://www.googleapis.com/auth/drive",
        "https://www.googleapis.com/auth/spreadsheets",
        "https://www.googleapis.com/auth/documents",
        "https://www.googleapis.com/auth/contacts",
        "https://www.googleapis.com/auth/tasks",
    ];
    let encode = |text: &str| text.replace(':', "%3A").replace('/', "%2F");
    let want: Vec<(String, String)> = [
        (
            "client_id",
            "google-id-0000.apps.googleusercontent.com".to_owned(),
        ),
        ("redirect_uri", encode(REDIRECT)),
        ("response_type", "code".to_owned()),
        (
            "scope",
            scopes
                .iter()
                .map(|s| encode(s))
                .collect::<Vec<_>>()
                .join("%20"),
        ),
        ("access_type", "offline".to_owned()),
        ("include_granted_scopes", "true".to_owned()),
        ("prompt", "consent".to_owned()),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), value))
    .collect();
    let without_state = |url: &str| {
        let mut params = query(url);
        params.retain(|(name, _)| name != "state");
        params
    };
    assert_eq!(without_state(&first), want);
    assert_eq!(without_state(&second), want);
    let (a, b) = (state_of(&first), state_of(&second));
    assert_ne!(a, b);
    for state in [&a, &b] {
        assert!(
            state.len() >= 32 && state.bytes().all(|c| c.is_ascii_hexdigit()),
            "{state}"
        );
    }
}

#[test]
fn a_good_state_stores_the_grant_once_and_every_other_state_stores_nothing() {
    let dir = Scratch::new();
    let stash = dir.0.join("stash");
    let checks = Checks::start();
    let (_daemon, socket) = serve(&dir.0, &stash, &checks.url);
    put_google(&stash, None);
    checks.answer_with(
        "200 OK",
        &format!(
            r#"{{"access_token": "access-0000", "refresh_token": "google-refresh-0000", "scope": "{CALENDAR}"}}"#
        ),
    );

    let state = state_of(&authorize(&socket, SESSION).url.expect("a page"));
    assert_eq!(
        grant(&socket, SESSION, "0123456789abcdef0123456789abcdef"),
        REFUSED_STATE
    );
    assert_eq!(grant(&socket, "session-other-0000", &state), REFUSED_STATE);
    assert_eq!(google_scope(&stash), None);
    assert!(
        checks.requests.try_recv().is_err(),
        "no exchange without a good state"
    );

    let state = state_of(&authorize(&socket, SESSION).url.expect("a page"));
    assert_eq!(
        grant(&socket, SESSION, &state),
        ConnectorGrant {
            granted: true,
            reason: None
        }
    );
    assert_eq!(google_scope(&stash), Some(CALENDAR.to_owned()));
    assert_eq!(
        checks.requests.try_iter().collect::<Vec<_>>(),
        ["POST /token HTTP/1.1"]
    );

    assert_eq!(grant(&socket, SESSION, &state), REFUSED_STATE);
    assert!(
        checks.requests.try_recv().is_err(),
        "a spent state is not exchanged again"
    );
}

#[test]
fn a_failed_exchange_stores_nothing() {
    let dir = Scratch::new();
    let stash = dir.0.join("stash");
    let checks = Checks::start();
    let (_daemon, socket) = serve(&dir.0, &stash, &checks.url);
    put_google(&stash, None);

    checks.answer_with("400 Bad Request", r#"{"error": "invalid_grant"}"#);
    let state = state_of(&authorize(&socket, SESSION).url.expect("a page"));
    assert_eq!(
        grant(&socket, SESSION, &state),
        ConnectorGrant {
            granted: false,
            reason: Some(ConnectorGrantReason::Exchange)
        }
    );
    checks.answer_with("200 OK", r#"{"access_token": "access-0000"}"#);
    let state = state_of(&authorize(&socket, SESSION).url.expect("a page"));
    assert_eq!(
        grant(&socket, SESSION, &state).reason,
        Some(ConnectorGrantReason::Exchange)
    );
    assert_eq!(google_scope(&stash), None);
}

/// An in-process host whose stash under `scratch` holds the Google client.
fn host(scratch: &Scratch) -> Host {
    let stash = scratch.0.join("stash");
    put_google(&stash, None);
    let settings = Settings {
        stash: Some(stash),
        ..settings(scratch)
    };
    Host::open(settings).expect("host")
}

#[test]
fn a_state_expires_ten_minutes_after_the_consent_page() {
    let scratch = Scratch::new();
    let host = host(&scratch);
    let now = 1_800_000_000;
    let url = host
        .connector_authorize("google", DASHBOARD, SESSION, now)
        .expect("authorize")
        .url
        .expect("a page");
    assert_eq!(
        host.connector_grant(
            "google",
            SESSION,
            &state_of(&url),
            "code-code-0000",
            now + 600
        ),
        Ok(REFUSED_STATE)
    );
    assert_eq!(google_scope(&scratch.0.join("stash")), None);
}

#[test]
fn only_an_oauth_connector_has_a_consent() {
    let scratch = Scratch::new();
    let host = host(&scratch);
    for name in ["garmin", "github", "nothing"] {
        assert!(
            host.connector_authorize(name, DASHBOARD, SESSION, 1)
                .is_err(),
            "{name}"
        );
        assert!(
            host.connector_grant(name, SESSION, "a", "b", 1).is_err(),
            "{name}"
        );
    }
}

/// A host over the scratch install whose `paseka.toml` names `connectors.dir` and
/// `connectors.state` in `scratch`, and those two directories.
fn custom_host(scratch: &Scratch) -> (Host, PathBuf, PathBuf) {
    let dir = scratch.0.join("connectors");
    let state = scratch.0.join("connector-state");
    let settings = settings(scratch);
    fs::write(
        &settings.config,
        format!(
            "[connectors]\ndir = \"{}\"\nstate = \"{}\"\n",
            dir.display(),
            state.display()
        ),
    )
    .expect("paseka.toml");
    (Host::open(settings).expect("host"), dir, state)
}

/// The synthetic program of a custom connector.
fn program() -> Vec<String> {
    vec!["/usr/bin/synthetic-source".to_owned(), "--stdio".to_owned()]
}

#[test]
fn a_custom_connector_added_is_discovered_without_enabled_and_removed_with_its_state() {
    let scratch = Scratch::new();
    let (host, dir, state) = custom_host(&scratch);

    let manifest = host
        .connector_custom_add("notes", "mcp", &program())
        .expect("added");
    let recipe = dir.join("notes/recipe.json");
    assert_eq!(
        manifest.command,
        [
            "bin/paseka-connector-custom",
            "--kind",
            "mcp",
            "--recipe",
            recipe.to_str().expect("UTF-8 path"),
            "--",
            "/usr/bin/synthetic-source",
            "--stdio"
        ]
    );
    assert_eq!(manifest.transport, Transport::Mcp);
    assert_eq!(manifest.source.addresses, Vec::<String>::new());
    assert!(dir.join("notes/bin/paseka-connector-custom").is_file());
    assert!(!recipe.exists(), "unexplored until its recipe is written");
    let found = discover(&dir, &[]).expect("discovery");
    assert_eq!(found.refused, Vec::<(String, String)>::new());
    let names: Vec<(&str, bool)> = found
        .connectors
        .iter()
        .map(|c| (c.name.as_str(), c.custom))
        .collect();
    assert_eq!(names, [("notes", true)]);
    assert_eq!(found.connectors[0].manifest, manifest);

    fs::create_dir_all(state.join("notes/data")).expect("state dir");
    fs::write(state.join("notes/runner.json"), "{\"cursor\": \"3\"}").expect("runner.json");
    assert_eq!(
        host.connector_custom_remove("notes"),
        Ok("notes".to_owned())
    );
    assert!(!dir.join("notes").exists());
    assert!(!state.join("notes").exists());
    assert_eq!(discover(&dir, &[]).expect("discovery").connectors.len(), 0);
}

#[test]
fn a_name_of_the_registry_or_of_an_existing_directory_is_refused_and_left_as_it_was() {
    let scratch = Scratch::new();
    let (host, dir, _) = custom_host(&scratch);
    let refused = |name: &str, kind: &str, command: &[String]| {
        host.connector_custom_add(name, kind, command)
            .expect_err(name)
            .code
    };

    assert_eq!(refused("google", "mcp", &program()), RefusalCode::Duplicate);
    assert!(!dir.join("google").exists());
    let own = dir.join("notes");
    fs::create_dir_all(&own).expect("the owner's connector");
    fs::write(own.join("connector.json"), "{}").expect("its manifest");
    assert_eq!(refused("notes", "cli", &program()), RefusalCode::Duplicate);
    assert_eq!(
        fs::read_dir(&own).expect("listing").count(),
        1,
        "only the owner's file"
    );
    for (name, kind, command) in [
        ("Notes", "mcp", program()),
        ("other", "api", program()),
        ("other", "mcp", Vec::new()),
        (
            "other",
            "cli",
            vec!["/usr/bin/synthetic-source".to_owned(), String::new()],
        ),
    ] {
        assert_eq!(
            refused(name, kind, &command),
            RefusalCode::Invalid,
            "{name} {kind}"
        );
    }
    assert!(!dir.join("other").exists());
}

#[test]
fn removing_a_directory_that_add_did_not_create_is_refused_and_keeps_it() {
    let scratch = Scratch::new();
    let (host, dir, state) = custom_host(&scratch);
    let own = dir.join("notes");
    fs::create_dir_all(&own).expect("the owner's connector");
    fs::write(own.join("connector.json"), "{}").expect("its manifest");
    fs::create_dir_all(state.join("notes")).expect("its state");

    for name in ["notes", "absent"] {
        let refused = host.connector_custom_remove(name).expect_err(name);
        assert_eq!(refused.code, RefusalCode::NotAllowed, "{name}");
    }
    assert!(own.join("connector.json").is_file());
    assert!(state.join("notes").is_dir());
}

/// The recipe of the synthetic server's `list_records`.
fn records_recipe() -> serde_json::Map<String, serde_json::Value> {
    let recipe = serde_json::json!({"tool": "list_records", "entries": "records", "id": "id",
        "text": "body", "cursor": "seq", "after": "after", "limit": "limit"});
    recipe.as_object().expect("an object").clone()
}

#[test]
fn a_recipe_through_the_client_is_written_at_0644_and_never_replaces_one() {
    let scratch = Scratch::new();
    let (host, dir, _) = custom_host(&scratch);
    host.connector_custom_add("notes", "mcp", &program())
        .expect("added");
    let mut request = client_request(ClientOp::ConnectorCustomRecipe, None);
    request.connector = Some("notes".to_owned());
    request.args = Some(records_recipe());

    let answer = client::handle(&host, &request);

    assert!(answer.ok, "{answer:?}");
    assert_eq!(answer.result, Some(serde_json::json!("notes")));
    let path = dir.join("notes/recipe.json");
    let mode = fs::metadata(&path)
        .expect("recipe.json")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o644);
    let written = fs::read(&path).expect("recipe.json");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&written).expect("JSON"),
        serde_json::Value::Object(records_recipe())
    );
    assert!(!dir.join("notes/recipe.json.tmp").exists());

    let mut other = records_recipe();
    other.insert("text".to_owned(), serde_json::json!("title"));
    let refused = host
        .connector_custom_recipe("notes", &other)
        .expect_err("a recipe exists");
    assert_eq!(refused.code, RefusalCode::Duplicate);
    assert_eq!(fs::read(&path).expect("recipe.json"), written, "kept");
}

#[test]
fn a_recipe_for_an_unmarked_directory_or_one_the_wrapper_rejects_is_refused_and_not_written() {
    let scratch = Scratch::new();
    let (host, dir, _) = custom_host(&scratch);
    let own = dir.join("own");
    fs::create_dir_all(&own).expect("the owner's connector");
    fs::write(own.join("connector.json"), "{}").expect("its manifest");
    let refused = host
        .connector_custom_recipe("own", &records_recipe())
        .expect_err("unmarked");
    assert_eq!(refused.code, RefusalCode::NotAllowed);
    assert!(!own.join("recipe.json").exists());

    host.connector_custom_add("notes", "cli", &program())
        .expect("added");
    let temp = dir.join("notes/recipe.json.tmp");
    let mut unstrung = records_recipe();
    unstrung.remove("tool");
    unstrung.insert("limit".to_owned(), serde_json::json!(10));
    for (recipe, why) in [
        (
            records_recipe(),
            "the recipe names a tool, which only an mcp source has",
        ),
        (unstrung, "limit is not a non-empty string"),
    ] {
        let refused = host
            .connector_custom_recipe("notes", &recipe)
            .expect_err(why);
        assert_eq!(refused.code, RefusalCode::Invalid, "{why}");
        assert_eq!(refused.message, format!("{}: {why}", temp.display()));
        assert!(!dir.join("notes/recipe.json").exists(), "{why}");
        assert!(!temp.exists(), "{why}");
    }
}

/// The registration of the api source of `api.example.test` whose key is `NOTES_KEY`.
fn notes_api() -> Api {
    Api {
        host: "api.example.test".to_owned(),
        header: "X-Api-Key".to_owned(),
        prefix: "Key ".to_owned(),
        secret: "NOTES_KEY".to_owned(),
        explore: "/".to_owned(),
    }
}

#[test]
fn an_api_source_is_registered_with_its_api_json_and_a_wrapper_naming_no_program() {
    let scratch = Scratch::new();
    let (host, dir, state) = custom_host(&scratch);

    let manifest = host
        .connector_custom_add_api("notes", &notes_api())
        .expect("added");
    let recipe = dir.join("notes/recipe.json");
    assert_eq!(
        manifest.command,
        [
            "bin/paseka-connector-custom",
            "--kind",
            "api",
            "--recipe",
            recipe.to_str().expect("UTF-8 path"),
        ]
    );
    let written = fs::read(dir.join("notes/api.json")).expect("api.json");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&written).expect("JSON"),
        serde_json::json!({"host": "api.example.test", "header": "X-Api-Key", "prefix": "Key ",
            "secret": "NOTES_KEY", "explore": "/"})
    );
    assert!(dir.join("notes/custom").is_file());
    let found = discover(&dir, &[]).expect("discovery");
    assert_eq!(found.refused, Vec::<(String, String)>::new());
    assert_eq!(found.connectors[0].api, Some(notes_api()));
    assert_eq!(found.connectors[0].manifest, manifest);

    fs::create_dir_all(state.join("notes")).expect("state dir");
    assert_eq!(
        host.connector_custom_remove("notes"),
        Ok("notes".to_owned())
    );
    assert!(!dir.join("notes").exists());
    assert!(!state.join("notes").exists());
}

#[test]
fn an_api_source_through_the_client_reads_its_key_as_a_bearer_authorization_by_default() {
    let scratch = Scratch::new();
    let (host, dir, _) = custom_host(&scratch);
    let add = |args: serde_json::Value| {
        let mut request = client_request(ClientOp::ConnectorCustomAdd, None);
        request.connector = Some("notes".to_owned());
        request.kind = Some("api".to_owned());
        request.args = args.as_object().cloned();
        client::handle(&host, &request)
    };

    for args in [
        serde_json::json!({"host": "api.example.test"}),
        serde_json::json!({"host": "api.example.test", "secret": "NOTES_KEY", "method": "POST"}),
        serde_json::json!({"host": "api.example.test", "secret": 7}),
    ] {
        let refusal = add(args.clone()).refusal.expect("refused");
        assert_eq!(refusal.code, RefusalCode::Invalid, "{args}");
        assert!(!dir.join("notes").exists(), "{args}");
    }
    let answer = add(serde_json::json!({"host": "api.example.test", "secret": "NOTES_KEY"}));
    assert!(answer.ok, "{answer:?}");
    let written = fs::read(dir.join("notes/api.json")).expect("api.json");
    assert_eq!(
        serde_json::from_slice::<Api>(&written).expect("a registration"),
        Api {
            header: "Authorization".to_owned(),
            prefix: "Bearer ".to_owned(),
            ..notes_api()
        }
    );
}

#[test]
fn an_api_source_through_the_client_explores_its_own_absolute_path_or_else_the_root() {
    let scratch = Scratch::new();
    let (host, dir, _) = custom_host(&scratch);
    let add = |explore: Option<&str>| {
        let mut args = serde_json::json!({"host": "api.example.test", "secret": "NOTES_KEY"});
        if let Some(explore) = explore {
            args["explore"] = serde_json::json!(explore);
        }
        let mut request = client_request(ClientOp::ConnectorCustomAdd, None);
        request.connector = Some("notes".to_owned());
        request.kind = Some("api".to_owned());
        request.args = args.as_object().cloned();
        client::handle(&host, &request)
    };
    let kept = || {
        let written = fs::read(dir.join("notes/api.json")).expect("api.json");
        serde_json::from_slice::<Api>(&written)
            .expect("a registration")
            .explore
    };

    for (explore, message) in [
        ("v1/index", r#"explore "v1/index" is not an absolute path"#),
        (
            "/v1/an index",
            r#"explore "/v1/an index" holds a space, a control character or other than ASCII"#,
        ),
        (
            "/v1/index\n",
            r#"explore "/v1/index\n" holds a space, a control character or other than ASCII"#,
        ),
        (
            "/v1/\u{7f}",
            r#"explore "/v1/\u{7f}" holds a space, a control character or other than ASCII"#,
        ),
    ] {
        let refusal = add(Some(explore)).refusal.expect("refused");
        assert_eq!(refusal.code, RefusalCode::Invalid, "{explore:?}");
        assert_eq!(refusal.message, message);
        assert!(!dir.join("notes").exists(), "{explore:?}");
    }

    let answer = add(Some("/v1/index?verbose=1"));
    assert!(answer.ok, "{answer:?}");
    assert_eq!(kept(), "/v1/index?verbose=1");
    assert_eq!(
        host.connector_custom_remove("notes"),
        Ok("notes".to_owned())
    );
    let answer = add(None);
    assert!(answer.ok, "{answer:?}");
    assert_eq!(kept(), "/");
}

#[test]
fn an_api_registration_that_could_reach_elsewhere_or_hold_no_key_is_invalid_and_leaves_nothing() {
    let scratch = Scratch::new();
    let (host, dir, _) = custom_host(&scratch);
    let at = |host: &str| Api {
        host: host.to_owned(),
        ..notes_api()
    };
    let cases = [
        (at("192.0.2.7"), r#"host "192.0.2.7" is an IP literal"#),
        (
            at("[2001:db8::7]"),
            r#"host "[2001:db8::7]" is an IP literal"#,
        ),
        (at("2001:db8::7"), r#"host "2001:db8::7" is an IP literal"#),
        (at("localhost"), r#"host "localhost" is localhost"#),
        (
            at("notes.localhost"),
            r#"host "notes.localhost" is localhost"#,
        ),
        (
            at("api.example.test:8443"),
            r#"host "api.example.test:8443" has a port; an api source is reached at 443"#,
        ),
        (
            at("api.example.test/v1"),
            r#"host "api.example.test/v1" has a path"#,
        ),
        (
            at("API.example.test"),
            r#"host "API.example.test" is not a lowercase DNS name"#,
        ),
        (
            Api {
                header: "X Api Key".to_owned(),
                ..notes_api()
            },
            r#"header "X Api Key" is not an RFC 9110 token"#,
        ),
        (
            Api {
                header: "X-Api-Key:".to_owned(),
                ..notes_api()
            },
            r#"header "X-Api-Key:" is not an RFC 9110 token"#,
        ),
        (
            Api {
                header: "Host".to_owned(),
                ..notes_api()
            },
            "header Host is one the request sets itself",
        ),
        (
            Api {
                secret: String::new(),
                ..notes_api()
            },
            r#"secret "" is not a stash secret name"#,
        ),
    ];
    for (api, message) in cases {
        let refused = host
            .connector_custom_add_api("notes", &api)
            .expect_err(message);
        assert_eq!(refused.code, RefusalCode::Invalid, "{message}");
        assert_eq!(refused.message, message);
        assert!(!dir.join("notes").exists(), "{message}");
    }
}
