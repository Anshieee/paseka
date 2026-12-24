//! `paseka-api`'s page "Models and subscriptions" (ADR-0130 sections 9 and 11) against a fake qb
//! gateway and a fake qbd on Unix sockets and a fake engine: what the page shows (names, models,
//! efforts, states and shares only, never a credential), the conversation's model as the engine
//! keeps it, and its switch as the engine's C6 `set_route` with `global` (the owner's
//! `/model --global`), refused on a read-only install; qb's config is never written.

#![allow(clippy::unwrap_used)]

mod common;

use std::fs;
use std::io::{Read as _, Write as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;

use std::collections::BTreeMap;

use common::Scratch;
use paseka_api::config::Settings;
use paseka_api::engine::Engine;
use paseka_api::host::{Refusal, Socket};
use paseka_api::http::{Request, Response};
use paseka_api::models::{DEFAULT_PROBE, Note, Qb};
use paseka_api::server::Server;
use serde_json::{Value, json};

const HOST: &str = "127.0.0.1:8760";
const NOW: u64 = 1_800_000_000;
const BEARER: &str = "fake-qbd-bearer-0123";
const OWNER: &str = "owner:main";

/// The fake engine: the routes stored per session key and as the default, the configured route
/// `chat`, and every C6 request it got. Like the engine, a global `set_route` to the configured
/// alias clears the stored default, and an alias the gateway does not list is `bad_request`.
#[derive(Default)]
struct Journal {
    sessions: BTreeMap<String, String>,
    default: Option<String>,
    calls: Vec<(String, Value)>,
}

struct FakeEngine(Arc<Mutex<Journal>>);

impl Engine for FakeEngine {
    fn call(&self, method: &str, body: &Value) -> Result<Value, Refusal> {
        let mut j = self.0.lock().unwrap();
        j.calls.push((method.to_owned(), body.clone()));
        let session = body["session"].as_str().unwrap().to_owned();
        match method {
            "status" => {
                let route = j
                    .sessions
                    .get(&session)
                    .or(j.default.as_ref())
                    .cloned()
                    .unwrap_or_else(|| "chat".into());
                Ok(json!({"session": session, "running": false, "since": 0,
                    "queue_depth": 0, "route": route}))
            }
            "set_route" => {
                let route = body["route"].as_str().unwrap().to_owned();
                if !["deep", "quick", "chat", "compact", "relay"].contains(&route.as_str()) {
                    return Err(Refusal::new(
                        "invalid",
                        format!("unknown route alias {route:?}"),
                    ));
                }
                if body["global"] == true {
                    j.default = (route != "chat").then(|| route.clone());
                }
                j.sessions.insert(session.clone(), route.clone());
                Ok(json!({"session": session, "route": route, "global": body["global"]}))
            }
            _ => Err(Refusal::new("internal", "no such method")),
        }
    }
}

/// One request a fake received: method, target, lowercase headers, body.
#[derive(Debug, Clone)]
struct Seen {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: Value,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

/// The fake gateway's config file: its hash and routes.
struct Gateway {
    sha256: String,
    routes: Value,
    seen: Vec<Seen>,
}

fn config_routes() -> Value {
    json!([
        {"alias": "deep", "role": "owner", "difficulty": 1, "expected_minutes": 2},
        {"alias": "quick", "role": "owner", "difficulty": 2, "expected_minutes": 2},
        {"alias": "chat", "role": "owner", "vendor": "sub-a", "model": "model-large",
         "expected_minutes": 5, "logins": ["sub-login"]},
        {"alias": "compact", "role": "owner", "vendor": "sub-a", "model": "model-small",
         "logins": ["sub-login"]},
        {"alias": "relay", "role": "owner", "chain": [
            {"vendor": "sub-a", "model": "model-large"},
            {"vendor": "key-b", "model": "model-large", "effort": "low"}]}
    ])
}

fn read_request(stream: &mut UnixStream) -> Option<Seen> {
    let mut raw = Vec::new();
    let mut piece = [0u8; 4096];
    let end = loop {
        if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        let n = stream.read(&mut piece).ok()?;
        if n == 0 {
            return None;
        }
        raw.extend_from_slice(&piece[..n]);
    };
    let head = String::from_utf8(raw[..end - 4].to_vec()).ok()?;
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, target) = (first.next()?.to_owned(), first.next()?.to_owned());
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(n, v)| (n.to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    let length = headers
        .iter()
        .find(|(n, _)| n == "content-length")
        .and_then(|(_, v)| v.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = raw[end..].to_vec();
    while body.len() < length {
        let n = stream.read(&mut piece).ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&piece[..n]);
    }
    Some(Seen {
        method,
        target,
        headers,
        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
    })
}

fn reply(stream: &mut UnixStream, status: u16, etag: Option<&str>, body: &Value) {
    let text = body.to_string();
    let etag = etag.map_or_else(String::new, |e| format!("ETag: \"{e}\"\r\n"));
    let _ = stream.write_all(
        format!(
            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n{etag}Content-Length: {}\r\nConnection: close\r\n\r\n{text}",
            text.len()
        )
        .as_bytes(),
    );
}

/// The fake gateway at `path`: config routes, route states, the ladder of role `owner`, spend,
/// and the config edit with `If-Match`.
fn fake_gateway(path: &Path) -> Arc<Mutex<Gateway>> {
    let listener = UnixListener::bind(path).unwrap();
    let gateway = Arc::new(Mutex::new(Gateway {
        sha256: "sha-1".into(),
        routes: config_routes(),
        seen: Vec::new(),
    }));
    let shared = Arc::clone(&gateway);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let Some(seen) = read_request(&mut stream) else {
                continue;
            };
            let mut g = shared.lock().unwrap();
            g.seen.push(seen.clone());
            match (seen.method.as_str(), seen.target.as_str()) {
                ("GET", "/v1/model/config/routes") => {
                    let body = json!({"sha256": g.sha256, "routes": g.routes,
                        "spend_caps": {"key-login": 20.0}});
                    let sha = g.sha256.clone();
                    reply(&mut stream, 200, Some(sha.as_str()), &body);
                }
                ("PUT", "/v1/model/config/routes") => {
                    let tag = seen.header("if-match").unwrap_or("").trim_matches('"');
                    if tag == g.sha256 {
                        g.routes = seen.body["routes"].clone();
                        g.sha256 = format!("sha-{}", g.seen.len());
                        let body = json!({"sha256": g.sha256,
                            "backup": "/scratch/qb/gateway.toml.bak-1800000000"});
                        reply(&mut stream, 200, None, &body);
                    } else {
                        reply(
                            &mut stream,
                            412,
                            None,
                            &json!({"class": "bad_request", "retryable": false,
                                "message": "If-Match is not the file's hash"}),
                        );
                    }
                }
                ("GET", "/v1/model/routes") => reply(
                    &mut stream,
                    200,
                    None,
                    &json!({"routes": [
                        {"alias": "chat", "state": "ready", "vendor": "sub-a", "model": "model-large"},
                        {"alias": "compact", "state": "ready", "vendor": "sub-a", "model": "model-small"},
                        {"alias": "deep", "state": "ready"},
                        {"alias": "quick", "state": "exhausted", "resets_at": NOW + 3600},
                        {"alias": "relay", "state": "ready", "vendor": "sub-a", "model": "model-large"}]}),
                ),
                ("GET", "/v1/model/ladder?role=owner") => reply(
                    &mut stream,
                    200,
                    None,
                    &json!({"role": "owner", "steps": [
                        {"difficulty": 1, "routes": ["deep"], "candidates": [
                            {"vendor": "sub-a", "model": "model-large", "effort": "high", "tier": 1,
                             "state": "ready"},
                            {"vendor": "key-b", "model": "model-large", "tier": 3, "state": "ready"}]},
                        {"difficulty": 2, "routes": ["quick"], "candidates": [
                            {"vendor": "sub-a", "model": "model-small", "tier": 1,
                             "state": "exhausted", "resets_at": NOW + 3600}]}]}),
                ),
                ("GET", "/v1/model/spend") => reply(
                    &mut stream,
                    200,
                    None,
                    &json!({"logins": [{"login": "key-login", "spent_usd": 4.0,
                        "reserved_usd": 1.0, "cap_usd": 20.0, "period_end": NOW + 86_400}]}),
                ),
                _ => reply(
                    &mut stream,
                    404,
                    None,
                    &json!({"class": "bad_request", "retryable": false, "message": "no such path"}),
                ),
            }
        }
    });
    gateway
}

/// The fake qbd at `path`: `GET /v1/state` for the bearer [`BEARER`], with a field a qbd might
/// add that names a credential, which the page must never pass on.
fn fake_qbd(path: &Path) -> Arc<Mutex<Vec<Seen>>> {
    let listener = UnixListener::bind(path).unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let kept = Arc::clone(&seen);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let Some(request) = read_request(&mut stream) else {
                continue;
            };
            let authorized =
                request.header("authorization") == Some(format!("Bearer {BEARER}").as_str());
            let roles = request.target == "/v1/roles";
            kept.lock().unwrap().push(request);
            if !authorized {
                reply(
                    &mut stream,
                    401,
                    None,
                    &json!({"error": "unauthorized", "message": "unknown client"}),
                );
                continue;
            }
            if roles {
                // Step 3 is on qbd's ladder, but no route names it, so the gateway's
                // ladder answer leaves it out.
                reply(
                    &mut stream,
                    200,
                    None,
                    &json!({"roles": [{"name": "owner", "ladder": [
                        {"difficulty": 1, "candidates": [
                            {"vendor": "sub-a", "model": "model-large", "effort": "high", "tier": 1},
                            {"vendor": "key-b", "model": "model-large", "tier": 3}]},
                        {"difficulty": 2, "candidates": [
                            {"vendor": "sub-a", "model": "model-small", "tier": 1}]},
                        {"difficulty": 3, "candidates": [
                            {"vendor": "sub-a", "model": "model-tiny", "effort": "low", "tier": 1}]}],
                        "reserves": []}]}),
                );
                continue;
            }
            reply(
                &mut stream,
                200,
                None,
                &json!({"api_version": "v1", "now": NOW, "leases": [], "logins": [
                    {"login": "sub-login", "vendor": "sub-a", "status": "ok",
                     "credentials": "/scratch/creds/sk-ant-secret.json",
                     "windows": [
                        {"name": "five_hour", "used": 0.25, "reserved": 0.0, "resets_at": NOW + 7200,
                         "observed_at": NOW - 60, "source": "stream", "stale": false},
                        {"name": "seven_day", "used": 0.666, "reserved": 0.0,
                         "observed_at": NOW - 60, "source": "stream", "stale": false}]},
                    {"login": "key-login", "vendor": "key-b", "status": "auth_dead",
                     "windows": [
                        {"name": "spend", "used": 0.25, "reserved": 0.0, "observed_at": 0,
                         "source": "assumed", "stale": true}]}]}),
            );
        }
    });
    seen
}

struct Bed {
    server: Server,
    gateway: Arc<Mutex<Gateway>>,
    qbd: Arc<Mutex<Vec<Seen>>>,
    journal: Arc<Mutex<Journal>>,
    dir: Scratch,
}

/// A server whose qb is the fakes; `edit` is `api.models_edit`, `bearer` whether
/// `api.qbd_bearer_file` is set, `qb` whether `qb.socket` is.
fn bed(edit: bool, bearer: bool, qb: bool) -> Bed {
    let dir = Scratch::new();
    let gateway_socket = dir.0.join("gateway.sock");
    let qbd_socket = dir.0.join("qbd.sock");
    let gateway = fake_gateway(&gateway_socket);
    let qbd = fake_qbd(&qbd_socket);
    let bearer_file = dir.0.join("qbd-bearer");
    fs::write(&bearer_file, format!("{BEARER}\n")).unwrap();
    let settings = Settings {
        listen: HOST.parse().unwrap(),
        url: format!("http://{HOST}"),
        socket: dir.0.join("plugins.sock"),
        state: dir.0.join("state"),
        language: "ru",
        timezone: Some("UTC".into()),
        day_start: None,
        hive: None,
        engine: None,
        garden: None,
        qb: qb.then(|| Qb {
            gateway: gateway_socket.clone(),
            qbd: qbd_socket.clone(),
            qbd_bearer_file: bearer.then(|| bearer_file.clone()),
            edit,
            uses: vec![
                ("chat".into(), "conversation"),
                ("compact".into(), "compression"),
            ],
            owner_session: Some(OWNER.into()),
            notes: BTreeMap::from([(
                "relay".to_owned(),
                Note {
                    name: Some("Relay judge".into()),
                    note: Some("checks the agents' work".into()),
                },
            )]),
        }),
        aims_run: None,
    };
    let journal = Arc::new(Mutex::new(Journal::default()));
    let server = Server::with(
        settings,
        Box::new(Socket::new(&dir.0.join("plugins.sock"))),
        Box::new(|| NOW),
    )
    .with_engine(Some(Box::new(FakeEngine(Arc::clone(&journal)))));
    Bed {
        server,
        gateway,
        qbd,
        journal,
        dir,
    }
}

fn request(method: &str, target: &str, cookie: &str, body: &str) -> Request {
    let mut headers = vec![
        ("host".to_owned(), HOST.to_owned()),
        ("cookie".to_owned(), cookie.to_owned()),
    ];
    if method != "GET" {
        headers.push(("content-type".to_owned(), "application/json".to_owned()));
    }
    Request {
        method: method.to_owned(),
        path: target.to_owned(),
        query: String::new(),
        headers,
        body: body.as_bytes().to_vec(),
    }
}

fn body(response: &Response) -> Value {
    serde_json::from_slice(&response.body).unwrap_or(Value::Null)
}

fn sign_in(bed: &Bed) -> String {
    let token = bed.server.store().issue_login(NOW).unwrap();
    let mut login = request(
        "POST",
        "/api/login",
        "",
        &json!({"token": token}).to_string(),
    );
    login.headers.retain(|(n, _)| n != "cookie");
    let answer = bed.server.handle(&login);
    assert_eq!(answer.status, 204);
    let cookie = answer
        .headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case("Set-Cookie"))
        .map(|(_, v)| v.clone())
        .unwrap();
    cookie.split(';').next().unwrap().to_owned()
}

fn route<'a>(page: &'a Value, alias: &str) -> &'a Value {
    page["routes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["alias"] == alias)
        .unwrap()
}

fn login<'a>(page: &'a Value, name: &str) -> &'a Value {
    page["logins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["name"] == name)
        .unwrap()
}

fn puts(bed: &Bed) -> Vec<Seen> {
    bed.gateway
        .lock()
        .unwrap()
        .seen
        .iter()
        .filter(|s| s.method == "PUT")
        .cloned()
        .collect()
}

#[test]
fn the_page_shows_routes_ladders_and_logins_by_name_only() {
    let bed = bed(true, true, true);
    let cookie = sign_in(&bed);
    let session = body(
        &bed.server
            .handle(&request("GET", "/api/session", &cookie, "")),
    );
    assert_eq!(session["models"], true);
    let answer = bed
        .server
        .handle(&request("GET", "/api/models", &cookie, ""));
    assert_eq!(answer.status, 200, "{:?}", body(&answer));
    let page = body(&answer);
    assert_eq!(page["editable"], true);
    assert_eq!(page["efforts"], json!(["low", "medium", "high", "max"]));

    let chat = route(&page, "chat");
    assert_eq!(
        (&chat["kind"], &chat["model"], &chat["state"]),
        (&json!("pin"), &json!("model-large"), &json!("ready"))
    );
    assert_eq!(chat["uses"], json!(["conversation"]));
    assert_eq!(chat["logins"], json!(["sub-login"]));
    // No route of qb is switched from the page: qb's config edit would move its comments.
    for r in page["routes"].as_array().unwrap() {
        assert_eq!(r["editable"], false, "{}", r["alias"]);
        assert!(r.get("models").is_none(), "{}", r["alias"]);
    }
    assert_eq!(route(&page, "compact")["uses"], json!(["compression"]));
    // The owner's words for a route the install's keys do not name.
    let relay = route(&page, "relay");
    assert_eq!(
        (&relay["name"], &relay["note"]),
        (&json!("Relay judge"), &json!("checks the agents' work"))
    );
    assert!(route(&page, "deep").get("name").is_none());

    let deep = route(&page, "deep");
    assert_eq!(
        (&deep["kind"], &deep["step"], &deep["steps"]),
        (&json!("ladder"), &json!(1), &json!([1, 2, 3]))
    );
    let quick = route(&page, "quick");
    assert_eq!(quick["state"], "exhausted");
    assert_eq!(quick["resets_local"], "2027-01-15 09:00");
    assert_eq!(relay["kind"], "chain");
    assert_eq!(relay["chain"][1]["effort"], "low");

    let ladder = &page["ladders"][0];
    assert_eq!(ladder["role"], "owner");
    assert_eq!(ladder["steps"][0]["candidates"][0]["effort"], "high");
    assert_eq!(ladder["steps"][1]["candidates"][0]["state"], "exhausted");
    // A step no route names is on the page from qbd's ladder, without a state.
    assert_eq!(ladder["steps"][2]["step"], 3);
    assert_eq!(ladder["steps"][2]["routes"], json!([]));
    assert_eq!(ladder["steps"][2]["candidates"][0]["model"], "model-tiny");
    assert_eq!(ladder["steps"][2]["candidates"][0]["state"], Value::Null);

    let sub = login(&page, "sub-login");
    assert_eq!(
        (&sub["kind"], &sub["state"]),
        (&json!("subscription"), &json!("ok"))
    );
    assert_eq!(sub["windows"][0]["name"], "five_hour");
    assert_eq!(sub["windows"][0]["used"], 0.25);
    assert_eq!(sub["windows"][0]["resets_local"], "2027-01-15 10:00");
    assert_eq!(sub["windows"][1]["used"], 0.67);
    let key = login(&page, "key-login");
    assert_eq!(
        (&key["kind"], &key["state"]),
        (&json!("key"), &json!("auth_dead"))
    );
    assert_eq!(key["cap"]["used"], 0.25);
    assert_eq!(key["windows"][0]["known"], false);
    assert_eq!(page["logins_reason"], Value::Null);

    let text = String::from_utf8(answer.body.clone()).unwrap();
    for (position, secret) in [
        "sk-",
        "credentials",
        "/scratch",
        BEARER,
        "token",
        "bearer",
        "usd",
    ]
    .into_iter()
    .enumerate()
    {
        // The message names the forbidden item by position only, never its text.
        assert!(
            !text.to_lowercase().contains(&secret.to_lowercase()),
            "forbidden item {position} of the list is in the page's answer"
        );
    }
    let asked = bed.qbd.lock().unwrap();
    let targets: Vec<&str> = asked.iter().map(|s| s.target.as_str()).collect();
    assert_eq!(targets, ["/v1/roles", "/v1/state"]);
    assert!(puts(&bed).is_empty(), "a read wrote the gateway's config");
}

#[test]
fn the_page_shows_the_conversation_as_the_engine_keeps_it() {
    let bed = bed(true, true, true);
    let cookie = sign_in(&bed);
    let page = body(
        &bed.server
            .handle(&request("GET", "/api/models", &cookie, "")),
    );
    // The conversation as the engine keeps it: nothing stored, so the configured route.
    let conversation = &page["chat"];
    assert_eq!(page["chat_reason"], Value::Null);
    assert_eq!(
        (
            &conversation["current"],
            &conversation["default"],
            &conversation["configured"]
        ),
        (&json!("chat"), &json!("chat"), &json!("chat"))
    );
    assert_eq!(conversation["editable"], true);
    let choice = |alias: &str| {
        conversation["choices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["alias"] == alias)
            .cloned()
            .unwrap()
    };
    assert_eq!(choice("chat")["model"], "model-large");
    // A ladder route runs its step's first candidate, with its effort.
    assert_eq!(
        (&choice("deep")["model"], &choice("deep")["effort"]),
        (&json!("model-large"), &json!("high"))
    );
    assert_eq!(choice("quick")["model"], "model-small");
    assert_eq!(choice("relay")["model"], "model-large");
    let asked: Vec<Value> = bed
        .journal
        .lock()
        .unwrap()
        .calls
        .iter()
        .map(|c| c.1.clone())
        .collect();
    assert_eq!(
        asked,
        [json!({"session": OWNER}), json!({"session": DEFAULT_PROBE})]
    );
}

#[test]
fn without_qbd_the_logins_are_named_from_the_gateway() {
    let bed = bed(true, false, true);
    let cookie = sign_in(&bed);
    let page = body(
        &bed.server
            .handle(&request("GET", "/api/models", &cookie, "")),
    );
    assert_eq!(page["logins_reason"], "not_configured");
    assert_eq!(login(&page, "key-login")["kind"], "key");
    assert_eq!(login(&page, "key-login")["cap"]["used"], 0.25);
    assert_eq!(login(&page, "sub-login")["kind"], "subscription");
    assert_eq!(login(&page, "sub-login")["state"], Value::Null);
    assert!(bed.qbd.lock().unwrap().is_empty());
}

#[test]
fn the_conversations_switch_is_the_engines_global_set_route_and_qb_is_never_written() {
    let bed = bed(true, true, true);
    let cookie = sign_in(&bed);
    let put = |target: &str, body: &Value| {
        bed.server
            .handle(&request("PUT", target, &cookie, &body.to_string()))
    };
    // The owner switched this session alone to `quick` in the chat (`/model quick`).
    bed.journal
        .lock()
        .unwrap()
        .sessions
        .insert(OWNER.into(), "quick".into());
    let page = body(
        &bed.server
            .handle(&request("GET", "/api/models", &cookie, "")),
    );
    assert_eq!(
        (&page["chat"]["current"], &page["chat"]["default"]),
        (&json!("quick"), &json!("chat"))
    );

    let answer = put("/api/models/chat", &json!({"route": "deep"}));
    assert_eq!(answer.status, 200, "{:?}", body(&answer));
    assert_eq!(body(&answer), json!({"current": "deep", "default": "deep"}));
    let sets: Vec<Value> = bed
        .journal
        .lock()
        .unwrap()
        .calls
        .iter()
        .filter(|c| c.0 == "set_route")
        .map(|c| c.1.clone())
        .collect();
    assert_eq!(
        sets,
        [json!({"session": OWNER, "route": "deep", "global": true})]
    );
    let page = body(
        &bed.server
            .handle(&request("GET", "/api/models", &cookie, "")),
    );
    assert_eq!(
        (
            &page["chat"]["current"],
            &page["chat"]["default"],
            &page["chat"]["configured"]
        ),
        (&json!("deep"), &json!("deep"), &json!("chat"))
    );

    // Back to the configured route: the engine clears its stored default.
    let back = put("/api/models/chat", &json!({"route": "chat"}));
    assert_eq!(body(&back), json!({"current": "chat", "default": "chat"}));

    for (ask, status, code) in [
        (json!({"route": "gpt"}), 400, "refused"),
        (json!({"route": "Not An Alias"}), 400, "invalid"),
        (json!({}), 400, "invalid"),
    ] {
        let answer = put("/api/models/chat", &ask);
        assert_eq!(answer.status, status, "{ask}: {:?}", body(&answer));
        assert_eq!(body(&answer)["refusal"]["code"], code, "{ask}");
    }
    // The old switch of a qb route is gone.
    let old = put(
        "/api/models/routes/chat",
        &json!({"sha256": "sha-1", "model": "model-small"}),
    );
    assert_eq!(old.status, 404);
    assert!(puts(&bed).is_empty(), "the page wrote qb's config");
}

#[test]
fn without_the_engine_the_conversation_is_not_shown_and_not_switched() {
    let bed = bed(true, true, true);
    let cookie = sign_in(&bed);
    let server = bed.server.with_engine(None);
    let page = body(&server.handle(&request("GET", "/api/models", &cookie, "")));
    assert_eq!(page["chat"], Value::Null);
    assert_eq!(page["chat_reason"], "not_configured");
    assert_eq!(page["editable"], false);
    assert_eq!(route(&page, "chat")["model"], "model-large");
    let answer = server.handle(&request(
        "PUT",
        "/api/models/chat",
        &cookie,
        &json!({"route": "deep"}).to_string(),
    ));
    assert_eq!(answer.status, 404);
    assert_eq!(body(&answer)["refusal"]["code"], "not_configured");
}

#[test]
fn a_read_only_install_never_writes() {
    let bed = bed(false, true, true);
    let cookie = sign_in(&bed);
    let page = body(
        &bed.server
            .handle(&request("GET", "/api/models", &cookie, "")),
    );
    assert_eq!(page["editable"], false);
    assert_eq!(page["edit_reason"], "read_only");
    assert_eq!(page["chat"]["editable"], false);
    assert_eq!(page["chat"]["current"], "chat");
    let answer = bed.server.handle(&request(
        "PUT",
        "/api/models/chat",
        &cookie,
        &json!({"route": "deep"}).to_string(),
    ));
    assert_eq!(answer.status, 403);
    assert_eq!(body(&answer)["refusal"]["code"], "read_only");
    assert!(
        bed.journal
            .lock()
            .unwrap()
            .calls
            .iter()
            .all(|c| c.0 != "set_route"),
        "a read-only install switched the model"
    );
    assert!(puts(&bed).is_empty());
}

#[test]
fn without_qb_the_page_is_not_configured_and_a_gateway_down_is_unavailable() {
    let bed_none = bed(true, true, false);
    let cookie = sign_in(&bed_none);
    let session = body(
        &bed_none
            .server
            .handle(&request("GET", "/api/session", &cookie, "")),
    );
    assert_eq!(session["models"], false);
    let answer = bed_none
        .server
        .handle(&request("GET", "/api/models", &cookie, ""));
    assert_eq!(answer.status, 404);
    assert_eq!(body(&answer)["refusal"]["code"], "not_configured");

    let down = bed(true, true, true);
    fs::remove_file(down.dir.0.join("gateway.sock")).unwrap();
    let cookie = sign_in(&down);
    let answer = down
        .server
        .handle(&request("GET", "/api/models", &cookie, ""));
    assert_eq!(answer.status, 503);
    assert_eq!(body(&answer)["refusal"]["code"], "unavailable");
}
