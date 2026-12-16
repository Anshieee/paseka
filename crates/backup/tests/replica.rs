//! `replica-watch` and `replica-check` (ADR-0118 section 16) through the binary, the fake
//! litestream and a fake `systemctl` of `tests/common`: the lag, the episode of two bad checks in
//! a row, the `NRestarts` rule, the watch that cannot run, and the restore and check of each
//! replica after the spool lock.

mod common;

use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::{Duration, UNIX_EPOCH};

use paseka_backup::age::write_key;
use paseka_backup::config::duration_seconds;
use paseka_backup::replicate::OFF;
use paseka_backup::spool::Spool;

use common::{Core, Root, core, s, side, stderr, stdout};

/// The end of the fake litestream's generation, 2026-01-02T01:00:00Z.
const END: u64 = 1_767_315_600;
const UNIT: &str = "paseka-backup-replicate.service";

/// Replication on with the core's two databases, `extra` added to `[replication]`, and the age
/// key; both databases modified `lag` seconds after the replica's end.
fn replicating(root: &Root, extra: &str, lag: u64) -> Core {
    root.backup_toml(&format!("[replication]\nenabled = true\n{extra}"));
    let core = core(root);
    write_key(&root.dirs.data().join("age-identity")).expect("age key");
    for db in [&core.archive, &core.journal] {
        touch(db, END + lag);
    }
    core
}

/// Sets the modification time of `path`, made when absent, to `seconds` since 1970.
fn touch(path: &Path, seconds: u64) {
    File::options()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|f| f.set_modified(UNIX_EPOCH + Duration::from_secs(seconds)))
        .expect("set mtime");
}

fn watch(root: &Root) -> Output {
    root.run(&["replica-watch"])
}

/// The exit code, stdout lines and stderr of a run.
fn ended(out: &Output) -> (Option<i32>, Vec<String>, String) {
    (out.status.code(), stdout(out), stderr(out))
}

fn in_sync(lag: u64, restarts: u64) -> Vec<String> {
    vec![format!(
        "replica-watch: 2 databases within lag_alert 20m, the largest lag {lag} s; {UNIT} active, \
         NRestarts {restarts}"
    )]
}

#[test]
fn lag_alert_reads_the_interval_syntax_of_sync_interval() {
    for (text, seconds) in [("90s", Some(90)), ("20m", Some(1200)), ("2h", Some(7200))] {
        assert_eq!(duration_seconds(text), seconds, "{text}");
    }
    for text in ["0m", "20", "20 m", "1d", "", "m", "1234567890s"] {
        assert_eq!(duration_seconds(text), None, "{text}");
    }
}

#[test]
fn the_lag_is_the_newer_mtime_of_the_database_and_its_wal_after_the_replicas_end() {
    let root = Root::new();
    let core = replicating(&root, "lag_alert = \"90s\"\n", 30);
    root.fake_systemctl("active", 0);

    let synced = watch(&root);
    touch(&side(&core.journal, "-wal"), END + 95);
    let behind = watch(&root);
    touch(&side(&core.journal, "-wal"), END - 600);
    let wal_older = watch(&root);

    assert_eq!(
        ended(&synced),
        (
            Some(0),
            vec![format!(
                "replica-watch: 2 databases within lag_alert 90s, the largest lag 30 s; {UNIT} \
                 active, NRestarts 0"
            )],
            String::new()
        )
    );
    assert_eq!(
        ended(&behind),
        (
            Some(0),
            vec![
                format!(
                    "replica-watch: paseka/engine.journal {} lags its replica by 95 s, above \
                     lag_alert 90s",
                    s(&core.journal)
                ),
                "replica-watch: one bad check; the next one in a row alerts".to_owned(),
            ],
            String::new()
        )
    );
    assert_eq!(wal_older.status.code(), Some(0));
    assert_eq!(
        stdout(&wal_older),
        [format!(
            "replica-watch: 2 databases within lag_alert 90s, the largest lag 30 s; {UNIT} \
             active, NRestarts 0"
        )]
    );
    let generations = root
        .litestream_calls()
        .into_iter()
        .filter(|c| c[0] == "generations")
        .count();
    assert_eq!(generations, 6);
}

#[test]
fn a_database_modified_before_the_replicas_end_has_no_lag() {
    let root = Root::new();
    let core = replicating(&root, "", 0);
    touch(&core.archive, END - 3600);
    root.fake_systemctl("active", 0);

    assert_eq!(
        ended(&watch(&root)),
        (Some(0), in_sync(0, 0), String::new())
    );
}

#[test]
fn only_the_second_bad_check_in_a_row_alerts_and_a_good_one_ends_the_episode() {
    let root = Root::new();
    replicating(&root, "", 10);
    root.fake_systemctl("inactive", 0);
    let cause = format!("{UNIT} is inactive, not active");

    let first = watch(&root);
    let second = watch(&root);
    let third = watch(&root);
    root.fake_systemctl("active", 0);
    let good = watch(&root);
    let after = watch(&root);

    assert_eq!(
        ended(&first),
        (
            Some(0),
            vec![
                format!("replica-watch: {cause}"),
                "replica-watch: one bad check; the next one in a row alerts".to_owned(),
            ],
            String::new()
        )
    );
    assert_eq!(
        ended(&second),
        (
            Some(1),
            Vec::new(),
            format!("paseka-backup: replica-watch: {cause}\n")
        )
    );
    assert_eq!(
        ended(&third),
        (
            Some(0),
            vec![format!("replica-watch: the episode goes on: {cause}")],
            String::new()
        )
    );
    assert_eq!(
        ended(&good),
        (
            Some(0),
            vec![format!(
                "replica-watch: the episode ended: every replica within lag_alert 20m, {UNIT} \
                 active"
            )],
            String::new()
        )
    );
    assert_eq!(ended(&after), (Some(0), in_sync(10, 0), String::new()));
}

#[test]
fn a_good_check_between_two_bad_ones_starts_no_episode() {
    let root = Root::new();
    replicating(&root, "", 10);

    let mut codes = Vec::new();
    for active in ["failed", "active", "failed", "active"] {
        root.fake_systemctl(active, 0);
        codes.push(watch(&root).status.code());
    }

    assert_eq!(codes, [Some(0); 4]);
}

#[test]
fn nrestarts_that_grew_since_the_last_check_is_a_cause_and_a_lower_one_is_not() {
    let root = Root::new();
    replicating(&root, "", 10);
    let grew = |from: u64, to: u64| {
        format!(
            "{UNIT} restarted {} times since the last check, NRestarts {to}",
            to - from
        )
    };

    root.fake_systemctl("active", 3);
    let first = watch(&root);
    root.fake_systemctl("active", 4);
    let once = watch(&root);
    root.fake_systemctl("active", 6);
    let twice = watch(&root);
    root.fake_systemctl("active", 6);
    let steady = watch(&root);
    root.fake_systemctl("active", 0);
    let reset = watch(&root);

    assert_eq!(ended(&first), (Some(0), in_sync(10, 3), String::new()));
    assert_eq!(once.status.code(), Some(0));
    assert_eq!(stdout(&once)[0], format!("replica-watch: {}", grew(3, 4)));
    assert_eq!(
        ended(&twice),
        (
            Some(1),
            Vec::new(),
            format!("paseka-backup: replica-watch: {}\n", grew(4, 6))
        )
    );
    assert_eq!(steady.status.code(), Some(0));
    assert!(stdout(&steady)[0].starts_with("replica-watch: the episode ended: "));
    assert_eq!(ended(&reset), (Some(0), in_sync(10, 0), String::new()));
}

#[test]
fn a_replica_without_a_generation_is_a_cause() {
    let root = Root::new();
    let core = replicating(&root, "", 10);
    root.fake_systemctl("active", 0);

    let out = root.run_with(
        &["replica-watch"],
        &[(
            "FAKE_LITESTREAM_GENERATIONS",
            "name  generation  lag  start  end",
        )],
    );

    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        stdout(&out)[..2],
        [
            format!(
                "replica-watch: paseka/memory.archive {} has no generation in its replica",
                s(&core.archive)
            ),
            format!(
                "replica-watch: paseka/engine.journal {} has no generation in its replica",
                s(&core.journal)
            ),
        ]
    );
}

#[test]
fn a_watch_that_cannot_run_exits_1_with_one_line_and_keeps_its_episode_count() {
    let root = Root::new();
    replicating(&root, "", 10);
    root.fake_systemctl("inactive", 0);
    let first = watch(&root);
    let unread = root.run_with(
        &["replica-watch"],
        &[(
            "FAKE_LITESTREAM_GENERATIONS",
            "name  generation  lag  start  end\nfile  0a  1s  yesterday  today",
        )],
    );
    fs::remove_file(root.bin.join("litestream")).expect("rm litestream");
    let missing = watch(&root);
    root.fake_litestream(&root.bin, "v0.3.14");
    let second = watch(&root);

    assert_eq!(first.status.code(), Some(0));
    assert_eq!(
        ended(&unread),
        (
            Some(1),
            Vec::new(),
            "paseka-backup: replica-watch: litestream generations printed a line it cannot \
             read: \"file  0a  1s  yesterday  today\"\n"
                .to_owned()
        )
    );
    assert_eq!(
        ended(&missing),
        (
            Some(1),
            Vec::new(),
            format!(
                "paseka-backup: litestream: not found in {} or on PATH\n",
                s(&root.dirs.home.join(".local/bin"))
            )
        )
    );
    assert_eq!(second.status.code(), Some(1));
}

#[test]
fn with_replication_off_the_watch_and_the_check_say_so_and_exit_0() {
    let root = Root::new();
    core(&root);

    for step in ["replica-watch", "replica-check"] {
        assert_eq!(
            ended(&root.run(&[step])),
            (Some(0), vec![format!("{step}: {OFF}")], String::new())
        );
    }
    assert_eq!(root.litestream_calls(), Vec::<Vec<String>>::new());
}

/// The directory of the restored copies.
fn check_dir(root: &Root) -> PathBuf {
    root.dirs.cache.join("paseka-backup/replica-check")
}

#[test]
fn replica_check_restores_and_checks_each_replica_then_removes_the_copies() {
    let root = Root::new();
    let core = replicating(&root, "", 0);
    let stale = check_dir(&root).join("0.sqlite3");
    common::write(&stale, "a copy a killed check left");

    let out = root.run(&["replica-check"]);

    assert_eq!(
        ended(&out),
        (
            Some(0),
            [
                ("memory.archive", &core.archive),
                ("engine.journal", &core.journal),
            ]
            .iter()
            .map(|(name, db)| format!(
                "replica-check: paseka/{name} {}: the latest position restored, integrity check ok",
                s(db)
            ))
            .collect(),
            String::new()
        )
    );
    let restores: Vec<Vec<String>> = root
        .litestream_calls()
        .into_iter()
        .filter(|c| c[0] == "restore")
        .collect();
    assert_eq!(restores.len(), 2);
    for (n, call) in restores.iter().enumerate() {
        assert_eq!(
            call[3..5],
            [
                "-o".to_owned(),
                s(&check_dir(&root).join(format!("{n}.sqlite3")))
            ]
        );
        assert!(!call.contains(&"-timestamp".to_owned()));
    }
    assert!(!check_dir(&root).exists());
}

#[test]
fn a_replica_that_does_not_restore_fails_the_check_with_one_line() {
    let root = Root::new();
    let core = replicating(&root, "", 0);

    let out = root.run_with(&["replica-check"], &[("FAKE_LITESTREAM_FAIL_RESTORE", "1")]);

    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr(&out),
        format!(
            "paseka-backup: replica-check: litestream exited 1 restoring paseka/memory.archive \
             {}\npaseka-backup: replica-check: litestream exited 1 restoring \
             paseka/engine.journal {}\n",
            s(&core.archive),
            s(&core.journal)
        )
    );
    assert!(!check_dir(&root).exists());
}

#[test]
fn a_restored_copy_that_fails_its_check_fails_the_check() {
    let root = Root::new();
    let core = replicating(&root, "", 0);
    fs::write(&core.journal, vec![0x5a; 8192]).expect("garbage");

    let out = root.run(&["replica-check"]);

    assert_eq!(out.status.code(), Some(1));
    assert_eq!(stdout(&out).len(), 1, "{:?}", stdout(&out));
    let err = stderr(&out);
    assert!(
        err.starts_with(&format!(
            "paseka-backup: replica-check: paseka/engine.journal {} integrity_check of the copy ",
            s(&core.journal)
        )) && err.lines().count() == 1,
        "{err}"
    );
}

#[test]
fn replica_check_waits_for_the_spool_lock_of_the_nightly_run() {
    let root = Root::new();
    replicating(&root, "", 0);
    let held = Spool::open(&root.spool()).expect("lock");

    let mut child = root
        .command(&["replica-check"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");
    let mut lines = BufReader::new(child.stdout.take().expect("stdout")).lines();
    let waiting = lines.next().expect("a line").expect("read");
    let restores_while_held = root
        .litestream_calls()
        .iter()
        .filter(|c| c[0] == "restore")
        .count();
    drop(held);
    let rest: Vec<String> = lines.map(|l| l.expect("read")).collect();
    let status = child.wait().expect("wait");

    assert_eq!(
        waiting,
        format!(
            "replica-check: the spool {} is locked by another run; waiting for it",
            s(&root.spool())
        )
    );
    assert_eq!(restores_while_held, 0);
    assert_eq!((status.code(), rest.len()), (Some(0), 2), "{rest:?}");
}
