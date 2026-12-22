//! `paseka-feedback` end to end on a synthetic journal: collect, signals, marks, the batch and its
//! consent, export, bug reports (ADR-0127, ADR-0131).

#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_wrap,
    clippy::too_many_lines,
    clippy::unwrap_used,
    clippy::needless_pass_by_value,
    clippy::similar_names,
    reason = "synthetic times in a test"
)]

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use paseka_feedback::batch::{self, Answer};
use paseka_feedback::config::Settings;
use paseka_feedback::spool::{self, Mark};
use paseka_feedback::store::Store;
use paseka_feedback::{collect, journal, report, time};
use serde_json::{Value, json};

/// 2026-11-30 12:00 UTC.
const NOON: i64 = 20_787 * time::DAY_MS + 12 * 3_600_000;

fn fresh(name: &str) -> (PathBuf, Settings) {
    let dir = std::env::temp_dir().join(format!("paseka-feedback-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let mut s = Settings::defaults(dir.join("feedback"));
    s.events = Some(dir.join("events.ndjson"));
    // No test reaches the network: the upload tests set a loopback fake intake.
    s.endpoint = None;
    (dir, s)
}

fn append(path: &Path, lines: &[Value]) {
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    for l in lines {
        writeln!(f, "{l}").unwrap();
    }
}

/// The journal lines of one turn at `at_ms` (seconds in the journal), with a canary MCP server,
/// an owner route alias and fields no projection keeps.
fn turn(session: u64, n: u64, at_ms: i64, end: Value, tools: &[(&str, bool)]) -> Vec<Value> {
    let at = at_ms as f64 / 1000.0;
    let mut out = vec![json!({
        "v": 1, "at": at, "kind": "turn", "session": session, "turn": n,
        "route": "canary-route-alias", "input_chars": 140, "images": 0,
        "key": "agent:main:telegram:dm:42", "prompt": "CANARY-PROMPT-TEXT"
    })];
    out.push(json!({
        "v": 1, "at": at + 1.0, "kind": "request", "session": session, "turn": n,
        "ms": 900, "usage": {"input": 1000, "output": 50, "cache_read": 0, "cache_write": 0},
        "route": {"vendor": "example-vendor", "model": "example-model", "login_label": "CANARY-LOGIN"}
    }));
    for (name, is_error) in tools {
        out.push(json!({
            "v": 1, "at": at + 2.0, "kind": "tool", "session": session, "turn": n,
            "name": name, "ms": 120, "is_error": is_error, "args": "CANARY-ARGS"
        }));
    }
    let mut end_line = json!({"v": 1, "at": at + 3.0, "kind": "turn_end", "session": session, "turn": n, "steps": 2});
    for (k, v) in end.as_object().unwrap() {
        end_line[k] = v.clone();
    }
    out.push(end_line);
    out
}

fn ok_end() -> Value {
    json!({"end": "stopped", "stop": "end"})
}

fn case_signals(store: &Store) -> Vec<(i64, Vec<String>)> {
    let ids: Vec<i64> = {
        let mut st = store
            .conn
            .prepare("SELECT turn FROM \"case\" ORDER BY turn")
            .unwrap();
        st.query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    ids.into_iter()
        .map(|id| (id, collect::signals_of(&store.conn, id).unwrap()))
        .collect()
}

#[test]
fn collect_is_idempotent_and_follows_the_rotation() {
    let (dir, s) = fresh("rotation");
    let events = s.events.clone().unwrap();
    append(
        &events,
        &turn(1, 1, NOON, ok_end(), &[("read_file", false)]),
    );
    append(
        &events,
        &turn(
            1,
            2,
            NOON + 60_000,
            json!({"end": "error", "error": "timeout"}),
            &[],
        ),
    );
    let mut store = Store::open(&s.dir).unwrap();
    let first = collect::collect(&mut store, &s, NOON + 120_000).unwrap();
    assert_eq!(first.cases, 1);
    let again = collect::collect(&mut store, &s, NOON + 120_000).unwrap();
    assert_eq!((again.lines, again.cases), (0, 0));
    // The engine rotates: the rest of the old file, then the new one.
    append(
        &events,
        &turn(1, 3, NOON + 180_000, json!({"end": "max_steps"}), &[]),
    );
    fs::rename(&events, journal::rotated(&events)).unwrap();
    append(
        &events,
        &turn(
            1,
            4,
            NOON + 240_000,
            ok_end(),
            &[("terminal", true), ("terminal", false)],
        ),
    );
    let third = collect::collect(&mut store, &s, NOON + 300_000).unwrap();
    assert_eq!(third.cases, 2);
    let cases = case_signals(&store);
    let names: Vec<Vec<String>> = cases.iter().map(|c| c.1.clone()).collect();
    assert_eq!(
        names,
        [
            vec!["turn_failed"],
            vec!["turn_failed"],
            vec!["tools_failed"]
        ]
    );
    let turns: i64 = store
        .conn
        .query_row("SELECT count(*) FROM turn", [], |r| r.get(0))
        .unwrap();
    assert_eq!(turns, 4);
    drop(store);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn engine_fields_give_slow_rephrased_stopped_and_reset() {
    let (dir, s) = fresh("fields");
    let events = s.events.clone().unwrap();
    let mut first = turn(
        2,
        1,
        NOON,
        json!({"end": "stopped", "first_visible_ms": 31_000, "total_ms": 40_000}),
        &[],
    );
    first[0]["queue_ms"] = json!(15);
    append(&events, &first);
    let mut second = turn(2, 2, NOON + 60_000, ok_end(), &[]);
    second[0]["similar_to_previous"] = json!(true);
    second[0]["gap_s"] = json!(20);
    append(&events, &second);
    append(
        &events,
        &[
            json!({"v": 1, "at": (NOON + 62_000) as f64 / 1000.0, "kind": "interrupt", "session": 2, "turn": 2}),
        ],
    );
    append(
        &events,
        &[json!({"v": 1, "at": (NOON + 100_000) as f64 / 1000.0, "kind": "reset", "gap_s": 30})],
    );
    let mut store = Store::open(&s.dir).unwrap();
    collect::collect(&mut store, &s, NOON + 200_000).unwrap();
    let cases = case_signals(&store);
    assert_eq!(cases[0].1, ["rephrased", "slow"]);
    assert_eq!(cases[1].1, ["reset_after_reply", "stopped"]);
    drop(store);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_mark_goes_through_the_spool_into_a_case_and_a_positive_one_cancels() {
    let (dir, s) = fresh("marks");
    let events = s.events.clone().unwrap();
    append(
        &events,
        &turn(
            3,
            1,
            NOON,
            json!({"end": "stopped", "first_visible_ms": 99_000}),
            &[],
        ),
    );
    append(&events, &turn(3, 2, NOON + 60_000, ok_end(), &[]));
    let mark = |id: &str, at: i64, kind: &str, comment: Option<&str>| Mark {
        id: id.to_owned(),
        at_ms: at,
        kind: kind.to_owned(),
        turn: None,
        comment: comment.map(str::to_owned),
    };
    spool::write(
        &s.spool(),
        &mark("m1", NOON + 30_000, "reaction_positive", None),
    )
    .unwrap();
    spool::write(
        &s.spool(),
        &mark("m2", NOON + 90_000, "bug", Some("it forgot my list")),
    )
    .unwrap();
    let mut store = Store::open(&s.dir).unwrap();
    let o = collect::collect(&mut store, &s, NOON + 120_000).unwrap();
    assert_eq!(o.marks, 2);
    assert_eq!(spool::list(&s.spool()).len(), 0);
    let cases = case_signals(&store);
    assert_eq!(cases.len(), 1, "{cases:?}");
    assert_eq!(cases[0].1, ["bug"]);
    let comment: String = store
        .conn
        .query_row("SELECT comment FROM \"case\"", [], |r| r.get(0))
        .unwrap();
    assert_eq!(comment, "it forgot my list");
    drop(store);
    fs::remove_dir_all(dir).unwrap();
}

fn store_with_cases(name: &str) -> (PathBuf, Settings, Store) {
    let (dir, s) = fresh(name);
    let events = s.events.clone().unwrap();
    append(
        &events,
        &turn(
            4,
            1,
            NOON,
            json!({"end": "error", "error": "timeout"}),
            &[
                ("mcp__canary-bank-server__list_accounts", true),
                ("canary_own_tool", false),
            ],
        ),
    );
    append(
        &events,
        &turn(4, 2, NOON + 60_000, ok_end(), &[("web_search", false)]),
    );
    spool::write(
        &s.spool(),
        &Mark {
            id: "bug1".to_owned(),
            at_ms: NOON + 5_000,
            kind: "bug".to_owned(),
            turn: None,
            comment: Some("CANARY-COMMENT call me at +44 20 7946 0958".to_owned()),
        },
    )
    .unwrap();
    let store = Store::open(&s.dir).unwrap();
    (dir, s, store)
}

#[test]
fn the_batch_carries_no_canary_and_its_consent_is_bound_to_the_bytes() {
    let (dir, s, mut store) = store_with_cases("batch");
    let built = batch::digest(&mut store, &s, NOON + 120_000)
        .unwrap()
        .unwrap();
    let text = String::from_utf8(built.bytes.clone()).unwrap();
    for canary in ["CANARY", "canary", "+44", "agent:main", "session", "login"] {
        assert!(!text.contains(canary), "{canary} in {text}");
    }
    assert!(text.contains("\"name\":\"mcp\""), "{text}");
    assert!(text.contains("\"name\":\"other\""), "{text}");
    assert!(text.contains("\"route\":\"custom\""), "{text}");
    let parsed: paseka_contracts::generated::c13::Batch =
        serde_json::from_slice(&built.bytes).unwrap();
    assert_eq!(parsed.cases.len(), 1);
    let shown = batch::find(&store.conn, &built.sha256).unwrap().unwrap();
    batch::rebuilt(&shown).unwrap();
    // Bytes changed after they were shown are refused before anything else.
    let mut edited = shown.clone();
    edited.bytes.push(b' ');
    assert!(
        batch::rebuilt(&edited)
            .unwrap_err()
            .contains("hash that was shown")
    );

    // A newer digest replaces the shown batch: the older hash is refused.
    let newer = batch::digest(&mut store, &s, NOON + 130_000)
        .unwrap()
        .unwrap();
    assert_ne!(newer.sha256, built.sha256);
    let err = batch::answer(
        &mut store,
        &built.sha256[..8],
        Answer::Approve,
        NOON + 140_000,
    )
    .unwrap_err();
    assert!(err.contains("replaced"), "{err}");
    assert!(batch::answer(&mut store, "abc", Answer::Approve, NOON).is_err());
    // A hand-edited pending batch does not pass the projection.
    let tampered = String::from_utf8(newer.bytes.clone())
        .unwrap()
        .replace("\"mcp\"", "\"mcp__x\"");
    store
        .conn
        .execute(
            "UPDATE doc SET bytes = ?1 WHERE sha256 = ?2",
            rusqlite::params![tampered.as_bytes(), newer.sha256],
        )
        .unwrap();
    assert!(batch::answer(&mut store, &newer.sha256, Answer::Approve, NOON + 140_000).is_err());
    store
        .conn
        .execute(
            "UPDATE doc SET bytes = ?1 WHERE sha256 = ?2",
            rusqlite::params![newer.bytes, newer.sha256],
        )
        .unwrap();
    // Approved, then exported byte for byte.
    batch::answer(
        &mut store,
        &newer.sha256[..12],
        Answer::Approve,
        NOON + 150_000,
    )
    .unwrap();
    let out = dir.join("batch.json");
    let (doc, path) = batch::export(&mut store, &s, None, Some(&out), NOON + 160_000).unwrap();
    assert_eq!(path, out);
    assert_eq!(fs::read(&out).unwrap(), newer.bytes);
    assert_eq!(doc.sha256, newer.sha256);
    assert_eq!(batch::sent(&store.conn).unwrap().len(), 1);
    // Its cases are not offered again.
    assert!(
        batch::digest(&mut store, &s, NOON + 170_000)
            .unwrap()
            .is_none()
    );
    drop(store);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_pending_batch_expires_after_seven_days() {
    let (dir, s, mut store) = store_with_cases("expire");
    let built = batch::digest(&mut store, &s, NOON + 120_000)
        .unwrap()
        .unwrap();
    let late = NOON + 120_000 + batch::EXPIRE_MS + 1;
    let err = batch::answer(&mut store, &built.sha256, Answer::Approve, late).unwrap_err();
    assert!(err.contains("expired"), "{err}");
    drop(store);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn no_error_texts_keeps_the_error_details_out_of_the_uploaded_report() {
    let (dir, s, mut store) = store_with_cases("no-error-texts");
    let plain = report::Input::default();
    let (_, with) = report::draft(&mut store, &s, "latest", &plain, NOON + 120_000).unwrap();
    assert!(
        !with.context.errors.is_empty(),
        "the case has no error details"
    );
    let input = report::Input {
        no_error_texts: true,
        ..Default::default()
    };
    let (doc, r) = report::draft(&mut store, &s, "latest", &input, NOON + 120_000).unwrap();
    assert!(
        r.context.errors.is_empty(),
        "error details in the report: {:?}",
        r.context.errors
    );
    let payload: serde_json::Value = serde_json::from_slice(&doc.bytes).unwrap();
    assert_eq!(payload["context"]["errors"], json!([]), "{payload}");
    drop(store);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_bug_report_is_guarded_approved_by_its_own_hash_and_links_an_issue() {
    let (dir, s, mut store) = store_with_cases("report");
    let story = dir.join("story.json");
    fs::write(
        &story,
        json!({
            "title": "Accounts were not listed",
            "expected": "A list of accounts from canary-bank-server.",
            "actual": "The tool failed; the key sk-abcdefghijklmnop was shown. Write to someone@example.org",
            "steps": ["Asked for the accounts", "The tool timed out"],
            "drafted_by": "example-vendor/example-model-mini"
        })
        .to_string(),
    )
    .unwrap();
    let input = report::Input {
        words: None,
        story: Some(serde_json::from_slice(&fs::read(&story).unwrap()).unwrap()),
        exact: vec!["canary-bank-server".to_owned()],
        window: vec![
            json!({"from": "owner", "text": "please list every account of mine at the bank right now thanks", "picked": false}),
        ],
        no_error_texts: false,
    };
    let (doc, r) = report::draft(&mut store, &s, "latest", &input, NOON + 120_000).unwrap();
    let text = String::from_utf8(doc.bytes.clone()).unwrap();
    for canary in [
        "canary-bank-server",
        "sk-abcdefghijklmnop",
        "someone@example.org",
        "7946",
        "CANARY-PROMPT",
        "CANARY-ARGS",
    ] {
        assert!(!text.contains(canary), "{canary} in {text}");
    }
    assert!(
        r.story.owner_words.contains("[removed: phone]"),
        "{:?}",
        r.story.owner_words
    );
    assert_ne!(r.context.journal.len(), 0);
    let shown = report::render(&r, &doc.sha256, paseka_feedback::config::Language::En, None);
    assert!(shown.contains("PUBLIC"), "{shown}");
    let private = report::render(
        &r,
        &doc.sha256,
        paseka_feedback::config::Language::En,
        Some("intake.example.org"),
    );
    assert!(!private.contains("PUBLIC"), "{private}");
    assert!(
        private.contains("Paseka developers' server (intake.example.org)"),
        "{private}"
    );
    let ru = report::render(
        &r,
        &doc.sha256,
        paseka_feedback::config::Language::Ru,
        Some("intake.example.org"),
    );
    assert!(ru.contains("сервер разработчиков Пасеки"), "{ru}");
    assert!(shown.contains(&format!("/feedback send {}", &doc.sha256[..8])));
    batch::answer(&mut store, &doc.sha256, Answer::Approve, NOON + 130_000).unwrap();
    let (sent, path) =
        batch::export(&mut store, &s, Some(&doc.sha256[..8]), None, NOON + 140_000).unwrap();
    assert_eq!(fs::read(path).unwrap(), doc.bytes);
    let url = report::issue_url(&sent.bytes).unwrap().unwrap();
    assert!(url.starts_with(report::ISSUE_URL), "{url}");
    assert!(url.len() <= report::ISSUE_URL_CHARS);
    assert!(url.contains("Accounts%20were%20not%20listed"), "{url}");
    drop(store);
    fs::remove_dir_all(dir).unwrap();
}

/// The built `paseka-feedback-upload`, the real network path.
fn helper() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_paseka-feedback-upload"))
}

/// One request the fake intake took.
#[derive(Debug)]
struct Taken {
    head: String,
    body: Vec<u8>,
}

/// A loopback fake intake that answers `answer(body)` to each request and sends what it took on
/// the channel; its endpoint and the channel.
fn fake_intake(
    answer: impl Fn(&[u8]) -> (u16, String) + Send + 'static,
) -> (
    paseka_feedback::config::Endpoint,
    std::sync::mpsc::Receiver<Taken>,
) {
    use std::io::Read as _;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut buf = Vec::new();
            let mut piece = [0u8; 4096];
            let end = loop {
                if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break i + 4;
                }
                let n = stream.read(&mut piece).unwrap();
                assert_ne!(n, 0);
                buf.extend_from_slice(&piece[..n]);
            };
            let head = String::from_utf8(buf[..end].to_vec()).unwrap();
            let length: usize = head
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .map(|v| v.trim().parse().unwrap())
                })
                .unwrap();
            let mut body = buf.split_off(end);
            while body.len() < length {
                let n = stream.read(&mut piece).unwrap();
                body.extend_from_slice(&piece[..n]);
            }
            let (status, text) = answer(&body);
            write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                text.len()
            )
            .unwrap();
            let _ = tx.send(Taken { head, body });
        }
    });
    let endpoint =
        paseka_feedback::config::Endpoint::parse(&format!("http://127.0.0.1:{port}/paseka-intake"))
            .unwrap()
            .unwrap();
    (endpoint, rx)
}

/// A store with one approved batch; its bytes and sha256.
fn approved_batch(name: &str) -> (PathBuf, Settings, Store, Vec<u8>, String) {
    let (dir, s, mut store) = store_with_cases(name);
    let built = batch::digest(&mut store, &s, NOON + 120_000)
        .unwrap()
        .unwrap();
    batch::answer(&mut store, &built.sha256, Answer::Approve, NOON + 130_000).unwrap();
    (dir, s, store, built.bytes, built.sha256)
}

fn state_of(store: &Store, sha: &str) -> String {
    batch::find(&store.conn, sha).unwrap().unwrap().state
}

#[test]
fn an_approved_batch_is_uploaded_byte_for_byte_and_becomes_sent() {
    use paseka_feedback::upload;
    let (dir, mut s, mut store, bytes, sha) = approved_batch("upload-ok");
    let (endpoint, taken) = fake_intake(|body| {
        let sha = paseka_feedback::sha256_hex(body);
        (
            201,
            format!("{{\"id\":\"00aa11bb22cc33dd\",\"sha256\":\"{sha}\"}}"),
        )
    });
    s.endpoint = Some(endpoint);
    // A second /feedback send of the same hash: the approval stands.
    batch::answer(&mut store, &sha[..8], Answer::Approve, NOON + 135_000).unwrap();
    let (done, failed) =
        upload::upload(&mut store, &s, Some(&sha[..8]), NOON + 140_000, helper()).unwrap();
    assert_eq!(failed, None);
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].id, "00aa11bb22cc33dd");
    let got = taken.recv().unwrap();
    assert_eq!(got.body, bytes, "the body is exactly the approved bytes");
    let head = got.head.to_ascii_lowercase();
    assert!(
        head.starts_with("post /paseka-intake/v1/batch http/1.1\r\n"),
        "{head}"
    );
    assert!(
        head.contains(&format!("x-paseka-sha256: {sha}\r\n")),
        "{head}"
    );
    assert!(
        head.contains("content-type: application/json\r\n"),
        "{head}"
    );
    assert!(head.contains("user-agent: paseka-feedback/"), "{head}");
    assert!(!head.contains("cookie"), "{head}");
    assert_eq!(state_of(&store, &sha), "sent");
    let log = batch::sent(&store.conn).unwrap();
    assert_eq!(log.len(), 1);
    assert!(
        log[0].ends_with("sent to 127.0.0.1 as 00aa11bb22cc33dd"),
        "{log:?}"
    );
    // Nothing is left to upload; a sent one is refused before any connection.
    let (done, failed) = upload::upload(&mut store, &s, None, NOON + 150_000, helper()).unwrap();
    assert!(done.is_empty() && failed.is_none());
    assert!(upload::upload(&mut store, &s, Some(&sha), NOON, helper()).is_err());
    assert!(taken.try_recv().is_err());
    drop(store);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_refused_or_wrong_answer_leaves_the_document_approved() {
    use paseka_feedback::upload;
    let (dir, mut s, mut store, _bytes, sha) = approved_batch("upload-refused");
    let answers = std::sync::Mutex::new(vec![
        (
            201,
            "{\"id\":\"00aa11bb22cc33dd\",\"sha256\":\"0000\"}".to_owned(),
        ),
        (413, "{\"error\":\"too large\"}".to_owned()),
        (500, "x".repeat(2000)),
        (200, "not json".to_owned()),
    ]);
    let (endpoint, taken) = fake_intake(move |_| answers.lock().unwrap().remove(0));
    s.endpoint = Some(endpoint);
    for expect in ["another sha256", "413", "500", "no JSON"] {
        let (done, failed) =
            upload::upload(&mut store, &s, Some(&sha), NOON + 140_000, helper()).unwrap();
        assert_eq!(done, Vec::new());
        let failed = failed.unwrap();
        assert!(failed.contains(expect), "{expect}: {failed}");
        assert!(failed.chars().count() < 400, "{failed}");
        assert_eq!(state_of(&store, &sha), "approved");
        taken.recv().unwrap();
    }
    assert_eq!(batch::sent(&store.conn).unwrap(), Vec::<String>::new());
    drop(store);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn nothing_but_an_approved_document_reaches_the_network() {
    use paseka_feedback::upload;
    let (dir, mut s, mut store) = store_with_cases("upload-pending");
    let built = batch::digest(&mut store, &s, NOON + 120_000)
        .unwrap()
        .unwrap();
    // The endpoint off: a clear refusal.
    let err = upload::upload(&mut store, &s, Some(&built.sha256), NOON, helper()).unwrap_err();
    assert!(err.contains("feedback.endpoint is off"), "{err}");
    let (endpoint, taken) = fake_intake(|_| (500, String::new()));
    s.endpoint = Some(endpoint);
    let err = upload::upload(&mut store, &s, Some(&built.sha256), NOON, helper()).unwrap_err();
    assert!(err.contains("pending"), "{err}");
    // Without a hash only approved documents go; there is none.
    let (done, failed) = upload::upload(&mut store, &s, None, NOON, helper()).unwrap();
    assert!(done.is_empty() && failed.is_none());
    // Approved, then edited in the store: refused before any connection.
    batch::answer(&mut store, &built.sha256, Answer::Approve, NOON + 130_000).unwrap();
    let mut edited = built.bytes.clone();
    edited.push(b' ');
    store
        .conn
        .execute(
            "UPDATE doc SET bytes = ?1 WHERE sha256 = ?2",
            rusqlite::params![edited, built.sha256],
        )
        .unwrap();
    assert!(upload::upload(&mut store, &s, Some(&built.sha256), NOON, helper()).is_err());
    assert!(
        taken
            .recv_timeout(std::time::Duration::from_millis(300))
            .is_err(),
        "no request reached the intake"
    );
    // With an endpoint, export writes the file and leaves the document approved for upload.
    store
        .conn
        .execute(
            "UPDATE doc SET bytes = ?1 WHERE sha256 = ?2",
            rusqlite::params![built.bytes, built.sha256],
        )
        .unwrap();
    let out = dir.join("b.json");
    let (doc, _) = batch::export(&mut store, &s, Some(&built.sha256), Some(&out), NOON).unwrap();
    assert_eq!(doc.state, "approved");
    assert_eq!(fs::read(&out).unwrap(), built.bytes);
    assert_eq!(batch::sent(&store.conn).unwrap(), Vec::<String>::new());
    drop(store);
    fs::remove_dir_all(dir).unwrap();
}

/// A money record of the finances plugin (ADR-0142 section 5, ADR-0144, eval
/// `plugin.finances.privacy`): the journal holds the tool's arguments with an amount, the owner's
/// words and a counterparty; the batch names the tool only `mcp` and holds none of them.
#[test]
fn a_finances_record_leaves_nothing_but_mcp() {
    let (dir, s) = fresh("finances");
    let events = s.events.clone().unwrap();
    let mut first = turn(
        5,
        1,
        NOON,
        json!({"end": "error", "error": "timeout"}),
        &[("mcp__plugins__finances_log", true)],
    );
    for line in &mut first {
        if line["kind"] == "tool" {
            line["args"] = json!(
                r#"{"words": "такси 98765.43 евро", "amount": "98765.43", "currency": "EUR", "counterparty": "Kafana Zlatna"}"#
            );
        }
    }
    append(&events, &first);
    append(
        &events,
        &turn(
            5,
            2,
            NOON + 60_000,
            ok_end(),
            &[("mcp__plugins__finances_month", false)],
        ),
    );
    let mut store = Store::open(&s.dir).unwrap();
    let built = batch::digest(&mut store, &s, NOON + 120_000)
        .unwrap()
        .unwrap();
    let text = String::from_utf8(built.bytes.clone()).unwrap();
    for canary in ["98765", "такси", "Kafana", "finances", "plugins"] {
        assert!(!text.contains(canary), "{canary} in {text}");
    }
    assert!(text.contains("\"name\":\"mcp\""), "{text}");
    drop(store);
    fs::remove_dir_all(dir).unwrap();
}

/// Stores in the inbox at `root` one C1 `unit_failed` event `id` with `payload`, taken at Unix
/// time `created_s`, as the inbox's `events.sqlite3` keeps it.
fn unit_failed(root: &Path, id: &str, payload: &Value, created_s: f64) {
    fs::create_dir_all(root).unwrap();
    let conn = rusqlite::Connection::open(root.join("events.sqlite3")).unwrap();
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS events (
            id TEXT PRIMARY KEY, packet BLOB NOT NULL, digest TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'pending', attempts INTEGER NOT NULL DEFAULT 0,
            lease TEXT, lease_until REAL, available REAL NOT NULL DEFAULT 0,
            session_id TEXT, outcome TEXT, created REAL NOT NULL)",
    )
    .unwrap();
    let packet = json!({
        "version": 1, "kind": "unit_failed", "id": id, "payload": payload.to_string(),
        "source_ts": created_s, "trust": "untrusted-source-data", "mac": "0".repeat(64)
    });
    conn.execute(
        "INSERT INTO events(id, packet, digest, created) VALUES(?1, ?2, ?3, ?4)",
        rusqlite::params![
            id,
            packet.to_string().into_bytes(),
            "0".repeat(64),
            created_s
        ],
    )
    .unwrap();
}

fn seconds(ms: i64) -> f64 {
    ms as f64 / 1000.0
}

/// A loopback intake no test of an offer contacts: the endpoint on, so unit reports may be built.
fn intake_on() -> Option<paseka_feedback::config::Endpoint> {
    paseka_feedback::config::Endpoint::parse("http://127.0.0.1:9/paseka-intake").unwrap()
}

/// The PO's test: a failure whose journal tail holds a name, an email, a home path and a chat id
/// gives a report with none of them, and the intake receives exactly the approved bytes.
#[test]
fn a_unit_failure_report_holds_no_personal_data_and_leaves_as_approved() {
    use paseka_feedback::config::Language;
    use paseka_feedback::{unit, upload};
    let (dir, mut s) = fresh("unit-private");
    let root = dir.join("inbox");
    let name = "Avery Testperson";
    let email = format!("avery.testperson@{}", "example.org");
    let home = ["", "home", "avery-test", "notes", "diary.txt"].join("/");
    let chat = format!("-100{}", 1_234_567_890_u64);
    let host = "canary-host-name";
    let journal = format!(
        "2026-11-30T12:00:00+00:00 paseka-garden[4242]: owner {name} <{email}> opened {home}\n\
         2026-11-30T12:00:01+00:00 paseka-garden[4242]: telegram chat {chat}: database is locked\n\
         2026-11-30T12:00:01+00:00 systemd[777]: paseka-garden.service: Failed with result 'exit-code'."
    );
    unit_failed(
        &root,
        "core:unit:paseka-garden-0a1b2c3d:exit-code:2026-11-30",
        &json!({"unit": "paseka-garden.service", "host": host, "result": "exit-code", "journal": journal}),
        seconds(NOON),
    );
    s.inbox = Some(root);
    let (endpoint, taken) = fake_intake(|body| {
        let sha = paseka_feedback::sha256_hex(body);
        (
            201,
            format!("{{\"id\":\"00aa11bb22cc33dd\",\"sha256\":\"{sha}\"}}"),
        )
    });
    s.endpoint = Some(endpoint);
    let mut store = Store::open(&s.dir).unwrap();
    let offered = unit::offer(&mut store, &s, "v0.1.0-test", NOON + 60_000).unwrap();
    assert_eq!(offered.len(), 1);
    let (doc, r) = &offered[0];
    let text = String::from_utf8(doc.bytes.clone()).unwrap();
    for private in [
        name,
        "Avery",
        "Testperson",
        "avery",
        email.as_str(),
        "example.org",
        home.as_str(),
        "home",
        "diary",
        chat.as_str(),
        "1234567890",
        "telegram",
        host,
    ] {
        assert!(!text.contains(private), "{private} in {text}");
    }
    let failure = r.context.unit.as_ref().unwrap();
    assert_eq!(
        (
            failure.unit.as_str(),
            failure.result.as_str(),
            failure.class.as_str()
        ),
        ("paseka-garden.service", "exit-code", "database_locked")
    );
    assert_eq!(r.header.install_id, None);
    assert_eq!(r.header.paseka, "v0.1.0-test");
    let shown = report::render(r, &doc.sha256, Language::En, Some("intake.example.org"));
    assert!(shown.contains("A paseka service failed."), "{shown}");
    assert!(
        shown.contains(
            "unit paseka-garden.service, result exit-code, class database_locked, signature"
        ),
        "{shown}"
    );
    assert!(shown.contains(&format!("/feedback send {}", &doc.sha256[..8])));
    let ru = report::render(r, &doc.sha256, Language::Ru, None);
    assert!(ru.contains("Служба Пасеки упала."), "{ru}");

    let approved =
        batch::answer(&mut store, &doc.sha256[..8], Answer::Approve, NOON + 70_000).unwrap();
    assert_eq!(approved.bytes, doc.bytes);
    let (done, failed) = upload::upload(
        &mut store,
        &s,
        Some(&doc.sha256[..8]),
        NOON + 80_000,
        helper(),
    )
    .unwrap();
    assert_eq!(failed, None);
    assert_eq!(done.len(), 1);
    let got = taken.recv().unwrap();
    assert_eq!(
        got.body, approved.bytes,
        "the intake receives the approved bytes"
    );
    assert!(
        got.head
            .to_ascii_lowercase()
            .starts_with("post /paseka-intake/v1/report http/1.1\r\n"),
        "{}",
        got.head
    );
    assert_eq!(state_of(&store, &doc.sha256), "sent");
    assert_eq!(report::issue_url(&approved.bytes).unwrap(), None);
    drop(store);
    fs::remove_dir_all(dir).unwrap();
}

/// One offer per signature and build: a repeat, a declined or an expired one is not offered
/// again under the same build; a new build offers it once more.
#[test]
fn a_unit_failure_is_offered_once_per_signature_and_build() {
    use paseka_contracts::generated::c14::UnitErrorClass;
    use paseka_feedback::unit;
    let (dir, mut s) = fresh("unit-dedup");
    let root = dir.join("inbox");
    let crash = |id: &str, at_ms: i64| {
        unit_failed(
            &root,
            id,
            &json!({"unit": "paseka-engine.service", "host": "h", "result": "exit-code",
                    "journal": "thread 'main' panicked at src/main.rs:1:1"}),
            seconds(at_ms),
        );
    };
    unit_failed(
        &root,
        "old",
        &json!({"unit": "paseka-tg.service", "host": "h", "result": "signal", "journal": ""}),
        seconds(NOON - batch::EXPIRE_MS - 1_000),
    );
    crash("e1", NOON);
    s.inbox = Some(root.clone());
    s.endpoint = intake_on();
    let mut store = Store::open(&s.dir).unwrap();
    let first = unit::offer(&mut store, &s, "v0.1.0-a", NOON + 1_000).unwrap();
    assert_eq!(
        first.len(),
        1,
        "the failure older than a week is not offered"
    );
    let failure = first[0].1.context.unit.clone().unwrap();
    assert_eq!(failure.class, UnitErrorClass::Panic);
    crash("e2", NOON + 2_000);
    let repeat = unit::offer(&mut store, &s, "v0.1.0-a", NOON + 3_000).unwrap();
    assert_eq!(repeat, Vec::new(), "a repeat");
    batch::answer(&mut store, &first[0].0.sha256, Answer::Reject, NOON + 4_000).unwrap();
    crash("e3", NOON + 5_000);
    let declined = unit::offer(&mut store, &s, "v0.1.0-a", NOON + 6_000).unwrap();
    assert_eq!(declined, Vec::new(), "declined");

    crash("e4", NOON + 7_000);
    let again = unit::offer(&mut store, &s, "v0.1.0-b", NOON + 8_000).unwrap();
    assert_eq!(again.len(), 1, "a new build");
    assert_eq!(again[0].1.context.unit.as_ref(), Some(&failure));
    assert_eq!(again[0].1.header.paseka, "v0.1.0-b");
    let late = NOON + 8_000 + batch::EXPIRE_MS + 1;
    let err = batch::answer(&mut store, &again[0].0.sha256, Answer::Approve, late).unwrap_err();
    assert!(err.contains("expired"), "{err}");
    crash("e5", late);
    let expired = unit::offer(&mut store, &s, "v0.1.0-b", late + 1_000).unwrap();
    assert_eq!(expired, Vec::new(), "expired");

    unit_failed(
        &root,
        "e6",
        &json!({"unit": "paseka-garden.service", "host": "h", "result": "exit-code", "journal": ""}),
        seconds(late + 2_000),
    );
    let other = unit::offer(&mut store, &s, "v0.1.0-b", late + 3_000).unwrap();
    assert_eq!(other.len(), 1, "another unit");
    drop(store);
    fs::remove_dir_all(dir).unwrap();
}

/// With `feedback.share = off` nothing is built and the inbox is not read: a broken inbox store
/// is no error until sharing is on, and then one line of the digest.
#[test]
fn with_share_off_no_unit_report_is_built_and_the_inbox_is_not_read() {
    use paseka_feedback::config::Share;
    use paseka_feedback::{text, unit};
    let (dir, mut s) = fresh("unit-off");
    let root = dir.join("inbox");
    unit_failed(
        &root,
        "e1",
        &json!({"unit": "paseka-engine.service", "host": "h", "result": "exit-code", "journal": ""}),
        seconds(NOON),
    );
    s.inbox = Some(root.clone());
    s.endpoint = intake_on();
    s.share = Share::Off;
    let mut store = Store::open(&s.dir).unwrap();
    assert_eq!(
        unit::offer(&mut store, &s, "v0.1.0-a", NOON + 1_000).unwrap(),
        Vec::new()
    );
    fs::write(root.join("events.sqlite3"), b"not a database").unwrap();
    assert_eq!(
        unit::offer(&mut store, &s, "v0.1.0-a", NOON + 2_000).unwrap(),
        Vec::new()
    );
    let docs: i64 = store
        .conn
        .query_row("SELECT count(*) FROM doc", [], |r| r.get(0))
        .unwrap();
    assert_eq!(docs, 0);
    s.share = Share::Ask;
    let out = text::digest(&mut store, &s, "v0.1.0-a", NOON + 3_000).unwrap();
    assert!(out.starts_with(text::UNIT_UNREAD), "{out}");
    assert!(out.contains("events.sqlite3"), "{out}");
    assert_eq!(out.lines().count(), 1, "{out}");
    drop(store);
    fs::remove_dir_all(dir).unwrap();
}

/// A unit report leaves only to `feedback.endpoint`: with the endpoint off, or with the issue
/// link on, a failure in the inbox builds no document and the digest offers no report.
#[test]
fn a_unit_report_is_built_only_when_it_can_leave_to_the_endpoint_alone() {
    use paseka_feedback::text;
    for issue_link in [false, true] {
        let (dir, mut s) = fresh(if issue_link {
            "unit-issue-link"
        } else {
            "unit-endpoint-off"
        });
        let root = dir.join("inbox");
        unit_failed(
            &root,
            "e1",
            &json!({"unit": "paseka-engine.service", "host": "h", "result": "exit-code", "journal": ""}),
            seconds(NOON),
        );
        s.inbox = Some(root);
        if issue_link {
            s.endpoint = intake_on();
            s.issue_link = true;
        }
        let mut store = Store::open(&s.dir).unwrap();
        let out = text::digest(&mut store, &s, "v0.1.0-a", NOON + 1_000).unwrap();
        assert_eq!(out, "nothing new to offer\n", "issue link {issue_link}");
        let docs: i64 = store
            .conn
            .query_row("SELECT count(*) FROM doc", [], |r| r.get(0))
            .unwrap();
        assert_eq!(docs, 0, "issue link {issue_link}");
        drop(store);
        fs::remove_dir_all(dir).unwrap();
    }
}

/// A malformed `unit_failed` row is passed over for good and the valid one after it is offered;
/// an inbox that cannot be read is one line beside the batch summary.
#[test]
fn a_broken_inbox_row_or_store_leaves_the_batch_summary_standing() {
    use paseka_feedback::text;
    const SUMMARY: &str = "What is inside: paseka feedback preview --json";
    let (dir, mut s, mut store) = store_with_cases("unit-broken");
    let root = dir.join("inbox");
    unit_failed(
        &root,
        "bad",
        &json!({"unit": "paseka-engine.service"}),
        seconds(NOON),
    );
    unit_failed(
        &root,
        "good",
        &json!({"unit": "paseka-garden.service", "host": "h", "result": "exit-code", "journal": ""}),
        seconds(NOON + 1_000),
    );
    s.inbox = Some(root);
    s.endpoint = intake_on();
    let out = text::digest(&mut store, &s, "v0.1.0-a", NOON + 120_000).unwrap();
    assert!(out.contains(SUMMARY), "{out}");
    assert!(
        out.contains("unit paseka-garden.service, result exit-code"),
        "{out}"
    );
    assert!(!out.contains(text::UNIT_UNREAD), "{out}");
    let reports: i64 = store
        .conn
        .query_row("SELECT count(*) FROM doc WHERE kind = 'report'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(reports, 1);
    let again = text::digest(&mut store, &s, "v0.1.0-a", NOON + 130_000).unwrap();
    assert!(again.contains(SUMMARY), "{again}");
    assert!(!again.contains("A paseka service failed."), "{again}");
    assert!(!again.contains(text::UNIT_UNREAD), "{again}");

    s.inbox = Some(dir.join("no-inbox"));
    let missing = text::digest(&mut store, &s, "v0.1.0-a", NOON + 140_000).unwrap();
    assert!(missing.contains(SUMMARY), "{missing}");
    let unread: Vec<&str> = missing
        .lines()
        .filter(|l| l.starts_with(text::UNIT_UNREAD))
        .collect();
    assert_eq!(unread.len(), 1, "{missing}");
    drop(store);
    fs::remove_dir_all(dir).unwrap();
}
