//! `paseka-connectors` against a fake C10 socket, with `paseka-connector-test`, scripted stdio
//! connectors and scripted MCP servers over pipes; `serve` under SIGTERM. A fake `systemd-run` on `PATH` records its argv, skips the launcher,
//! which refuses outside a unit, runs the connector under `timeout` for `RuntimeMaxSec=` and
//! prints the real one's start and result lines, or fails to start under a marker file; under
//! another marker it connects the run's broker as fd 3 named `broker`, as `OpenFile=` does, and
//! keeps the connector's environment. A fake `systemctl` records its argv and stops the run. A
//! scripted connector stands in for the launcher's stderr line where a test needs it. An api
//! source's holder is `paseka-connectors-https` built with its `connectors-loopback-http` test
//! switch, sending to a loopback fake of the source.

mod common;

use std::collections::HashMap;
use std::fs;
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use paseka_contracts::generated::c11::{RunOutcome, RunRecord};
use paseka_core::connectors::Api;
use paseka_core::connectors::holder::LOOPBACK;
use paseka_core::plugins::{Host, Settings};
use serde_json::{Value, json};

use common::checks::{
    Checks, MULTILINE, SECRETS, STASH_KEY, copy_key, key_entries, put, put_google, put_stash_key,
    stash_key_records,
};
use common::http::{json_answer, read_request};
use common::packages::settings_in;
use common::{Scratch, unix_now, write_mode};

const RUNNER: &str = env!("CARGO_BIN_EXE_paseka-connectors");
const ITEM_ID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

/// The binary `name` of this build: in the target directory that holds this test.
fn built(name: &str) -> PathBuf {
    let exe = std::env::current_exe().expect("test executable");
    exe.ancestors()
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
        .unwrap_or_else(|| {
            panic!(
                "no {name} above {}; build the workspace (cargo test --workspace)",
                exe.display()
            )
        })
}

/// One `put` the fake archive received, with the cursor stored when it arrived.
struct Put {
    raw: Vec<u8>,
    body: Value,
    cursor_then: Option<String>,
}

/// A C10 socket that answers `put`: `stored` for a new `(source, external_id)`, `duplicate`
/// for a repeat, `409 conflict` for a repeat with other bytes, and the status and code of
/// `answers` for the external ids it names; and `sync`, which it counts.
struct FakeArchive {
    puts: Arc<Mutex<Vec<Put>>>,
    answers: Arc<Mutex<HashMap<String, (u16, &'static str)>>>,
    syncs: Arc<AtomicUsize>,
}

impl FakeArchive {
    fn start(socket: &Path, state_file: PathBuf) -> Self {
        Self::start_after(socket, state_file, Duration::ZERO)
    }

    /// The archive bound at once that accepts only after `delay`, as `paseka-memory serve` is
    /// while its start pulls the engine's dialogue.
    fn start_after(socket: &Path, state_file: PathBuf, delay: Duration) -> Self {
        let listener = UnixListener::bind(socket).expect("bind the fake archive");
        let puts = Arc::new(Mutex::new(Vec::<Put>::new()));
        let answers = Arc::new(Mutex::new(HashMap::new()));
        let syncs = Arc::new(AtomicUsize::new(0));
        let (seen, rules, synced) = (Arc::clone(&puts), Arc::clone(&answers), Arc::clone(&syncs));
        thread::spawn(move || {
            thread::sleep(delay);
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let Some((target, body)) = read_request(&mut stream) else {
                    continue;
                };
                if target == "POST /v1/sync" {
                    assert_eq!(body, b"{}");
                    synced.fetch_add(1, Ordering::SeqCst);
                    let _ = stream.write_all(&json_answer(200, &json!({"put": 0, "synced": true})));
                    continue;
                }
                assert_eq!(target, "POST /v1/put");
                let raw = body;
                let body: Value = serde_json::from_slice(&raw).expect("put body");
                let cursor_then = fs::read(&state_file).ok().and_then(|bytes| {
                    let state: Value = serde_json::from_slice(&bytes).expect("runner.json");
                    state["cursor"].as_str().map(str::to_owned)
                });
                let id = body["external_id"]
                    .as_str()
                    .expect("external_id")
                    .to_owned();
                let rule = rules.lock().expect("answers").get(&id).copied();
                let mut seen = seen.lock().expect("puts");
                let first = seen
                    .iter()
                    .find(|p| p.body["external_id"] == body["external_id"]);
                let changed = first.is_some_and(|p| p.body["bytes_b64"] != body["bytes_b64"]);
                let answer = match rule.or(changed.then_some((409, "conflict"))) {
                    Some((status, code)) => {
                        json_answer(status, &json!({"code": code, "message": "fake"}))
                    }
                    None => json_answer(
                        200,
                        &json!({
                            "id": ITEM_ID,
                            "status": if first.is_some() { "duplicate" } else { "stored" },
                        }),
                    ),
                };
                seen.push(Put {
                    raw,
                    body,
                    cursor_then,
                });
                drop(seen);
                let _ = stream.write_all(&answer);
            }
        });
        Self {
            puts,
            answers,
            syncs,
        }
    }

    fn answer(&self, external_id: &str, status: u16, code: &'static str) {
        self.answers
            .lock()
            .expect("answers")
            .insert(external_id.to_owned(), (status, code));
    }

    fn clear_answers(&self) {
        self.answers.lock().expect("answers").clear();
    }

    /// The external ids put so far, in order.
    fn ids(&self) -> Vec<String> {
        self.puts
            .lock()
            .expect("puts")
            .iter()
            .map(|p| p.body["external_id"].as_str().expect("id").to_owned())
            .collect()
    }
}

/// A connectors directory, state, log and C10 socket path under one scratch directory.
struct Bed {
    scratch: Scratch,
}

impl Bed {
    fn new() -> Self {
        let bed = Self {
            scratch: Scratch::new(),
        };
        fs::create_dir(bed.dir()).expect("connectors dir");
        fs::create_dir(bed.fakes()).expect("fakes dir");
        let calls = bed.scratch.0.join("calls");
        write_mode(
            &bed.fakes().join("systemd-run"),
            format!(
                r#"#!/bin/sh
printf 'systemd-run' >> '{calls}'
printf ' %s' "$@" >> '{calls}'
printf '\n' >> '{calls}'
max=
unit=
while [ "$1" != -- ]; do
  case "$1" in
    --property=RuntimeMaxSec=*) max=${{1#--property=RuntimeMaxSec=}} ;;
    --unit=*) unit=${{1#--unit=}}.service ;;
    --property=OpenFile=*)
      broker=${{1#--property=OpenFile=}}
      if [ -S "${{broker%:broker}}" ]; then echo "${{broker%:broker}}" >> '{brokers}'; fi ;;
  esac
  shift
done
if [ -e '{fakes}/fail-start' ]; then
  echo "Failed to start transient service unit: Unit $unit was already loaded or has a fragment file." >&2
  exit 1
fi
shift
while [ "$1" != -- ]; do shift; done
shift
echo "Running as unit: $unit; invocation ID: 0f" >&2
if [ -e '{fakes}/pass-broker' ]; then
  env > '{fakes}/unit-env'
  python3 -c 'import os, socket, sys
s = socket.socket(socket.AF_UNIX)
s.connect(sys.argv[1])
os.dup2(s.fileno(), 3)
# When the socket already is fd 3, dup2 leaves it close-on-exec.
os.set_inheritable(3, True)
os.execvp(sys.argv[2], sys.argv[2:])' "${{broker%:broker}}" timeout "$max" \
    sh -c 'LISTEN_PID=$$ LISTEN_FDS=1 LISTEN_FDNAMES=broker exec "$0" "$@"' "$@"
else
  sh -c 'echo $$ > "$0"; exec timeout "$@"' '{fakes}/'"$unit.pid" "$max" "$@"
fi
code=$?
case $code in
  0) result=success ;;
  124) result=timeout code=1 ;;
  *) result=exit-code ;;
esac
echo "Finished with result: $result" >&2
echo "Main processes terminated with: code=exited/status=$code" >&2
exit $code
"#,
                calls = calls.display(),
                fakes = bed.fakes().display(),
                brokers = bed.scratch.0.join("brokers").display(),
            )
            .as_bytes(),
            0o755,
        );
        write_mode(
            &bed.fakes().join("systemctl"),
            format!(
                "#!/bin/sh\nprintf 'systemctl %s\\n' \"$*\" >> '{calls}'\nif [ \"$2\" = stop ]; then kill \"$(cat '{fakes}/'\"$3.pid\")\"; fi\n",
                calls = calls.display(),
                fakes = bed.fakes().display(),
            )
            .as_bytes(),
            0o755,
        );
        bed
    }

    fn fakes(&self) -> PathBuf {
        self.scratch.0.join("fakes")
    }

    /// The fakes' calls, one line each: the program and its argv.
    fn calls(&self) -> Vec<String> {
        fs::read_to_string(self.scratch.0.join("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// The broker sockets the fake `systemd-run` found listening when it started, one per line.
    fn brokers(&self) -> Vec<String> {
        fs::read_to_string(self.scratch.0.join("brokers"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn dir(&self) -> PathBuf {
        self.scratch.0.join("connectors")
    }

    fn state(&self) -> PathBuf {
        self.scratch.0.join("state")
    }

    fn log(&self) -> PathBuf {
        self.scratch.0.join("connectors.log")
    }

    fn socket(&self) -> PathBuf {
        self.scratch.0.join("c10")
    }

    fn run_dir(&self) -> PathBuf {
        self.scratch.0.join("run")
    }

    /// The files left in `run_dir`.
    fn left_in_run_dir(&self) -> Vec<String> {
        fs::read_dir(self.run_dir())
            .map(|dir| {
                dir.map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn state_file(&self, name: &str) -> PathBuf {
        self.state().join(name).join("runner.json")
    }

    fn archive(&self, name: &str) -> FakeArchive {
        FakeArchive::start(&self.socket(), self.state_file(name))
    }

    /// Writes `paseka.toml` with `enabled`, the paths above and the `extra` lines.
    fn config(&self, enabled: &str, extra: &str) {
        let text = format!(
            "[memory]\nsocket = \"{}\"\n\n[connectors]\ndir = \"{}\"\nstate = \"{}\"\nlog = \"{}\"\nrun_dir = \"{}\"\nenabled = \"{enabled}\"\n\n{extra}",
            self.socket().display(),
            self.dir().display(),
            self.state().display(),
            self.log().display(),
            self.run_dir().display(),
        );
        fs::write(self.scratch.0.join("paseka.toml"), text).expect("paseka.toml");
    }

    fn manifest(&self, name: &str, manifest: &Value) {
        let dir = self.dir().join(name);
        fs::create_dir_all(&dir).expect("connector dir");
        fs::write(dir.join("connector.json"), manifest.to_string()).expect("manifest");
    }

    /// `paseka-connector-test` as connector `name`, needing `key` when given.
    fn test_connector(&self, name: &str, key: Option<&str>) {
        let bin = self.dir().join(name).join("bin");
        fs::create_dir_all(&bin).expect("bin dir");
        symlink(
            built("paseka-connector-test"),
            bin.join("paseka-connector-test"),
        )
        .expect("symlink");
        let mut manifest = manifest(name, "bin/paseka-connector-test");
        if let Some(key) = key {
            manifest["key"] = json!(key);
        }
        self.manifest(name, &manifest);
    }

    /// A `/bin/sh` script as connector `name`.
    fn script(&self, name: &str, body: &str) {
        self.manifest(name, &manifest(name, "run.sh"));
        write_mode(
            &self.dir().join(name).join("run.sh"),
            format!("#!/bin/sh\n{body}\n").as_bytes(),
            0o755,
        );
    }

    /// A run of connector `name` that delivers `items` and one checkpoint, after checking that it
    /// ended `ok`; its record.
    fn deliver(&self, name: &str, items: &[Value]) -> RunRecord {
        let mut lines: Vec<String> = items.iter().map(say).collect();
        lines.push(say(&json!({"type": "checkpoint", "cursor": "c1"})));
        lines.push(say(&json!({"type": "done"})));
        self.script(name, &lines.join("\n"));
        let out = self.run(name);
        assert!(out.status.success(), "{}", stderr(&out));
        self.last()
    }

    /// A `/bin/sh` script as connector `name` that needs `key`, under `timeout` seconds when
    /// given.
    fn keyed_script(&self, name: &str, key: &str, timeout: Option<u64>, body: &str) {
        self.script(name, body);
        let mut keyed = manifest(name, "run.sh");
        keyed["key"] = json!(key);
        if let Some(timeout) = timeout {
            keyed["timeout"] = json!(timeout);
        }
        self.manifest(name, &keyed);
    }

    /// Asserts that neither `connectors.log` nor `stderr` holds a part of a synthetic secret.
    fn no_secret_value(&self, stderr: &str) {
        let log = fs::read_to_string(self.log()).expect("log");
        let multiline: Vec<&str> = MULTILINE.1.lines().collect();
        for part in SECRETS.iter().chain(&multiline) {
            assert!(!log.contains(part), "{part} in the log");
            assert!(!stderr.contains(part), "{part} in stderr");
        }
    }

    fn command(&self, args: &[&str]) -> Command {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let mut paths = vec![self.fakes()];
        paths.extend(std::env::split_paths(&path));
        let mut command = Command::new(RUNNER);
        command
            .env("PATH", std::env::join_paths(paths).expect("PATH"))
            .args(args)
            .arg("--config")
            .arg(self.scratch.0.join("paseka.toml"))
            .current_dir(&self.scratch.0);
        command
    }

    fn runner(&self, args: &[&str]) -> Output {
        self.command(args).output().expect("run paseka-connectors")
    }

    /// A script connector `name` that blocks reading the FIFO it returns until the test opens
    /// it for writing, then ends `done`; that open returns once the connector runs.
    fn blocking(&self, name: &str) -> PathBuf {
        let fifo = self.scratch.0.join(format!("{name}.fifo"));
        let made = Command::new("mkfifo").arg(&fifo).status().expect("mkfifo");
        assert!(made.success());
        self.script(
            name,
            &format!(
                "read line < '{}'\nprintf '%s\\n' '{{\"type\":\"done\"}}'",
                fifo.display()
            ),
        );
        fifo
    }

    fn runner_state(&self, name: &str) -> Value {
        serde_json::from_slice(&fs::read(self.state_file(name)).expect("runner.json"))
            .expect("runner.json")
    }

    fn run(&self, name: &str) -> Output {
        self.runner(&["run", name])
    }

    fn records(&self) -> Vec<RunRecord> {
        fs::read_to_string(self.log())
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).expect("a C11 RunRecord line"))
            .collect()
    }

    fn last(&self) -> RunRecord {
        self.records().pop().expect("a run record")
    }

    fn cursor(&self, name: &str) -> Option<String> {
        let bytes = fs::read(self.state_file(name)).ok()?;
        let state: Value = serde_json::from_slice(&bytes).expect("runner.json");
        state["cursor"].as_str().map(str::to_owned)
    }

    fn set_cursor(&self, name: &str, cursor: &str) {
        fs::create_dir_all(self.state().join(name)).expect("state dir");
        fs::write(
            self.state_file(name),
            json!({ "cursor": cursor }).to_string(),
        )
        .expect("runner.json");
    }
}

fn manifest(name: &str, program: &str) -> Value {
    json!({
        "name": name,
        "version": "0.1.0",
        "contract": "0.1.0",
        "transport": "stdio",
        "command": [program],
        "schedule": {"every": 60},
        "source": {"addresses": []}
    })
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn items(from: u64, to: u64) -> Vec<String> {
    (from..=to).map(|n| format!("item-{n}")).collect()
}

impl Bed {
    /// A `/bin/sh` MCP server as connector `name` running `body`, with `$log` naming the file of
    /// the messages it reads.
    fn mcp(&self, name: &str, body: &str) {
        let mut manifest = manifest(name, "run.sh");
        manifest["transport"] = json!("mcp");
        self.manifest(name, &manifest);
        write_mode(
            &self.dir().join(name).join("run.sh"),
            format!(
                "#!/bin/sh\nlog='{}'\n{body}\n",
                self.mcp_log_path(name).display()
            )
            .as_bytes(),
            0o755,
        );
    }

    fn mcp_log_path(&self, name: &str) -> PathBuf {
        self.dir().join(name).join("in.log")
    }

    /// The messages the MCP server `name` read, in order.
    fn mcp_log(&self, name: &str) -> Vec<Value> {
        fs::read_to_string(self.mcp_log_path(name))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).expect("a JSON message"))
            .collect()
    }
}

/// Shell that reads one message of the runner and logs it.
const READ_LINE: &str = "read -r m; printf '%s\\n' \"$m\" >> \"$log\"";

/// Shell that writes `message` as one line.
fn say(message: &Value) -> String {
    let text = message.to_string();
    assert!(!text.contains('\''), "{text}");
    format!("printf '%s\\n' '{text}'")
}

/// Shell that reads one request and answers it with `message`.
fn answer(message: &Value) -> String {
    format!("{READ_LINE}\n{}", say(message))
}

fn initialized(version: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "result": {
        "protocolVersion": version,
        "capabilities": {"tools": {}},
        "serverInfo": {"name": "scripted", "version": "0.0.1"},
    }})
}

/// Shell of the handshake: `initialize` answered with protocol `2025-11-25`, then
/// `notifications/initialized` read.
fn handshake() -> String {
    format!("{}\n{READ_LINE}", answer(&initialized("2025-11-25")))
}

fn mcp_item(id: &str) -> Value {
    json!({"external_id": id, "kind": "text/plain", "text": "t", "bytes_b64": ""})
}

/// The answer to call `id` with a page of `items`; its `content` repeats them as text.
fn page(id: u64, items: &[&str], cursor: Option<&str>, more: bool) -> Value {
    let items: Vec<Value> = items.iter().map(|id| mcp_item(id)).collect();
    json!({"jsonrpc": "2.0", "id": id, "result": {
        "content": [{"type": "text", "text": Value::from(items.clone()).to_string()}],
        "structuredContent": {"items": items, "cursor": cursor, "more": more},
    }})
}

#[test]
fn the_holder_answers_version_with_the_build_identity_the_release_checks() {
    let holder = env!("CARGO_BIN_EXE_paseka-connectors-https");
    let out = Command::new(holder)
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .expect("run the holder");
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!(
            "paseka-connectors-https {}\n",
            paseka_contracts::BUILD_VERSION
        )
    );
    let out = Command::new(holder)
        .args(["--version", "extra"])
        .stdin(Stdio::null())
        .output()
        .expect("run the holder");
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
}

#[test]
fn items_arrive_under_the_manifest_name_and_a_second_run_continues_from_the_cursor() {
    let bed = Bed::new();
    bed.test_connector("test", None);
    bed.config("test", "");
    let archive = bed.archive("test");

    let out = bed.run("test");
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("paseka-connectors: test ok: stored 100, duplicate 0"),
        "{}",
        stderr(&out)
    );
    assert_eq!(archive.ids(), items(1, 100));
    let puts = archive.puts.lock().expect("puts");
    for (n, put) in (1u64..).zip(puts.iter()) {
        assert_eq!(put.body["source"], "test");
        let before = (n > 1).then(|| (n - 1).to_string());
        assert_eq!(put.cursor_then, before, "cursor when item {n} was put");
    }
    drop(puts);
    assert_eq!(bed.cursor("test").as_deref(), Some("100"));
    let record = bed.last();
    assert_eq!((record.outcome, record.stored), (RunOutcome::Ok, 100));
    assert!(record.cursor_moved);
    let unit = record.unit.expect("the run's unit");
    let at = unit
        .strip_prefix("paseka-connector-test-")
        .and_then(|rest| rest.strip_suffix(".service"))
        .expect("unit name");
    assert!(at.bytes().all(|b| b.is_ascii_digit()), "{unit}");
    let calls = bed.calls();
    let [call] = calls.as_slice() else {
        panic!("{calls:?}")
    };
    let (options, launcher) = call.split_once(" -- ").expect("launcher after --");
    assert!(
        options.starts_with(&format!(
            "systemd-run --user --wait --pipe --collect --unit=paseka-connector-test-{at} --slice=background.slice --property=NoNewPrivileges=yes "
        )),
        "{options}"
    );
    assert!(
        options.ends_with(" --property=TimeoutStopSec=10s --property=RuntimeMaxSec=300s"),
        "{options}"
    );
    assert_eq!(
        launcher,
        format!(
            "{RUNNER} exec test {} {} -- {}",
            bed.state().join("test").join("data").display(),
            bed.dir().join("test").display(),
            bed.dir()
                .join("test")
                .join("bin")
                .join("paseka-connector-test")
                .display()
        )
    );

    let out = bed.run("test");
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(archive.ids()[100..], items(101, 200)[..]);
    assert_eq!(bed.cursor("test").as_deref(), Some("200"));
}

#[test]
fn a_failed_put_ends_the_run_archive_at_the_last_answered_checkpoint() {
    let bed = Bed::new();
    bed.test_connector("test", None);
    bed.config("test", "");
    let archive = bed.archive("test");
    archive.answer("item-3", 500, "store_failed");

    let out = bed.run("test");
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).contains("test archive: stored 2")
            && stderr(&out).contains("500 store_failed"),
        "{}",
        stderr(&out)
    );
    assert_eq!(archive.ids(), items(1, 3));
    assert_eq!(bed.cursor("test").as_deref(), Some("2"));
    let record = bed.last();
    assert_eq!(record.outcome, RunOutcome::Archive);
    assert_eq!(
        bed.calls().last().map(String::as_str),
        Some(format!("systemctl --user stop {}", record.unit.expect("unit")).as_str())
    );

    archive.clear_answers();
    let out = bed.run("test");
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(archive.ids()[3..], items(3, 102)[..]);
}

#[test]
fn an_archive_that_does_not_answer_ends_the_run_archive_with_the_cursor_unchanged() {
    let bed = Bed::new();
    bed.test_connector("test", None);
    bed.config("test", "");
    bed.set_cursor("test", "7");

    let out = bed.run("test");
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).contains("test archive: stored 0")
            && stderr(&out).contains("put \"item-8\": connect:"),
        "{}",
        stderr(&out)
    );
    assert_eq!(bed.cursor("test").as_deref(), Some("7"));
    let record = bed.last();
    assert_eq!(record.outcome, RunOutcome::Archive);
    assert!(!record.cursor_moved);
}

#[test]
fn a_put_the_starting_archive_answers_late_is_sent_again_and_the_run_ends_ok() {
    // An install restarts the archive while the runner's first runs go (issue #1034): the new
    // archive's socket is bound, but it accepts only after its start's pull of the dialogue,
    // later than one put's 10 s bound.
    let bed = Bed::new();
    let line = |text: &str| format!("printf '%s\\n' '{text}'");
    let item = |id: &str| {
        line(&format!(
            r#"{{"type":"item","external_id":"{id}","kind":"text/plain","text":"t","bytes_b64":""}}"#
        ))
    };
    let script = [
        item("mail-1"),
        line(r#"{"type":"checkpoint","cursor":"c1"}"#),
        item("mail-2"),
        line(r#"{"type":"checkpoint","cursor":"c2"}"#),
        line(r#"{"type":"done"}"#),
    ]
    .join("\n");
    bed.script("mail", &script);
    bed.config("mail", "");
    let archive = FakeArchive::start_after(
        &bed.socket(),
        bed.state_file("mail"),
        Duration::from_secs(11),
    );

    let out = bed.run("mail");
    assert!(out.status.success(), "{}", stderr(&out));
    let record = bed.last();
    assert_eq!(record.outcome, RunOutcome::Ok);
    assert_eq!(record.stored + record.duplicate, 2);
    assert!(record.cursor_moved);
    assert_eq!(bed.cursor("mail").as_deref(), Some("c2"));
    // The put the runner stopped waiting for may reach the archive too: a put is idempotent.
    let ids = archive.ids();
    assert!(
        ids.ends_with(&["mail-1".to_owned(), "mail-2".to_owned()])
            && ids.iter().filter(|id| *id == "mail-1").count() <= 2,
        "{ids:?}"
    );
}

#[test]
fn too_large_items_and_conflicts_are_logged_and_the_run_goes_on() {
    let bed = Bed::new();
    // Seventeen lines over the 1 MiB + 4 KiB line cap, one line under it whose `put` body is
    // over 1 MiB, a conflict and two small items.
    let item = |id: &str| {
        format!(
            "printf '%s\\n' '{{\"type\":\"item\",\"external_id\":\"{id}\",\"kind\":\"text/plain\",\"text\":\"t\",\"bytes_b64\":\"\"}}'"
        )
    };
    let script = format!(
        "{small1}
i=1
while [ $i -le 17 ]; do
  printf '{{\"type\":\"item\",\"external_id\":\"big-%s\",\"kind\":\"text/plain\",\"text\":\"' $i
  head -c 1060000 /dev/zero | tr '\\0' a
  printf '\",\"bytes_b64\":\"\"}}\\n'
  i=$((i + 1))
done
printf '{{\"type\":\"item\",\"external_id\":\"body-1\",\"kind\":\"text/plain\",\"text\":\"'
head -c 1048600 /dev/zero | tr '\\0' a
printf '\",\"bytes_b64\":\"\"}}\\n'
{conflict}
{small2}
printf '%s\\n' '{{\"type\":\"checkpoint\",\"cursor\":\"c1\"}}' '{{\"type\":\"done\"}}'",
        small1 = item("small-1"),
        conflict = item("conflict-1"),
        small2 = item("small-2"),
    );
    bed.script("big", &script);
    bed.config("big", "");
    let archive = bed.archive("big");
    archive.answer("conflict-1", 409, "conflict");

    let out = bed.run("big");
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(archive.ids(), ["small-1", "conflict-1", "small-2"]);
    let record = bed.last();
    let mut too_large: Vec<String> = (1..=17).map(|n| format!("big-{n}")).collect();
    too_large.push("body-1".to_owned());
    assert_eq!(record.outcome, RunOutcome::Ok);
    assert_eq!(
        (record.stored, record.conflict, record.too_large),
        (2, 1, 18)
    );
    assert_eq!(record.too_large_ids, too_large);
    assert_eq!(record.conflict_ids, ["conflict-1"]);
    assert_eq!(bed.cursor("big").as_deref(), Some("c1"));
}

/// The `item` line of the event `id` with `text`, `bytes` in base64 and the time `at`.
fn event(id: &str, text: &str, bytes: &str, at: Option<f64>) -> Value {
    let mut item = json!({
        "type": "item",
        "external_id": id,
        "kind": "application/json",
        "text": text,
        "bytes_b64": bytes,
    });
    if let Some(at) = at {
        item["at"] = json!(at);
    }
    item
}

/// What `record` counted: stored, duplicate and conflict.
fn counts(record: &RunRecord) -> [u64; 3] {
    [record.stored, record.duplicate, record.conflict]
}

#[test]
fn each_later_version_of_an_event_is_stored_once_beside_the_first() {
    let bed = Bed::new();
    bed.config("plans", "");
    let archive = bed.archive("plans");
    let first = event("ev1", "Dinner\n2026-12-24", "djE=", Some(1_796_115_600.0));
    let moved = event("ev1", "Dinner\n2026-12-26", "djI=", Some(1_796_119_200.125));
    let cancelled = event(
        "ev1",
        "Cancelled: Dinner\n2026-12-26",
        "djM=",
        Some(1_796_122_800.0),
    );
    assert_eq!(
        counts(&bed.deliver("plans", std::slice::from_ref(&first))),
        [1, 0, 0]
    );
    let changed = bed.deliver("plans", &[moved.clone(), cancelled.clone()]);
    assert_eq!(counts(&changed), [2, 0, 0]);
    assert_eq!(changed.conflict_ids, Vec::<String>::new());
    assert_eq!(
        archive.ids(),
        ["ev1", "ev1", "ev1#1796119200.125", "ev1", "ev1#1796122800"]
    );
    let puts = archive.puts.lock().expect("puts");
    for (put, version) in [(&puts[2], &moved), (&puts[4], &cancelled)] {
        for field in ["kind", "text", "bytes_b64", "at"] {
            assert_eq!(put.body[field], version[field], "{field}");
        }
    }
    drop(puts);

    let replay = bed.deliver("plans", &[cancelled, first, moved]);
    assert_eq!(counts(&replay), [0, 3, 0]);
}

#[test]
fn versions_that_arrive_latest_first_are_each_stored_once() {
    let bed = Bed::new();
    bed.config("plans", "");
    let _archive = bed.archive("plans");
    let versions = [
        event("ev1", "Dinner\n2026-12-27", "djM=", Some(300.0)),
        event("ev1", "Dinner\n2026-12-26", "djI=", Some(200.0)),
        event("ev1", "Dinner\n2026-12-24", "djE=", Some(100.0)),
    ];
    assert_eq!(counts(&bed.deliver("plans", &versions)), [3, 0, 0]);
    assert_eq!(counts(&bed.deliver("plans", &versions)), [0, 3, 0]);
}

#[test]
fn a_full_listing_over_bare_ids_stores_only_what_changed_and_only_once() {
    let bed = Bed::new();
    bed.config("plans", "");
    let archive = bed.archive("plans");
    let kept = event("ev1", "Dinner\n2026-12-24", "djE=", Some(100.0));
    let old = event("ev2", "Skating\n2026-12-25", "djE=", Some(100.0));
    bed.deliver("plans", &[kept.clone(), old]);

    let latest = event("ev2", "Skating\n2026-12-28", "djI=", Some(200.0));
    let listing = [kept, latest];
    assert_eq!(counts(&bed.deliver("plans", &listing)), [1, 1, 0]);
    assert_eq!(counts(&bed.deliver("plans", &listing)), [0, 2, 0]);
    assert_eq!(archive.ids()[2..5], ["ev1", "ev2", "ev2#200"]);
}

#[test]
fn a_change_without_a_version_id_of_its_own_is_a_conflict_and_the_run_goes_on() {
    let bed = Bed::new();
    bed.config("plans", "");
    let archive = bed.archive("plans");
    // `#1796115600` takes 11 of the 512 bytes of an id.
    let (fits, over) = ("a".repeat(501), "b".repeat(502));
    let at = Some(1_796_115_600.0);
    let ids = ["untimed", "twice", &fits, &over];
    bed.deliver("plans", &ids.map(|id| event(id, "Dinner", "djE=", at)));

    let record = bed.deliver(
        "plans",
        &[
            event("untimed", "Dinner", "djI=", None),
            event("twice", "Dinner", "djI=", at),
            event("twice", "Dinner", "djM=", at),
            event(&over, "Dinner", "djI=", at),
            event(&fits, "Dinner", "djI=", at),
            event("next", "Dinner", "djE=", at),
        ],
    );
    assert_eq!(counts(&record), [3, 0, 3]);
    assert_eq!(record.conflict_ids, ["untimed", "twice", over.as_str()]);
    assert_eq!(
        archive.ids()[ids.len()..],
        [
            "untimed",
            "twice",
            "twice#1796115600",
            "twice",
            "twice#1796115600",
            over.as_str(),
            fits.as_str(),
            format!("{fits}#1796115600").as_str(),
            "next",
        ]
    );
    assert_eq!(bed.cursor("plans").as_deref(), Some("c1"));
}

#[test]
fn discovery_schedules_only_enabled_names_with_valid_manifests() {
    let bed = Bed::new();
    bed.test_connector("test", None);
    bed.test_connector("other", None);
    let mut bad_port = manifest("badport", "run.sh");
    bad_port["source"]["addresses"] = json!(["source.example.org:65536"]);
    bed.manifest("badport", &bad_port);
    let mut unknown_field = manifest("badjson", "run.sh");
    unknown_field["network"] = json!("direct");
    bed.manifest("badjson", &unknown_field);
    bed.manifest("renamed", &manifest("test", "run.sh"));
    bed.manifest(".git", &manifest("git", "run.sh"));
    bed.config("test, badport,badjson,renamed,missing,Bad,.git", "");

    let out = bed.runner(&["list"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "test stdio every 60s\n"
    );
    let lines = stderr(&out);
    for expected in [
        "paseka-connectors: badport: source.addresses: port 65536 of \"source.example.org:65536\" is outside 1..65535",
        "paseka-connectors: badjson: connector.json is not a C11 Manifest: wrong field or value",
        "paseka-connectors: renamed: manifest name \"test\" is not its directory name",
        "paseka-connectors: missing: no connector.json in",
        "paseka-connectors: Bad: not a connector name",
        "paseka-connectors: .git: not a connector name",
    ] {
        assert!(lines.contains(expected), "{expected:?} in {lines}");
    }
    assert_eq!(lines.lines().count(), 6, "{lines}");

    let out = bed.run("badport");
    assert_eq!(out.status.code(), Some(2));
    assert!(
        stderr(&out).contains("is outside 1..65535"),
        "{}",
        stderr(&out)
    );
    let out = bed.run("other");
    assert_eq!(out.status.code(), Some(2));
    assert!(
        stderr(&out).contains("other: not in connectors.enabled"),
        "{}",
        stderr(&out)
    );
    assert_eq!(bed.records(), Vec::<RunRecord>::new());
}

#[test]
fn a_relative_key_file_or_data_dir_is_refused_before_the_connector_starts() {
    let bed = Bed::new();
    bed.test_connector("keyed", Some("notes"));
    bed.config(
        "keyed",
        "[connectors.keyed]\nkey_file = \"keys/notes.env\"\n",
    );
    let archive = bed.archive("keyed");

    let out = bed.run("keyed");
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).contains("keyed refused key_file_not_absolute")
            && stderr(&out).contains("connectors.keyed.key_file keys/notes.env is not absolute"),
        "{}",
        stderr(&out)
    );
    let record = bed.last();
    assert_eq!(record.outcome, RunOutcome::Refused);
    assert_eq!(record.code.as_deref(), Some("key_file_not_absolute"));

    let text = fs::read_to_string(bed.scratch.0.join("paseka.toml")).expect("config");
    let relative = text.replace(
        &format!("state = \"{}\"", bed.state().display()),
        "state = \"state\"",
    );
    fs::write(bed.scratch.0.join("paseka.toml"), relative).expect("config");
    let out = bed.run("keyed");
    assert!(
        stderr(&out).contains("keyed refused data_dir_not_absolute")
            && stderr(&out).contains("data_dir state/keyed/data is not absolute"),
        "{}",
        stderr(&out)
    );
    assert_eq!(bed.last().code.as_deref(), Some("data_dir_not_absolute"));
    assert!(!bed.scratch.0.join("state").exists());
    assert_eq!(archive.ids(), Vec::<String>::new());
}

#[test]
fn over_long_ids_and_cursors_and_broken_lines_end_or_refuse_the_run() {
    let bed = Bed::new();
    let long_id = "é".repeat(257);
    bed.script(
        "longid",
        &format!(
            "printf '%s\\n' '{{\"type\":\"item\",\"external_id\":\"{long_id}\",\"kind\":\"text/plain\",\"text\":\"t\",\"bytes_b64\":\"\"}}'"
        ),
    );
    let long_cursor = "x".repeat(4097);
    bed.script(
        "longcursor",
        &format!("printf '%s\\n' '{{\"type\":\"checkpoint\",\"cursor\":\"{long_cursor}\"}}'"),
    );
    bed.script("notjson", "printf 'hello\\n'");
    bed.script(
        "failing",
        "printf '%s\\n' '{\"type\":\"error\",\"code\":\"auth_failed\",\"message\":\"refused\"}'",
    );
    bed.script("crashing", "echo boom >&2; exit 3");
    bed.script(
        "launcher",
        "echo 'paseka-connectors: exec refused seccomp: NoNewPrivs 0, Seccomp 0' >&2; exit 125",
    );
    bed.script(
        "execfailed",
        "echo 'paseka-connectors: exec landlock abi 8' >&2; echo 'paseka-connectors: exec refused exec_failed: /srv/c/bin/run: No such file or directory (os error 2)' >&2; exit 125",
    );
    bed.script(
        "forged",
        "echo 'paseka-connectors: exec landlock abi 8' >&2; echo 'paseka-connectors: exec refused seccomp: x' >&2; exit 125",
    );
    bed.script(
        "fakeresult",
        "echo 'Finished with result: timeout' >&2; exit 3",
    );
    bed.test_connector("stored", None);
    bed.set_cursor("stored", &long_cursor);
    bed.config(
        "longid,longcursor,notjson,failing,crashing,launcher,execfailed,forged,fakeresult,stored",
        "",
    );
    let archive = bed.archive("stored");

    for (name, outcome, code, line) in [
        (
            "longid",
            RunOutcome::Protocol,
            None,
            "line 1: external_id has 514 bytes, over 512",
        ),
        (
            "longcursor",
            RunOutcome::Protocol,
            None,
            "line 1: cursor has 4097 bytes, over 4096",
        ),
        (
            "notjson",
            RunOutcome::Protocol,
            None,
            "line 1: not a C11 Line: JSON syntax error",
        ),
        ("failing", RunOutcome::Error, Some("auth_failed"), "refused"),
        ("crashing", RunOutcome::Exit, None, "exit status: 3"),
        (
            "launcher",
            RunOutcome::Refused,
            Some("seccomp"),
            "launcher refused seccomp: stored 0",
        ),
        (
            "execfailed",
            RunOutcome::Refused,
            Some("exec_failed"),
            "execfailed refused exec_failed: stored 0",
        ),
        ("forged", RunOutcome::Exit, None, "exit status: 125"),
        ("fakeresult", RunOutcome::Exit, None, "exit status: 3"),
        (
            "stored",
            RunOutcome::Refused,
            Some("cursor_too_long"),
            "stored cursor has 4097 bytes, over 4096",
        ),
    ] {
        let out = bed.run(name);
        assert_eq!(out.status.code(), Some(1), "{name}");
        assert!(stderr(&out).contains(line), "{name}: {}", stderr(&out));
        let record = bed.last();
        assert_eq!(record.connector, name);
        assert_eq!(record.outcome, outcome, "{name}");
        assert_eq!(record.code.as_deref(), code, "{name}");
    }
    assert_eq!(bed.last().stderr, "");
    let crashed = bed
        .records()
        .into_iter()
        .find(|r| r.connector == "crashing");
    assert_eq!(crashed.expect("crashing record").stderr, "boom\n");
    assert_eq!(archive.ids(), Vec::<String>::new());
}

#[test]
fn reset_clears_the_cursor_and_the_next_run_starts_over() {
    let bed = Bed::new();
    bed.test_connector("test", None);
    bed.config("test", "");
    let archive = bed.archive("test");
    assert!(bed.run("test").status.success());
    assert_eq!(bed.cursor("test").as_deref(), Some("100"));

    let out = bed.runner(&["reset", "test"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stderr(&out), "paseka-connectors: test: cursor cleared\n");
    assert_eq!(bed.cursor("test"), None);
    assert!(bed.state_file("test").is_file());

    assert!(bed.run("test").status.success());
    assert_eq!(archive.ids()[100..], items(1, 100)[..]);
    let record = bed.last();
    assert_eq!((record.stored, record.duplicate), (0, 100));

    let out = bed.runner(&["reset", "../test"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).contains("is not a connector name"),
        "{}",
        stderr(&out)
    );
}

#[test]
fn the_run_record_lists_its_fields_and_grants_without_key_value_or_content() {
    let bed = Bed::new();
    let key_value = "KEYVALUE-5f1c9e";
    let key_file = bed.scratch.0.join("notes.env");
    write_mode(
        &key_file,
        format!("NOTES_TOKEN={key_value}\n").as_bytes(),
        0o600,
    );
    bed.test_connector("test", Some("notes"));
    bed.config(
        "test",
        &format!(
            "[connectors.test]\nkey_file = \"{}\"\nallow = \"files.example.org:443, 10.0.0.2:8080\"\n",
            key_file.display()
        ),
    );
    let archive = bed.archive("test");

    let out = bed.run("test");
    assert!(out.status.success(), "{}", stderr(&out));
    let puts = archive.puts.lock().expect("puts");
    assert!(
        puts[0].body["text"]
            .as_str()
            .expect("text")
            .contains("key sha256:")
    );
    drop(puts);
    let log = fs::read_to_string(bed.log()).expect("log");
    let mode = fs::metadata(bed.log()).expect("log").permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert_eq!(log.lines().count(), 1);
    let line: Value = serde_json::from_str(log.trim_end()).expect("record");
    let mut keys: Vec<&str> = line
        .as_object()
        .expect("object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "at",
            "conflict",
            "conflict_ids",
            "connector",
            "cursor_moved",
            "duplicate",
            "duration_ms",
            "grants",
            "outcome",
            "stderr",
            "stored",
            "too_large",
            "too_large_ids",
            "unit"
        ]
    );
    assert_eq!(
        line["grants"],
        json!({"allow": ["files.example.org:443", "10.0.0.2:8080"]})
    );
    for text in [log.as_str(), &stderr(&out)] {
        assert!(!text.contains(key_value));
        assert!(!text.contains("synthetic item"));
        assert!(!text.contains("key sha256"));
    }
}

#[test]
fn stash_secrets_reach_a_run_as_its_own_0600_key_file_gone_after_every_outcome() {
    let bed = Bed::new();
    let stash = bed.scratch.0.join("stash");
    put_stash_key(&stash);
    let runs = [
        (
            "mail-ok",
            r#"printf '%s\n' '{"type":"done"}'"#,
            None,
            RunOutcome::Ok,
        ),
        (
            "mail-error",
            r#"printf '%s\n' '{"type":"error","code":"source_unavailable","message":"synthetic"}'"#,
            None,
            RunOutcome::Error,
        ),
        (
            "mail-timeout",
            "exec sleep 30",
            Some(1),
            RunOutcome::Timeout,
        ),
    ];
    let names: Vec<&str> = runs.iter().map(|run| run.0).collect();
    bed.config(&names.join(","), &stash_key_records(&stash, &names));
    let store = paseka_stash::Store::new(&stash);
    let values: Vec<(String, String)> = STASH_KEY
        .iter()
        .map(|name| {
            let value = store.get(name).expect("stash").expect("secret");
            ((*name).to_owned(), value)
        })
        .collect();
    assert!(values[1].1.starts_with('{') && values[2].1.contains('\n'));

    for (name, ending, timeout, outcome) in runs {
        let seen = bed.scratch.0.join(format!("seen-{name}"));
        fs::create_dir(&seen).expect("seen dir");
        bed.keyed_script(
            name,
            "notes",
            timeout,
            &format!("{}\n{ending}", copy_key(&seen)),
        );

        let out = bed.run(name);
        assert_eq!(bed.last().outcome, outcome, "{}", stderr(&out));
        let read = |file: &str| fs::read_to_string(seen.join(file)).expect(file);
        assert_eq!(read("mode"), "600\n", "{name}");
        assert_eq!(key_entries(&read("key")), values, "{name}");
        let path = PathBuf::from(read("path"));
        assert_eq!(path.parent(), Some(bed.run_dir().as_path()), "{name}");
        let calls = bed.calls();
        let call = calls
            .iter()
            .rfind(|c| c.starts_with("systemd-run "))
            .expect("call");
        assert!(
            call.contains(&format!(" exec {name} "))
                && call.contains(&format!(" --key {} -- ", path.display())),
            "{call}"
        );
        assert!(!path.exists(), "{name}: {}", path.display());
        assert_eq!(bed.left_in_run_dir(), Vec::<String>::new(), "{name}");
        bed.no_secret_value(&stderr(&out));
    }

    fs::write(bed.fakes().join("fail-start"), "").expect("marker");
    let out = bed.run("mail-ok");
    assert_eq!(bed.last().code.as_deref(), Some("unit_start_failed"));
    assert_eq!(bed.left_in_run_dir(), Vec::<String>::new());
    bed.no_secret_value(&stderr(&out));
}

#[test]
fn a_grant_of_the_registry_reaches_only_the_broker_and_a_key_file_for_it_is_refused() {
    let bed = Bed::new();
    let stash = bed.scratch.0.join("stash");
    put_stash_key(&stash);
    let seen = bed.scratch.0.join("seen");
    fs::create_dir(&seen).expect("seen dir");
    let keep = format!(
        "read -r request\nprintf '%s' \"$request\" > '{}'\nprintf '%s\\n' '{{\"type\":\"done\"}}'",
        seen.join("request").display()
    );
    bed.keyed_script("mail", "google", None, &keep);
    bed.config("mail", &stash_key_records(&stash, &["mail"]));

    let out = bed.run("mail");
    assert_eq!(bed.last().outcome, RunOutcome::Ok, "{}", stderr(&out));
    let request: Value =
        serde_json::from_str(&fs::read_to_string(seen.join("request")).expect("request"))
            .expect("request JSON");
    assert_eq!(request["key_file"], Value::Null);
    let calls = bed.calls();
    let call = calls
        .iter()
        .rfind(|c| c.starts_with("systemd-run "))
        .expect("call");
    assert!(!call.contains(" --key "), "{call}");
    assert_eq!(bed.left_in_run_dir(), Vec::<String>::new());
    bed.no_secret_value(&stderr(&out));

    let owner_file = bed.scratch.0.join("google.env");
    fs::write(&owner_file, "GOOGLE_OAUTH_TOKEN=synthetic\n").expect("owner key file");
    bed.config(
        "mail",
        &format!(
            "[connectors.mail]\nkey_file = \"{}\"\n",
            owner_file.display()
        ),
    );
    let before = bed.calls().len();
    let out = bed.run("mail");
    let record = bed.last();
    assert_eq!(
        (record.outcome, record.code.as_deref()),
        (RunOutcome::Refused, Some("owner_record"))
    );
    assert!(
        stderr(&out).contains("key google is a grant, which only the broker holds"),
        "{}",
        stderr(&out)
    );
    assert_eq!(bed.calls().len(), before);
}

#[test]
fn a_secret_the_stash_lacks_or_cannot_open_is_refused_by_name_before_any_unit_or_file() {
    let bed = Bed::new();
    let stash = bed.scratch.0.join("stash");
    put_google(&stash, None);
    bed.keyed_script("mail", "google", None, r#"printf '%s\n' '{"type":"done"}'"#);
    bed.config("mail", &stash_key_records(&stash, &["mail"]));

    let out = bed.run("mail");
    assert_eq!(out.status.code(), Some(1));
    let record = bed.last();
    assert_eq!(
        (record.outcome, record.code.as_deref(), record.unit),
        (RunOutcome::Refused, Some("key_unreadable"), None)
    );
    assert!(
        stderr(&out).contains("mail refused key_unreadable: stored 0")
            && stderr(&out)
                .contains("connectors.mail.secrets: the stash holds no secret GOOGLE_OAUTH_TOKEN"),
        "{}",
        stderr(&out)
    );
    assert_eq!(bed.calls(), Vec::<String>::new());
    assert_eq!(bed.left_in_run_dir(), Vec::<String>::new());
    bed.no_secret_value(&stderr(&out));

    put_stash_key(&stash);
    fs::write(stash.join("key"), [7u8; 32]).expect("another stash key");
    let out = bed.run("mail");
    assert_eq!(bed.last().code.as_deref(), Some("key_unreadable"));
    assert!(
        stderr(&out).contains("connectors.mail.secrets: secret GOOGLE_OAUTH_CLIENT: ")
            && stderr(&out).contains("the value of GOOGLE_OAUTH_CLIENT does not open"),
        "{}",
        stderr(&out)
    );
    assert_eq!(bed.calls(), Vec::<String>::new());
    assert_eq!(bed.left_in_run_dir(), Vec::<String>::new());
    bed.no_secret_value(&stderr(&out));
}

#[test]
fn a_run_past_its_timeout_ends_timeout_and_keeps_its_stored_cursor() {
    let bed = Bed::new();
    let mut sleeper = manifest("sleeper", "run.sh");
    sleeper["timeout"] = json!(1);
    bed.manifest("sleeper", &sleeper);
    write_mode(
        &bed.dir().join("sleeper").join("run.sh"),
        b"#!/bin/sh\nprintf '%s\\n' '{\"type\":\"item\",\"external_id\":\"s-1\",\"kind\":\"text/plain\",\"text\":\"t\",\"bytes_b64\":\"\"}' '{\"type\":\"checkpoint\",\"cursor\":\"c1\"}'\nexec sleep 30\n",
        0o755,
    );
    bed.config("sleeper", "");
    let archive = bed.archive("sleeper");

    let out = bed.run("sleeper");
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).contains("sleeper timeout: stored 1")
            && stderr(&out).contains("ran past its timeout of 1 s"),
        "{}",
        stderr(&out)
    );
    let record = bed.last();
    assert_eq!(record.outcome, RunOutcome::Timeout);
    assert!(record.cursor_moved);
    assert!(record.duration_ms < 10_000, "{}", record.duration_ms);
    assert_eq!(bed.cursor("sleeper").as_deref(), Some("c1"));
    assert_eq!(archive.ids(), ["s-1"]);
    assert!(bed.calls()[0].contains(" --property=RuntimeMaxSec=1s "));
}

#[test]
fn exec_outside_a_run_unit_is_refused_before_it_executes_anything() {
    let bed = Bed::new();
    let marker = bed.scratch.0.join("marker");
    let data = bed.scratch.0.join("data");
    let marker_text = marker.to_str().expect("UTF-8 path");
    let data_text = data.to_str().expect("UTF-8 path");
    let out = Command::new(RUNNER)
        .args([
            "exec",
            "test",
            data_text,
            "/usr",
            "--",
            "/usr/bin/touch",
            marker_text,
        ])
        .output()
        .expect("run the launcher");
    assert_eq!(out.status.code(), Some(125), "{}", stderr(&out));
    let line = stderr(&out);
    // A test host that itself runs under NoNewPrivs and a filter is still no run unit.
    assert!(
        line.starts_with("paseka-connectors: exec refused seccomp: NoNewPrivs ")
            || line.starts_with("paseka-connectors: exec refused unit: cgroup "),
        "{line}"
    );
    assert_eq!(line.lines().count(), 1, "{line}");
    assert!(!marker.exists());
    assert!(!data.exists());

    for args in [
        &["exec", "Bad", data_text, "--", "/usr/bin/touch"][..],
        &["exec", "test", data_text, "/usr/bin/touch", marker_text],
        &["exec", "test", data_text, "--"],
    ] {
        let out = Command::new(RUNNER).args(args).output().expect("run");
        assert_eq!(out.status.code(), Some(2), "{args:?}");
    }
    assert!(!marker.exists());
}

#[test]
fn a_unit_that_fails_to_start_is_refused_with_the_line_of_systemd_run() {
    let bed = Bed::new();
    bed.test_connector("test", None);
    bed.config("test", "");
    let archive = bed.archive("test");
    fs::write(bed.fakes().join("fail-start"), "").expect("marker");

    let out = bed.run("test");
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).contains(
            "test refused unit_start_failed: stored 0, duplicate 0, conflict 0, too_large 0, cursor unchanged, "
        ) && stderr(&out).contains("; systemd-run: Failed to start transient service unit: Unit paseka-connector-test-"),
        "{}",
        stderr(&out)
    );
    let record = bed.last();
    assert_eq!(record.outcome, RunOutcome::Refused);
    assert_eq!(record.code.as_deref(), Some("unit_start_failed"));
    assert_eq!(record.unit, None);
    assert_eq!(archive.ids(), Vec::<String>::new());
}

#[test]
fn the_launcher_gets_the_owner_paths_and_the_record_names_the_landlock_used() {
    let bed = Bed::new();
    let key_file = bed.scratch.0.join("notes.env");
    write_mode(&key_file, b"NOTES_TOKEN=x\n", 0o600);
    bed.test_connector("keyed", Some("notes"));
    bed.script(
        "landlocked",
        "echo 'paseka-connectors: exec landlock abi 8' >&2; echo said >&2; printf '%s\\n' '{\"type\":\"done\"}'",
    );
    bed.script("unconfined", "printf '%s\\n' '{\"type\":\"done\"}'");
    bed.script("relative", "printf '%s\\n' '{\"type\":\"done\"}'");
    bed.config(
        "keyed,landlocked,unconfined,relative",
        &format!(
            "[connectors.keyed]\nkey_file = \"{}\"\nread = \"/srv/shared, /srv/export\"\nwrite = \"/srv/outbox\"\n\n\
             [connectors.unconfined]\nlandlock = \"off\"\n\n\
             [connectors.relative]\nwrite = \"/srv/outbox, outbox\"\n",
            key_file.display()
        ),
    );
    let _archive = bed.archive("keyed");

    let out = bed.run("keyed");
    assert!(out.status.success(), "{}", stderr(&out));
    let launcher = |name: &str| {
        bed.calls()
            .iter()
            .filter(|call| call.starts_with("systemd-run "))
            .find_map(|call| {
                let (_, launcher) = call.split_once(" -- ")?;
                launcher
                    .contains(&format!(" exec {name} "))
                    .then(|| launcher.to_owned())
            })
            .expect("a systemd-run call")
    };
    let dir = bed.dir().join("keyed");
    assert_eq!(
        launcher("keyed"),
        format!(
            "{RUNNER} exec keyed {} {} --key {} --read /srv/shared --read /srv/export --write /srv/outbox -- {}",
            bed.state().join("keyed").join("data").display(),
            dir.display(),
            key_file.display(),
            dir.join("bin").join("paseka-connector-test").display()
        )
    );
    assert_eq!(
        bed.last().grants.read.as_deref(),
        Some(&["/srv/shared".to_owned(), "/srv/export".to_owned()][..])
    );

    let out = bed.run("landlocked");
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        stderr(&out).contains(" ms, landlock abi 8\n"),
        "{}",
        stderr(&out)
    );
    let record = bed.last();
    assert_eq!(record.landlock_abi, Some(8));
    assert_eq!(record.stderr, "said\n");

    let out = bed.run("unconfined");
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        stderr(&out).contains(" ms, landlock off\n"),
        "{}",
        stderr(&out)
    );
    assert!(launcher("unconfined").contains(" --landlock-off -- "));
    let log = fs::read_to_string(bed.log()).expect("log");
    let line: Value = serde_json::from_str(log.lines().last().expect("line")).expect("record");
    assert_eq!(line["grants"], json!({"landlock": "off"}));
    assert_eq!(line.get("landlock_abi"), None);

    let out = bed.run("relative");
    assert!(
        stderr(&out).contains("relative refused owner_record")
            && stderr(&out).contains("connectors.relative.write: outbox is not absolute"),
        "{}",
        stderr(&out)
    );
    assert_eq!(bed.last().unit, None);
}

#[test]
fn the_broker_listens_before_the_unit_starts_and_leaves_no_socket_after_ok_exit_or_refused() {
    let bed = Bed::new();
    bed.test_connector("test", None);
    bed.script("failing", "exit 3");
    bed.config("test,failing", "");
    let _archive = bed.archive("test");

    for (name, outcome) in [("test", RunOutcome::Ok), ("failing", RunOutcome::Exit)] {
        bed.run(name);
        let record = bed.last();
        assert_eq!(record.outcome, outcome, "{name}: {}", record.stderr);
        let unit = record.unit.expect("unit");
        let socket = bed.run_dir().join(format!(
            "{}.sock",
            unit.strip_suffix(".service").expect("unit")
        ));
        let calls = bed.calls();
        let call = calls
            .iter()
            .rfind(|c| c.starts_with("systemd-run "))
            .expect("call");
        assert!(
            call.contains(&format!(
                " --property=RestrictAddressFamilies= --property=OpenFile={}:broker ",
                socket.display()
            )),
            "{call}"
        );
        assert!(
            bed.brokers().contains(&socket.display().to_string()),
            "{name}: {:?}",
            bed.brokers()
        );
        assert_eq!(bed.left_in_run_dir(), Vec::<String>::new(), "{name}");
    }

    fs::write(bed.fakes().join("fail-start"), "").expect("marker");
    bed.run("test");
    assert_eq!(bed.last().code.as_deref(), Some("unit_start_failed"));
    assert_eq!(bed.left_in_run_dir(), Vec::<String>::new());
    let mode = fs::metadata(bed.run_dir())
        .expect("run_dir")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700);
}

#[test]
fn network_direct_opens_inet_and_the_record_names_the_connect_ports_landlock_limits() {
    let bed = Bed::new();
    let addresses = json!(["notes.example.test:443", "notes.example.test:8080"]);
    for (name, landlock) in [
        ("direct", "abi 4 connect 443,8080,9000"),
        ("older", "abi 3"),
    ] {
        let mut direct = manifest(name, "run.sh");
        direct["source"]["addresses"] = addresses.clone();
        bed.manifest(name, &direct);
        write_mode(
            &bed.dir().join(name).join("run.sh"),
            format!(
                "#!/bin/sh\necho 'paseka-connectors: exec landlock {landlock}' >&2\nprintf '%s\\n' '{{\"type\":\"done\"}}'\n"
            )
            .as_bytes(),
            0o755,
        );
    }
    bed.config(
        "direct,older",
        "[connectors.direct]\nnetwork = \"direct\"\nallow = \"127.0.0.1:8080, 127.0.0.1:9000\"\n\n\
         [connectors.older]\nnetwork = \"direct\"\n",
    );

    let out = bed.run("direct");
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        stderr(&out).contains(", landlock abi 4, direct connect ports [443,8080,9000]\n"),
        "{}",
        stderr(&out)
    );
    let record = bed.last();
    assert_eq!(record.connect_ports, Some(vec![443, 8080, 9000]));
    assert_eq!(record.landlock_abi, Some(4));
    let calls = bed.calls();
    let call = calls.last().expect("call");
    assert!(
        call.contains(" --property=RestrictAddressFamilies=AF_INET AF_INET6 --property=OpenFile="),
        "{call}"
    );
    assert!(
        call.contains(" --direct --port 443 --port 8080 --port 9000 -- "),
        "{call}"
    );

    let out = bed.run("older");
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        stderr(&out).contains(", landlock abi 3, direct connect ports not limited\n"),
        "{}",
        stderr(&out)
    );
    let log = fs::read_to_string(bed.log()).expect("log");
    let line: Value = serde_json::from_str(log.lines().last().expect("line")).expect("record");
    assert_eq!(line.get("connect_ports"), None);
    assert_eq!(line["grants"], json!({"network": "direct"}));
    assert!(
        bed.calls()
            .last()
            .expect("call")
            .contains(" --direct --port 443 --port 8080 -- ")
    );
}

#[test]
fn a_second_run_of_a_connector_while_one_runs_is_busy_and_starts_no_unit() {
    let bed = Bed::new();
    let fifo = bed.blocking("slow");
    bed.config("slow", "");
    let first = bed
        .command(&["run", "slow"])
        .stderr(Stdio::piped())
        .spawn()
        .expect("first run");
    let mut release = File::options()
        .write(true)
        .open(&fifo)
        .expect("the first run's connector reads the FIFO");

    let out = bed.run("slow");
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).contains("slow busy: stored 0, duplicate 0, conflict 0, too_large 0, cursor unchanged, 0 ms; its last run still runs"),
        "{}",
        stderr(&out)
    );
    let busy = bed.last();
    assert_eq!((busy.outcome, busy.unit), (RunOutcome::Busy, None));
    assert_eq!(
        bed.calls()
            .iter()
            .filter(|c| c.starts_with("systemd-run "))
            .count(),
        1
    );

    writeln!(release, "go").expect("release");
    drop(release);
    let first = first.wait_with_output().expect("first run");
    assert!(first.status.success(), "{}", stderr(&first));
    assert_eq!(bed.last().outcome, RunOutcome::Ok);

    let again = bed
        .command(&["run", "slow"])
        .stderr(Stdio::piped())
        .spawn()
        .expect("third run");
    let mut release = File::options().write(true).open(&fifo).expect("FIFO");
    writeln!(release, "go").expect("release");
    drop(release);
    let again = again.wait_with_output().expect("third run");
    assert!(again.status.success(), "{}", stderr(&again));
    assert_eq!(bed.last().outcome, RunOutcome::Ok);
}

#[test]
fn rate_limited_sets_not_before_in_the_state_and_other_errors_keep_the_schedule() {
    let bed = Bed::new();
    bed.script(
        "limited",
        "printf '%s\\n' '{\"type\":\"error\",\"code\":\"rate_limited\",\"message\":\"slow down\",\"retry_after\":300}'",
    );
    bed.script(
        "refused",
        "printf '%s\\n' '{\"type\":\"error\",\"code\":\"auth_failed\",\"message\":\"no\"}'",
    );
    bed.config("limited,refused", "");
    bed.set_cursor("limited", "c7");

    let before = unix_now();
    let out = bed.run("limited");
    let after = unix_now();
    assert_eq!(out.status.code(), Some(1));
    let record = bed.last();
    assert_eq!(
        (record.outcome, record.code.as_deref()),
        (RunOutcome::Error, Some("rate_limited"))
    );
    let state = bed.runner_state("limited");
    assert_eq!(state["cursor"], "c7");
    let start = state["last_start"].as_f64().expect("last_start");
    assert!((record.at - start).abs() < 1e-6, "{start} {}", record.at);
    let not_before = state["not_before"].as_f64().expect("not_before");
    assert!(
        not_before >= before + 300.0 && not_before <= after + 300.0,
        "{before} {not_before} {after}"
    );

    let out = bed.run("refused");
    assert_eq!(out.status.code(), Some(1));
    let state = bed.runner_state("refused");
    assert!(state["last_start"].as_f64().is_some(), "{state}");
    assert_eq!(state.get("not_before"), None);
}

#[test]
fn a_two_mib_item_with_its_external_id_last_is_too_large_and_a_cut_line_without_one_is_protocol() {
    let bed = Bed::new();
    let big = "printf '{\"type\":\"item\",\"kind\":\"text/plain\",\"bytes_b64\":\"\",\"text\":\"'
head -c 2097152 /dev/zero | tr '\\0' a
printf '\",\"meta\":{\"external_id\":\"inner\"},\"external_id\":\"last-1\"}\\n'";
    bed.script(
        "big",
        &format!("{big}\nprintf '%s\\n' '{{\"type\":\"done\",\"cursor\":\"c1\"}}'"),
    );
    bed.script(
        "noid",
        "printf '{\"type\":\"item\",\"text\":\"'\nhead -c 2097152 /dev/zero | tr '\\0' a\nprintf '\"}\\n{\"type\":\"done\"}\\n'",
    );
    bed.config("big,noid", "");
    let archive = bed.archive("big");

    let out = bed.run("big");
    assert!(out.status.success(), "{}", stderr(&out));
    let record = bed.last();
    assert_eq!(record.too_large_ids, ["last-1"]);
    assert_eq!((record.too_large, record.stored), (1, 0));
    assert_eq!(bed.cursor("big").as_deref(), Some("c1"));

    let out = bed.run("noid");
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).contains(
            "noid protocol: stored 0, duplicate 0, conflict 0, too_large 0, cursor unchanged, "
        ) && stderr(&out).contains(
            "; line 1 is over 1052672 bytes and has no top-level external_id, so no too_large id can be kept"
        ),
        "{}",
        stderr(&out)
    );
    assert_eq!(archive.ids(), Vec::<String>::new());
}

#[test]
fn serve_runs_due_connectors_calls_sync_and_on_sigterm_stops_its_units_with_their_records() {
    let bed = Bed::new();
    bed.test_connector("test", None);
    let fifo = bed.blocking("slow");
    bed.config("test,slow,missing", "sync_every = 600\n");
    let archive = bed.archive("test");

    let mut serve = bed
        .command(&["serve"])
        .stderr(Stdio::piped())
        .spawn()
        .expect("serve");
    let (lines, said) = mpsc::channel();
    let pipe = serve.stderr.take().expect("stderr");
    let reader = thread::spawn(move || {
        for line in BufReader::new(pipe).lines() {
            let line = line.expect("stderr line");
            lines.send(line).expect("line");
        }
    });
    let wait_for = |needle: &str| -> Vec<String> {
        let mut seen = Vec::new();
        loop {
            let line = said
                .recv_timeout(Duration::from_secs(30))
                .unwrap_or_else(|e| panic!("{e} before {needle:?}: {seen:?}"));
            let found = line.contains(needle);
            seen.push(line);
            if found {
                return seen;
            }
        }
    };
    let mut seen = wait_for("paseka-connectors: test ok: stored 100");
    let release = File::options()
        .write(true)
        .open(&fifo)
        .expect("the slow connector reads the FIFO");

    let manual = bed.run("slow");
    assert_eq!(manual.status.code(), Some(1));
    assert!(
        stderr(&manual).contains("slow busy: "),
        "{}",
        stderr(&manual)
    );

    let killed = Command::new("kill")
        .args(["-TERM", &serve.id().to_string()])
        .status()
        .expect("kill");
    assert!(killed.success());
    seen.extend(wait_for("paseka-connectors: stopped"));
    let status = serve.wait().expect("serve");
    drop(release);
    reader.join().expect("reader");
    assert_eq!(status.code(), Some(0), "{seen:?}");
    let seen = seen.join("\n");
    for line in [
        "paseka-connectors: missing: no connector.json in",
        "paseka-connectors: ready: 2 connectors, sync every 600 s",
        "paseka-connectors: stopping: 1 runs in flight",
        "stopped at the runner's shutdown",
    ] {
        assert!(seen.contains(line), "{line:?} in {seen}");
    }

    let records = bed.records();
    let of = |name: &str| -> Vec<&RunRecord> {
        records.iter().filter(|r| r.connector == name).collect()
    };
    assert_eq!(of("test").len(), 1);
    assert_eq!(of("test")[0].outcome, RunOutcome::Ok);
    let slow = of("slow");
    assert_eq!(slow.len(), 2, "{slow:?}");
    assert_eq!(
        (slow[0].outcome, slow[0].unit.as_ref()),
        (RunOutcome::Busy, None)
    );
    let unit = slow[1].unit.clone().expect("the stopped run's unit");
    assert_eq!(slow[1].outcome, RunOutcome::Exit);
    assert!(
        bed.calls()
            .contains(&format!("systemctl --user stop {unit}")),
        "{:?}",
        bed.calls()
    );
    assert_eq!(archive.syncs.load(Ordering::SeqCst), 1);
    assert_eq!(archive.ids(), items(1, 100));
    assert!(bed.runner_state("test")["last_start"].as_f64().is_some());
    assert_eq!(bed.left_in_run_dir(), Vec::<String>::new());
}

#[test]
fn an_mcp_connector_pages_through_paseka_pull_and_stores_each_cursor_after_its_items() {
    let bed = Bed::new();
    let pages = [
        answer(&page(2, &["m-1", "m-2"], Some("c1"), true)),
        answer(&page(3, &["m-3"], Some("c2"), true)),
        answer(&page(4, &["m-4"], Some("c3"), false)),
    ];
    bed.mcp("mcp", &format!("{}\n{}", handshake(), pages.join("\n")));
    bed.config("mcp", "");
    bed.set_cursor("mcp", "c0");
    let archive = bed.archive("mcp");
    archive.answer("m-2", 409, "conflict");

    let out = bed.run("mcp");
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        stderr(&out)
            .contains("mcp ok: stored 3, duplicate 0, conflict 1, too_large 0, cursor moved"),
        "{}",
        stderr(&out)
    );
    let puts = archive.puts.lock().expect("puts");
    let seen: Vec<(&str, Option<&str>)> = puts
        .iter()
        .map(|p| {
            assert_eq!(p.body["source"], "mcp");
            (
                p.body["external_id"].as_str().expect("id"),
                p.cursor_then.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            ("m-1", Some("c0")),
            ("m-2", Some("c0")),
            ("m-3", Some("c1")),
            ("m-4", Some("c2"))
        ]
    );
    drop(puts);
    assert_eq!(bed.cursor("mcp").as_deref(), Some("c3"));
    let record = bed.last();
    assert_eq!(record.outcome, RunOutcome::Ok);
    assert_eq!(record.conflict_ids, ["m-2"]);
    assert!(
        bed.calls()
            .iter()
            .all(|call| !call.starts_with("systemctl")),
        "{:?}",
        bed.calls()
    );

    let read = bed.mcp_log("mcp");
    assert_eq!(read.len(), 5, "{read:?}");
    assert_eq!(
        read[0],
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": {"name": "mcp", "version": "0.1.0"},
        }})
    );
    assert_eq!(
        read[1],
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"})
    );
    let contract = read[2]["params"]["arguments"]["contract"].clone();
    assert!(
        contract.as_str().is_some_and(|v| v.starts_with("0.")),
        "{contract}"
    );
    for (index, (id, cursor)) in [(2u64, "c0"), (3, "c1"), (4, "c2")].into_iter().enumerate() {
        assert_eq!(
            read[index + 2],
            json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {
                "name": "paseka_pull",
                "arguments": {
                    "contract": contract,
                    "cursor": cursor,
                    "limit": 100,
                    "key_file": null,
                    "data_dir": bed.state().join("mcp").join("data"),
                },
            }})
        );
    }
}

#[test]
fn a_server_request_gets_method_not_found_and_a_notification_is_ignored() {
    let bed = Bed::new();
    let body = format!(
        "{}\n{READ_LINE}\n{}\n{}\n{READ_LINE}\n{}",
        handshake(),
        say(&json!({"jsonrpc": "2.0", "method": "notifications/message",
            "params": {"level": "info", "data": "synthetic"}})),
        say(&json!({"jsonrpc": "2.0", "id": "r-1", "method": "roots/list"})),
        say(&page(2, &["m-1"], Some("c1"), false)),
    );
    bed.mcp("asks", &body);
    bed.config("asks", "");
    let archive = bed.archive("asks");

    let out = bed.run("asks");
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(archive.ids(), ["m-1"]);
    let read = bed.mcp_log("asks");
    assert_eq!(read.len(), 4, "{read:?}");
    assert_eq!(
        read[3],
        json!({"jsonrpc": "2.0", "id": "r-1",
            "error": {"code": -32601, "message": "Method not found"}})
    );
}

#[test]
fn an_is_error_result_ends_the_run_error_and_rate_limited_sets_not_before() {
    let bed = Bed::new();
    let limited = json!({"jsonrpc": "2.0", "id": 2, "result": {
        "content": [{"type": "text", "text": "slow down"}],
        "structuredContent": {"code": "rate_limited", "message": "slow down", "retry_after": 300},
        "isError": true,
    }});
    bed.mcp("limited", &format!("{}\n{}", handshake(), answer(&limited)));
    bed.config("limited", "");
    bed.set_cursor("limited", "c7");

    let before = unix_now();
    let out = bed.run("limited");
    let after = unix_now();
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).contains("limited error rate_limited: stored 0")
            && stderr(&out).contains("; slow down"),
        "{}",
        stderr(&out)
    );
    let state = bed.runner_state("limited");
    assert_eq!(state["cursor"], "c7");
    let not_before = state["not_before"].as_f64().expect("not_before");
    assert!(
        not_before >= before + 300.0 && not_before <= after + 300.0,
        "{before} {not_before} {after}"
    );
}

#[test]
fn every_protocol_fault_of_an_mcp_server_ends_the_run_protocol_naming_it() {
    let bed = Bed::new();
    let init = |answer_line: &Value| answer(answer_line);
    let call = |answer_line: &Value| format!("{}\n{}", handshake(), answer(answer_line));
    let cases = [
        (
            "notjson",
            format!("{READ_LINE}\nprintf '%s\\n' 'not json'"),
            "message 1 is not a JSON-RPC 2.0 message as the runner expects: JSON syntax error at line 1 column 2",
        ),
        (
            "nojsonrpc",
            init(&json!({"id": 1, "result": {"protocolVersion": "2025-11-25"}})),
            "message 1 is not JSON-RPC 2.0: its jsonrpc is not \"2.0\"",
        ),
        (
            "otherid",
            init(&json!({"jsonrpc": "2.0", "id": 7, "result": {"protocolVersion": "2025-11-25"}})),
            "message 1 answers id 7, not the pending initialize 1",
        ),
        (
            "version",
            init(&initialized("2023-01-01")),
            "initialize answered protocol version \"2023-01-01\", which the runner does not speak",
        ),
        (
            "rpcerror",
            call(&json!({"jsonrpc": "2.0", "id": 2,
                "error": {"code": -32602, "message": "unknown tool"}})),
            "message 2 answers tools/call with JSON-RPC error -32602: unknown tool",
        ),
        (
            "nostructured",
            call(&json!({"jsonrpc": "2.0", "id": 2,
                "result": {"content": [{"type": "text", "text": "[]"}]}})),
            "page 1: the paseka_pull result has no structuredContent",
        ),
        (
            "notpage",
            call(&json!({"jsonrpc": "2.0", "id": 2,
                "result": {"structuredContent": {"items": [], "more": true}}})),
            "page 1: the structuredContent is not a C11 Page",
        ),
        (
            "baditem",
            call(
                &json!({"jsonrpc": "2.0", "id": 2, "result": {"structuredContent": {
                "items": [{"external_id": "x", "kind": "", "text": "t", "bytes_b64": ""}],
                "cursor": null, "more": false}}}),
            ),
            "page 1 item 1: item \"x\": kind is empty",
        ),
        (
            "longnumber",
            format!(
                "{}\n{READ_LINE}\nprintf '{{\"jsonrpc\":\"2.0\",\"id\":'\nhead -c 4096 /dev/zero | tr '\\0' 1\nprintf '}}\\n'",
                handshake()
            ),
            "message 2 has a number over 1024 bytes",
        ),
        (
            "duplicate",
            format!(
                "{}\n{READ_LINE}\nprintf '%s\\n' '{}'",
                handshake(),
                r#"{"jsonrpc":"2.0","id":2,"result":{"structuredContent":{"items":[{"external_id":"x","kind":"text/plain","text":"t","bytes_b64":"","kind":"text/html"}],"cursor":null,"more":false}}}"#
            ),
            "page 1 item 1: has the field kind twice",
        ),
        (
            "loops",
            format!(
                "{}\n{}\n{}",
                handshake(),
                answer(&page(2, &[], Some("c1"), true)),
                answer(&page(3, &[], Some("c1"), true))
            ),
            "page 2 has more: true with the cursor it was called with",
        ),
    ];
    let names: Vec<&str> = cases.iter().map(|(name, ..)| *name).collect();
    for (name, body, _) in &cases {
        bed.mcp(name, body);
    }
    bed.config(&names.join(","), "");

    for (name, _, reason) in &cases {
        let out = bed.run(name);
        assert_eq!(out.status.code(), Some(1), "{name}: {}", stderr(&out));
        assert!(
            stderr(&out).contains(&format!("{name} protocol: stored 0"))
                && stderr(&out).contains(&format!("; {reason}")),
            "{name}: {}",
            stderr(&out)
        );
        assert_eq!(bed.last().outcome, RunOutcome::Protocol);
    }
    assert_eq!(bed.cursor("loops").as_deref(), Some("c1"));
}

#[test]
fn a_two_mib_item_with_its_id_after_the_cut_is_too_large_and_its_page_goes_on() {
    let bed = Bed::new();
    let small = |id: &str| mcp_item(id).to_string();
    let big = |tail: &str| {
        format!(
            "printf '{{\"kind\":\"text/plain\",\"bytes_b64\":\"\",\"text\":\"'\nhead -c 2097152 /dev/zero | tr '\\0' a\nprintf '\"{tail}}}'"
        )
    };
    let body = format!(
        "{handshake}\n{READ_LINE}
printf '{{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{{\"content\":[{{\"type\":\"text\",\"text\":\"'
head -c 2097152 /dev/zero | tr '\\0' a
printf '\"}}],\"structuredContent\":{{\"items\":[{s1},'
{big}
printf ',{s2}],\"cursor\":\"c1\",\"more\":false}}}}}}\\n'",
        handshake = handshake(),
        s1 = small("small-1"),
        s2 = small("small-2"),
        big = big(",\"external_id\":\"big-1\""),
    );
    bed.mcp("big", &body);
    let noid = format!(
        "{handshake}\n{READ_LINE}
printf '{{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{{\"structuredContent\":{{\"items\":['
{big}
printf '],\"cursor\":\"c1\",\"more\":false}}}}}}\\n'",
        handshake = handshake(),
        big = big(""),
    );
    bed.mcp("noid", &noid);
    bed.config("big,noid", "");
    let archive = bed.archive("big");

    let out = bed.run("big");
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(archive.ids(), ["small-1", "small-2"]);
    let record = bed.last();
    assert_eq!(
        (record.stored, record.too_large, record.too_large_ids),
        (2, 1, vec!["big-1".to_owned()])
    );
    assert_eq!(bed.cursor("big").as_deref(), Some("c1"));

    let out = bed.run("noid");
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).contains(
            "; page 1 item 1: is over 1052672 bytes and has no external_id, so no too_large id can be kept"
        ),
        "{}",
        stderr(&out)
    );
    assert_eq!(bed.last().outcome, RunOutcome::Protocol);
}

#[test]
fn blank_lines_between_mcp_messages_are_skipped() {
    let bed = Bed::new();
    let body = format!(
        "{READ_LINE}\nprintf '\\n \\r\\n\\n'\n{}\n{READ_LINE}\n{READ_LINE}\nprintf '\\n\\n'\n{}",
        say(&initialized("2025-11-25")),
        say(&page(2, &["m-1"], Some("c1"), false)),
    );
    bed.mcp("blank", &body);
    bed.config("blank", "");
    let archive = bed.archive("blank");

    let out = bed.run("blank");
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(archive.ids(), ["m-1"]);
    assert_eq!(bed.cursor("blank").as_deref(), Some("c1"));
}

#[test]
fn an_mcp_server_that_ends_mid_session_names_the_answer_it_owed() {
    let bed = Bed::new();
    bed.mcp(
        "quits",
        &format!(
            "{}\n{}\n{READ_LINE}",
            handshake(),
            answer(&page(2, &["m-1"], Some("c1"), true))
        ),
    );
    bed.mcp("crashes", &format!("{READ_LINE}\nexit 3"));
    bed.config("quits,crashes", "");
    let archive = bed.archive("quits");

    let out = bed.run("quits");
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).contains("quits protocol: stored 1")
            && stderr(&out).contains(
                "; the MCP server ended its stdout before it answered paseka_pull page 2"
            ),
        "{}",
        stderr(&out)
    );
    assert_eq!(archive.ids(), ["m-1"]);
    assert_eq!(bed.cursor("quits").as_deref(), Some("c1"));

    let out = bed.run("crashes");
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).contains("crashes exit: stored 0")
            && stderr(&out).contains(
                "; exit status: 3; the MCP server ended its stdout before it answered initialize"
            ),
        "{}",
        stderr(&out)
    );
    assert_eq!(bed.last().outcome, RunOutcome::Exit);
}

#[test]
fn an_item_past_the_limit_before_its_cursor_ends_the_run_protocol_undelivered() {
    let bed = Bed::new();
    let many: Vec<String> = items(1, 101);
    let ids: Vec<&str> = many.iter().map(String::as_str).collect();
    bed.mcp(
        "wide",
        &format!(
            "{}\n{}",
            handshake(),
            answer(&page(2, &ids, Some("c1"), false))
        ),
    );
    let line = |id: &str| {
        format!(
            "printf '%s\\n' '{}'",
            json!({"type": "item", "external_id": id, "kind": "text/plain", "text": "t",
                "bytes_b64": ""})
        )
    };
    let checkpoint = "printf '%s\\n' '{\"type\":\"checkpoint\",\"cursor\":\"100\"}'";
    let paged: Vec<String> = (1..=150)
        .map(|n| {
            let item = line(&format!("item-{n}"));
            if n == 100 {
                format!("{item}\n{checkpoint}")
            } else {
                item
            }
        })
        .collect();
    bed.script(
        "paged",
        &format!(
            "{}\nprintf '%s\\n' '{{\"type\":\"done\",\"cursor\":\"150\"}}'",
            paged.join("\n")
        ),
    );
    let unpaged: Vec<String> = (1..=101).map(|n| line(&format!("item-{n}"))).collect();
    bed.script(
        "unpaged",
        &format!(
            "{}\nprintf '%s\\n' '{{\"type\":\"done\"}}'",
            unpaged.join("\n")
        ),
    );
    bed.config("wide,paged,unpaged", "");
    let archive = bed.archive("wide");

    let out = bed.run("wide");
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).contains("wide protocol: stored 100")
            && stderr(&out).contains("; page 1 item 101 is over the request's limit of 100 items"),
        "{}",
        stderr(&out)
    );
    assert_eq!(archive.ids(), items(1, 100));
    assert_eq!(bed.cursor("wide"), None);

    archive.puts.lock().expect("puts").clear();
    let out = bed.run("paged");
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(archive.ids(), items(1, 150));
    assert_eq!(bed.cursor("paged").as_deref(), Some("150"));

    archive.puts.lock().expect("puts").clear();
    let out = bed.run("unpaged");
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).contains("unpaged protocol: stored 100")
            && stderr(&out).contains(
                "; line 101: item 101 since the last checkpoint is over the request's limit of 100 items"
            ),
        "{}",
        stderr(&out)
    );
    assert_eq!(archive.ids(), items(1, 100));
}

#[test]
fn an_mcp_server_that_stops_answering_ends_at_the_manifest_timeout() {
    let bed = Bed::new();
    bed.mcp(
        "hangs",
        &format!("{}\n{READ_LINE}\nexec sleep 30", handshake()),
    );
    let mut manifest: Value = serde_json::from_slice(
        &fs::read(bed.dir().join("hangs").join("connector.json")).expect("manifest"),
    )
    .expect("manifest");
    manifest["timeout"] = json!(1);
    bed.manifest("hangs", &manifest);
    bed.config("hangs", "");

    let out = bed.run("hangs");
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).contains("hangs timeout: stored 0")
            && stderr(&out).contains("ran past its timeout of 1 s"),
        "{}",
        stderr(&out)
    );
}

/// A plugin host whose config is the bed's `paseka.toml`, with its own files beside the bed's.
fn host(bed: &Bed) -> Host {
    let settings = Settings {
        config: bed.scratch.0.join("paseka.toml"),
        ..settings_in(&bed.scratch.0.join("host"))
    };
    Host::open(settings).expect("host")
}

/// The synthetic source's argv: `paseka-connector-mcp-synthetic` with `args`.
fn synthetic(args: &[&str]) -> Vec<String> {
    let program = built("paseka-connector-mcp-synthetic");
    std::iter::once(program.to_str().expect("UTF-8 path"))
        .chain(args.iter().copied())
        .map(str::to_owned)
        .collect()
}

/// `command` registered through the host as the custom connector `name` of `kind`, with
/// `recipe` as its `recipe.json` when given; the bed's config is written first.
fn register(bed: &Bed, name: &str, kind: &str, command: &[String], recipe: Option<&Value>) {
    host(bed)
        .connector_custom_add(name, kind, command)
        .expect("registered");
    if let Some(recipe) = recipe {
        fs::write(bed.dir().join(name).join("recipe.json"), recipe.to_string()).expect("recipe");
    }
}

#[test]
fn a_registered_wrapper_puts_the_test_connectors_bodies_byte_for_byte_for_the_same_records() {
    let bodies = |transport: &str| {
        let bed = Bed::new();
        if transport == "mcp" {
            bed.config("", "");
            let recipe = json!({"tool": "list_records", "entries": "records", "id": "id",
                "text": "body", "cursor": "seq", "after": "after", "limit": "limit"});
            let server = synthetic(&["--count", "100"]);
            register(&bed, "synthetic", "mcp", &server, Some(&recipe));
        } else {
            bed.test_connector("synthetic", None);
            bed.config("synthetic", "");
        }
        let archive = bed.archive("synthetic");
        let out = bed.run("synthetic");
        assert!(out.status.success(), "{transport}: {}", stderr(&out));
        assert_eq!(
            bed.cursor("synthetic").as_deref(),
            Some("100"),
            "{transport}"
        );
        let puts = archive.puts.lock().expect("puts");
        puts.iter().map(|put| put.raw.clone()).collect::<Vec<_>>()
    };
    let (stdio, mcp) = (bodies("stdio"), bodies("mcp"));
    assert_eq!(stdio.len(), 100);
    assert_eq!(
        String::from_utf8_lossy(&stdio[0]),
        r#"{"source":"synthetic","external_id":"item-1","kind":"text/plain","text":"synthetic item 1","bytes_b64":"c3ludGhldGljIGl0ZW0gMQ=="}"#
    );
    assert!(stdio == mcp, "the bodies differ");
}

#[test]
fn an_unexplored_custom_connector_stores_its_listing_and_ends_internal_until_its_recipe_pulls() {
    let bed = Bed::new();
    bed.config("", "");
    register(&bed, "notes", "mcp", &synthetic(&["--count", "3"]), None);
    let archive = bed.archive("notes");

    let listed = bed.runner(&["list"]);
    assert!(listed.status.success(), "{}", stderr(&listed));
    assert_eq!(
        String::from_utf8_lossy(&listed.stdout),
        "notes mcp every 3600s\n"
    );
    let out = bed.run("notes");
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    let line = stderr(&out);
    assert!(
        line.contains(
            "notes error internal: stored 0, duplicate 0, conflict 0, too_large 0, \
             cursor unchanged"
        ) && line.contains("; unexplored: listing stored, no recipe"),
        "{line}"
    );
    let record = bed.last();
    assert_eq!(
        (record.outcome, record.code.as_deref()),
        (RunOutcome::Error, Some("internal"))
    );
    // The goals run shows a source `error` when its last recorded run is not `ok` and no later
    // run started.
    assert_eq!(bed.runner_state("notes")["last_start"], json!(record.at));
    let path = bed.state().join("notes/listing.json");
    let mode = fs::metadata(&path)
        .expect("listing.json")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    let stored = fs::read(&path).expect("listing.json");
    let listing: Value = serde_json::from_slice(&stored).expect("JSON");
    assert_eq!(listing["at"], json!(record.at));
    let tools = &listing["listing"]["tools"];
    assert_eq!(tools[0]["name"], "list_records", "{listing}");
    assert_eq!(tools[0]["read_only"], "allowed");
    assert!(
        tools[0]["sample"]
            .as_str()
            .expect("sample")
            .contains("synthetic item 3"),
        "{listing}"
    );
    assert_eq!(tools[1]["name"], "send_message");
    assert!(
        tools[1]["read_only"]
            .as_str()
            .expect("verdict")
            .starts_with("refused tool send_message: "),
        "{listing}"
    );
    assert_eq!(archive.ids(), Vec::<String>::new());
    assert_eq!(bed.cursor("notes"), None);

    let recipe = json!({"tool": "list_records", "entries": "records", "id": "id",
        "text": "body", "cursor": "seq", "after": "after", "limit": "limit"});
    let written =
        host(&bed).connector_custom_recipe("notes", recipe.as_object().expect("an object"));
    assert_eq!(written, Ok("notes".to_owned()));
    let out = bed.run("notes");
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(bed.last().outcome, RunOutcome::Ok);
    assert_eq!(archive.ids(), items(1, 3));
    assert_eq!(bed.cursor("notes").as_deref(), Some("3"));
    assert_eq!(fs::read(&path).expect("listing.json"), stored, "left alone");
    register(
        &bed,
        "mapped",
        "mcp",
        &synthetic(&["--count", "2"]),
        Some(&recipe),
    );
    let out = bed.run("mapped");
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(!bed.state().join("mapped/listing.json").exists());

    assert_eq!(
        host(&bed).connector_custom_remove("notes"),
        Ok("notes".to_owned())
    );
    assert!(!path.exists());
}

#[test]
fn a_cli_connector_runs_only_while_the_owners_record_gives_it_no_network_or_write_path() {
    let bed = Bed::new();
    let calls = bed.scratch.0.join("calls-of-the-program");
    let calls = calls.to_str().expect("UTF-8 path");
    let recipe = json!({"entries": "records", "id": "id", "text": "body", "cursor": "seq",
        "after": "--after", "limit": "--limit"});
    bed.config("", "");
    let program = synthetic(&["--cli", "--calls", calls, "--count", "3"]);
    register(&bed, "notes", "cli", &program, Some(&recipe));
    let archive = bed.archive("notes");
    let outbox = bed.scratch.0.join("outbox");
    fs::create_dir(&outbox).expect("outbox");
    for widening in [
        "network = \"direct\"".to_owned(),
        format!("write = \"{}\"", outbox.display()),
        "allow = \"source.example.org:443\"".to_owned(),
        "landlock = \"off\"".to_owned(),
    ] {
        bed.config("", &format!("[connectors.notes]\n{widening}\n"));
        let out = bed.run("notes");
        assert_eq!(out.status.code(), Some(1), "{widening}: {}", stderr(&out));
        let line = stderr(&out);
        assert!(
            line.contains("notes error internal: stored 0")
                && line.contains("refused command ")
                && line.contains("so register one that needs the network as an MCP server"),
            "{widening}: {line}"
        );
        assert!(
            !Path::new(calls).exists(),
            "{widening}: the program started"
        );
    }

    bed.config("", "[connectors.notes]\nread = \"/usr/share\"\n");
    let out = bed.run("notes");
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(archive.ids(), items(1, 3));
    assert_eq!(fs::read_to_string(calls).expect("calls"), "run\n");
}

/// The stash secret of the api source `notes` and its synthetic key.
const NOTES_KEY: (&str, &str) = ("NOTES_KEY", "synthetic-key-one");

impl Bed {
    /// The api source `notes` of `api.example.test` registered through the host with its recipe,
    /// its key the stash secret [`NOTES_KEY`] of `stash` in `X-Api-Key` after `Key `; the fake
    /// `systemd-run` passes its runs the broker.
    fn api_source(&self, stash: &Path) {
        self.config("", &format!("[stash]\ndir = \"{}\"\n", stash.display()));
        let api = Api {
            host: "api.example.test".to_owned(),
            header: "X-Api-Key".to_owned(),
            prefix: "Key ".to_owned(),
            secret: NOTES_KEY.0.to_owned(),
            explore: "/".to_owned(),
        };
        host(self)
            .connector_custom_add_api("notes", &api)
            .expect("registered");
        let recipe = json!({"path": "/v1/notes", "entries": "records", "id": "id", "text": "body",
            "cursor": "seq", "after": "after", "limit": "limit"});
        fs::write(self.dir().join("notes/recipe.json"), recipe.to_string()).expect("recipe");
        fs::write(self.fakes().join("pass-broker"), "").expect("marker");
    }

    /// One run of `notes` whose holder sends every call to `checks`.
    fn run_api(&self, checks: &Checks) -> Output {
        let addr = checks.url.strip_prefix("http://").expect("an http URL");
        self.command(&["run", "notes"])
            .env(LOOPBACK, addr)
            .output()
            .expect("run paseka-connectors")
    }
}

/// Every regular file under `dir` with its bytes; none when `dir` does not exist.
fn files_under(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut files = Vec::new();
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => panic!("{}: {e}", dir.display()),
        };
        for entry in entries {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.is_file() {
                let bytes = fs::read(&path).expect("a file");
                files.push((path, bytes));
            }
        }
    }
    files
}

#[test]
fn an_api_source_pulls_a_page_through_its_holder_and_its_key_reaches_only_the_source() {
    let bed = Bed::new();
    let stash = bed.scratch.0.join("stash");
    put(&stash, NOTES_KEY.0, NOTES_KEY.1);
    bed.api_source(&stash);
    let checks = Checks::start();
    let records = json!({"records": [{"id": 1, "body": "note 1", "seq": 1},
        {"id": 2, "body": "note 2", "seq": 2}]});
    checks.answer_with("200 OK", &records.to_string());
    let archive = bed.archive("notes");

    let out = bed.run_api(&checks);
    assert!(out.status.success(), "{}", stderr(&out));
    // The goals run reads a source whose last run ended `ok` with status `ok`.
    assert_eq!(bed.last().outcome, RunOutcome::Ok, "{}", stderr(&out));
    assert_eq!(archive.ids(), ["1", "2"]);
    assert_eq!(bed.cursor("notes").as_deref(), Some("2"));
    let heads: Vec<Vec<String>> = checks.heads.try_iter().collect();
    assert_eq!(heads.len(), 1);
    assert_eq!(heads[0][0], "GET /v1/notes?limit=100 HTTP/1.1");
    let keyed = format!("X-Api-Key: Key {}", NOTES_KEY.1);
    assert!(
        heads[0].contains(&keyed),
        "the key goes in the registered header after its prefix"
    );

    let key = NOTES_KEY.1.as_bytes();
    let mut seen = vec![
        (
            PathBuf::from("the run record"),
            fs::read(bed.log()).expect("log"),
        ),
        (
            PathBuf::from("the unit's argv"),
            bed.calls().join("\n").into_bytes(),
        ),
        (
            PathBuf::from("the unit's environment"),
            fs::read(bed.fakes().join("unit-env")).expect("unit env"),
        ),
        (PathBuf::from("stderr"), out.stderr.clone()),
    ];
    seen.extend(files_under(&bed.run_dir()));
    seen.extend(files_under(&bed.state()));
    seen.extend(files_under(&bed.dir()));
    for (what, bytes) in &seen {
        assert!(
            !bytes.windows(key.len()).any(|w| w == key),
            "the key is in {}",
            what.display()
        );
    }
}

#[test]
fn an_api_source_without_its_secret_is_refused_key_unreadable_and_a_401_ends_auth_failed() {
    let bed = Bed::new();
    let stash = bed.scratch.0.join("stash");
    put(&stash, "OTHER_KEY", "synthetic-key-two");
    bed.api_source(&stash);
    let checks = Checks::start();
    checks.answer_with("200 OK", r#"{"records": []}"#);
    let archive = bed.archive("notes");

    let out = bed.run_api(&checks);
    let record = bed.last();
    // A run that ends other than `ok` makes the goals run's status of the source `error`.
    assert_eq!(
        (record.outcome, record.code.as_deref()),
        (RunOutcome::Refused, Some("key_unreadable")),
        "{}",
        stderr(&out)
    );
    assert!(
        stderr(&out).contains("api.json of notes: the stash holds no secret NOTES_KEY"),
        "{}",
        stderr(&out)
    );
    assert_eq!(record.unit, None);
    assert_eq!(bed.calls(), Vec::<String>::new());
    assert_eq!(checks.heads.try_iter().count(), 0);

    put(&stash, NOTES_KEY.0, NOTES_KEY.1);
    checks.answer_with("401 Unauthorized", "{}");
    let out = bed.run_api(&checks);
    let record = bed.last();
    assert_eq!(
        (record.outcome, record.code.as_deref()),
        (RunOutcome::Error, Some("auth_failed")),
        "{}",
        stderr(&out)
    );
    assert!(
        stderr(&out).contains("GET api.example.test/v1/notes answered HTTP 401"),
        "{}",
        stderr(&out)
    );
    assert_eq!(checks.heads.try_iter().count(), 1);
    assert_eq!(archive.ids(), Vec::<String>::new());
    assert_eq!(bed.cursor("notes"), None);
}
