//! Helpers shared by the `paseka-core` integration tests: owner-only scratch roots, hex and
//! packet signing, the golden fixture paths, the `serve` daemon, an in-process inbox, the
//! fake's test packages, the goal nudges' quiet window, the builders of synthetic goals and of a
//! host reminding of them, and a host's client socket with its requests.

// Each test crate compiles this module and uses only a subset of it.
#![allow(dead_code)]

pub(crate) mod checks;
pub(crate) mod daemon;
pub(crate) mod http;
pub(crate) mod inbox;
pub(crate) mod packages;

use std::fmt::Write as _;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use hmac::{Hmac, KeyInit, Mac};
use paseka_contracts::generated::c12::Refusal;
use paseka_contracts::plugin_client::{
    AimOfferItem, ClientOp, ClientRequest, ClientResponse, GoalOfferEntry,
};
use paseka_core::inbox::{EventRow, canonical};
use paseka_core::plugins::aims::{
    Actor, Aims, By, Cause, JOURNAL_LIMIT, NewAim, NewEntry, State, Step, Who,
};
use paseka_core::plugins::{Host, client};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sha2::Sha256;

/// Test key of `contracts/fixtures/README.md`, the key of the golden databases.
pub(crate) const GOLDEN_KEY_HEX: &str =
    "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

/// A fresh 0700 directory, removed on drop. `root()` is a path inside it that does not
/// exist yet.
pub(crate) struct Scratch(pub(crate) PathBuf);

impl Scratch {
    /// Under the temp dir, or under `/tmp` when the temp dir path leaves too little of the
    /// 107 bytes a socket path may have.
    pub(crate) fn new() -> Self {
        let temp = std::env::temp_dir();
        if temp.as_os_str().len() <= 48 {
            Self::under(&temp)
        } else {
            Self::under(Path::new("/tmp"))
        }
    }

    /// A new directory named by the pid, the start time of this test binary and a counter,
    /// so concurrent runs on one host never share it even when a pid is reused.
    pub(crate) fn under(base: &Path) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        static STARTED: OnceLock<u128> = OnceLock::new();
        let started = STARTED.get_or_init(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock after the epoch")
                .as_nanos()
        });
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = base.join(format!("paseka-it-{}-{started}-{n}", std::process::id()));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .expect("scratch dir");
        Self(dir)
    }

    pub(crate) fn root(&self) -> PathBuf {
        self.0.join("inbox")
    }

    pub(crate) fn socket(&self) -> PathBuf {
        self.0.join("s")
    }

    /// The root created 0700 with `producer.key` holding `key`.
    pub(crate) fn root_with_key(&self, key: &[u8]) -> PathBuf {
        let root = self.root();
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&root)
            .expect("root");
        write_mode(&root.join("producer.key"), key, 0o600);
        root
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The Unix time of the system clock.
pub(crate) fn unix_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after the epoch")
        .as_secs_f64()
}

/// `bytes` as UTF-8 text.
pub(crate) fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).expect("UTF-8")
}

/// The one stderr line of a refused run with exit `code`, and that stdout is empty.
pub(crate) fn refusal(out: &Output, code: i32) -> String {
    let stderr = text(&out.stderr);
    assert_eq!(out.status.code(), Some(code), "{stderr}");
    assert!(out.stdout.is_empty(), "{}", text(&out.stdout));
    assert_eq!(stderr.matches('\n').count(), 1, "{stderr}");
    assert!(stderr.ends_with('\n'), "{stderr}");
    stderr
}

pub(crate) fn write_mode(path: &Path, bytes: &[u8], mode: u32) {
    fs::write(path, bytes).expect("write");
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("chmod");
}

pub(crate) fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).expect("hex"))
        .collect()
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut out, b| {
        write!(out, "{b:02x}").expect("write to String");
        out
    })
}

/// The packet `body` with `mac` computed over its canonical JSON under `key`.
pub(crate) fn sign(key: &[u8], body: &Value) -> Value {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("hmac key");
    mac.update(&canonical(body).expect("canonical"));
    let tag = hex(&mac.finalize().into_bytes());
    let mut packet = body.clone();
    packet["mac"] = Value::String(tag);
    packet
}

/// A file of `contracts/fixtures/c1/golden`.
pub(crate) fn golden(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../contracts/fixtures/c1/golden")
        .join(name)
}

/// The `rows` of a golden `rows.*.json`.
pub(crate) fn golden_rows(name: &str) -> Vec<Value> {
    let rows: Value =
        serde_json::from_slice(&fs::read(golden(name)).expect("rows file")).expect("json");
    rows["rows"].as_array().expect("rows").clone()
}

/// The column values of `row` as the public API returns them, a blob as lowercase hex.
pub(crate) fn api_values(row: &EventRow) -> Value {
    json!({
        "id": row.id,
        "packet": hex(&row.packet),
        "digest": row.digest,
        "status": row.status,
        "attempts": row.attempts,
        "lease": row.lease,
        "lease_until": row.lease_until,
        "available": row.available,
        "session_id": row.session_id,
        "outcome": row.outcome,
        "created": row.created,
    })
}

/// The column values of a golden row, without their SQLite types.
pub(crate) fn golden_values(row: &Value) -> Value {
    let values = row
        .as_object()
        .expect("row")
        .iter()
        .map(|(column, cell)| (column.clone(), cell["value"].clone()))
        .collect();
    Value::Object(values)
}

/// The time of the goals' tests, Unix seconds.
pub(crate) const AIM_AT: i64 = 1_900_000_000;

/// A goals' store in a scratch directory of its own.
pub(crate) struct AimStore {
    pub(crate) dir: Scratch,
    pub(crate) path: PathBuf,
    pub(crate) store: Aims,
}

/// A new goals' store whose journals keep `limit` entries.
pub(crate) fn aim_store(limit: usize) -> AimStore {
    let dir = Scratch::new();
    let path = dir.0.join("aims.sqlite");
    let store = Aims::open(&path, limit).expect("open the goals' store");
    AimStore { dir, path, store }
}

impl AimStore {
    /// The same file closed and opened again with `limit`.
    pub(crate) fn reopen(self, limit: usize) -> Self {
        let Self { dir, path, store } = self;
        drop(store);
        let store = Aims::open(&path, limit).expect("reopen the goals' store");
        Self { dir, path, store }
    }

    /// The bytes of the store's file.
    pub(crate) fn bytes(&self) -> Vec<u8> {
        fs::read(&self.path).expect("read the goals' store")
    }
}

/// A synthetic open goal with `gist`, and no step, due day or link.
pub(crate) fn aim(gist: &str) -> NewAim<'_> {
    NewAim {
        gist,
        done_when: "a synthetic confirmation arrives",
        next_step: None,
        due: None,
        links: &[],
        state: State::Open,
    }
}

/// A goal `gist` created `minute` minutes after [`AIM_AT`], due `due`, with the step `step`, then
/// moved to `state`; answers its id.
pub(crate) fn goal(
    store: &mut Aims,
    gist: &str,
    state: State,
    due: Option<&str>,
    step: Option<(&str, Who)>,
    minute: i64,
) -> i64 {
    let step = step.map(|(text, who)| Step {
        text: text.to_owned(),
        who,
    });
    let new = NewAim {
        due,
        next_step: step.as_ref(),
        state: if state == State::Draft {
            State::Draft
        } else {
            State::Open
        },
        ..aim(gist)
    };
    let by = By::Actor(Actor::Owner);
    let id = store
        .create(&new, &cause(by, "the user set it", minute), None)
        .expect("create the goal")
        .id;
    if !matches!(state, State::Open | State::Draft) {
        let letter = mail(u32::try_from(id).expect("a small id"));
        let by = By::Source(&letter);
        store
            .set_state(id, state, &cause(by, "the letter says so", minute + 1))
            .expect("set the goal's state");
    }
    id
}

/// The source of the synthetic letter `n` of the mail connector.
pub(crate) fn mail(n: u32) -> String {
    format!("mail:message:<{n}@example.test>")
}

/// The source of the user's synthetic chat message `n`.
pub(crate) fn chat(n: u32) -> String {
    format!("chat:owner:{n}")
}

/// A cause by `by` for `reason`, `minute` minutes after [`AIM_AT`].
pub(crate) fn cause<'a>(by: By<'a>, reason: &'a str, minute: i64) -> Cause<'a> {
    Cause {
        by,
        reason,
        at: AIM_AT + minute * 60,
    }
}

/// A journal entry of `text` from `source`, `minute` minutes after [`AIM_AT`].
pub(crate) fn entry<'a>(text: &'a str, source: Option<&'a str>, minute: i64) -> NewEntry<'a> {
    NewEntry {
        text,
        source,
        at: AIM_AT + minute * 60,
    }
}

/// Seconds of a day.
pub(crate) const DAY: i64 = 86_400;

/// An `engine.day_start` that puts the logical day's start `minutes` before `t` (UTC, the tests'
/// zone): a negative value puts the next boundary `-minutes` after it.
pub(crate) fn day_start_before(t: i64, minutes: i64) -> u32 {
    let minute = t.rem_euclid(DAY) / 60;
    u32::try_from((minute - minutes).rem_euclid(1_440)).expect("a minute of the day")
}

/// Sets the quiet window so that `t` is `elapsed` minutes into a waking window of `waking`
/// minutes.
pub(crate) fn waking_at(host: &Host, t: i64, elapsed: i64, waking: i64) {
    let minute = i64::from(host.moment(t).minute);
    let hhmm = |m: i64| {
        let m = m.rem_euclid(1_440);
        format!("{:02}:{:02}", m / 60, m % 60)
    };
    // Each end set apart from the other first: the two may never be equal.
    host.set_core_setting("quiet_start", "", "en")
        .expect("quiet_start");
    host.set_core_setting("quiet_end", "", "en")
        .expect("quiet_end");
    let (start, end) = (hhmm(minute - elapsed + waking), hhmm(minute - elapsed));
    if end == "01:00" {
        host.set_core_setting("quiet_start", &start, "en")
            .expect("quiet_start");
        host.set_core_setting("quiet_end", &end, "en")
            .expect("quiet_end");
    } else {
        host.set_core_setting("quiet_end", &end, "en")
            .expect("quiet_end");
        host.set_core_setting("quiet_start", &start, "en")
            .expect("quiet_start");
    }
}

/// Moves the day `plugin` was turned on before today, as if it had been on since an earlier day:
/// its goals take part in today's nudges (ADR-0143, amendment of 2026-12-06).
pub(crate) fn turned_on_before_today(host: &Host, plugin: &str) {
    let moved = rusqlite::Connection::open(host.settings().state.join("host.sqlite"))
        .expect("the registry")
        .execute(
            "UPDATE core_state SET value = '2000-01-01' WHERE key = ?1",
            [format!("goal_nudges.turned_on.{plugin}")],
        )
        .expect("turned on");
    assert_eq!(moved, 1, "{plugin} was never turned on");
}

/// A host over a scratch install in `scratch` and a second handle of its goals' store. The
/// logical day of `t` started six hours before it, `t` is an hour into a waking window of 15
/// hours, and the install holds the product `fake`, off, whose `[goals]` tool `fake_goals`
/// answers the items of [`stage_goal_gap`].
pub(crate) fn aim_host(scratch: &Scratch, t: i64) -> (Host, Aims) {
    let settings = paseka_core::plugins::Settings {
        day_start: day_start_before(t, 360),
        ..packages::settings(scratch)
    };
    let toml = packages::head("fake", "product")
        + &packages::tool("fake_goals", "read")
        + "\n[goals]\ntool = \"fake_goals\"\n";
    packages::write_package(&settings.dir, "fake", &toml);
    let host = Host::open(settings).expect("the host");
    waking_at(&host, t, 60, 900);
    let store = Aims::open(&host.settings().state.join("aims.sqlite"), JOURNAL_LIMIT)
        .expect("the host's goals' store");
    (host, store)
}

/// The product `fake` of [`aim_host`] answers one goal of its own behind: 0 of 10 steps today,
/// without pace, a gap at any waking moment.
pub(crate) fn stage_goal_gap(scratch: &Scratch) {
    let store = scratch.0.join("state").join("fake");
    fs::create_dir_all(&store).expect("the store of fake");
    let item = json!({
        "id": "steps", "label": "steps", "period": "day", "unit": "", "value": 0.0,
        "min": 10.0, "state": "under", "remaining": 10.0, "pace": false
    });
    fs::write(store.join("goals.json"), json!([item]).to_string()).expect("goals.json");
}

/// The id of the offer `host`'s `goals_context` gives at `at` and the core goal it holds first.
pub(crate) fn offered_aim(host: &Host, at: i64) -> (String, AimOfferItem) {
    let context = host.goals_context(at, "en");
    let offer = context
        .offer
        .unwrap_or_else(|| panic!("no offer at {at}: {:?}", context.none));
    let goal = offer
        .items
        .first()
        .and_then(GoalOfferEntry::aim)
        .cloned()
        .unwrap_or_else(|| panic!("no goal first in {offer:?}"));
    (offer.id, goal)
}

/// Serves the client socket of a host over `scratch`'s packages on a thread of its own; answers
/// the socket.
pub(crate) fn serve(scratch: &Scratch) -> PathBuf {
    let settings = packages::settings(scratch);
    let socket = settings.socket.clone();
    let listener = client::bind(&socket).expect("bind the client socket");
    let host = Arc::new(Host::open(settings).expect("the host"));
    thread::spawn(move || client::serve(&host, &listener));
    socket
}

/// The host's answer at `socket` to the raw request `line`.
pub(crate) fn ask(socket: &Path, line: &str) -> ClientResponse {
    let mut stream = UnixStream::connect(socket).expect("connect to the client socket");
    stream
        .write_all(format!("{line}\n").as_bytes())
        .expect("send the request");
    let mut answer = String::new();
    BufReader::new(&stream)
        .read_line(&mut answer)
        .expect("read the answer");
    serde_json::from_str(&answer).expect("a ClientResponse")
}

/// A client request of `op` about `plugin`, without any other field.
pub(crate) fn client_request(op: ClientOp, plugin: Option<&str>) -> ClientRequest {
    ClientRequest {
        op,
        lang: None,
        plugin: plugin.map(str::to_owned),
        enabled: None,
        view: None,
        tool: None,
        args: None,
        key: None,
        value: None,
        valid_from: None,
        offer_id: None,
        used: None,
        connector: None,
        kind: None,
        command: None,
        dashboard: None,
        session: None,
        state: None,
        code: None,
        confirm: None,
        from: None,
        to: None,
        aim: None,
        cause: None,
        goal: None,
        edit: None,
        entry: None,
        people: None,
    }
}

/// [`serve`] over an empty install in `scratch`, and a second handle of the host's goals' store
/// whose journals keep `limit` entries.
pub(crate) fn aim_socket(scratch: &Scratch, limit: usize) -> (PathBuf, Aims) {
    let socket = serve(scratch);
    let path = packages::settings(scratch).state.join("aims.sqlite");
    let store = Aims::open(&path, limit).expect("the host's goals' store");
    (socket, store)
}

/// The result of the host's answer at `socket` to `request`, which must succeed, as a `T`.
pub(crate) fn aim_ok<T: DeserializeOwned>(socket: &Path, request: &Value) -> T {
    let answer = ask(socket, &request.to_string());
    assert!(answer.ok, "{request}: {:?}", answer.refusal);
    serde_json::from_value(answer.result.expect("a result")).expect("the op's answer type")
}

/// The refusal of the host's answer at `socket` to `request`, which must be refused.
pub(crate) fn aim_refused(socket: &Path, request: &Value) -> Refusal {
    let answer = ask(socket, &request.to_string());
    assert!(!answer.ok, "{request}: {:?}", answer.result);
    answer.refusal.expect("a refusal")
}

/// The wire cause of a write by the agent for `reason`.
pub(crate) fn agent_cause(reason: &str) -> Value {
    json!({"actor": "agent", "reason": reason})
}

/// An `aim_create` request of a synthetic goal `gist` in `state` with `extra` fields of the goal.
pub(crate) fn create_request(gist: &str, state: &str, extra: &Value) -> Value {
    let mut goal = json!({"gist": gist, "done_when": "a synthetic confirmation arrives"});
    let fields = extra.as_object().expect("the goal's extra fields").clone();
    goal.as_object_mut().expect("the goal").extend(fields);
    json!({"op": "aim_create", "goal": goal, "state": state,
           "cause": agent_cause("the agent found it")})
}
