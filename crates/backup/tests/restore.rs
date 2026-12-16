//! `paseka-backup snapshots`, `restore` and `restore-test` against the fake restic of
//! `tests/common` (ADR-0118 sections 2 and 10).

mod common;

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use common::{
    Root, SNAPSHOT, SNAPSHOT_TIME, SNAPSHOT_UTC, make_db, s, state, stderr, stdout, write,
};
use paseka_backup::restore::{Utc, parse_restic_time};
use rusqlite::Connection;
use sha2::{Digest, Sha256};

const HOST: &str = "example-host";

/// An initialised account whose one repository `local` has host [`HOST`] and whose one manifest
/// holds `states`.
fn account(states: &str) -> Root {
    let root = Root::new();
    root.initialised();
    root.without_core(&format!("host = \"{HOST}\"\n"), states);
    root
}

fn hex_sha256(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    Sha256::digest(bytes)
        .iter()
        .fold(String::new(), |mut hex, b| {
            let _ = write!(hex, "{b:02x}");
            hex
        })
}

/// [`SNAPSHOT_TIME`] moved by `nanos`.
fn snapshot_time(nanos: i64) -> SystemTime {
    let at = UNIX_EPOCH + Duration::new(SNAPSHOT_UTC.0, SNAPSHOT_UTC.1);
    if nanos >= 0 {
        at + Duration::from_nanos(nanos.unsigned_abs())
    } else {
        at - Duration::from_nanos(nanos.unsigned_abs())
    }
}

fn set_mtime(path: &Path, at: SystemTime) {
    File::options()
        .write(true)
        .open(path)
        .and_then(|f| f.set_modified(at))
        .expect("set mtime");
}

/// The one stderr line of a run that exited 1.
fn refused(out: &Output) -> String {
    assert_eq!(out.status.code(), Some(1), "{:?}", stdout(out));
    let text = stderr(out);
    assert_eq!(text.lines().count(), 1, "{text}");
    text.trim_end().to_owned()
}

fn args(items: &[&str]) -> Vec<String> {
    items.iter().map(|a| (*a).to_owned()).collect()
}

#[test]
fn restic_times_are_read_with_nanoseconds_and_offsets_in_utc() {
    let at = |seconds, nanos| Some(Utc { seconds, nanos });
    for (text, expected) in [
        (
            "2026-11-23T03:30:01.123456789+03:00",
            at(1_795_393_801, 123_456_789),
        ),
        (
            "2026-11-23T00:30:01.123456789Z",
            at(1_795_393_801, 123_456_789),
        ),
        ("2026-11-23T00:30:01Z", at(1_795_393_801, 0)),
        (
            "2026-11-22T19:00:01.5-05:30",
            at(1_795_393_801, 500_000_000),
        ),
        ("2026-11-23T00:30:01.000001+00:00", at(1_795_393_801, 1_000)),
        ("2026-01-01T01:00:00+02:00", at(1_767_222_000, 0)),
        (SNAPSHOT_TIME, at(1_767_315_845, 123_456_789)),
    ] {
        assert_eq!(parse_restic_time(text), expected, "{text}");
    }
    for text in [
        "2026-11-23 00:30:01Z",
        "2026-11-23T00:30:01",
        "2026-11-23T00:30:01.Z",
        "2026-11-23T00:30:01.1234567891Z",
        "2026-11-23T00:30:01+0300",
        "2026-11-23T24:00:00Z",
        "2026-02-30T00:00:00Z",
        "2026-11-23T00:30:01+03:00 ",
        "",
    ] {
        assert_eq!(parse_restic_time(text), None, "{text:?}");
    }
}

#[test]
fn restore_test_compares_by_sha256_and_skips_a_missing_or_newer_live_file() {
    let root = account("");
    let live = root.srv.join("notes.txt");
    write(&live, "synthetic notes\n");
    write(&root.stored(&live), "synthetic notes\n");
    set_mtime(&live, snapshot_time(-1_000_000_000));
    let digest = hex_sha256(b"synthetic notes\n");
    let dest = |n: u8| root.path.join(format!("dest-{n}"));
    let restored = |n: u8| dest(n).join(live.strip_prefix("/").expect("absolute"));
    let at = format!("snapshot {SNAPSHOT} of local");

    let out = root.run(&["restore-test", "local", &s(&live), &s(&dest(1))]);
    assert_eq!((out.status.code(), stderr(&out)), (Some(0), String::new()));
    let lines = stdout(&out);
    assert!(lines.contains(&format!(
        "restore-test: {} from {at} at {SNAPSHOT_TIME}: sha256 {digest}",
        s(&restored(1))
    )));
    assert_eq!(
        lines.last(),
        Some(&format!(
            "restore-test: ok, {} has the same sha256",
            s(&live)
        ))
    );
    let on_repo = vec!["--repo".to_owned(), s(&root.repo())];
    let snapshots = args(&[
        "snapshots",
        "latest",
        "--host",
        HOST,
        "--tag",
        "nightly",
        "--json",
        "--retry-lock",
        "10m",
    ]);
    let restore = |n: u8| {
        args(&[
            "restore",
            SNAPSHOT,
            "--target",
            &s(&dest(n)),
            "--include",
            &s(&live),
            "--retry-lock",
            "10m",
        ])
    };
    let calls = |n: u8| -> Vec<Vec<String>> {
        vec![
            vec!["version".to_owned()],
            [on_repo.clone(), snapshots.clone()].concat(),
            [on_repo.clone(), restore(n)].concat(),
        ]
    };
    assert_eq!(root.restic_calls(), calls(1));

    write(&root.stored(&live), "tampered\n");
    set_mtime(&live, snapshot_time(0));
    let out = root.run(&["restore-test", "local", &s(&live), &s(&dest(2))]);
    assert_eq!(
        refused(&out),
        format!(
            "paseka-backup: restore-test: {} and {} differ ({at})",
            s(&restored(2)),
            s(&live)
        )
    );
    assert!(stdout(&out).contains(&format!(
        "restore-test: {} from {at} at {SNAPSHOT_TIME}: sha256 {}",
        s(&restored(2)),
        hex_sha256(b"tampered\n")
    )));
    assert_eq!(fs::read(restored(2)).expect("restored"), b"tampered\n");

    set_mtime(&live, snapshot_time(1));
    let out = root.run(&["restore-test", "local", &s(&live), &s(&dest(3))]);
    assert_eq!((out.status.code(), stderr(&out)), (Some(0), String::new()));
    assert_eq!(
        stdout(&out).last(),
        Some(&format!(
            "restore-test: {} was modified after {at} at {SNAPSHOT_TIME}; the comparison is skipped",
            s(&live)
        ))
    );

    fs::remove_file(&live).expect("rm");
    let out = root.run(&["restore-test", "local", &s(&live), &s(&dest(4))]);
    assert_eq!((out.status.code(), stderr(&out)), (Some(0), String::new()));
    assert_eq!(
        stdout(&out).last(),
        Some(&format!(
            "restore-test: {} does not exist; the comparison is skipped",
            s(&live)
        ))
    );
    assert!(restored(4).is_file());

    assert_eq!(root.restic_calls()[9..], calls(4));
}

#[test]
fn restore_test_escapes_glob_characters_so_only_the_named_file_is_restored() {
    let root = account("");
    let dir = root.srv.join(r"g*?[1]\x");
    let live = dir.join("a[1].txt");
    let twin = dir.join("a1.txt");
    write(&live, "bracketed\n");
    write(&root.stored(&live), "bracketed\n");
    write(&root.stored(&twin), "twin\n");
    set_mtime(&live, snapshot_time(-1));
    let dest = root.path.join("dest");

    let out = root.run(&["restore-test", "local", &s(&live), &s(&dest)]);
    assert_eq!((out.status.code(), stderr(&out)), (Some(0), String::new()));
    assert_eq!(
        stdout(&out).last(),
        Some(&format!(
            "restore-test: ok, {} has the same sha256",
            s(&live)
        ))
    );
    let pattern = format!(r"{}/g\*\?\[1]\\x/a\[1].txt", s(&root.srv));
    let restore = root.restic_calls().pop().expect("call");
    assert_eq!(
        restore[2..],
        args(&[
            "restore",
            SNAPSHOT,
            "--target",
            &s(&dest),
            "--include",
            &pattern,
            "--retry-lock",
            "10m",
        ])
    );
    let restored_dir = dest.join(dir.strip_prefix("/").expect("absolute"));
    let names: Vec<_> = fs::read_dir(&restored_dir)
        .expect("restored")
        .map(|e| e.expect("entry").file_name())
        .collect();
    assert_eq!(names, ["a[1].txt"]);
}

#[test]
fn restore_test_refuses_with_one_line_before_writing_into_dest() {
    let root = account("");
    let live = root.srv.join("notes.txt");
    write(&live, "synthetic notes\n");
    write(&root.stored(&live), "synthetic notes\n");
    let dest = root.path.join("dest");
    let file = root.dirs.backup_toml();

    let out = root.run(&["restore-test", "elsewhere", &s(&live), &s(&dest)]);
    assert_eq!(
        refused(&out),
        format!(
            "paseka-backup: restore-test: no repository elsewhere in {}; there are local",
            s(&file)
        )
    );
    for path in ["srv/notes.txt", "/srv/../notes.txt", "/srv/./notes.txt"] {
        let out = root.run(&["restore-test", "local", path, &s(&dest)]);
        assert_eq!(
            refused(&out),
            format!("paseka-backup: restore-test: {path} must be an absolute path without . or ..")
        );
    }
    assert_eq!(root.restic_calls(), Vec::<Vec<String>>::new());
    assert!(!dest.exists());

    write(&dest.join("kept.txt"), "the owner's\n");
    let out = root.run(&["restore-test", "local", &s(&live), &s(&dest)]);
    assert_eq!(
        refused(&out),
        format!("paseka-backup: restore-test: {} is not empty", s(&dest))
    );
    assert_eq!(root.restic_calls(), Vec::<Vec<String>>::new());
    let names: Vec<_> = fs::read_dir(&dest)
        .expect("dest")
        .map(|e| e.expect("entry").file_name())
        .collect();
    assert_eq!(names, ["kept.txt"]);
    fs::remove_dir_all(&dest).expect("rm");

    let out = root.run_with(
        &["restore-test", "local", &s(&live), &s(&dest)],
        &[("FAKE_RESTIC_FAIL_RESTORE", "1")],
    );
    assert_eq!(
        refused(&out),
        format!(
            "paseka-backup: restore-test: {} from snapshot {SNAPSHOT} of local: restic exited 1",
            s(&live)
        )
    );
    assert!(!dest.exists());

    let out = root.run_with(
        &["restore-test", "local", &s(&live), &s(&dest)],
        &[("FAKE_RESTIC_NO_SNAPSHOT", "1")],
    );
    assert_eq!(
        refused(&out),
        format!("paseka-backup: restore-test: local has no snapshot of host {HOST} tagged nightly")
    );
    assert!(!dest.exists());

    let absent = root.srv.join("absent.txt");
    let out = root.run(&["restore-test", "local", &s(&absent), &s(&dest)]);
    assert_eq!(
        refused(&out),
        format!(
            "paseka-backup: restore-test: {} from snapshot {SNAPSHOT} of local: restic restored no file {}",
            s(&absent),
            s(&dest.join(absent.strip_prefix("/").expect("absolute")))
        )
    );
}

/// Copies the tree `from` to `to`.
fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("mkdir");
    for entry in fs::read_dir(from).expect("read") {
        let entry = entry.expect("entry");
        let dest = to.join(entry.file_name());
        if entry.file_type().expect("type").is_dir() {
            copy_tree(&entry.path(), &dest);
        } else {
            fs::copy(entry.path(), dest).expect("copy");
        }
    }
}

/// `path` under `target`.
fn under(target: &Path, path: &Path) -> PathBuf {
    target.join(path.strip_prefix("/").expect("absolute"))
}

#[test]
fn restore_moves_each_database_copy_to_its_source_path_and_checks_it() {
    let root = Root::new();
    let db = root.srv.join("app.db");
    make_db(&db, "WAL", 25);
    let plain = root.srv.join("plain.txt");
    write(&plain, "plain state\n");
    let states = [
        state(&db, "sqlite", ""),
        "[[state]]\nmodule = \"example\"\npath = \"/srv/example/dump\"\nkind = \"command\"\n\
         name = \"dump.bin\"\nargv = [\"echo\", \"synthetic dump\"]\nmax_mb = 1\n"
            .to_owned(),
    ]
    .join("\n");
    root.initialised();
    root.without_core(&format!("host = \"{HOST}\"\n"), &states);
    let out = root.run(&["backup"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    copy_tree(&root.spool(), &root.stored(&root.spool()));
    write(&root.stored(&plain), "plain state\n");
    let before = root.restic_calls().len();

    let target = root.path.join("target");
    let out = root.run(&["restore", "local", &s(&target)]);
    assert_eq!(
        (out.status.code(), stderr(&out)),
        (Some(0), String::new()),
        "{:?}",
        stdout(&out)
    );
    let spool = under(&target, &root.spool());
    let restored = under(&target, &db);
    let lines = stdout(&out);
    for line in [
        format!(
            "moved {} -> {}: integrity_check ok",
            s(&spool.join("example/app.db")),
            s(&restored)
        ),
        format!(
            "kept {}: command output of /srv/example/dump",
            s(&spool.join("example/dump.bin"))
        ),
        "restore: 1 of 1 databases moved and checked".to_owned(),
    ] {
        assert!(lines.contains(&line), "{line} not in {lines:?}");
    }
    assert_eq!(
        lines.last(),
        Some(&format!(
            "restore local: snapshot latest into {}, 0 failures",
            s(&target)
        ))
    );
    assert_eq!(
        root.restic_calls()[before..],
        [
            vec!["version".to_owned()],
            [
                vec!["--repo".to_owned(), s(&root.repo())],
                args(&["restore", "latest", "--target", &s(&target), "--host", HOST]),
                args(&["--tag", "nightly", "--verify", "--retry-lock", "10m"]),
            ]
            .concat(),
        ]
    );
    let rows: i64 = Connection::open(&restored)
        .and_then(|c| c.query_row("SELECT count(*) FROM items", [], |r| r.get(0)))
        .expect("rows");
    assert_eq!(rows, 25);
    assert!(!spool.join("example/app.db").exists());
    assert_eq!(
        fs::read_to_string(spool.join("example/dump.bin")).expect("dump"),
        "synthetic dump\n"
    );
    assert_eq!(
        fs::read_to_string(under(&target, &plain)).expect("plain"),
        "plain state\n"
    );

    let other = root.path.join("other");
    fs::create_dir(&other).expect("mkdir");
    let out = root.run(&["restore", "local", &s(&other), "0123abcd"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let last = root.restic_calls().pop().expect("call");
    assert_eq!(last[2..5], args(&["restore", "0123abcd", "--target"]));

    let calls = root.restic_calls().len();
    let out = root.run(&["restore", "local", &s(&target)]);
    assert_eq!(
        refused(&out),
        format!("paseka-backup: restore: target {} is not empty", s(&target))
    );
    assert_eq!(root.restic_calls().len(), calls);
    let out = root.run(&["restore", "elsewhere", &s(&root.path.join("t"))]);
    assert!(refused(&out).starts_with("paseka-backup: restore: no repository elsewhere in "));
}

#[test]
fn a_database_copy_that_fails_its_check_is_a_failure_line_and_exit_1() {
    let root = account("");
    let spool = root.stored(&root.spool());
    write(
        &spool.join("manifest.json"),
        r#"{"files":[
            {"spool":"example/bad.db","source":"/srv/example/bad.db","kind":"sqlite","module":"example"},
            {"spool":"example/good.db","source":"/srv/example/good.db","kind":"sqlite","module":"example"}
        ]}"#,
    );
    write(
        &spool.join("example/bad.db"),
        "not a database at all, synthetic\n",
    );
    make_db(&spool.join("example/good.db"), "DELETE", 3);
    let target = root.path.join("target");
    let out = root.run(&["restore", "local", &s(&target)]);
    let restored = under(&target, &root.spool());
    assert_eq!(
        refused(&out),
        format!(
            "paseka-backup: restore: {} -> {}: integrity_check cannot run: file is not a database",
            s(&restored.join("example/bad.db")),
            s(&target.join("srv/example/bad.db"))
        )
    );
    assert!(stdout(&out).contains(&format!(
        "moved {} -> {}: integrity_check ok",
        s(&restored.join("example/good.db")),
        s(&target.join("srv/example/good.db"))
    )));
    assert_eq!(
        stdout(&out).last(),
        Some(&format!(
            "restore local: snapshot latest into {}, 1 failures",
            s(&target)
        ))
    );
}

#[test]
fn a_manifest_path_that_leaves_the_target_is_refused() {
    let root = account("");
    let spool = root.stored(&root.spool());
    write(
        &spool.join("manifest.json"),
        r#"{"files":[{"spool":"../x.db","source":"/srv/x.db","kind":"sqlite","module":"example"}]}"#,
    );
    let target = root.path.join("target");
    let out = root.run(&["restore", "local", &s(&target)]);
    assert_eq!(
        refused(&out),
        "paseka-backup: restore: manifest.json lists ../x.db for /srv/x.db, which leaves the target"
    );
}

#[test]
fn snapshots_lists_one_repository_by_default_the_first_waiting_for_a_held_lock() {
    let root = Root::new();
    root.initialised();
    let second = root.path.join("repos/second");
    let file = root.backup_toml(&format!(
        "[[repository]]\nname = \"first\"\nurl = \"{}\"\n\n[[repository]]\nname = \"second\"\nurl = \"{}\"\n",
        s(&root.repo()),
        s(&second)
    ));
    let out = root.run(&["snapshots"]);
    assert_eq!((out.status.code(), stderr(&out)), (Some(0), String::new()));
    assert_eq!(
        stdout(&out),
        [
            "ID        Time                 Host          Tags",
            "01234567  2026-01-02 03:04:05  example-host  nightly",
        ]
    );
    let out = root.run(&["snapshots", "second"]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        root.restic_calls(),
        [
            vec!["version".to_owned()],
            args(&[
                "--repo",
                &s(&root.repo()),
                "snapshots",
                "--retry-lock",
                "10m"
            ]),
            vec!["version".to_owned()],
            args(&["--repo", &s(&second), "snapshots", "--retry-lock", "10m"]),
        ]
    );
    let out = root.run(&["snapshots", "third"]);
    assert_eq!(
        refused(&out),
        format!(
            "paseka-backup: snapshots: no repository third in {}; there are first, second",
            s(&file)
        )
    );
    let out = root.run_with(&["snapshots"], &[("FAKE_RESTIC_SNAPSHOTS_EXIT", "1")]);
    assert_eq!(
        refused(&out),
        "paseka-backup: snapshots: first: restic exited 1"
    );
}

#[test]
fn a_wrong_count_of_arguments_is_a_usage_error() {
    let root = Root::new();
    for argv in [
        &["snapshots", "a", "b"][..],
        &["restore", "a"],
        &["restore", "a", "b", "c", "d"],
        &["restore-test", "a", "/b"],
        &["restore-test", "a", "/b", "c", "d"],
    ] {
        let out = root.run(argv);
        assert_eq!(out.status.code(), Some(2), "{argv:?}");
    }
    assert_eq!(root.restic_calls(), Vec::<Vec<String>>::new());
}

#[test]
fn restic_0_17_or_newer_restores_without_the_hosts_posix_acls() {
    let exclude = args(&[
        "--exclude-xattr",
        "system.posix_acl_access",
        "--exclude-xattr",
        "system.posix_acl_default",
    ]);
    let has_exclude = |call: &[String]| call.windows(4).any(|w| w == exclude.as_slice());
    let root = account("");
    let live = root.srv.join("notes.txt");
    write(&live, "synthetic notes\n");
    write(&root.stored(&live), "synthetic notes\n");
    set_mtime(&live, snapshot_time(-1_000_000_000));

    let out = root.run(&[
        "restore-test",
        "local",
        &s(&live),
        &s(&root.path.join("d0")),
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let last = root.restic_calls().pop().expect("call");
    assert!(
        !has_exclude(&last),
        "restic 0.16 has no --exclude-xattr: {last:?}"
    );

    root.fake_restic(&root.bin, "0.17.0");
    let out = root.run(&[
        "restore-test",
        "local",
        &s(&live),
        &s(&root.path.join("d1")),
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let last = root.restic_calls().pop().expect("call");
    assert_eq!(last[2..4], args(&["restore", SNAPSHOT]));
    assert!(has_exclude(&last), "{last:?}");

    let _ = root.run(&["restore", "local", &s(&root.path.join("t1"))]);
    let restore = root
        .restic_calls()
        .into_iter()
        .rev()
        .find(|call| call.get(2).is_some_and(|c| c == "restore"))
        .expect("restore call");
    assert!(has_exclude(&restore), "{restore:?}");
}
