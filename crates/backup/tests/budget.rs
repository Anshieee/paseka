//! `[budget]` (ADR-0176): `plan` names it, a run within it says nothing, a run over it prints one
//! warning line per limit, publishes a signed C1 `backup_warning` to the owner inbox and keeps its
//! exit code, and a warning the inbox does not take fails the run.

mod common;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use common::{Root, backup_args, on_repo, s, state, stderr, stdout, write};
use hmac::{Hmac, KeyInit, Mac};
use serde_json::{Value, json};
use sha2::Sha256;

const MIB: u64 = 1 << 20;
const BUDGET: &str =
    "[budget]\nmax_added_packed = 300\nmax_files_new = 5000\nmax_duration = \"8h\"\n";

/// The owner inbox of `root`: its directory with `producer.key`, its socket and the key.
struct Inbox {
    root: PathBuf,
    socket: PathBuf,
    key: Vec<u8>,
}

impl Inbox {
    /// Names the inbox in `paseka.toml` and writes a random key; no socket listens yet.
    fn new(root: &Root) -> Self {
        let mut bytes = Vec::with_capacity(32);
        fs::File::open("/dev/urandom")
            .and_then(|f| f.take(32).read_to_end(&mut bytes))
            .expect("random key");
        assert_eq!(bytes.len(), 32, "a short read of /dev/urandom");
        let inbox = Self {
            root: root.path.join("inbox"),
            socket: root.path.join("inbox.sock"),
            key: bytes,
        };
        let key = inbox.root.join("producer.key");
        write(&key, &inbox.key);
        fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).expect("chmod key");
        write(
            &root.dirs.paseka_toml,
            format!(
                "[inbox]\nroot = \"{}\"\nsocket = \"{}\"\n",
                s(&inbox.root),
                s(&inbox.socket)
            ),
        );
        inbox
    }

    /// Takes one publish and answers it with `status`, echoing the packet's id on a `200`;
    /// returns the request's body, none when no request came within 30 s.
    fn listen(&self, status: u16) -> JoinHandle<Option<Vec<u8>>> {
        let listener = UnixListener::bind(&self.socket).expect("bind inbox");
        listener.set_nonblocking(true).expect("nonblocking");
        thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(30);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(e) if e.kind() == ErrorKind::WouldBlock && Instant::now() < deadline => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => return None,
                }
            };
            stream.set_nonblocking(false).expect("blocking");
            let body = read_request(&mut stream);
            let packet: Value = serde_json::from_slice(&body).expect("json body");
            let answer = json!({"id": packet["packet"]["id"]}).to_string();
            let reason = if status == 200 { "OK" } else { "Error" };
            write!(
                stream,
                "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                answer.len()
            )
            .expect("answer");
            Some(body)
        })
    }
}

/// The body of one HTTP request, read up to its `Content-Length`.
fn read_request(stream: &mut impl Read) -> Vec<u8> {
    let mut request = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = stream.read(&mut buf).expect("read request");
        assert!(n > 0, "the request ended early");
        request.extend_from_slice(&buf[..n]);
        let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") else {
            continue;
        };
        let head = String::from_utf8_lossy(&request[..end]).to_ascii_lowercase();
        assert!(head.starts_with("post /v1/publish http/1.1"), "{head}");
        let length: usize = head
            .lines()
            .find_map(|line| line.strip_prefix("content-length: "))
            .and_then(|n| n.trim().parse().ok())
            .expect("content-length");
        if request.len() >= end + 4 + length {
            return request[end + 4..end + 4 + length].to_vec();
        }
    }
}

/// The lowercase hex HMAC-SHA256 under `key` of the canonical JSON of `packet` without its
/// `mac`.
fn mac_of(key: &[u8], packet: &Value) -> String {
    let signed: BTreeMap<String, Value> = packet
        .as_object()
        .expect("packet object")
        .iter()
        .filter(|(k, _)| *k != "mac")
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("key");
    mac.update(Value::from_iter(signed).to_string().as_bytes());
    mac.finalize()
        .into_bytes()
        .iter()
        .fold(String::new(), |mut hex, b| {
            let _ = write!(hex, "{b:02x}");
            hex
        })
}

/// A run of one `dir` and one `file` state, without the core's manifest, under `budget`.
struct Night {
    root: Root,
    notes: PathBuf,
    settings: PathBuf,
}

fn night(budget: &str) -> Night {
    let root = Root::new();
    root.initialised();
    let notes = root.srv.join("notes");
    write(&notes.join("a.txt"), "a");
    let settings = root.srv.join("settings.json");
    write(&settings, "{}");
    root.without_core(
        &format!("host = \"example-host\"\n{budget}"),
        &[state(&notes, "dir", ""), state(&settings, "file", "")].join("\n"),
    );
    Night {
        root,
        notes,
        settings,
    }
}

/// A restic summary that added `packed` bytes and `files_new` files.
fn summary(packed: u64, files_new: u64) -> String {
    json!({
        "message_type": "summary", "files_new": files_new, "files_changed": 0,
        "files_unmodified": 0, "dirs_new": 0, "dirs_changed": 0, "data_added": packed * 2,
        "data_added_packed": packed, "total_files_processed": files_new,
        "total_bytes_processed": packed * 2, "total_duration": 1.5,
        "snapshot_id": "fedcba9876543210fedcba9876543210",
    })
    .to_string()
}

/// restic's `verbose_status` messages of this night: two files under `notes`, the settings,
/// one path outside the list and a directory, which adds no data.
fn verbose(n: &Night) -> PathBuf {
    let item = |path: String, bytes: u64| {
        json!({
            "message_type": "verbose_status", "action": "new", "item": path, "duration": 0.1,
            "data_size": bytes * 2, "data_size_in_repo": bytes, "metadata_size": 0,
            "metadata_size_in_repo": 0, "total_files": 0,
        })
        .to_string()
    };
    let lines = [
        item(s(&n.notes.join("a.txt")), 600 * MIB),
        item(s(&n.notes.join("deep/b.txt")), 10 * MIB),
        item(format!("{}/", s(&n.notes)), 0),
        item(s(&n.settings), 3 * MIB / 2),
        item("/srv/example/elsewhere/x".into(), MIB / 2),
    ];
    let file = n.root.path.join("verbose.jsonl");
    write(&file, lines.join("\n") + "\n");
    file
}

#[test]
fn plan_names_the_limits_and_where_a_warning_goes() {
    let n = night(BUDGET);
    let inbox = Inbox::new(&n.root);
    let out = n.root.run(&["plan"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let line = format!(
        "budget: added at most 300 MiB packed, at most 5000 new files, at most 8h; a night over \
         it is a warning to the owner inbox {}",
        s(&inbox.socket)
    );
    assert!(stdout(&out).contains(&line), "{:?}", stdout(&out));

    fs::remove_file(&n.root.dirs.paseka_toml).expect("rm paseka.toml");
    let out = n.root.run(&["plan"]);
    let line = format!(
        "budget: added at most 300 MiB packed, at most 5000 new files, at most 8h; a night over \
         it fails the run: the owner inbox cannot be reached: {} does not exist",
        s(&n.root.dirs.paseka_toml)
    );
    assert!(stdout(&out).contains(&line), "{:?}", stdout(&out));
}

#[test]
fn without_a_budget_plan_says_nothing_of_it_and_restic_is_not_verbose() {
    let n = night("");
    let out = n.root.run(&["plan"]);
    assert!(!stdout(&out).iter().any(|l| l.starts_with("budget")));
    let out = n.root.run(&["backup"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(
        n.root.restic_calls_any_day()[2],
        on_repo(&n.root, &backup_args(&n.root, "example-host"))
    );
}

#[test]
fn a_night_within_budget_prints_nothing_and_sends_nothing() {
    let n = night(BUDGET);
    Inbox::new(&n.root);
    let verbose = verbose(&n);
    let out = n.root.run_with(
        &["backup"],
        &[
            ("FAKE_RESTIC_SUMMARY", &summary(300 * MIB, 5000)),
            ("FAKE_RESTIC_VERBOSE", &s(&verbose)),
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let lines = stdout(&out);
    assert!(!lines.iter().any(|l| l.contains("budget")), "{lines:?}");
    let mut argv = on_repo(&n.root, &backup_args(&n.root, "example-host"));
    argv.push("--verbose=2".into());
    assert_eq!(n.root.restic_calls_any_day()[2], argv);
}

#[test]
fn a_night_over_budget_warns_the_owner_inbox_and_keeps_its_exit_code() {
    let n = night(BUDGET);
    let inbox = Inbox::new(&n.root);
    let verbose = verbose(&n);
    let taken = inbox.listen(200);
    let out = n.root.run_with(
        &["backup"],
        &[
            ("FAKE_RESTIC_SUMMARY", &summary(700 * MIB, 10205)),
            ("FAKE_RESTIC_VERBOSE", &s(&verbose)),
        ],
    );
    let body = taken.join().expect("inbox thread").expect("one publish");
    assert_eq!(
        (out.status.code(), stderr(&out)),
        (Some(0), String::new()),
        "{:?}",
        stdout(&out)
    );
    let most = format!(
        "most added: {} 610 MiB, {} 1.5 MiB, /srv/example/elsewhere/x 0.5 MiB",
        s(&n.notes),
        s(&n.settings)
    );
    let lines = stdout(&out);
    let id = "backup:budget:fedcba9876543210";
    let expected = [
        format!("warning: budget over: max_added_packed 700 MiB above 300 MiB (local); {most}"),
        format!("warning: budget over: max_files_new 10205 files above 5000 files (local); {most}"),
        format!("budget warning sent to the owner inbox as {id}"),
    ];
    let at = lines
        .iter()
        .position(|l| l.starts_with("warning: budget over:"))
        .expect("a warning line");
    assert_eq!(lines[at..at + 3], expected, "{lines:?}");
    assert!(lines[at + 3].starts_with("done in "), "{lines:?}");

    let request: Value = serde_json::from_slice(&body).expect("json");
    let packet = &request["packet"];
    assert_eq!(packet["version"], 1);
    assert_eq!(packet["kind"], "backup_warning");
    assert_eq!(packet["id"], id);
    assert_eq!(packet["trust"], "untrusted-source-data");
    assert!(packet["source_ts"].as_f64().is_some_and(|ts| ts > 1.7e9));
    assert_eq!(packet["mac"], mac_of(&inbox.key, packet));
    let payload: Value =
        serde_json::from_str(packet["payload"].as_str().expect("payload text")).expect("json");
    assert_eq!(
        payload,
        json!({
            "source": "backup",
            "host": "example-host",
            "over": [
                {"limit": "max_added_packed", "value": 700, "budget": 300, "unit": "MiB",
                 "repository": "local"},
                {"limit": "max_files_new", "value": 10205, "budget": 5000, "unit": "files",
                 "repository": "local"},
            ],
            "top": [
                {"path": s(&n.notes), "added_mib": 610.0},
                {"path": s(&n.settings), "added_mib": 1.5},
                {"path": "/srv/example/elsewhere/x", "added_mib": 0.5},
            ],
        })
    );
}

#[test]
fn a_warning_the_inbox_does_not_take_fails_the_run() {
    let n = night(BUDGET);
    let inbox = Inbox::new(&n.root);
    let over = [("FAKE_RESTIC_SUMMARY", summary(700 * MIB, 1))];
    let env: Vec<(&str, &str)> = over.iter().map(|(k, v)| (*k, v.as_str())).collect();

    let out = n.root.run_with(&["backup"], &env);
    assert_eq!(out.status.code(), Some(1), "{:?}", stdout(&out));
    let socket = s(&inbox.socket);
    assert!(
        stderr(&out).starts_with(&format!(
            "paseka-backup: budget: the warning cannot reach the owner inbox: inbox {socket} unreachable: "
        )),
        "{}",
        stderr(&out)
    );
    assert!(
        stdout(&out)
            .iter()
            .any(|l| l == "warning: budget over: max_added_packed 700 MiB above 300 MiB (local)"),
        "{:?}",
        stdout(&out)
    );

    let refused = inbox.listen(500);
    let out = n.root.run_with(&["backup"], &env);
    refused.join().expect("inbox thread").expect("one publish");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr(&out),
        format!(
            "paseka-backup: budget: the warning cannot reach the owner inbox: inbox {socket} answered 500\n"
        )
    );

    let key = inbox.root.join("producer.key");
    fs::set_permissions(&key, fs::Permissions::from_mode(0o644)).expect("chmod key");
    let out = n.root.run_with(&["backup"], &env);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr(&out),
        format!(
            "paseka-backup: budget: the warning cannot reach the owner inbox: {}: has mode 0644, \
             it must be 0600 or stricter\n",
            s(&key)
        )
    );

    fs::remove_file(&n.root.dirs.paseka_toml).expect("rm paseka.toml");
    let out = n.root.run_with(&["backup"], &env);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr(&out),
        format!(
            "paseka-backup: budget: the warning cannot reach the owner inbox: {} does not exist\n",
            s(&n.root.dirs.paseka_toml)
        )
    );
}
