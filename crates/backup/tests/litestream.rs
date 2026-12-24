//! `replicate` and `replica-restore` (ADR-0118 section 16) through the binary and the fake
//! litestream of `tests/common`: the argv, the keys in Litestream's environment only, the private
//! config file, the refusals and the latest position for a time after the replica's end.

mod common;

use std::fs;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use paseka_backup::age::{read_key, write_key};
use paseka_backup::replicate::OFF;
use rusqlite::Connection;
use rustix::process::{Pid, Signal, kill_process_group};

use common::{
    Core, KEY_ID, Root, S3_SECRET, add_rows, core, enable, make_db, put_r2_entry, s, side, stderr,
    stdout,
};

/// The default age key, written.
fn age_key(root: &Root) -> PathBuf {
    let file = root.dirs.data().join("age-identity");
    write_key(&file).expect("age key");
    file
}

/// The config file Litestream reads.
fn config_file(root: &Root) -> PathBuf {
    root.dirs.cache.join("paseka-backup/litestream.yml")
}

/// The variables of the fake litestream's call `n`.
fn env_of(root: &Root, n: usize) -> Vec<String> {
    root.litestream_recorded("env", n)
        .lines()
        .map(str::to_owned)
        .collect()
}

/// Replication on with the core's two databases and the age key.
fn replicating(root: &Root) -> (Core, PathBuf) {
    enable(root);
    let core = core(root);
    let key = age_key(root);
    (core, key)
}

#[test]
fn both_commands_are_refused_with_one_line_while_replication_is_off() {
    let root = Root::new();
    core(&root);
    age_key(&root);
    let db = root.dirs.state.join("paseka/memory/memory.archive");

    let replicate = root.run(&["replicate"]);
    let restore = root.run(&["replica-restore", &s(&db), &s(&root.path.join("out.db"))]);

    for (out, step) in [(&replicate, "replicate"), (&restore, "replica-restore")] {
        assert_eq!(
            (out.status.code(), stdout(out), stderr(out)),
            (
                Some(1),
                Vec::new(),
                format!("paseka-backup: {step}: {OFF}\n")
            )
        );
    }
    assert_eq!(root.litestream_calls(), Vec::<Vec<String>>::new());
}

#[test]
fn replicate_runs_litestream_with_the_keys_and_age_key_in_its_environment_only() {
    let root = Root::new();
    let (_, key_file) = replicating(&root);
    put_r2_entry(&root);
    let key = read_key(&key_file).expect("key");
    let config = config_file(&root);

    let printed = root.run(&["litestream-config"]);
    let out = root.run_with(
        &["replicate"],
        &[("LITESTREAM_AGE_IDENTITY", "parent-identity")],
    );

    assert_eq!(
        (out.status.code(), stderr(&out)),
        (Some(0), String::new()),
        "{:?}",
        stdout(&out)
    );
    assert_eq!(
        stdout(&out),
        [
            format!(
                "replicate: 2 databases by {}, config {}",
                s(&root.bin.join("litestream")),
                s(&config)
            ),
            "fake litestream: replicating".to_owned(),
        ]
    );
    assert_eq!(
        root.litestream_calls(),
        [
            vec!["version".to_owned()],
            vec!["replicate".to_owned(), "-config".to_owned(), s(&config)],
        ]
    );
    let env = env_of(&root, 2);
    for (name, value) in [
        ("LITESTREAM_ACCESS_KEY_ID", KEY_ID),
        ("LITESTREAM_SECRET_ACCESS_KEY", S3_SECRET),
        ("LITESTREAM_AGE_IDENTITY", &key.identity),
        ("LITESTREAM_AGE_RECIPIENT", &key.recipient),
    ] {
        let line = format!("{name}={value}");
        assert_eq!(
            env.iter()
                .filter(|l| l.starts_with(&format!("{name}=")))
                .count(),
            1,
            "{name}"
        );
        assert!(env.contains(&line), "{name}");
    }
    let written = root.litestream_recorded("config", 2);
    assert_eq!(written.as_bytes(), printed.stdout);
    assert_eq!(root.litestream_recorded("mode", 2).trim(), "600");
    let argv = root.litestream_recorded("argv", 2);
    for secret in [KEY_ID, S3_SECRET, &key.identity, &key.recipient] {
        assert!(!written.contains(secret) && !argv.contains(secret));
        assert!(!String::from_utf8_lossy(&out.stdout).contains(secret));
    }
}

/// Waits up to ten seconds for `path` to exist.
fn appears(path: &Path) -> bool {
    let until = Instant::now() + Duration::from_secs(10);
    while !path.exists() {
        if Instant::now() > until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

/// A stop of the unit sends SIGTERM to every process of its control group (issue #943). Litestream
/// 0.3.14 exits 1 when its closing checkpoint is cancelled; that exit must not be the unit's, so
/// `replicate` ends by the signal, which systemd counts as a clean stop, and Litestream still gets
/// the signal and shuts down.
#[test]
fn a_stop_ends_replicate_by_its_signal_while_litestream_shuts_down_with_exit_1() {
    let root = Root::new();
    replicating(&root);
    let mut command = root.command(&["replicate"]);
    command
        .env("FAKE_LITESTREAM_UNTIL_STOPPED", "1")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    let mut child = command.spawn().expect("spawn paseka-backup");
    let group = Pid::from_child(&child);

    assert!(appears(&root.litestream_calls.join("replicating")));
    kill_process_group(group, Signal::TERM).expect("SIGTERM to the group");
    let status = child.wait().expect("wait");

    assert_eq!(
        (status.code(), status.signal()),
        (None, Some(Signal::TERM.as_raw()))
    );
    assert!(appears(&root.litestream_calls.join("stopped")));
}

/// Litestream failing on its own fails the unit, which restarts it.
#[test]
fn replicate_exits_1_when_litestream_fails_on_its_own() {
    let root = Root::new();
    replicating(&root);

    let out = root.run_with(&["replicate"], &[("FAKE_LITESTREAM_EXIT", "1")]);

    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert_eq!(
        stdout(&out).last().map(String::as_str),
        Some("fake litestream: replicating")
    );
}

#[test]
fn replicate_refuses_a_database_not_in_wal_mode_before_starting_litestream() {
    let root = Root::new();
    replicating(&root);
    let app = root.srv.join("app.db");
    make_db(&app, "DELETE", 1);
    root.manifest(
        "m.toml",
        &common::state(&app, "sqlite", "replicate = true\n"),
    );

    let out = root.run(&["replicate"]);

    assert_eq!(
        (out.status.code(), stdout(&out), stderr(&out)),
        (
            Some(1),
            Vec::new(),
            format!(
                "paseka-backup: replicate: the database example/app.db {} is not in WAL mode; \
                 Litestream replicates only WAL databases\n",
                s(&app)
            )
        )
    );
    assert_eq!(root.litestream_calls(), Vec::<Vec<String>>::new());
}

#[test]
fn a_missing_age_key_names_init_and_starts_no_litestream() {
    let root = Root::new();
    enable(&root);
    core(&root);
    let file = root.dirs.data().join("age-identity");

    let out = root.run(&["replicate"]);

    assert_eq!(
        (out.status.code(), stderr(&out)),
        (
            Some(1),
            format!(
                "paseka-backup: age key: {} does not exist; paseka-backup init writes it, run it \
                 first\n",
                s(&file)
            )
        )
    );
    assert_eq!(root.litestream_calls(), Vec::<Vec<String>>::new());
}

#[test]
fn a_litestream_outside_the_0_3_line_or_older_than_0_3_14_is_one_line() {
    let root = Root::new();
    replicating(&root);
    let program = s(&root.bin.join("litestream"));

    for version in ["v0.3.13", "v0.5.2", "(development build)"] {
        root.fake_litestream(&root.bin, version);
        let out = root.run(&["replicate"]);
        let reason = match version {
            "v0.3.13" => "is version 0.3.13, not 0.3.14 or a later 0.3".to_owned(),
            "v0.5.2" => "is version 0.5.2, not 0.3.14 or a later 0.3".to_owned(),
            _ => format!("version cannot be read from \"{version}\""),
        };
        assert_eq!(
            (out.status.code(), stderr(&out)),
            (
                Some(1),
                format!("paseka-backup: litestream: {program} {reason}\n")
            )
        );
    }
    root.fake_litestream(&root.bin, "v0.3.15");
    assert_eq!(root.run(&["replicate"]).status.code(), Some(0));
}

#[test]
fn replica_restore_gives_litestream_its_argv_and_checks_the_output() {
    let root = Root::new();
    let (core, _) = replicating(&root);
    let output = root.path.join("restored/archive.db");
    let config = config_file(&root);

    let latest = root.run(&["replica-restore", &s(&core.archive), &s(&output)]);
    let at_output = root.path.join("restored/at.db");
    let at = root.run(&[
        "replica-restore",
        &s(&core.archive),
        &s(&at_output),
        "2026-01-02T00:30:00Z",
    ]);

    for (out, path, position) in [
        (&latest, &output, "latest"),
        (&at, &at_output, "at 2026-01-02T00:30:00Z"),
    ] {
        assert_eq!(
            (out.status.code(), stdout(out), stderr(out)),
            (
                Some(0),
                vec![format!(
                    "replica-restore: {} -> {} ({position}): integrity_check ok",
                    s(&core.archive),
                    s(path)
                )],
                String::new()
            )
        );
    }
    let restore = |out: &Path, extra: &[&str]| {
        let mut call = ["restore", "-config", &s(&config), "-o", &s(out)]
            .map(str::to_owned)
            .to_vec();
        call.extend(extra.iter().map(|a| (*a).to_owned()));
        call.push(s(&core.archive));
        call
    };
    assert_eq!(
        root.litestream_calls(),
        [
            vec!["version".to_owned()],
            restore(&output, &[]),
            vec!["version".to_owned()],
            restore(&at_output, &["-timestamp", "2026-01-02T00:30:00Z"]),
        ]
    );
    assert!(
        env_of(&root, 2)
            .iter()
            .any(|l| l.starts_with("LITESTREAM_AGE_IDENTITY="))
    );
}

/// The rows of `items` in a copy of `db` without its side files.
fn rows_alone(db: &Path, copy: &Path) -> i64 {
    fs::copy(db, copy).expect("copy");
    Connection::open(copy)
        .expect("open")
        .query_row("SELECT count(*) FROM items", [], |row| row.get(0))
        .expect("count")
}

#[test]
fn replica_restore_checkpoints_the_rows_of_the_outputs_wal_into_it_and_leaves_no_side_file() {
    let root = Root::new();
    let (core, _) = replicating(&root);
    // While this connection is open without checkpoints, its last 3 rows are only in the `-wal`.
    let live = Connection::open(&core.archive).expect("open");
    live.execute_batch("PRAGMA wal_autocheckpoint = 0")
        .expect("no checkpoint");
    add_rows(&live, 3);
    assert_eq!(rows_alone(&core.archive, &root.path.join("live.db")), 2);
    let output = root.path.join("restored/archive.db");

    let out = root.run(&["replica-restore", &s(&core.archive), &s(&output)]);
    drop(live);

    assert_eq!(
        (out.status.code(), stderr(&out)),
        (Some(0), String::new()),
        "{:?}",
        stdout(&out)
    );
    for suffix in ["-wal", "-shm"] {
        assert!(!side(&output, suffix).exists(), "{suffix}");
    }
    assert_eq!(rows_alone(&output, &root.path.join("alone.db")), 5);
}

#[test]
fn a_time_after_the_replicas_end_restores_its_latest_position_with_one_line() {
    let root = Root::new();
    let (core, _) = replicating(&root);
    let output = root.path.join("out.db");
    let time = "2026-01-02T02:00:00Z";

    let out = root.run(&["replica-restore", &s(&core.archive), &s(&output), time]);

    assert_eq!(
        (out.status.code(), stderr(&out)),
        (Some(0), String::new()),
        "{:?}",
        stdout(&out)
    );
    assert_eq!(
        stdout(&out),
        [
            format!(
                "replica-restore: {}: the replica ends before {time}; restoring its latest position",
                s(&core.archive)
            ),
            format!(
                "replica-restore: {} -> {} (latest): integrity_check ok",
                s(&core.archive),
                s(&output)
            ),
        ]
    );
    let calls: Vec<String> = root
        .litestream_calls()
        .iter()
        .map(|c| c[0].clone())
        .collect();
    assert_eq!(calls, ["version", "restore", "generations", "restore"]);
    assert!(!root.litestream_calls()[3].contains(&"-timestamp".to_owned()));
}

#[test]
fn a_time_before_the_replicas_start_fails_with_litestreams_answer() {
    let root = Root::new();
    let (core, _) = replicating(&root);
    let output = root.path.join("out.db");

    let out = root.run(&[
        "replica-restore",
        &s(&core.archive),
        &s(&output),
        "2026-01-01T23:00:00Z",
    ]);

    assert_eq!(
        (out.status.code(), stderr(&out)),
        (
            Some(1),
            "paseka-backup: replica-restore: litestream exited 1\n".to_owned()
        )
    );
    assert_eq!(
        stdout(&out),
        [
            "replica-restore litestream: time=2026-01-02T03:04:05Z level=ERROR msg=\"failed to run\" \
          error=\"no matching backups found\""
        ]
    );
    assert!(!output.exists());
    assert_eq!(root.litestream_calls().len(), 3);
}

#[test]
fn replica_restore_refuses_an_unknown_database_an_existing_output_and_a_bad_time() {
    let root = Root::new();
    let (core, _) = replicating(&root);
    let existing = root.path.join("existing.db");
    fs::write(&existing, "").expect("write");
    let fresh = s(&root.path.join("fresh.db"));

    let cases = [
        (
            vec![s(&core.inbox), fresh.clone()],
            format!(
                "{} is not a replicated database; plan lists them",
                s(&core.inbox)
            ),
        ),
        (
            vec![s(&core.archive), s(&existing)],
            format!("{} exists", s(&existing)),
        ),
        (
            vec![s(&core.archive), fresh.clone(), "yesterday".to_owned()],
            "yesterday is not an RFC 3339 time".to_owned(),
        ),
    ];
    for (args, reason) in cases {
        let mut argv = vec!["replica-restore"];
        argv.extend(args.iter().map(String::as_str));
        let out = root.run(&argv);
        assert_eq!(
            (out.status.code(), stderr(&out)),
            (
                Some(1),
                format!("paseka-backup: replica-restore: {reason}\n")
            )
        );
    }
    assert_eq!(root.litestream_calls(), Vec::<Vec<String>>::new());
}

#[test]
fn the_config_goes_through_a_temporary_of_this_process_and_leaves_another_runs_alone() {
    let root = Root::new();
    replicating(&root);
    let config = config_file(&root);
    let other = config.with_file_name("litestream.yml.tmp");
    common::write(&other, "another run's temporary");

    let out = root.run(&["replicate"]);

    assert_eq!((out.status.code(), stderr(&out)), (Some(0), String::new()));
    assert_eq!(
        fs::read_to_string(&other).expect("the other temporary"),
        "another run's temporary"
    );
    let mut left: Vec<String> = fs::read_dir(config.parent().expect("dir"))
        .expect("read dir")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("litestream.yml"))
        .collect();
    left.sort();
    assert_eq!(left, ["litestream.yml", "litestream.yml.tmp"]);
    assert_eq!(root.litestream_recorded("mode", 2).trim(), "600");
}
