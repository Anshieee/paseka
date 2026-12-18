//! A plugin host's client socket for the engine's tests: one JSON line in, one out, each
//! request recorded. A test crate uses it with `mod fake_host;` and scripts the answers, or keeps
//! the core's goals with [`store`].

#![allow(dead_code, reason = "each test crate uses its own part of the fake")]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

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

/// The goals a fake store of the core's goals keeps, as JSON `AimGoal`s.
pub(crate) type Goals = Arc<Mutex<Vec<Value>>>;

/// A fake store's revisions, each with its goal's id, and the Unix time it stamps them.
pub(crate) struct Revisions {
    pub(crate) kept: Vec<(i64, Value)>,
    pub(crate) now: i64,
}

/// The revisions a fake store keeps.
pub(crate) type History = Arc<Mutex<Revisions>>;

/// The gist of a new goal the fake store refuses.
pub(crate) const REFUSED: &str = "A goal the host refuses";
/// A due day whose edit the fake store answers by closing the socket.
pub(crate) const LOST: &str = "2099-12-31";

/// A host at `dir/plugins.sock` that keeps goals through [`answer`], stamping each revision at
/// `now` until a test moves it: the host, its goals and their revisions.
pub(crate) fn store(dir: &Path, now: i64) -> (FakeHost, Goals, History) {
    let goals = Goals::default();
    let history = Arc::new(Mutex::new(Revisions {
        kept: Vec::new(),
        now,
    }));
    let (kept, revisions) = (Arc::clone(&goals), Arc::clone(&history));
    let host = FakeHost::start(
        dir,
        Duration::ZERO,
        Box::new(move |asked, _| answer(&kept, &revisions, asked)),
    );
    (host, goals, history)
}

/// The fake store's answer to `asked` over `goals` and their `history`: the `aim_*` ops a run
/// uses, as the store does. It refuses to create [`REFUSED`] and closes the socket on an edit of
/// the due day [`LOST`].
pub(crate) fn answer(goals: &Goals, history: &History, asked: &Value) -> Option<Value> {
    if asked["edit"]["due"] == LOST {
        return None;
    }
    if asked["goal"]["gist"] == REFUSED {
        return Some(json!({"ok": false, "refusal": {"code": "invalid",
            "message": "a synthetic refusal"}}));
    }
    let mut goals = goals.lock().unwrap();
    let ok = |result: Value| json!({"ok": true, "result": result});
    let at = goals.iter().position(|g| g["id"] == asked["aim"]);
    Some(match (asked["op"].as_str().unwrap(), at) {
        ("aims_cleanup", _) => ok(json!([])),
        ("aims_list", _) => {
            let aims: Vec<&Value> = goals
                .iter()
                .filter(|g| g["state"] == asked["state"])
                .collect();
            ok(json!({"aims": aims, "cut": false}))
        }
        ("aim_create", _) => {
            let id = 100 + i64::try_from(goals.len()).unwrap();
            let mut created = asked["goal"].clone();
            created["id"] = json!(id);
            created["state"] = asked["state"].clone();
            created["revision"] = json!(1);
            created["created_at"] = json!(1);
            created["journal"] = json!([{"id": id * 10, "aim": id, "at": 1,
                "text": asked["entry"]["text"], "source": asked["entry"]["source"]}]);
            goals.push(created.clone());
            let mut history = history.lock().unwrap();
            let entry = json!({"revision": 1, "at": history.now, "change": "created",
                "previous": null, "reason": asked["cause"]["reason"],
                "actor": asked["cause"]["actor"]});
            history.kept.push((id, entry));
            ok(created)
        }
        ("aim_append", Some(at)) => {
            let entry = json!({"id": 1, "aim": asked["aim"], "at": 1,
                "text": asked["entry"]["text"], "source": asked["entry"]["source"]});
            goals[at]["journal"]
                .as_array_mut()
                .unwrap()
                .push(entry.clone());
            ok(json!({"entry": entry, "removed": []}))
        }
        ("aim_edit", Some(at)) => {
            for (key, value) in asked["edit"].as_object().unwrap() {
                goals[at][key.as_str()] = value.clone();
            }
            ok(goals[at].clone())
        }
        ("aim_state", Some(at)) => {
            let previous = goals[at]["state"].clone();
            let revision = goals[at]["revision"].as_i64().unwrap() + 1;
            goals[at]["state"] = asked["state"].clone();
            goals[at]["revision"] = json!(revision);
            let mut history = history.lock().unwrap();
            let id = goals[at]["id"].as_i64().unwrap();
            let entry = json!({"revision": revision, "at": history.now, "change": "state",
                "previous": previous, "reason": asked["cause"]["reason"],
                "source": asked["cause"]["source"]});
            history.kept.push((id, entry));
            ok(goals[at].clone())
        }
        ("aim_history", Some(at)) => {
            let id = goals[at]["id"].as_i64().unwrap();
            let history = history.lock().unwrap();
            let revisions: Vec<&Value> = history
                .kept
                .iter()
                .filter(|(aim, _)| *aim == id)
                .map(|(_, revision)| revision)
                .collect();
            ok(json!(revisions))
        }
        _ => json!({"ok": false, "refusal": {"code": "invalid", "message": "op"}}),
    })
}
