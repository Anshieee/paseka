//! `paseka-api`'s routes of the core's prompts (ADR-0138 section 6) on a stand-in engine, Home's
//! proposals, and the C6 client on a fake engine socket.

#![allow(clippy::unwrap_used)]

mod common;

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::os::unix::net::UnixListener;
use std::sync::{Arc, Mutex};
use std::thread;

use common::Scratch;
use paseka_api::config::Settings;
use paseka_api::engine::{self, Engine};
use paseka_api::host::{Refusal, Socket};
use paseka_api::http::{Request, Response};
use paseka_api::server::Server;
use serde_json::{Value, json};

const HOST: &str = "127.0.0.1:8760";
const NOW: u64 = 1_800_000_000;

type Calls = Arc<Mutex<Vec<(String, Value)>>>;

/// A stand-in engine that keeps every call and answers from canned C6 values.
struct Stand {
    calls: Calls,
}

fn version(n: u64, author: &str, status: &str, text: &str) -> Value {
    json!({"version": n, "author": author, "status": status, "at": 1_799_990_000u64,
        "text": text, "seed": 1})
}

fn prompt() -> Value {
    let mut pending = version(3, "agent", "pending", "Search the notes first.");
    pending["reason"] = json!("the owner asked");
    json!({"id": "search", "kind": "meta_skill", "enabled": true, "version": 2,
        "author": "owner", "at": 1_799_980_000u64, "text": "Mine.", "seed_text": "Look it up.",
        "seed_version": 1, "against_older_seed": false, "pending": [pending]})
}

impl Engine for Stand {
    fn call(&self, method: &str, body: &Value) -> Result<Value, Refusal> {
        self.calls
            .lock()
            .unwrap()
            .push((method.to_owned(), body.clone()));
        if body["id"] == "nope" {
            return Err(Refusal::new(
                "unknown_prompt",
                "no core prompt has the id nope",
            ));
        }
        Ok(match method {
            "core_prompts" => json!({"prompts": [prompt()]}),
            _ => json!({"prompt": prompt(), "versions": [version(2, "owner", "confirmed", "Mine."),
                version(1, "seed", "confirmed", "Look it up.")]}),
        })
    }
}

fn server(dir: &Scratch, engine: Option<Box<dyn Engine>>) -> Server {
    let socket = dir.0.join("plugins.sock");
    let settings = Settings {
        listen: HOST.parse().unwrap(),
        url: format!("http://{HOST}"),
        socket: socket.clone(),
        state: dir.0.join("state"),
        language: "ru",
        timezone: Some("UTC".into()),
        day_start: None,
        hive: None,
        engine: None,
        qb: None,
        aims_run: None,
    };
    Server::with(settings, Box::new(Socket::new(&socket)), Box::new(|| NOW)).with_engine(engine)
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

fn sign_in(server: &Server) -> String {
    let token = server.store().issue_login(NOW).unwrap();
    let mut login = request(
        "POST",
        "/api/login",
        "",
        &json!({"token": token}).to_string(),
    );
    login.headers.retain(|(n, _)| n != "cookie");
    let answer = server.handle(&login);
    assert_eq!(answer.status, 204);
    let cookie = answer
        .headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case("set-cookie"))
        .unwrap()
        .1
        .clone();
    cookie.split(';').next().unwrap().to_owned()
}

#[test]
fn the_routes_pass_the_core_prompts_through_the_engine() {
    let dir = Scratch::new();
    let calls: Calls = Arc::default();
    let server = server(
        &dir,
        Some(Box::new(Stand {
            calls: Arc::clone(&calls),
        })),
    );
    let cookie = sign_in(&server);
    let ask = |method: &str, target: &str, payload: &str| {
        server.handle(&request(method, target, &cookie, payload))
    };
    let sent = || calls.lock().unwrap().last().cloned().unwrap();

    assert_eq!(body(&ask("GET", "/api/session", ""))["core_prompts"], true);
    let list = ask("GET", "/api/core-prompts", "");
    assert_eq!(list.status, 200);
    let listed = body(&list);
    assert_eq!(listed["prompts"][0]["text"], "Mine.");
    assert_eq!(listed["prompts"][0]["at"], 1_799_980_000u64);
    assert_eq!(listed["prompts"][0]["at_local"], "2027-01-15 02:26");
    assert_eq!(
        listed["prompts"][0]["pending"][0]["at_local"],
        "2027-01-15 05:13"
    );
    assert_eq!(sent(), ("core_prompts".to_owned(), json!({})));

    let one = ask("GET", "/api/core-prompts/search", "");
    assert_eq!(body(&one)["versions"][1]["author"], "seed");
    assert_eq!(sent(), ("core_prompt".to_owned(), json!({"id": "search"})));

    assert_eq!(
        ask("PUT", "/api/core-prompts/search", r#"{"text": "Mine."}"#).status,
        200
    );
    assert_eq!(
        sent(),
        (
            "core_prompt_set".to_owned(),
            json!({"id": "search", "text": "Mine."})
        )
    );
    assert_eq!(
        ask("POST", "/api/core-prompts/search/restore", "{}").status,
        200
    );
    assert_eq!(
        sent(),
        ("core_prompt_restore".to_owned(), json!({"id": "search"}))
    );
    ask(
        "POST",
        "/api/core-prompts/search/restore",
        r#"{"version": 1}"#,
    );
    assert_eq!(
        sent(),
        (
            "core_prompt_restore".to_owned(),
            json!({"id": "search", "version": 1})
        )
    );
    ask(
        "POST",
        "/api/core-prompts/search/decide",
        r#"{"version": 3, "confirm": true}"#,
    );
    assert_eq!(
        sent(),
        (
            "core_prompt_decide".to_owned(),
            json!({"id": "search", "version": 3, "confirm": true})
        )
    );

    let missing = ask("GET", "/api/core-prompts/nope", "");
    assert_eq!(missing.status, 404);
    assert_eq!(body(&missing)["refusal"]["code"], "unknown_prompt");
}

#[test]
fn bad_requests_are_refused_before_the_engine_is_asked() {
    let dir = Scratch::new();
    let calls: Calls = Arc::default();
    let server = server(
        &dir,
        Some(Box::new(Stand {
            calls: Arc::clone(&calls),
        })),
    );
    let cookie = sign_in(&server);
    let ask = |method: &str, target: &str, payload: &str| {
        server.handle(&request(method, target, &cookie, payload))
    };
    let before = calls.lock().unwrap().len();
    for (method, target, payload, status) in [
        (
            "PUT",
            "/api/core-prompts/search",
            r#"{"text": "  \n"}"#,
            400,
        ),
        ("PUT", "/api/core-prompts/search", r#"{"txt": "x"}"#, 400),
        ("PUT", "/api/core-prompts/Search", r#"{"text": "x"}"#, 404),
        (
            "POST",
            "/api/core-prompts/search/restore",
            r#"{"version": 0}"#,
            400,
        ),
        (
            "POST",
            "/api/core-prompts/search/decide",
            r#"{"version": 3}"#,
            400,
        ),
        ("DELETE", "/api/core-prompts/search", "{}", 404),
    ] {
        assert_eq!(
            ask(method, target, payload).status,
            status,
            "{method} {target}"
        );
    }
    assert_eq!(calls.lock().unwrap().len(), before, "the engine was asked");
}

#[test]
fn home_lists_the_agents_proposals_and_without_an_engine_the_routes_are_unavailable() {
    let dir = Scratch::new();
    let calls: Calls = Arc::default();
    let server = server(&dir, Some(Box::new(Stand { calls })));
    let cookie = sign_in(&server);
    let home = body(&server.handle(&request("GET", "/api/home", &cookie, "")));
    assert_eq!(
        home["prompt_proposals"],
        json!([{"id": "search", "kind": "meta_skill", "version": 3,
            "reason": "the owner asked", "at_local": "2027-01-15 05:13"}])
    );
    assert!(home["prompt_proposals_refusal"].is_null());

    let bare = Scratch::new();
    let server = self::server(&bare, None);
    let cookie = sign_in(&server);
    let answer = server.handle(&request("GET", "/api/core-prompts", &cookie, ""));
    assert_eq!(answer.status, 503);
    assert_eq!(body(&answer)["refusal"]["code"], "unavailable");
    let home = body(&server.handle(&request("GET", "/api/home", &cookie, "")));
    assert!(home["prompt_proposals"].is_null());
    let session = body(&server.handle(&request("GET", "/api/session", &cookie, "")));
    assert_eq!(session["core_prompts"], false);
}

/// A fake engine socket: answers each request with `status` and `answer` and keeps the request
/// line and body.
fn fake_engine(
    path: &std::path::Path,
    status: &'static str,
    answer: Value,
) -> Arc<Mutex<Vec<(String, Value)>>> {
    let listener = UnixListener::bind(path).unwrap();
    let seen: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
    let kept = Arc::clone(&seen);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(&stream);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let mut length = 0;
            loop {
                let mut header = String::new();
                reader.read_line(&mut header).unwrap();
                if header == "\r\n" {
                    break;
                }
                if let Some(n) = header.to_ascii_lowercase().strip_prefix("content-length: ") {
                    length = n.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            kept.lock().unwrap().push((
                line.trim_end().to_owned(),
                serde_json::from_slice(&body).unwrap(),
            ));
            let out = answer.to_string();
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}",
                out.len()
            )
            .unwrap();
        }
    });
    seen
}

#[test]
fn the_c6_client_posts_one_request_and_reads_the_answer_or_the_error() {
    let dir = Scratch::new();
    let ok_socket = dir.0.join("ok.sock");
    let seen = fake_engine(&ok_socket, "200 OK", json!({"prompts": []}));
    let answer = engine::Socket::new(&ok_socket)
        .call("core_prompts", &json!({}))
        .unwrap();
    assert_eq!(answer, json!({"prompts": []}));
    assert_eq!(
        seen.lock().unwrap()[0],
        ("POST /v1/core_prompts HTTP/1.1".to_owned(), json!({}))
    );

    let missing = dir.0.join("missing.sock");
    fake_engine(
        &missing,
        "404 Not Found",
        json!({"code": "not_found", "message": "no core prompt has the id x"}),
    );
    let refused = engine::Socket::new(&missing)
        .call("core_prompt", &json!({"id": "x"}))
        .unwrap_err();
    assert_eq!(
        (refused.code.as_str(), refused.status()),
        ("unknown_prompt", 404)
    );
    let down = engine::Socket::new(&dir.0.join("none.sock"))
        .call("core_prompts", &json!({}))
        .unwrap_err();
    assert_eq!(down.code, "unavailable");
}
