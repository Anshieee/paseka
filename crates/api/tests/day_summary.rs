//! `paseka-api`'s route of the day summaries (ADR-0188 section 7) on a stand-in engine: the
//! request it passes to C6 `day_summary`, the answer it checks and gives `generated_local`, and
//! the refusals without an engine, of a malformed day and of the engine.

#![allow(clippy::unwrap_used)]

mod common;

use std::sync::{Arc, Mutex};

use common::Scratch;
use paseka_api::config::Settings;
use paseka_api::engine::Engine;
use paseka_api::host::{Refusal, Socket};
use paseka_api::http::{Request, Response};
use paseka_api::server::Server;
use serde_json::{Value, json};

const HOST: &str = "127.0.0.1:8760";
const NOW: u64 = 1_800_000_000;

type Calls = Arc<Mutex<Vec<(String, Value)>>>;

/// A stand-in engine that keeps every call and answers by the day asked.
struct Stand {
    calls: Calls,
}

impl Engine for Stand {
    fn call(&self, method: &str, body: &Value) -> Result<Value, Refusal> {
        self.calls
            .lock()
            .unwrap()
            .push((method.to_owned(), body.clone()));
        let day = body["day"].clone();
        match body["day"].as_str().unwrap() {
            "2026-12-16" => Ok(json!({"day": day, "state": "ready", "summary": {
                "text": "Alex moved the review to Thursday.",
                "events": [{"time": "09:40", "text": "Alex moved the review.",
                    "source": {"kind": "mail", "label": "mail"}}],
                "people": [{"name": "Alex"}],
                "sources": ["mail"],
                "generated_at": 1_799_990_000u64,
                "model": "qb/small"}})),
            "2026-12-15" => Ok(json!({"day": day, "state": "pending"})),
            "2026-12-14" => Err(Refusal::new(
                "invalid",
                "2026-12-14 is not before the logical today 2026-12-14",
            )),
            "2026-12-13" => Ok(json!({"day": day, "state": "queued"})),
            _ => Err(Refusal::new("unknown_prompt", "no such method or path")),
        }
    }
}

fn server(dir: &Scratch, engine: Option<Box<dyn Engine>>) -> Server {
    let socket = dir.0.join("plugins.sock");
    let settings = Settings {
        listen: HOST.parse().unwrap(),
        url: format!("http://{HOST}"),
        socket: socket.clone(),
        state: dir.0.join("state"),
        language: "en",
        timezone: Some("UTC".into()),
        day_start: None,
        hive: None,
        engine: None,
        garden: None,
        qb: None,
        aims_run: None,
    };
    Server::with(settings, Box::new(Socket::new(&socket)), Box::new(|| NOW)).with_engine(engine)
}

fn request(target: &str, cookie: &str) -> Request {
    Request {
        method: "GET".to_owned(),
        path: target.to_owned(),
        query: String::new(),
        headers: vec![
            ("host".to_owned(), HOST.to_owned()),
            ("cookie".to_owned(), cookie.to_owned()),
        ],
        body: Vec::new(),
    }
}

fn body(response: &Response) -> Value {
    serde_json::from_slice(&response.body).unwrap_or(Value::Null)
}

fn sign_in(server: &Server) -> String {
    let token = server.store().issue_login(NOW).unwrap();
    let login = Request {
        method: "POST".to_owned(),
        path: "/api/login".to_owned(),
        query: String::new(),
        headers: vec![
            ("host".to_owned(), HOST.to_owned()),
            ("content-type".to_owned(), "application/json".to_owned()),
        ],
        body: json!({"token": token}).to_string().into_bytes(),
    };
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
fn a_days_summary_is_asked_with_generate_and_passed_through_with_its_local_time() {
    let dir = Scratch::new();
    let calls: Calls = Arc::default();
    let server = server(
        &dir,
        Some(Box::new(Stand {
            calls: Arc::clone(&calls),
        })),
    );
    let cookie = sign_in(&server);
    let get = |day: &str| server.handle(&request(&format!("/api/days/{day}/summary"), &cookie));

    assert_eq!(
        body(&server.handle(&request("/api/session", &cookie)))["day_summaries"],
        true
    );
    let ready = get("2026-12-16");
    assert_eq!(ready.status, 200);
    let ready = body(&ready);
    assert_eq!(ready["state"], "ready");
    assert_eq!(ready["summary"]["events"][0]["source"]["kind"], "mail");
    assert_eq!(ready["summary"]["generated_at"], 1_799_990_000u64);
    assert_eq!(ready["summary"]["generated_local"], "2027-01-15 05:13");
    assert_eq!(
        calls.lock().unwrap().last().cloned().unwrap(),
        (
            "day_summary".to_owned(),
            json!({"day": "2026-12-16", "generate": true})
        )
    );

    let pending = get("2026-12-15");
    assert_eq!(pending.status, 200);
    assert_eq!(
        body(&pending),
        json!({"day": "2026-12-15", "state": "pending"})
    );

    let today = get("2026-12-14");
    assert_eq!(today.status, 400);
    assert_eq!(body(&today)["refusal"]["code"], "invalid");

    let off_contract = get("2026-12-13");
    assert_eq!(off_contract.status, 502);
    assert_eq!(body(&off_contract)["refusal"]["code"], "internal");

    let older_engine = get("2026-12-12");
    assert_eq!(older_engine.status, 503);
    assert_eq!(body(&older_engine)["refusal"]["code"], "unavailable");

    let before = calls.lock().unwrap().len();
    let malformed = get("16.12.2026");
    assert_eq!(malformed.status, 400);
    assert_eq!(body(&malformed)["refusal"]["code"], "invalid");
    assert_eq!(calls.lock().unwrap().len(), before, "the engine was asked");
}

#[test]
fn without_an_engine_the_summary_is_not_configured() {
    let dir = Scratch::new();
    let server = server(&dir, None);
    let cookie = sign_in(&server);
    assert_eq!(
        body(&server.handle(&request("/api/session", &cookie)))["day_summaries"],
        false
    );
    let answer = server.handle(&request("/api/days/2026-12-16/summary", &cookie));
    assert_eq!(answer.status, 404);
    assert_eq!(body(&answer)["refusal"]["code"], "not_configured");
}
