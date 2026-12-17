//! Helpers shared by the `paseka-core` integration tests: owner-only scratch roots, hex and
//! packet signing, the golden fixture paths, the `serve` daemon, an in-process inbox, the
//! fake's test packages and the builders of synthetic goals.

// Each test crate compiles this module and uses only a subset of it.
#![allow(dead_code)]

pub(crate) mod checks;
pub(crate) mod daemon;
pub(crate) mod http;
pub(crate) mod inbox;
pub(crate) mod packages;

use std::fmt::Write;
use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use hmac::{Hmac, KeyInit, Mac};
use paseka_core::inbox::{EventRow, canonical};
use paseka_core::plugins::aims::{Aims, By, Cause, NewAim, NewEntry, State};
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
