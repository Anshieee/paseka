//! The API under test against a fake plugin host on a Unix socket, its requests and its session.

use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use paseka_api::config::Settings;
use paseka_api::host::Socket;
use paseka_api::http::{Request, Response};
use paseka_api::server::Server;
use serde_json::{Value, json};

use super::Scratch;

pub(crate) const HOST: &str = "127.0.0.1:8760";
pub(crate) const NOW: u64 = 1_800_000_000;

/// The fake host: answers each request with the answer its `op` gets from `answer`, and keeps
/// every request it received.
pub(crate) fn fake_host(path: &Path, answer: fn(&Value) -> Value) -> Arc<Mutex<Vec<Value>>> {
    let listener = UnixListener::bind(path).unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let kept = Arc::clone(&seen);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            let reply = answer(&request);
            kept.lock().unwrap().push(request);
            stream.write_all(format!("{reply}\n").as_bytes()).unwrap();
        }
    });
    seen
}

pub(crate) struct Bed {
    pub(crate) server: Server,
    pub(crate) clock: Arc<AtomicU64>,
    pub(crate) seen: Arc<Mutex<Vec<Value>>>,
    pub(crate) dir: Scratch,
}

/// A bed whose host answers with `answer`, or is down without it.
pub(crate) fn bed_of(answer: Option<fn(&Value) -> Value>, day_start: Option<&str>) -> Bed {
    let dir = Scratch::new();
    let socket = dir.0.join("plugins.sock");
    let seen = match answer {
        Some(answer) => fake_host(&socket, answer),
        None => Arc::new(Mutex::new(Vec::new())),
    };
    let settings = Settings {
        listen: HOST.parse().unwrap(),
        url: format!("http://{HOST}"),
        socket: socket.clone(),
        state: dir.0.join("state"),
        language: "ru",
        timezone: Some("Europe/Belgrade".into()),
        day_start: day_start.map(str::to_owned),
        hive: None,
        engine: None,
        qb: None,
        aims_run: Some(dir.0.join("aims_run.json")),
    };
    let clock = Arc::new(AtomicU64::new(NOW));
    let read = Arc::clone(&clock);
    let server = Server::with(
        settings,
        Box::new(Socket::new(&socket)),
        Box::new(move || read.load(Ordering::SeqCst)),
    );
    Bed {
        server,
        clock,
        seen,
        dir,
    }
}

pub(crate) fn request(method: &str, target: &str, headers: &[(&str, &str)], body: &str) -> Request {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut all = vec![("host".to_owned(), HOST.to_owned())];
    if method != "GET" {
        all.push(("content-type".to_owned(), "application/json".to_owned()));
    }
    for (name, value) in headers {
        all.retain(|(n, _)| n.as_str() != *name);
        all.push(((*name).to_owned(), (*value).to_owned()));
    }
    Request {
        method: method.to_owned(),
        path: path.to_owned(),
        query: query.to_owned(),
        headers: all,
        body: body.as_bytes().to_vec(),
    }
}

pub(crate) fn body(response: &Response) -> Value {
    serde_json::from_slice(&response.body).unwrap_or(Value::Null)
}

pub(crate) fn header<'a>(response: &'a Response, name: &str) -> Option<&'a str> {
    response
        .headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// Spends a fresh login link and returns the `Cookie` header of its session.
pub(crate) fn sign_in(bed: &Bed) -> String {
    let token = bed.server.store().issue_login(NOW).unwrap();
    let answer = bed.server.handle(&request(
        "POST",
        "/api/login",
        &[],
        &json!({"token": token}).to_string(),
    ));
    assert_eq!(answer.status, 204, "{:?}", body(&answer));
    let cookie = header(&answer, "Set-Cookie").unwrap();
    for part in ["HttpOnly", "SameSite=Strict", "Path=/"] {
        assert!(cookie.contains(part), "{cookie}");
    }
    cookie.split(';').next().unwrap().to_owned()
}
