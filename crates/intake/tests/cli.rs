//! The binary `paseka-intake`: each command and each refused command line, by exit status and
//! output (ADR-0137).

#![allow(clippy::unwrap_used, reason = "a test")]

use std::fs;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, Command, Output, Stdio};
use std::time::Duration;

use paseka_intake::store::{DAY_S, Kind, Limits, Store, Stored};
use paseka_intake::time;
use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_paseka-intake");
const INSTALL: &str = "00112233445566778899aabbccddeeff";
const OTHER: &str = "ffeeddccbbaa99887766554433221100";
const HOUR_S: i64 = 3600;

/// Command lines answered with the help. `nowhere` is no address, so a `serve` that is wrongly
/// taken ends at its bind.
const NOT_UNDERSTOOD: &[&[&str]] = &[
    &[],
    &["unknown"],
    &["serve", "extra", "--listen", "nowhere"],
    &["serve", "--listen"],
    &["serve", "--listen", "nowhere", "--max-bytes"],
    &["list", "extra"],
    &["list", "--kind"],
    &["list", "--days"],
    &["show"],
    &["show", "one", "two"],
    &["delete"],
    &["delete", INSTALL],
    &["delete", "--install"],
    &["delete", "--install", INSTALL, "extra"],
    &["stats", "extra"],
];

/// Command lines with a value that is refused, and the line that says why.
const REFUSED_VALUES: &[(&[&str], &str)] = &[
    (
        &["serve", "--listen", "nowhere", "--max-bytes", "0"],
        "--max-bytes must be a positive number",
    ),
    (
        &["serve", "--listen", "nowhere", "--max-bytes", "-1"],
        "--max-bytes must be a positive number",
    ),
    (
        &["serve", "--listen", "nowhere", "--max-bytes", "many"],
        "--max-bytes must be a positive number",
    ),
    (
        &["list", "--kind", "story"],
        "--kind must be report or batch",
    ),
    (&["list", "--days", "week"], "--days must be a number"),
    (
        &["delete", "--install", "0011"],
        "an install id is 32 lowercase hex digits",
    ),
];

/// A fresh directory, removed on drop; the commands run in it.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("paseka-intake-cli-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn state(&self) -> PathBuf {
        self.0.join("state")
    }

    /// The binary without a default state directory.
    fn command(&self) -> Command {
        let mut command = Command::new(BIN);
        command
            .current_dir(&self.0)
            .env_remove("HOME")
            .env_remove("XDG_STATE_HOME")
            .stdin(Stdio::null());
        command
    }

    /// Runs `args` on the state directory `state`.
    fn run(&self, args: &[&str]) -> Output {
        self.command()
            .args(args)
            .arg("--state")
            .arg(self.state())
            .output()
            .unwrap()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[track_caller]
fn assert_output(out: &Output, status: i32, stdout: &str, stderr: &str) {
    assert_eq!(
        (
            out.status.code(),
            text(&out.stdout).as_str(),
            text(&out.stderr).as_str()
        ),
        (Some(status), stdout, stderr)
    );
}

/// Stores `body` in the store of `state` as received at `at`; its id.
fn put(state: &Path, kind: Kind, install: &str, body: &str, at: i64) -> String {
    let bytes = body.as_bytes();
    let sha = paseka_intake::sha256_hex(bytes);
    let stored = Store::open(state)
        .unwrap()
        .insert(kind, install, bytes, &sha, at, &Limits::default())
        .unwrap();
    let Stored::New(id) = stored else {
        panic!("the document is not new: {body}");
    };
    id
}

fn titled(title: &str) -> String {
    json!({ "story": { "title": title } }).to_string()
}

#[test]
fn the_version_and_the_help_go_to_stdout() {
    let dir = Dir::new("help");
    let version = format!("paseka-intake {}\n", paseka_contracts::BUILD_VERSION);
    for flag in ["-V", "--version"] {
        assert_output(&dir.command().arg(flag).output().unwrap(), 0, &version, "");
    }
    for flag in ["-h", "--help", "help"] {
        let out = dir.command().arg(flag).output().unwrap();
        let help = text(&out.stdout);
        assert_output(&out, 0, &help, "");
        for command in [
            "\n  serve [--listen ADDR] [--max-bytes N]\n",
            "\n  list [--kind report|batch] [--days N]\n",
            "\n  show ID ",
            "\n  delete --install ID ",
            "\n  stats ",
            "--state DIR",
        ] {
            assert!(help.contains(command), "{flag}: {command:?} in {help}");
        }
    }
}

#[test]
fn a_command_line_not_understood_prints_the_help_to_stderr_and_opens_no_store() {
    let dir = Dir::new("usage");
    let help = text(&dir.command().arg("help").output().unwrap().stdout);
    // Without arguments the missing state directory is not looked for.
    assert_output(&dir.command().output().unwrap(), 2, "", &help);
    let no_value = dir.command().args(["stats", "--state"]).output().unwrap();
    assert_output(&no_value, 2, "", &help);
    for args in NOT_UNDERSTOOD {
        let out = dir.run(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert_output(&out, 2, "", &help);
    }
    assert!(!dir.state().exists());
}

#[test]
fn a_refused_value_is_named_in_one_line_and_opens_no_store() {
    let dir = Dir::new("values");
    for (args, line) in REFUSED_VALUES {
        assert_output(&dir.run(args), 1, "", &format!("paseka-intake: {line}\n"));
    }
    assert!(!dir.state().exists());
}

#[test]
fn without_a_state_argument_the_store_is_under_the_state_home_or_the_home() {
    let dir = Dir::new("default-state");
    let (state_home, home) = (dir.0.join("xdg"), dir.0.join("home"));
    let now = time::now_s();
    let under_state_home = state_home.join("paseka-intake");
    put(&under_state_home, Kind::Batch, INSTALL, "four", now);
    let under_home = home.join(".local/state/paseka-intake");
    put(&under_home, Kind::Report, INSTALL, "three", now);
    let batch = "batch: 1 documents, 4 B, 1 install ids, 1 in the last 24 h\n";
    let report = "report: 1 documents, 5 B, 1 install ids, 1 in the last 24 h\n";
    let stats = |state_home: Option<&Path>, home: Option<&Path>| {
        let mut command = dir.command();
        command.arg("stats");
        if let Some(path) = state_home {
            command.env("XDG_STATE_HOME", path);
        }
        if let Some(path) = home {
            command.env("HOME", path);
        }
        command.output().unwrap()
    };
    assert_output(&stats(Some(&state_home), Some(&home)), 0, batch, "");
    assert_output(&stats(None, Some(&home)), 0, report, "");
    // A relative path is taken for no path.
    let relative = Path::new("xdg");
    assert_output(&stats(Some(relative), Some(&home)), 0, report, "");
    let nowhere = "paseka-intake: HOME must be set to an absolute path, or pass --state\n";
    assert_output(&stats(None, None), 1, "", nowhere);
    assert_output(&stats(None, Some(Path::new("home"))), 1, "", nowhere);
}

#[test]
fn list_prints_a_line_per_document_of_the_asked_days_and_kind() {
    let dir = Dir::new("list");
    assert_output(&dir.run(&["list"]), 0, "no documents\n", "");
    let now = time::now_s();
    let line = |kind: Kind, install: &str, body: &str, at: i64, tail: &str| {
        let id = put(&dir.state(), kind, install, body, at);
        let shown = if install.is_empty() {
            "-"
        } else {
            &install[..8]
        };
        format!(
            "{id}  {}  {}  {shown}  {} B{tail}\n",
            time::stamp(at),
            kind.as_str(),
            body.len()
        )
    };
    let week = now - 7 * DAY_S;
    let older = line(Kind::Batch, INSTALL, "older", week - HOUR_S, "");
    let first = line(
        Kind::Report,
        INSTALL,
        &titled("The list was empty"),
        week + HOUR_S,
        "  \"The list was empty\"",
    );
    let batch = line(Kind::Batch, OTHER, &titled("no report"), now - HOUR_S, "");
    // The title is cut to 80 characters and printed escaped.
    let start = "a".repeat(78);
    let last = line(
        Kind::Report,
        "",
        &titled(&format!("{start}\n\"cut")),
        now,
        &format!("  \"{start}\\n\\\"\""),
    );
    for (args, listed) in [
        (&["list"][..], format!("{first}{batch}{last}")),
        (
            &["list", "--days", "8"],
            format!("{older}{first}{batch}{last}"),
        ),
        (&["list", "--days", "1"], format!("{batch}{last}")),
        (&["list", "--days", "0"], format!("{batch}{last}")),
        (&["list", "--kind", "report"], format!("{first}{last}")),
        (&["list", "--kind", "batch"], batch),
    ] {
        assert_output(&dir.run(args), 0, &listed, "");
    }
}

#[test]
fn show_prints_one_document_as_escaped_json_under_a_warning() {
    let dir = Dir::new("show");
    let now = time::now_s();
    let received = time::stamp(now);
    let body = titled("\u{1b}[31mred");
    let id = put(&dir.state(), Kind::Report, "", &body, now);
    let out = dir.run(&["show", &id]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let shown = text(&out.stdout);
    let parts: Vec<&str> = shown.splitn(3, '\n').collect();
    let sha = paseka_intake::sha256_hex(body.as_bytes());
    let size = body.len();
    assert_eq!(
        parts[0],
        format!("report {id} received {received} UTC, {size} B, sha256 {sha}, install -")
    );
    assert!(parts[1].starts_with("UNTRUSTED: "), "{shown}");
    assert_eq!(
        parts[2],
        "{\n  \"story\": {\n    \"title\": \"\\u001b[31mred\"\n  }\n}\n"
    );
    let id = put(&dir.state(), Kind::Batch, INSTALL, "[]", now);
    let shown = text(&dir.run(&["show", &id]).stdout);
    let sha = paseka_intake::sha256_hex(b"[]");
    let head =
        format!("batch {id} received {received} UTC, 2 B, sha256 {sha}, install {INSTALL}\n");
    assert!(shown.starts_with(&head), "{shown}");
    let missing = "paseka-intake: no document has that id\n";
    assert_output(&dir.run(&["show", "no-such-id"]), 1, "", missing);
}

#[test]
fn delete_removes_the_documents_of_one_install_id() {
    let dir = Dir::new("delete");
    let now = time::now_s();
    put(&dir.state(), Kind::Report, INSTALL, "one", now);
    put(&dir.state(), Kind::Batch, INSTALL, "two", now);
    put(&dir.state(), Kind::Batch, OTHER, "three", now);
    let delete = ["delete", "--install", INSTALL];
    assert_output(&dir.run(&delete), 0, "deleted 2 documents\n", "");
    let left = "batch: 1 documents, 5 B, 1 install ids, 1 in the last 24 h\n";
    assert_output(&dir.run(&["stats"]), 0, left, "");
    assert_output(&dir.run(&delete), 0, "deleted 0 documents\n", "");
}

#[test]
fn stats_print_a_line_per_kind_and_take_the_state_before_or_after_the_command() {
    let dir = Dir::new("stats");
    assert_output(&dir.run(&["stats"]), 0, "no documents\n", "");
    let now = time::now_s();
    put(&dir.state(), Kind::Report, INSTALL, "one", now - 2 * DAY_S);
    put(&dir.state(), Kind::Report, INSTALL, "four", now - HOUR_S);
    put(&dir.state(), Kind::Report, OTHER, "three", now);
    put(
        &dir.state(),
        Kind::Batch,
        OTHER,
        "eleven byte",
        now - 2 * DAY_S,
    );
    let lines = "batch: 1 documents, 11 B, 1 install ids, 0 in the last 24 h\n\
                 report: 3 documents, 12 B, 2 install ids, 2 in the last 24 h\n";
    assert_output(&dir.run(&["stats"]), 0, lines, "");
    let mut before = dir.command();
    before.arg("--state").arg(dir.state()).arg("stats");
    assert_output(&before.output().unwrap(), 0, lines, "");
}

#[test]
fn a_store_that_is_no_database_is_named_in_one_line() {
    let dir = Dir::new("broken");
    fs::create_dir(dir.state()).unwrap();
    fs::write(
        dir.state().join("intake.sqlite"),
        "not a database at all\n".repeat(200),
    )
    .unwrap();
    let line = "paseka-intake: intake.sqlite: file is not a database\n";
    assert_output(&dir.run(&["stats"]), 1, "", line);
}

#[test]
fn serve_ends_on_an_address_it_cannot_bind() {
    let dir = Dir::new("bind");
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = taken.local_addr().unwrap().to_string();
    for listen in [addr.as_str(), "nowhere"] {
        let out = dir.run(&["serve", "--listen", listen, "--max-bytes", "1"]);
        let stderr = text(&out.stderr);
        assert_eq!((out.status.code(), out.stdout.len()), (Some(1), 0));
        let start = format!("paseka-intake: bind {listen}: ");
        assert!(stderr.starts_with(&start), "{stderr}");
        assert_eq!(stderr.lines().count(), 1, "{stderr}");
    }
}

/// A served intake, killed on drop.
struct Daemon {
    child: Child,
    addr: SocketAddr,
    /// Kept open: the daemon writes a line to its stderr for each document.
    log: BufReader<ChildStderr>,
}

impl Daemon {
    /// Serves the state directory of `dir` on a free loopback port. Another process may take the
    /// port before the daemon binds it, hence the attempts.
    fn start(dir: &Dir, max_bytes: usize) -> Self {
        for _ in 0..20 {
            let addr = TcpListener::bind("127.0.0.1:0")
                .unwrap()
                .local_addr()
                .unwrap();
            let mut child = dir
                .command()
                .args(["serve", "--listen", &addr.to_string()])
                .args(["--max-bytes", &max_bytes.to_string()])
                .arg("--state")
                .arg(dir.state())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let mut log = BufReader::new(child.stderr.take().unwrap());
            let mut line = String::new();
            log.read_line(&mut line).unwrap();
            let mut daemon = Self { child, addr, log };
            let store = dir.state().join("intake.sqlite");
            let ready = format!(
                "paseka-intake: listening on {addr}, store {}\n",
                store.display()
            );
            if line == ready {
                return daemon;
            }
            let rest = daemon.stop();
            let taken = format!("paseka-intake: bind {addr}: ");
            assert!(line.starts_with(&taken), "{line}{rest}");
        }
        panic!("no free port in 20 attempts");
    }

    /// The answer to one raw request.
    fn exchange(&self, head: &str, body: &[u8]) -> String {
        let mut stream = TcpStream::connect(self.addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        let mut raw = head.as_bytes().to_vec();
        raw.extend_from_slice(body);
        stream.write_all(&raw).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        answer
    }

    fn post(&self, path: &str, body: &[u8]) -> String {
        let length = body.len();
        let head =
            format!("POST {path} HTTP/1.1\r\nHost: intake\r\nContent-Length: {length}\r\n\r\n");
        self.exchange(&head, body)
    }

    /// Kills the daemon; what it logged after its first line.
    fn stop(&mut self) -> String {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let mut rest = String::new();
        self.log.read_to_string(&mut rest).unwrap();
        rest
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn fixture(name: &str) -> Vec<u8> {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../contracts/fixtures");
    fs::read(fixtures.join(name)).unwrap()
}

#[test]
fn serve_answers_requests_on_its_address_within_its_max_bytes() {
    let dir = Dir::new("serve");
    let report = fixture("c14/valid/Report.drafted.json");
    let batch = fixture("c13/valid/Batch.full.json");
    let mut daemon = Daemon::start(&dir, report.len());
    let health = daemon.exchange("GET /v1/health HTTP/1.1\r\nHost: intake\r\n\r\n", b"");
    assert!(health.starts_with("HTTP/1.1 200 OK\r\n"), "{health}");
    assert!(health.ends_with("\r\n\r\nok\n"), "{health}");
    let created = daemon.post("/v1/report", &report);
    assert!(created.starts_with("HTTP/1.1 201 Created\r\n"), "{created}");
    let (_, json) = created.split_once("\r\n\r\n").unwrap();
    let answer: Value = serde_json::from_slice(json.as_bytes()).unwrap();
    let id = answer["id"].as_str().unwrap();
    let full = daemon.post("/v1/batch", &batch);
    assert!(
        full.starts_with("HTTP/1.1 507 Insufficient Storage\r\n"),
        "{full}"
    );
    assert_eq!(
        daemon.stop(),
        format!(
            "paseka-intake: report {id} {} B 201\npaseka-intake: batch - {} B 507\n",
            report.len(),
            batch.len()
        )
    );
    let listed = text(&dir.run(&["list"]).stdout);
    assert!(listed.starts_with(&format!("{id}  ")), "{listed}");
    assert_eq!(listed.lines().count(), 1, "{listed}");
}
