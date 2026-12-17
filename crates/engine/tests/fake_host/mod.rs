//! A plugin host's client socket for the engine's tests: one JSON line in, one out, each
//! request recorded. A test crate uses it with `mod fake_host;` and scripts the answers.

#![allow(dead_code, reason = "each test crate uses its own part of the fake")]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;

/// What the fake host answers to one request, given the requests before it; `None` closes the
/// connection without a line.
pub(crate) type Answer = dyn Fn(&Value, &[Value]) -> Option<Value> + Send + Sync;

/// The fake host's socket and the requests it got.
pub(crate) struct FakeHost {
    pub(crate) socket: PathBuf,
    requests: Arc<Mutex<Vec<Value>>>,
}

impl FakeHost {
    /// A host at `dir/plugins.sock` answering through `answer`, after `delay`.
    pub(crate) fn start(dir: &Path, delay: Duration, answer: Box<Answer>) -> Self {
        let socket = dir.join("plugins.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut line = String::new();
                if BufReader::new(&stream).read_line(&mut line).is_err() {
                    continue;
                }
                let Ok(asked) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                let before = seen.lock().unwrap().clone();
                seen.lock().unwrap().push(asked.clone());
                std::thread::sleep(delay);
                if let Some(reply) = answer(&asked, &before) {
                    let _ = stream.write_all(format!("{reply}\n").as_bytes());
                }
            }
        });
        Self { socket, requests }
    }

    /// Every request the host got, in order.
    pub(crate) fn requests(&self) -> Vec<Value> {
        self.requests.lock().unwrap().clone()
    }

    /// The `op` of each request, in order.
    pub(crate) fn ops(&self) -> Vec<String> {
        self.requests()
            .iter()
            .map(|r| r["op"].as_str().unwrap().to_owned())
            .collect()
    }
}
