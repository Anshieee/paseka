//! `paseka-intake` on the contracts' fixtures: the routes, every refusal, idempotence, the delete
//! by install id, and a store with exact limits and counts that holds nothing but the body
//! (ADR-0137).

#![allow(clippy::unwrap_used, clippy::cast_possible_wrap, reason = "a test")]

use std::fs;
use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::Arc;

use paseka_intake::http::{Request, Response};
use paseka_intake::server::Server;
use paseka_intake::store::{DAY_S, Kind, Limits, Store, Stored};
use serde_json::Value;

/// 2026-11-30 12:00 UTC.
const NOON: i64 = 1_796_040_000;
const INSTALL: &str = "00112233445566778899aabbccddeeff";

fn fixture(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../contracts/fixtures")
        .join(name);
    fs::read(&path).unwrap()
}

/// A compact copy of `bytes` with `edit` applied.
fn edited(bytes: &[u8], edit: impl FnOnce(&mut Value)) -> Vec<u8> {
    let mut v: Value = serde_json::from_slice(bytes).unwrap();
    edit(&mut v);
    serde_json::to_vec(&v).unwrap()
}

fn batch(n: u32) -> Vec<u8> {
    edited(&fixture("c13/valid/Batch.full.json"), |v| {
        v["header"]["batch_id"] = Value::String(format!("{n:032x}"));
    })
}

fn report(n: u32) -> Vec<u8> {
    edited(&fixture("c14/valid/Report.drafted.json"), |v| {
        v["header"]["report_id"] = Value::String(format!("{n:032x}"));
    })
}

fn server(name: &str, limits: Limits) -> (PathBuf, Server) {
    let dir = std::env::temp_dir().join(format!("paseka-intake-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let store = Store::open(&dir).unwrap();
    (dir, Server::new(store, limits, Box::new(|| NOON)))
}

fn post(path: &str, body: &[u8], sha: Option<&str>) -> Request {
    let mut headers = vec![("content-length".to_owned(), body.len().to_string())];
    if let Some(sha) = sha {
        headers.push(("x-paseka-sha256".to_owned(), sha.to_owned()));
    }
    Request {
        method: "POST".to_owned(),
        path: path.to_owned(),
        headers,
        body: body.to_vec(),
    }
}

fn request(method: &str, path: &str) -> Request {
    Request {
        method: method.to_owned(),
        path: path.to_owned(),
        headers: Vec::new(),
        body: Vec::new(),
    }
}

fn json(r: &Response) -> Value {
    serde_json::from_slice(&r.body).unwrap()
}

#[test]
fn reports_and_batches_are_stored_once_and_deleted_by_install_id() {
    let (dir, s) = server("routes", Limits::default());
    let body = report(1);
    let sha = paseka_intake::sha256_hex(&body);
    let first = s.handle(&post("/v1/report", &body, Some(&sha)));
    assert_eq!(
        first.status,
        201,
        "{}",
        String::from_utf8_lossy(&first.body)
    );
    let answer = json(&first);
    assert_eq!(answer["sha256"], sha.as_str());
    let id = answer["id"].as_str().unwrap().to_owned();
    assert_eq!(id.len(), 16);
    // The same bytes again: the same id, nothing stored twice; under a front's prefix too.
    let again = s.handle(&post("/paseka-intake/v1/report", &body, None));
    assert_eq!(again.status, 200);
    assert_eq!(json(&again)["id"], id.as_str());
    let b = s.handle(&post("/v1/batch", &batch(1), None));
    assert_eq!(b.status, 201);
    // Not-drafted reports and the other valid fixtures are accepted as they are.
    let f = fixture("c14/valid/Report.not_drafted.json");
    assert_eq!(s.handle(&post("/v1/report", &f, None)).status, 201);
    let f = fixture("c13/valid/Batch.empty_day.json");
    assert_eq!(s.handle(&post("/v1/batch", &f, None)).status, 201);
    let stored = s.with_store(|st| st.get(&id).unwrap().unwrap());
    assert_eq!(stored.1, body);
    assert_eq!(stored.0.received_at, NOON);
    assert_eq!(stored.0.install_id, INSTALL);

    let health = s.handle(&request("GET", "/v1/health"));
    assert_eq!((health.status, health.body.as_slice()), (200, &b"ok\n"[..]));
    assert_eq!(s.handle(&request("GET", "/v1/report")).status, 405);
    assert_eq!(s.handle(&request("POST", "/v1/health")).status, 405);
    assert_eq!(s.handle(&request("GET", "/")).status, 404);
    assert_eq!(s.handle(&request("GET", "/v1/other")).status, 404);
    assert_eq!(
        s.handle(&request("GET", &format!("/v1/install/{INSTALL}")))
            .status,
        405
    );
    assert_eq!(
        s.handle(&request("DELETE", "/v1/install/nothex")).status,
        404
    );

    let total = s.with_store(|st| st.list(None, 0).unwrap().len());
    let mine = s.with_store(|st| {
        st.list(None, 0)
            .unwrap()
            .iter()
            .filter(|r| r.install_id == INSTALL)
            .count()
    });
    let deleted = s.handle(&request("DELETE", &format!("/x/v1/install/{INSTALL}")));
    assert_eq!(deleted.status, 200);
    assert_eq!(json(&deleted)["deleted"], mine);
    assert_eq!(
        s.with_store(|st| st.list(None, 0).unwrap().len()),
        total - mine
    );
    drop(s);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn every_refusal_stores_nothing() {
    let limits = Limits {
        reports_per_install: 2,
        batches_per_install: 1,
        anonymous_reports: 1,
        docs_per_day: 100,
        max_bytes: 1 << 20,
    };
    let (dir, s) = server("refusals", limits);
    // 422: an unknown field, an invalid fixture, not JSON, not UTF-8, another major.
    let extra = edited(&report(2), |v| v["extra"] = Value::Bool(true));
    let r = s.handle(&post("/v1/report", &extra, None));
    assert_eq!(r.status, 422);
    assert!(
        json(&r)["error"]
            .as_str()
            .unwrap()
            .contains("unknown field"),
        "{r:?}"
    );
    for f in [
        "c14/invalid/Report.extra_chat_id.json",
        "c14/invalid/Message.from_tool.json",
    ] {
        assert_eq!(
            s.handle(&post("/v1/report", &fixture(f), None)).status,
            422,
            "{f}"
        );
    }
    for f in [
        "c13/invalid/Header.extra_chat_id.json",
        "c13/invalid/Batch.extra_text.json",
    ] {
        assert_eq!(
            s.handle(&post("/v1/batch", &fixture(f), None)).status,
            422,
            "{f}"
        );
    }
    assert_eq!(s.handle(&post("/v1/batch", &report(3), None)).status, 422);
    assert_eq!(s.handle(&post("/v1/report", b"not json", None)).status, 422);
    assert_eq!(
        s.handle(&post("/v1/report", &[0xff, 0xfe], None)).status,
        422
    );
    let major = edited(&report(4), |v| v["version"] = Value::String("1.0.0".into()));
    assert_eq!(s.handle(&post("/v1/report", &major, None)).status, 422);
    // 400: the claimed sha256 is not the body's.
    let body = report(5);
    let wrong = paseka_intake::sha256_hex(b"other");
    assert_eq!(
        s.handle(&post("/v1/report", &body, Some(&wrong))).status,
        400
    );
    assert!(s.with_store(|st| st.list(None, 0).unwrap().is_empty()));

    // 429: per install id and kind per UTC day; an anonymous report has its own pool.
    assert_eq!(s.handle(&post("/v1/report", &report(6), None)).status, 201);
    assert_eq!(s.handle(&post("/v1/report", &report(7), None)).status, 201);
    assert_eq!(s.handle(&post("/v1/report", &report(8), None)).status, 429);
    assert_eq!(s.handle(&post("/v1/batch", &batch(1), None)).status, 201);
    assert_eq!(s.handle(&post("/v1/batch", &batch(2), None)).status, 429);
    // The same bytes again are not counted against the limit.
    assert_eq!(s.handle(&post("/v1/batch", &batch(1), None)).status, 200);
    let anonymous = |n: u32| {
        edited(&report(n), |v| {
            v["header"].as_object_mut().unwrap().remove("install_id");
        })
    };
    assert_eq!(
        s.handle(&post("/v1/report", &anonymous(9), None)).status,
        201
    );
    assert_eq!(
        s.handle(&post("/v1/report", &anonymous(10), None)).status,
        429
    );
    assert_eq!(s.with_store(|st| st.list(None, 0).unwrap().len()), 4);
    drop(s);
    fs::remove_dir_all(dir).unwrap();

    // 507: the size cap, then the day cap.
    let small = Limits {
        max_bytes: report(1).len() as i64 + 10,
        ..Limits::default()
    };
    let (dir, s) = server("full", small);
    assert_eq!(s.handle(&post("/v1/report", &report(1), None)).status, 201);
    assert_eq!(s.handle(&post("/v1/report", &report(2), None)).status, 507);
    drop(s);
    fs::remove_dir_all(dir).unwrap();
    let day = Limits {
        docs_per_day: 1,
        ..Limits::default()
    };
    let (dir, s) = server("day", day);
    assert_eq!(s.handle(&post("/v1/batch", &batch(1), None)).status, 201);
    assert_eq!(s.handle(&post("/v1/report", &report(2), None)).status, 507);
    drop(s);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_store_keeps_no_address_header_or_agent() {
    let (dir, s) = server("schema", Limits::default());
    let columns: Vec<String> = s.with_store(|st| {
        let mut stmt = st
            .conn()
            .prepare("SELECT name FROM pragma_table_info('doc')")
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    });
    assert_eq!(
        columns,
        [
            "id",
            "kind",
            "sha256",
            "install_id",
            "received_at",
            "size",
            "body"
        ]
    );
    let tables: Vec<String> = s.with_store(|st| {
        let mut stmt = st
            .conn()
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    });
    assert_eq!(tables, ["doc"]);
    let mode = fs::metadata(dir.join("intake.sqlite"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    drop(s);
    fs::remove_dir_all(dir).unwrap();
}

/// Stores `body` with its own sha256.
fn put(
    store: &mut Store,
    kind: Kind,
    install: &str,
    body: &[u8],
    now_s: i64,
    limits: &Limits,
) -> Stored {
    let sha = paseka_intake::sha256_hex(body);
    store
        .insert(kind, install, body, &sha, now_s, limits)
        .unwrap()
}

/// Writes `n` batches of `size` claimed bytes received at `at`, each of an install id of its own.
fn seed(store: &Store, n: i64, size: i64, at: i64) {
    store
        .conn()
        .execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1)
             INSERT INTO doc(id, kind, sha256, install_id, received_at, size, body)
             SELECT printf('%d-%d', ?3, i), 'batch', printf('%d-%d', ?3, i), printf('%032x', i),
                    ?3, ?2, x'' FROM n",
            (n, size, at),
        )
        .unwrap();
}

#[test]
fn stats_count_documents_bytes_installs_and_recent_ones_per_kind() {
    let (dir, s) = server("stats", Limits::default());
    let other = "ffeeddccbbaa99887766554433221100";
    s.with_store(|st| {
        assert_eq!(st.stats(NOON).unwrap().len(), 0);
        for (kind, install, body, at) in [
            (Kind::Report, INSTALL, "one", NOON - 1),
            (Kind::Report, INSTALL, "four", NOON),
            (Kind::Report, "", "seventy", NOON + 5),
            (Kind::Batch, INSTALL, "eleven byte", NOON - DAY_S),
            (Kind::Batch, other, "thirteen byte", NOON),
        ] {
            let stored = put(st, kind, install, body.as_bytes(), at, &Limits::default());
            assert!(matches!(stored, Stored::New(_)), "{body}: {stored:?}");
        }
        assert_eq!(
            st.stats(NOON).unwrap(),
            [
                ("batch".to_owned(), 2, 24, 2, 1),
                ("report".to_owned(), 3, 14, 2, 2)
            ]
        );
    });
    drop(s);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_body_is_read_back_by_its_id_alone() {
    let (dir, s) = server("body", Limits::default());
    s.with_store(|st| {
        let stored = put(st, Kind::Report, "", b"four", NOON, &Limits::default());
        let Stored::New(id) = stored else {
            panic!("the document is not new");
        };
        assert_eq!(st.body(&id).unwrap(), Some(b"four".to_vec()));
        assert_eq!(st.body("no such id").unwrap(), None);
    });
    drop(s);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_install_has_its_documents_of_a_utc_day_and_no_more() {
    let (dir, s) = server("per-day", Limits::default());
    let midnight = NOON - DAY_S / 2;
    let refused = Stored::Refused(429, "too many documents of this install today");
    for (kind, install, cap) in [
        (Kind::Report, INSTALL, 20),
        (Kind::Batch, INSTALL, 10),
        (Kind::Report, "", 200),
    ] {
        let put_at = |at: i64, n: i32| {
            let body = format!("{kind:?} {install} {at} {n}");
            s.with_store(|st| put(st, kind, install, body.as_bytes(), at, &Limits::default()))
        };
        for at in [midnight - 1, midnight] {
            for n in 1..=cap {
                let stored = put_at(at, n);
                assert!(matches!(stored, Stored::New(_)), "{at} {n}: {stored:?}");
            }
        }
        assert_eq!(put_at(midnight + DAY_S - 1, 0), refused);
        let next_day = put_at(midnight + DAY_S, 0);
        assert!(matches!(next_day, Stored::New(_)), "{next_day:?}");
    }
    drop(s);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_store_takes_2000_documents_a_day() {
    let (dir, s) = server("all-day", Limits::default());
    let midnight = NOON - DAY_S / 2;
    s.with_store(|st| {
        seed(st, 5, 1, midnight - 1);
        seed(st, 1999, 1, midnight);
        let mut put_at =
            |body: &[u8], at: i64| put(st, Kind::Batch, INSTALL, body, at, &Limits::default());
        assert!(matches!(put_at(b"last", NOON), Stored::New(_)));
        assert_eq!(
            put_at(b"over", midnight + DAY_S - 1),
            Stored::Refused(507, "the intake is full for today")
        );
        assert!(matches!(put_at(b"over", midnight + DAY_S), Stored::New(_)));
    });
    drop(s);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_bodies_fill_the_store_to_its_last_byte() {
    let (dir, s) = server("bytes", Limits::default());
    let full = Stored::Refused(507, "the intake is full");
    s.with_store(|st| {
        seed(st, 1, 1_073_741_824 - 10, NOON);
        let mut put_now =
            |body: &[u8]| put(st, Kind::Batch, INSTALL, body, NOON, &Limits::default());
        assert_eq!(put_now(b"eleven byte"), full);
        assert!(matches!(put_now(b"ten bytes!"), Stored::New(_)));
        assert_eq!(put_now(b"1"), full);
    });
    drop(s);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_install_id_is_32_lowercase_hex_digits() {
    let digits = "0123456789abcdef0123456789abcdef";
    assert!(paseka_intake::check::is_install_id(digits));
    for id in [
        "",
        &digits[1..],
        &format!("{digits}0"),
        "0123456789abcdef0123456789abcdeg",
        "0123456789ABCDEF0123456789ABCDEF",
    ] {
        assert!(!paseka_intake::check::is_install_id(id), "{id}");
    }
}

/// One raw exchange with a served intake.
fn exchange(addr: std::net::SocketAddr, raw: &[u8]) -> String {
    let mut c = TcpStream::connect(addr).unwrap();
    c.write_all(raw).unwrap();
    let mut out = String::new();
    let _ = c.read_to_string(&mut out);
    out
}

#[test]
fn over_tcp_a_large_body_is_refused_before_it_is_read() {
    let (dir, s) = server("tcp", Limits::default());
    let s = Arc::new(s);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let served = Arc::clone(&s);
    std::thread::spawn(move || served.serve(&listener));
    let big = exchange(
        addr,
        b"POST /v1/report HTTP/1.1\r\nHost: x\r\nContent-Length: 70000\r\n\r\n",
    );
    assert!(big.starts_with("HTTP/1.1 413 "), "{big}");
    let none = exchange(addr, b"POST /v1/report HTTP/1.1\r\nHost: x\r\n\r\n");
    assert!(none.starts_with("HTTP/1.1 411 "), "{none}");
    let body = report(1);
    let mut raw = format!(
        "POST /v1/report HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    raw.extend_from_slice(&body);
    let ok = exchange(addr, &raw);
    assert!(ok.starts_with("HTTP/1.1 201 "), "{ok}");
    let health = exchange(addr, b"GET /v1/health HTTP/1.1\r\nHost: x\r\n\r\n");
    assert!(health.ends_with("\r\n\r\nok\n"), "{health}");
    fs::remove_dir_all(dir).unwrap();
}
