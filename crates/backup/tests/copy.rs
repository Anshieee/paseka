//! The spool and the database copies of `paseka-backup backup` (ADR-0118 sections 6 and 7).

mod common;

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::Path;
use std::process::Output;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::thread;
use std::time::Duration;

use common::{Root, add_rows, make_db, s, side, state, stderr, stdout, write};
use paseka_backup::config::{self, Check};
use paseka_backup::copy::{Copies, copy_databases};
use paseka_backup::pattern::escape;
use paseka_backup::plan::{self, Plan};
use paseka_backup::spool::Spool;
use paseka_backup::sqlite::{self, CopyError, LIMITS, Limits, Used};
use rusqlite::Connection;

/// Row count, smallest and largest id of a copy.
fn rows(path: &Path) -> (i64, i64, i64) {
    let conn = Connection::open(path).expect("open copy");
    conn.query_row(
        "SELECT count(*), coalesce(min(id), 0), coalesce(max(id), 0) FROM items",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .expect("rows")
}

/// Makes the entry of row 5 in the index `items_body` disagree with its row, a damage
/// `integrity_check` finds and `quick_check` does not.
fn damage_index(db: &Path) {
    let (root, page_size): (i64, i64) = {
        let conn = Connection::open(db).expect("open");
        let root = conn
            .query_row(
                "SELECT rootpage FROM sqlite_schema WHERE name = 'items_body'",
                [],
                |r| r.get(0),
            )
            .expect("root page");
        let size = conn
            .query_row("PRAGMA page_size", [], |r| r.get(0))
            .expect("page size");
        (root, size)
    };
    let mut bytes = fs::read(db).expect("read");
    let start = usize::try_from((root - 1) * page_size).expect("offset");
    let page = &mut bytes[start..start + usize::try_from(page_size).expect("size")];
    let at = page
        .windows(9)
        .position(|w| w == b"body-0005")
        .expect("the index entry");
    page[at + 8] = b'4';
    fs::write(db, bytes).expect("write");
}

/// Steps 2 and 5 of a run through the library: the spool and the plan.
fn spool_and_plan(root: &Root) -> (Spool, Plan) {
    let config = config::load(&root.dirs).expect("config");
    let spool = Spool::open(&config.spool).expect("spool");
    let plan = plan::plan(&config, &root.dirs);
    (spool, plan)
}

fn copies(root: &Root, limits: &Limits) -> Copies {
    let (spool, plan) = spool_and_plan(root);
    assert_eq!(plan.failures, Vec::<String>::new());
    copy_databases(&spool, &plan.databases, 0, limits).expect("copies")
}

/// [`LIMITS`] with the sizes of `check = "auto"` replaced.
fn sizes(quick_above: u64, light_above: u64) -> Limits {
    Limits {
        quick_above,
        light_above,
        ..LIMITS
    }
}

/// The stdout lines of a run about the database copies.
fn copy_lines(out: &Output) -> Vec<String> {
    stdout(out)
        .into_iter()
        .filter(|l| {
            ["copied ", "reused ", "skipped ", "fingerprints "]
                .iter()
                .any(|p| l.starts_with(p))
        })
        .collect()
}

/// Whether a line starts with `prefix`.
fn has(lines: &[String], prefix: &str) -> bool {
    lines.iter().any(|l| l.starts_with(prefix))
}

#[test]
fn a_copy_during_wal_commits_holds_every_earlier_row_in_one_file_of_mode_0600() {
    let root = Root::new();
    let db = root.srv.join("app.db");
    make_db(&db, "WAL", 5000);
    root.without_core("", &state(&db, "sqlite", ""));
    let committed = Arc::new(AtomicI64::new(5000));
    let stop = Arc::new(AtomicBool::new(false));
    let writer = {
        let (db, committed, stop) = (db.clone(), committed.clone(), stop.clone());
        thread::spawn(move || {
            let conn = Connection::open(&db).expect("writer");
            while !stop.load(Ordering::SeqCst) {
                add_rows(&conn, 1);
                committed.fetch_add(1, Ordering::SeqCst);
            }
        })
    };
    while committed.load(Ordering::SeqCst) < 5100 {
        thread::yield_now();
    }

    let (spool, plan) = spool_and_plan(&root);
    let before = committed.load(Ordering::SeqCst);
    let out = copy_databases(&spool, &plan.databases, 0, &LIMITS).expect("copies");
    while committed.load(Ordering::SeqCst) < before + 50 {
        thread::yield_now();
    }
    stop.store(true, Ordering::SeqCst);
    writer.join().expect("writer thread");

    assert_eq!(out.failures, Vec::<String>::new());
    let copy = root.spool().join("example/app.db");
    assert!(has(
        &out.lines,
        &format!("copied {} -> {} (check integrity, ", s(&db), s(&copy))
    ));
    let (count, min, max) = rows(&copy);
    assert!(
        max >= before,
        "{max} rows copied, {before} committed before"
    );
    assert_eq!(
        (count, min),
        (max, 1),
        "the copy is the state of one commit"
    );
    assert_eq!(fs::metadata(&copy).expect("copy").mode() & 0o777, 0o600);
    let mode: String = Connection::open(&copy)
        .expect("open copy")
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .expect("journal mode");
    assert_eq!(mode, "delete");
    let mut names: Vec<String> = fs::read_dir(copy.parent().expect("dir"))
        .expect("read_dir")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["app.db"], "one file, nothing left beside it");
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let live = format!("{}{suffix}", escape(&db));
        assert!(
            plan.excludes.contains(&live),
            "{live} in {:?}",
            plan.excludes
        );
    }
}

#[test]
fn check_auto_is_integrity_up_to_the_limit_and_quick_above_it() {
    let root = Root::new();
    let db = root.srv.join("app.db");
    make_db(&db, "DELETE", 20);
    let size = fs::metadata(&db).expect("db").len();
    let dest = root.srv.join("copy/app.db");
    let checked = |check, limit| {
        sqlite::copy(&db, &dest, check, &sizes(limit, LIMITS.light_above)).expect("copy")
    };
    assert_eq!(checked(Check::Auto, size), Used::Integrity);
    assert_eq!(checked(Check::Auto, size - 1), Used::Quick);
    assert_eq!(checked(Check::Integrity, 0), Used::Integrity);
    assert_eq!(checked(Check::Quick, LIMITS.quick_above), Used::Quick);

    damage_index(&db);
    assert_eq!(checked(Check::Auto, 0), Used::Quick);
    match sqlite::copy(&db, &dest, Check::Auto, &LIMITS) {
        Err(CopyError::Failed(reason)) => assert!(
            reason.starts_with("integrity_check of the copy failed: "),
            "{reason}"
        ),
        other => panic!("{other:?}"),
    }

    root.without_core("", &state(&db, "sqlite", ""));
    let out = copies(&root, &sizes(0, LIMITS.light_above));
    assert_eq!(out.failures, Vec::<String>::new());
    assert!(has(&out.lines, &format!("copied {} -> ", s(&db))));
    assert!(out.lines[0].contains("(check quick, "), "{:?}", out.lines);
}

#[test]
fn check_none_copies_without_a_check() {
    let root = Root::new();
    let db = root.srv.join("app.db");
    make_db(&db, "DELETE", 20);
    damage_index(&db);
    let dest = root.srv.join("copy/app.db");
    assert_eq!(
        sqlite::copy(&db, &dest, Check::None, &sizes(0, 0)).expect("copy"),
        Used::None
    );
    assert_eq!(rows(&dest).0, 20);

    root.without_core("", &state(&db, "sqlite", "check = \"none\"\n"));
    let out = copies(&root, &sizes(0, 0));
    assert_eq!(out.failures, Vec::<String>::new());
    assert!(out.lines[0].contains("(check none, "), "{:?}", out.lines);
    let out = copies(&root, &sizes(0, 0));
    assert!(
        has(&out.lines, &format!("reused {} -> ", s(&db))),
        "{:?}",
        out.lines
    );
}

#[test]
fn check_auto_is_quick_up_to_the_light_size_and_light_above_it() {
    let root = Root::new();
    let db = root.srv.join("app.db");
    make_db(&db, "DELETE", 20);
    let size = fs::metadata(&db).expect("db").len();
    let dest = root.srv.join("copy/app.db");
    let checked = |check, limits| sqlite::copy(&db, &dest, check, &limits).expect("copy");
    assert_eq!(checked(Check::Auto, sizes(0, size)), Used::Quick);
    assert_eq!(checked(Check::Auto, sizes(0, size - 1)), Used::Light);
    assert_eq!(checked(Check::Integrity, sizes(0, 0)), Used::Integrity);
    assert_eq!(checked(Check::Quick, sizes(0, 0)), Used::Quick);
    assert_eq!(checked(Check::None, sizes(0, 0)), Used::None);

    root.without_core("", &state(&db, "sqlite", ""));
    let out = copies(&root, &sizes(0, 0));
    assert_eq!(out.failures, Vec::<String>::new());
    assert!(out.lines[0].contains("(check light, "), "{:?}", out.lines);

    let bytes = fs::read(&dest).expect("copy");
    let page = 4096;
    for (name, damaged) in [
        ("short.db", bytes[..bytes.len() - 100].to_vec()),
        ("page-short.db", bytes[..bytes.len() - page].to_vec()),
        ("long.db", [&bytes[..], &[0; 100]].concat()),
    ] {
        let path = root.srv.join(name);
        write(&path, damaged);
        match sqlite::verify(&path, Check::Auto, &sizes(0, 0)) {
            Err(reason) => assert!(
                reason.starts_with("light check of the copy failed: "),
                "{name}: {reason}"
            ),
            other => panic!("{name}: {other:?}"),
        }
    }
    assert_eq!(
        sqlite::verify(&dest, Check::Auto, &sizes(0, 0)),
        Ok(Used::Light)
    );
}

#[test]
fn a_check_past_its_budget_is_interrupted_and_fails_the_copy() {
    let root = Root::new();
    let db = root.srv.join("app.db");
    make_db(&db, "DELETE", 20);
    let spent = Limits {
        budget: Duration::ZERO,
        ..LIMITS
    };
    let dest = root.srv.join("copy/app.db");
    write(&dest, "previous");
    for (check, pragma) in [
        (Check::Integrity, "integrity_check"),
        (Check::Quick, "quick_check"),
        (Check::Auto, "integrity_check"),
    ] {
        assert_eq!(
            sqlite::copy(&db, &dest, check, &spent),
            Err(CopyError::Failed(format!(
                "{pragma} of the copy stopped at its budget of 0 s"
            )))
        );
    }
    assert_eq!(fs::read(&dest).expect("dest"), b"previous");
    let names: Vec<_> = fs::read_dir(dest.parent().expect("dir"))
        .expect("read_dir")
        .map(|e| e.expect("entry").file_name())
        .collect();
    assert_eq!(names, ["app.db"], "no temporary file left");

    root.without_core("", &state(&db, "sqlite", "check = \"quick\"\n"));
    let out = copies(&root, &spent);
    assert_eq!(
        out.failures,
        [format!(
            "paseka-backup: copy: {}: quick_check of the copy stopped at its budget of 0 s",
            s(&db)
        )]
    );
}

#[test]
fn stale_temporaries_and_a_large_previous_copy_are_removed_before_the_copy() {
    let root = Root::new();
    let db = root.srv.join("app.db");
    make_db(&db, "DELETE", 20);
    root.without_core("", &state(&db, "sqlite", "check = \"integrity\"\n"));
    let large = Limits {
        drop_previous_above: 0,
        ..LIMITS
    };
    assert_eq!(copies(&root, &large).failures, Vec::<String>::new());
    let copy = root.spool().join("example/app.db");
    let dir = copy.parent().expect("dir");
    let stale = ["", "-journal", "-wal", "-shm"]
        .map(|suffix| dir.join(format!(".app.db.tmp-4000000{suffix}")));
    let kept = [dir.join(".other.db.tmp-4000000"), dir.join(".app.db.tmp-x")];
    for path in stale.iter().chain(&kept) {
        write(path, "left by another run");
    }

    damage_index(&db);
    let out = copies(&root, &large);
    assert_eq!(out.failures.len(), 1, "{:?}", out.failures);
    assert!(
        out.failures[0].starts_with(&format!(
            "paseka-backup: copy: {}: integrity_check of the copy failed: ",
            s(&db)
        )),
        "{:?}",
        out.failures
    );
    for path in &stale {
        assert!(!path.exists(), "{}", s(path));
    }
    for path in &kept {
        assert!(path.exists(), "{}", s(path));
    }
    assert!(!copy.exists(), "the large previous copy is removed");
    let store: serde_json::Value =
        serde_json::from_slice(&fs::read(root.spool().join(".fingerprints.json")).expect("store"))
            .expect("json");
    assert_eq!(
        store,
        serde_json::json!({}),
        "its fingerprint entry is removed"
    );
}

#[test]
fn the_free_space_counts_a_large_previous_copy_as_free() {
    let root = Root::new();
    let big = root.srv.join("big.db");
    make_db(&big, "DELETE", 2);
    root.without_core("", &state(&big, "sqlite", ""));
    let spool = root.spool();
    let free = Spool::open(&spool)
        .expect("spool")
        .free_bytes()
        .expect("free");
    fs::OpenOptions::new()
        .write(true)
        .open(&big)
        .expect("open big")
        .set_len(free + (64 << 20))
        .expect("sparse");
    let copy = spool.join("example/big.db");
    write(&copy, "");
    fs::OpenOptions::new()
        .write(true)
        .open(&copy)
        .expect("open copy")
        .set_len(2 << 30)
        .expect("sparse");

    let out = copies(&root, &LIMITS);
    assert_eq!(out.failures, Vec::<String>::new());
    assert!(
        has(
            &out.lines,
            &format!("copied {} -> {} (check integrity, ", s(&big), s(&copy))
        ),
        "{:?}",
        out.lines
    );
    assert!(fs::metadata(&copy).expect("copy").len() < (1 << 20));
}

#[test]
fn a_failed_check_or_copy_keeps_the_previous_copy_and_fails_the_run() {
    let root = Root::new();
    let db = root.srv.join("app.db");
    make_db(&db, "DELETE", 20);
    root.without_core("", &state(&db, "sqlite", "check = \"integrity\"\n"));
    let copy = root.spool().join("example/app.db");
    let out = root.run(&["backup"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let previous = fs::read(&copy).expect("copy");

    damage_index(&db);
    let out = root.run(&["backup"]);
    assert_eq!(out.status.code(), Some(1));
    let line = format!(
        "paseka-backup: copy: {}: integrity_check of the copy failed: ",
        s(&db)
    );
    assert!(stderr(&out).starts_with(&line), "{}", stderr(&out));
    assert_eq!(stderr(&out).lines().count(), 1);
    assert_eq!(fs::read(&copy).expect("copy"), previous);

    fs::write(&db, b"not a database at all".repeat(100)).expect("garbage");
    let out = root.run(&["backup"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).starts_with(&format!("paseka-backup: copy: {}: ", s(&db))),
        "{}",
        stderr(&out)
    );
    assert_eq!(fs::read(&copy).expect("copy"), previous);
    let names: Vec<_> = fs::read_dir(copy.parent().expect("dir"))
        .expect("read_dir")
        .map(|e| e.expect("entry").file_name())
        .collect();
    assert_eq!(names, ["app.db"], "no temporary file left");
}

#[test]
fn an_unchanged_database_is_reused_and_a_changed_one_copied_again() {
    let root = Root::new();
    let db = root.srv.join("app.db");
    make_db(&db, "WAL", 5);
    root.without_core("", &state(&db, "sqlite", ""));
    let copy = root.spool().join("example/app.db");
    let reused = format!("reused {} -> {}", s(&db), s(&copy));
    let copied = format!("copied {} -> {} (check integrity, ", s(&db), s(&copy));

    let out = root.run(&["backup"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(has(&stdout(&out), &copied), "{:?}", stdout(&out));
    let first = fs::metadata(&copy).expect("copy");

    let out = root.run(&["backup"]);
    assert_eq!(
        (out.status.code(), copy_lines(&out), stderr(&out)),
        (Some(0), vec![reused.clone()], String::new())
    );
    let again = fs::metadata(&copy).expect("copy");
    assert_eq!(
        (again.ino(), again.mtime(), again.mtime_nsec()),
        (first.ino(), first.mtime(), first.mtime_nsec())
    );

    make_db(&db, "WAL", 2);
    let out = root.run(&["backup"]);
    assert!(has(&stdout(&out), &copied), "{:?}", stdout(&out));
    assert_eq!(rows(&copy), (7, 1, 7));

    let writer = Connection::open(&db).expect("writer");
    writer
        .execute_batch("PRAGMA wal_autocheckpoint = 0")
        .expect("no checkpoint");
    add_rows(&writer, 1);
    assert!(fs::metadata(side(&db, "-wal")).expect("wal").len() > 0);
    let out = root.run(&["backup"]);
    assert!(has(&stdout(&out), &copied), "{:?}", stdout(&out));
    assert_eq!(rows(&copy), (8, 1, 8));
    let out = root.run(&["backup"]);
    assert_eq!(copy_lines(&out), vec![reused.clone()], "an unchanged -wal");
    add_rows(&writer, 1);
    let out = root.run(&["backup"]);
    assert!(
        has(&stdout(&out), &copied),
        "a changed -wal: {:?}",
        stdout(&out)
    );
    assert_eq!(rows(&copy), (9, 1, 9));
}

#[test]
fn a_missing_damaged_or_changed_copy_or_unreadable_fingerprints_give_a_new_copy() {
    let root = Root::new();
    let db = root.srv.join("app.db");
    make_db(&db, "DELETE", 5);
    root.without_core("", &state(&db, "sqlite", ""));
    let spool = root.spool();
    let copy = spool.join("example/app.db");
    let copied = format!("copied {} -> {} (check integrity, ", s(&db), s(&copy));
    let reused = vec![format!("reused {} -> {}", s(&db), s(&copy))];
    let run = || {
        let out = root.run(&["backup"]);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        copy_lines(&out)
    };
    assert!(has(&run(), &copied));
    assert_eq!(run(), reused);

    fs::remove_file(&copy).expect("rm copy");
    assert!(has(&run(), &copied), "a missing copy");
    assert_eq!(run(), reused);

    let mut bytes = fs::read(&copy).expect("copy");
    bytes.push(b'x');
    fs::write(&copy, &bytes).expect("damage");
    assert!(has(&run(), &copied), "a damaged copy");
    assert_eq!(run(), reused);

    let bytes = fs::read(&copy).expect("copy");
    let other = spool.join("example/other");
    fs::write(&other, &bytes).expect("same bytes");
    fs::rename(&other, &copy).expect("replace");
    assert!(has(&run(), &copied), "a replaced copy");
    assert_eq!(run(), reused);

    let fingerprints = spool.join(".fingerprints.json");
    assert_eq!(
        fs::metadata(&fingerprints).expect("store").mode() & 0o777,
        0o600
    );
    fs::write(&fingerprints, "{not json").expect("damage store");
    let lines = run();
    assert!(
        has(
            &lines,
            &format!("fingerprints {} cannot be read: ", s(&fingerprints))
        ),
        "{lines:?}"
    );
    assert!(has(&lines, &copied), "{lines:?}");
    assert_eq!(run(), reused);

    root.without_core("", &state(&db, "sqlite", "check = \"quick\"\n"));
    assert!(
        has(
            &run(),
            &format!("copied {} -> {} (check quick, ", s(&db), s(&copy))
        ),
        "another check"
    );
}

#[test]
fn scan_sqlite_copies_databases_outside_the_excludes_once_under_nested_trees() {
    let root = Root::new();
    let core = root.dirs.state.join("paseka");
    let inner = core.join("example");
    let nested = inner.join("nested.db");
    let top = core.join("inbox.sqlite3");
    make_db(&nested, "WAL", 3);
    make_db(&top, "WAL", 4);
    make_db(&inner.join("skip/excluded.db"), "WAL", 1);
    write(&inner.join("notes.txt"), "not a database");
    root.manifest(
        "m.toml",
        &format!(
            "[[state]]\nmodule = \"example\"\npath = \"{}\"\nkind = \"dir\"\nscan_sqlite = true\nexclude = [\"skip\"]\n",
            s(&inner)
        ),
    );
    let spool = root.spool();
    let found = |module: &str, db: &Path| {
        spool
            .join(module)
            .join(".found")
            .join(db.strip_prefix("/").expect("absolute"))
    };
    let out = root.run(&["backup"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let lines = stdout(&out);
    let copied: Vec<&String> = lines.iter().filter(|l| l.starts_with("copied ")).collect();
    assert_eq!(copied.len(), 2, "{lines:?}");
    assert!(copied[0].starts_with(&format!(
        "copied {} -> {} (check integrity, ",
        s(&nested),
        s(&found("paseka", &nested))
    )));
    assert!(copied[1].starts_with(&format!(
        "copied {} -> {} (check integrity, ",
        s(&top),
        s(&found("paseka", &top))
    )));
    assert_eq!(rows(&found("paseka", &nested)), (3, 1, 3));
    assert!(!spool.join("example").exists(), "copied once");
}

#[test]
fn a_database_gone_before_its_copy_is_skipped_and_another_error_fails_the_run() {
    let root = Root::new();
    let scan = root.srv.join("scan");
    let found = scan.join("found.db");
    let broken = scan.join("broken.db");
    let optional = root.srv.join("optional.db");
    let required = root.srv.join("required.db");
    for db in [&found, &optional, &required] {
        make_db(db, "WAL", 2);
    }
    make_db(&scan.join("kept.db"), "WAL", 2);
    root.without_core(
        "",
        &[
            state(&scan, "dir", "scan_sqlite = true\n"),
            state(&optional, "sqlite", "optional = true\n"),
        ]
        .join("\n"),
    );
    let (spool, plan) = spool_and_plan(&root);
    assert_eq!(plan.databases.len(), 3, "{:?}", plan.databases);
    for db in [&found, &optional] {
        fs::remove_file(db).expect("rm");
    }
    let out = copy_databases(&spool, &plan.databases, 0, &LIMITS).expect("copies");
    assert_eq!(
        out.failures,
        Vec::<String>::new(),
        "the run stays a success"
    );
    assert!(
        out.lines
            .contains(&format!("skipped {}: it no longer exists", s(&found)))
    );
    assert!(
        out.lines
            .contains(&format!("skipped {}: it no longer exists", s(&optional)))
    );
    assert!(has(
        &out.lines,
        &format!("copied {} -> ", s(&scan.join("kept.db")))
    ));
    drop(spool);

    let mut header = b"SQLite format 3\0".to_vec();
    header.extend_from_slice(&[0xff; 200]);
    write(&broken, header);
    root.without_core(
        "",
        &[
            state(&scan, "dir", "scan_sqlite = true\n"),
            state(&required, "sqlite", ""),
        ]
        .join("\n"),
    );
    let (spool, plan) = spool_and_plan(&root);
    fs::remove_file(&required).expect("rm");
    let out = copy_databases(&spool, &plan.databases, 0, &LIMITS).expect("copies");
    assert_eq!(out.failures.len(), 2, "{:?}", out.failures);
    assert!(out.failures.contains(&format!(
        "paseka-backup: copy: missing sqlite example {}: it no longer exists",
        s(&required)
    )));
    assert!(
        has(
            &out.failures,
            &format!("paseka-backup: copy: {}: cannot be ", s(&broken))
        ),
        "{:?}",
        out.failures
    );

    let dest = root.srv.join("dest/app.db");
    write(&dest, "previous");
    assert_eq!(
        sqlite::copy(&required, &dest, Check::Auto, &LIMITS),
        Err(CopyError::Gone)
    );
    assert_eq!(fs::read(&dest).expect("dest"), b"previous");
}

#[test]
fn spool_free_space_below_the_copies_stops_the_run_before_any_copy() {
    let root = Root::new();
    let small = root.srv.join("small.db");
    let big = root.srv.join("big.db");
    make_db(&small, "DELETE", 2);
    make_db(&big, "DELETE", 2);
    root.without_core(
        "",
        &[state(&small, "sqlite", ""), state(&big, "sqlite", "")].join("\n"),
    );
    let spool = root.spool();
    let free = Spool::open(&spool)
        .expect("spool")
        .free_bytes()
        .expect("free");
    let file = fs::OpenOptions::new()
        .write(true)
        .open(&big)
        .expect("open big");
    file.set_len(free + (64 << 20)).expect("sparse");
    let need = fs::metadata(&small).expect("small").len() + free + (64 << 20);

    let out = root.run(&["backup"]);
    assert_eq!(out.status.code(), Some(1));
    let err = stderr(&out);
    let prefix = format!("paseka-backup: spool: {} has ", s(&spool));
    let suffix = format!(
        " MiB free, the copies of this run need up to {} MiB\n",
        need.div_ceil(1 << 20)
    );
    let mib = err
        .strip_prefix(&prefix)
        .and_then(|rest| rest.strip_suffix(&suffix))
        .unwrap_or_else(|| panic!("{err}"));
    // Other tests free space on the same file system meanwhile, so the run's own reading may
    // exceed `free`; it must still be below what the copies need.
    assert!(mib.parse::<u64>().expect("MiB") < need.div_ceil(1 << 20));
    assert_eq!(stdout(&out), Vec::<String>::new());
    assert!(!spool.join("example").exists(), "no copy");
}

#[test]
fn the_spool_is_a_0700_directory_a_link_is_refused_and_a_held_lock_refuses_the_run() {
    let root = Root::new();
    root.backup_toml("[backup]\ncore = false\n");
    let spool = root.spool();
    let out = root.run(&["backup"]);
    assert_eq!((out.status.code(), stderr(&out)), (Some(0), String::new()));
    assert_eq!(fs::metadata(&spool).expect("spool").mode() & 0o7777, 0o700);

    fs::set_permissions(&spool, fs::Permissions::from_mode(0o755)).expect("chmod");
    let out = root.run(&["backup"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(fs::metadata(&spool).expect("spool").mode() & 0o7777, 0o700);

    let held = Spool::open(&spool).expect("first run");
    let out = root.run(&["backup"]);
    assert_eq!(
        (out.status.code(), stdout(&out), stderr(&out)),
        (
            Some(1),
            Vec::new(),
            format!(
                "paseka-backup: spool: {} is locked by another run\n",
                s(&spool)
            )
        )
    );
    drop(held);
    assert_eq!(root.run(&["backup"]).status.code(), Some(0));

    fs::remove_dir_all(&spool).expect("rm spool");
    let target = root.srv.join("elsewhere");
    fs::create_dir_all(&target).expect("mkdir");
    symlink(&target, &spool).expect("symlink");
    let out = root.run(&["backup"]);
    assert_eq!(
        (out.status.code(), stderr(&out)),
        (
            Some(1),
            format!("paseka-backup: spool: {} is a symbolic link\n", s(&spool))
        )
    );
    assert_eq!(fs::read_dir(&target).expect("target").count(), 0);
}
