//! `paseka-engine serve` started from the built binary in a scratch directory, and the C6 calls
//! on its socket as raw HTTP/1.1 bytes. A test crate uses it with
//! `mod fake_gateway; mod c6_wire;`.

#![allow(dead_code, reason = "each test crate uses its own part of the helpers")]

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use paseka_contracts::generated::c4g::{Role, StopReason};
use paseka_contracts::generated::c6::{
    Ack, IdleStatus, InboxTurns, InjectResponse, InterruptResponse, RouteSet, SessionStatus,
    SubmitTurnResponse, TurnEvent, TurnEventsPage, TurnOutcome, TurnReport, TurnState,
};
use paseka_engine::agent::{Ended, Outcome, text_message};
use paseka_engine::journal::{Journal, Writer};
use paseka_engine::serve::{Ending, Runner, Server};
use rustix::process::{Pid, Signal, kill_process};
use serde_json::{Value, json};

use crate::fake_gateway::{Answer, FakeGateway, LIVENESS, Scratch};

const BIN: &str = env!("CARGO_BIN_EXE_paseka-engine");
pub(crate) const OWNER: &str = "owner";

/// A running `paseka-engine serve`, killed on drop.
pub(crate) struct Engine {
    child: Child,
    pub(crate) socket: PathBuf,
}

impl Engine {
    /// The next line `serve` wrote to stderr.
    pub(crate) fn stderr_line(&mut self) -> String {
        let mut line = String::new();
        BufReader::new(self.child.stderr.as_mut().unwrap())
            .read_line(&mut line)
            .unwrap();
        line
    }

    /// The next line `serve` wrote to stderr that starts with `prefix`, read a byte at a time so
    /// that no later line stays behind in a dropped buffer.
    pub(crate) fn stderr_starting(&mut self, prefix: &str) -> String {
        let stderr = self.child.stderr.as_mut().unwrap();
        loop {
            let mut line = Vec::new();
            let mut byte = [0_u8; 1];
            while line.last() != Some(&b'\n') {
                assert_ne!(stderr.read(&mut byte).unwrap(), 0, "stderr closed");
                line.push(byte[0]);
            }
            let line = String::from_utf8(line).unwrap();
            if line.starts_with(prefix) {
                return line;
            }
        }
    }
}

impl Engine {
    /// Sends `signal` to `serve`.
    pub(crate) fn signal(&self, signal: Signal) {
        kill_process(Pid::from_child(&self.child), signal).unwrap();
    }

    /// The exit status of `serve` once it exits within `limit`; none while it still runs then.
    pub(crate) fn exit_within(&mut self, limit: Duration) -> Option<ExitStatus> {
        let deadline = Instant::now() + limit;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return Some(status);
            }
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The settings of a serve run in `dir` against `gateway`, its C6 socket at `socket`.
pub(crate) fn config(dir: &Path, gateway: &Path, socket: &Path) -> PathBuf {
    let brain = dir.join("brain");
    fs::create_dir_all(&brain).unwrap();
    fs::write(brain.join("SOUL.md"), "You are the test assistant.\n").unwrap();
    let text = format!(
        "[qb]\nsocket = \"{}\"\n\n[engine]\njournal = \"{}\"\nterminal_output = \"{}\"\nsoul_file = \"{}\"\nmemory_file = \"{}\"\nuser_file = \"{}\"\nskills_dir = \"{}\"\nc6_socket = \"{}\"\nowner_session = \"{OWNER}\"\ndefault_route = \"main\"\n",
        gateway.display(),
        dir.join("journal.sqlite3").display(),
        dir.join("terminal-output").display(),
        brain.join("SOUL.md").display(),
        brain.join("MEMORY.md").display(),
        brain.join("USER.md").display(),
        brain.join("skills").display(),
        socket.display(),
    );
    let path = dir.join("paseka.toml");
    fs::write(&path, text).unwrap();
    path
}

/// `paseka-engine <args>` in `dir` with an environment of `PATH` and `HOME` only.
pub(crate) fn command(dir: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(BIN);
    command
        .args(args)
        .current_dir(dir)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", dir);
    command
}

/// Starts `serve` with the settings at `config` and waits for its ready line.
pub(crate) fn start(dir: &Path, config: &Path) -> Engine {
    start_with(dir, config, &[])
}

/// As [`start`], with the variables `vars` set too.
pub(crate) fn start_with(dir: &Path, config: &Path, vars: &[(&str, &str)]) -> Engine {
    let mut child = command(dir, &["serve", "--config", config.to_str().unwrap()])
        .envs(vars.iter().copied())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let mut stderr = String::new();
    if line.is_empty() {
        child
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut stderr)
            .unwrap();
    }
    let socket = line
        .strip_prefix("paseka-engine ready ")
        .unwrap_or_else(|| panic!("no ready line: {stderr}"))
        .trim_end()
        .into();
    Engine { child, socket }
}

/// Appends to the session of `key` one turn per pair of `(question, answer)`, without steps.
pub(crate) fn converse(journal: &mut Journal, key: &str, pairs: &[(&str, &str)]) {
    let session = journal.session(key).unwrap().id;
    for (question, answer) in pairs {
        let turn = journal.next_turn(session).unwrap();
        let outcome = Outcome {
            messages: vec![text_message(Role::Assistant, answer)],
            steps: Vec::new(),
            ended: Ended::Stopped(StopReason::End),
            compacted: None,
        };
        journal
            .append(turn, &[text_message(Role::User, question)], &outcome, 1_000)
            .unwrap();
    }
}

/// A gateway with `script` and a started engine in a fresh directory.
pub(crate) fn setup(script: Vec<Answer>) -> (FakeGateway, Scratch, Engine) {
    let fake = FakeGateway::start(script);
    let dir = Scratch::new();
    let config = config(&dir.0, fake.socket(), &dir.path("c6.sock"));
    let engine = start(&dir.0, &config);
    (fake, dir, engine)
}

/// One answer as read from the wire.
pub(crate) struct Response {
    pub(crate) status: u16,
    pub(crate) head: String,
    pub(crate) body: Vec<u8>,
}

/// Sends `raw` on a fresh connection and reads the answer up to the end of the stream.
pub(crate) fn exchange(socket: &Path, raw: &[u8]) -> Response {
    let request = String::from_utf8_lossy(raw);
    let call = request.lines().next().unwrap_or_default();
    let body = request.split_once("\r\n\r\n").map_or("", |(_, body)| body);
    parse(&answer(connect(socket, raw), &format!("{call} {body}")))
}

/// Sends `raw` on a fresh connection whose reads wait at most [`LIVENESS`].
pub(crate) fn connect(socket: &Path, raw: &[u8]) -> UnixStream {
    let mut stream = UnixStream::connect(socket).unwrap();
    stream.set_read_timeout(Some(LIVENESS)).unwrap();
    stream.write_all(raw).unwrap();
    stream
}

/// The bytes of `stream` up to its end, failing by the name of `call` past [`LIVENESS`].
fn answer(mut stream: UnixStream, call: &str) -> Vec<u8> {
    let mut answer = Vec::new();
    if let Err(e) = stream.read_to_end(&mut answer) {
        panic!("no answer to {call} within the liveness ceiling {LIVENESS:?}: {e}");
    }
    answer
}

/// The answer to `raw`, which the server refuses before reading its last byte: closing with
/// unread bytes resets the stream after the answer.
pub(crate) fn exchange_refused(socket: &Path, raw: &[u8]) -> Response {
    let mut stream = connect(socket, raw);
    let mut answer = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => return parse(&answer),
            Err(_) if !answer.is_empty() => return parse(&answer),
            Ok(n) => answer.extend_from_slice(&chunk[..n]),
            Err(e) => panic!("read: {e}"),
        }
    }
}

pub(crate) fn parse(answer: &[u8]) -> Response {
    let end = answer
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .unwrap_or_else(|| panic!("no head in {:?}", String::from_utf8_lossy(answer)));
    let head = String::from_utf8(answer[..end].to_vec()).unwrap();
    let status = head[9..12].parse().unwrap();
    let body = answer[end + 4..].to_vec();
    let length = format!("\r\nContent-Length: {}\r\n", body.len());
    assert!(head.starts_with("HTTP/1.1 "), "{head}");
    assert!(
        head.contains("\r\nContent-Type: application/json\r\n"),
        "{head}"
    );
    assert!(
        head.contains(&length),
        "exactly the body, then the end: {head}"
    );
    assert!(head.ends_with("\r\nConnection: close"), "{head}");
    Response { status, head, body }
}

pub(crate) fn request(method: &str, body: &[u8]) -> Vec<u8> {
    let mut raw = format!(
        "POST /v1/{method} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    raw.extend_from_slice(body);
    raw
}

pub(crate) fn post(socket: &Path, method: &str, body: &Value) -> Response {
    exchange(socket, &request(method, body.to_string().as_bytes()))
}

pub(crate) fn ok(response: &Response) -> &[u8] {
    assert_eq!(
        response.status,
        200,
        "{}",
        String::from_utf8_lossy(&response.body)
    );
    &response.body
}

pub(crate) fn submit(socket: &Path, body: &Value) -> SubmitTurnResponse {
    serde_json::from_slice(ok(&post(socket, "submit_turn", body))).unwrap()
}

pub(crate) fn prompt(socket: &Path, session: &str, prompt: &str) -> String {
    let answer = submit(socket, &json!({"session": session, "prompt": prompt}));
    assert!(answer.accepted);
    answer.turn.unwrap()
}

pub(crate) fn status(socket: &Path, session: &str, turn: Option<&str>) -> SessionStatus {
    let mut body = json!({"session": session});
    if let Some(turn) = turn {
        body["turn"] = turn.into();
    }
    serde_json::from_slice(ok(&post(socket, "status", &body))).unwrap()
}

pub(crate) fn report(socket: &Path, session: &str, turn: &str) -> TurnReport {
    status(socket, session, Some(turn)).turn.unwrap()
}

pub(crate) fn interrupt(socket: &Path, session: &str) -> InterruptResponse {
    serde_json::from_slice(ok(&post(socket, "interrupt", &json!({"session": session})))).unwrap()
}

pub(crate) fn is_idle(socket: &Path) -> IdleStatus {
    serde_json::from_slice(ok(&post(socket, "is_idle", &json!({})))).unwrap()
}

/// The report of `turn` once it has ended, waiting at most 10 s.
pub(crate) fn ended(socket: &Path, session: &str, turn: &str) -> TurnReport {
    until_ended(turn, || report(socket, session, turn))
}

/// The first report `read` gives of `turn` in state `ended`, polling at most 10 s.
pub(crate) fn until_ended(turn: &str, mut read: impl FnMut() -> TurnReport) -> TurnReport {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let report = read();
        if report.state == TurnState::Ended {
            return report;
        }
        assert!(Instant::now() < deadline, "{turn} did not end: {report:?}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

pub(crate) fn inject(socket: &Path, event_id: &str, attempt: u64) -> InjectResponse {
    let body = json!({
        "event_id": event_id,
        "kind": "task_result",
        "prompt": format!("RESULT of {event_id}."),
        "lease": "0123abcd",
        "attempt": attempt,
    });
    serde_json::from_slice(ok(&post(socket, "inject", &body))).unwrap()
}

pub(crate) fn set_route(socket: &Path, session: &str, route: &str) -> RouteSet {
    let body = json!({"session": session, "route": route});
    serde_json::from_slice(ok(&post(socket, "set_route", &body))).unwrap()
}

/// The raw `turn_events` request for the events of `turn` of `session` after `after`.
pub(crate) fn events_request(session: &str, turn: &str, after: u64) -> Vec<u8> {
    let body = json!({"session": session, "turn": turn, "after": after});
    request("turn_events", body.to_string().as_bytes())
}

/// The page `turn_events` answers for `turn` of `session` after `after`.
pub(crate) fn turn_events(socket: &Path, session: &str, turn: &str, after: u64) -> TurnEventsPage {
    let response = exchange(socket, &events_request(session, turn, after));
    serde_json::from_slice(ok(&response)).unwrap()
}

/// The page of a `turn_events` answer read to the end of `stream`.
pub(crate) fn read_page(stream: UnixStream) -> TurnEventsPage {
    serde_json::from_slice(ok(&parse(&answer(stream, "turn_events")))).unwrap()
}

/// The state of `turn` of `session` once it is over (`ended`, `dropped` or `unknown`), read on
/// `turn_events`, which answers as the turn appends an event or ends.
pub(crate) fn until_over(socket: &Path, session: &str, turn: &str) -> TurnState {
    let mut after = 0;
    loop {
        let page = turn_events(socket, session, turn, after);
        if matches!(
            page.state,
            TurnState::Ended | TurnState::Dropped | TurnState::Unknown
        ) {
            return page.state;
        }
        after += page.events.len() as u64;
    }
}

/// Every event of `turn` of `session` once it is over, read on `turn_events` as
/// [`until_over`] reads them.
pub(crate) fn events_until_over(socket: &Path, session: &str, turn: &str) -> Vec<TurnEvent> {
    let mut events = Vec::new();
    loop {
        let page = turn_events(socket, session, turn, events.len() as u64);
        events.extend(page.events);
        if matches!(
            page.state,
            TurnState::Ended | TurnState::Dropped | TurnState::Unknown
        ) {
            return events;
        }
    }
}

/// Holds `inbox_turns` for `session` on a fresh connection; the server registers the hold before
/// it serves a later connection.
pub(crate) fn hold_inbox(socket: &Path, session: &str) -> UnixStream {
    let body = json!({"session": session});
    connect(socket, &request("inbox_turns", body.to_string().as_bytes()))
}

/// The `inbox_turns` answer read to the end of `stream`.
pub(crate) fn read_inbox(stream: UnixStream) -> InboxTurns {
    serde_json::from_slice(ok(&parse(&answer(stream, "inbox_turns")))).unwrap()
}

/// Makes the owner session free for an `inject`: its key gets a session in the journal and a
/// held `inbox_turns`, returned.
pub(crate) fn open_inbox(socket: &Path) -> UnixStream {
    set_route(socket, OWNER, "main");
    hold_inbox(socket, OWNER)
}

pub(crate) fn report_delivery(socket: &Path, session: &str, turn: &str, delivery: &str) -> Ack {
    let body = json!({"session": session, "turn": turn, "delivery": delivery});
    serde_json::from_slice(ok(&post(socket, "report_delivery", &body))).unwrap()
}

/// A turn that ended with `outcome` and left nothing else.
pub(crate) fn ending(outcome: TurnOutcome) -> Ending {
    Ending {
        outcome,
        line: None,
        answer: None,
        reactions: Vec::new(),
        resets_at: None,
        tools_ran: None,
        signals: None,
        idle_compaction: None,
    }
}

/// A server whose turns `runner` runs, over a journal in `dir`, that serves peers of `uid` with
/// `timeout`.
pub(crate) fn server_with(
    dir: &Scratch,
    runner: Arc<dyn Runner>,
    uid: u32,
    timeout: Duration,
) -> Server {
    let path = dir.path("journal.sqlite3");
    let writer = Writer::open(&path).unwrap();
    Server::new(
        (writer, Journal::open_read_only(&path).unwrap()),
        runner,
        (OWNER.to_owned(), "main".to_owned()),
        uid,
        timeout,
    )
}

/// Serves `sent` on one end of a socketpair while the other end reads; the raw answer and how
/// long serving took.
pub(crate) fn serve_pair(server: &Server, sent: &[u8]) -> (Vec<u8>, Duration) {
    let (mut client, end) = UnixStream::pair().unwrap();
    client.write_all(sent).unwrap();
    std::thread::scope(|scope| {
        let reader = scope.spawn(move || {
            let mut answer = Vec::new();
            client.read_to_end(&mut answer).unwrap();
            answer
        });
        let started = Instant::now();
        server.serve(&end);
        let elapsed = started.elapsed();
        drop(end);
        (reader.join().unwrap(), elapsed)
    })
}

/// The answer `server` gives to `method` with `body` on a socketpair.
pub(crate) fn call_server(server: &Server, method: &str, body: &Value) -> Response {
    let (raw, _) = serve_pair(server, &request(method, body.to_string().as_bytes()));
    parse(&raw)
}
