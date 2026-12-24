//! The API under test against a fake plugin host on a Unix socket, its requests and its session,
//! and a fake daemon that speaks HTTP/1.1 on another.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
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

/// The request line and body of each request a fake daemon received.
pub(crate) type Received = Arc<Mutex<Vec<(String, Value)>>>;

/// A fake daemon's socket: answers each request with the status and body `answer` gives its
/// request line and body, and keeps every request it received.
pub(crate) fn fake_daemon(
    path: &Path,
    answer: impl Fn(&str, &Value) -> (&'static str, Value) + Send + 'static,
) -> Received {
    let listener = UnixListener::bind(path).unwrap();
    let seen = Received::default();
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
            let line = line.trim_end().to_owned();
            let body: Value = serde_json::from_slice(&body).unwrap();
            let (status, reply) = answer(&line, &body);
            kept.lock().unwrap().push((line, body));
            let out = reply.to_string();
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

/// What a fake received since the last call.
pub(crate) fn asked<T>(seen: &Mutex<Vec<T>>) -> Vec<T> {
    std::mem::take(&mut *seen.lock().unwrap())
}

pub(crate) struct Bed {
    pub(crate) server: Server,
    pub(crate) clock: Arc<AtomicU64>,
    pub(crate) seen: Arc<Mutex<Vec<Value>>>,
    pub(crate) dir: Scratch,
}

/// A bed whose host answers with `answer`, or is down without it.
pub(crate) fn bed_of(answer: Option<fn(&Value) -> Value>, day_start: Option<&str>) -> Bed {
    bed_with(answer, |settings| {
        settings.day_start = day_start.map(str::to_owned);
    })
}

/// A bed as [`bed_of`] gives, its settings changed by `change`.
pub(crate) fn bed_with(
    answer: Option<fn(&Value) -> Value>,
    change: impl FnOnce(&mut Settings),
) -> Bed {
    let dir = Scratch::new();
    let socket = dir.0.join("plugins.sock");
    let seen = match answer {
        Some(answer) => fake_host(&socket, answer),
        None => Arc::new(Mutex::new(Vec::new())),
    };
    let mut settings = Settings {
        listen: HOST.parse().unwrap(),
        url: format!("http://{HOST}"),
        socket: socket.clone(),
        state: dir.0.join("state"),
        language: "ru",
        timezone: Some("Europe/Belgrade".into()),
        day_start: None,
        hive: None,
        engine: None,
        garden: None,
        qb: None,
        aims_run: Some(dir.0.join("aims_run.json")),
    };
    change(&mut settings);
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

/// The answer to a request of the session `cookie`.
pub(crate) fn send(bed: &Bed, cookie: &str, method: &str, target: &str, text: &str) -> Response {
    let headers = [("cookie", cookie)];
    bed.server.handle(&request(method, target, &headers, text))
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
