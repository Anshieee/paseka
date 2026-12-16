//! Retention and check after a repository's snapshot (ADR-0118 sections 6 and 9) against the fake
//! restic of `tests/common`: the run through the library on an injected day, and its failures
//! through the binary, whose lines are the same on every day.

mod common;

use std::ffi::OsString;

use common::{
    Root, backup_args, check_args, forget_args, on_repo, state, stderr, stdout, unlock_args, write,
};
use paseka_backup::day::Day;
use paseka_backup::{config, run};

/// One `dir` state and the default repository, which holds a `config`; `backup` added to the
/// `[backup]` table and `retention` as `[retention]`.
fn configure(root: &Root, backup: &str, retention: &str) {
    root.initialised();
    let notes = root.srv.join("notes");
    write(&notes.join("a.txt"), "a");
    root.backup_toml(&format!(
        "[backup]\ncore = false\n{backup}\n[retention]\n{retention}"
    ));
    root.manifest("m.toml", &state(&notes, "dir", ""));
}

/// `backup` through the library on `day` with the fake restic's variables `env`; its exit code.
fn back_up_on(root: &Root, day: Day, env: &[(&str, &str)]) -> u8 {
    let config = config::load(&root.dirs).expect("config");
    let mut parent = root.env();
    parent.extend(
        env.iter()
            .map(|(name, value)| (OsString::from(name), OsString::from(value))),
    );
    run::backup(&config, &root.dirs, &parent, day, Vec::new())
}

fn day(year: i64, month: i64, date: i64) -> Day {
    Day::civil(year, month, date).expect("a date")
}

fn owned(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| (*a).to_owned()).collect()
}

#[test]
fn off_the_prune_day_forget_keeps_by_the_retention_and_each_keep_tag_then_one_check_runs() {
    let root = Root::new();
    configure(
        &root,
        "host = \"example-host\"\n",
        "keep_daily = 3\nkeep_weekly = 2\nkeep_monthly = 12\n\
         keep_tags = [\"final-2026\", \"before-move\"]\nprune_weekday = \"sun\"\n",
    );
    assert_eq!(back_up_on(&root, day(2026, 11, 30), &[]), 0);
    let forget = owned(&[
        "forget",
        "--tag",
        "nightly",
        "--host",
        "example-host",
        "--group-by",
        "host,tags",
        "--keep-daily",
        "3",
        "--keep-weekly",
        "2",
        "--keep-monthly",
        "12",
        "--keep-tag",
        "final-2026",
        "--keep-tag",
        "before-move",
        "--retry-lock",
        "10m",
    ]);
    assert_eq!(
        root.restic_calls(),
        [
            owned(&["version"]),
            on_repo(&root, &backup_args(&root, "example-host")),
            on_repo(&root, &unlock_args()),
            on_repo(&root, &forget),
            on_repo(&root, &check_args()),
        ]
    );
}

#[test]
fn on_the_prune_day_forget_prunes_and_a_second_check_reads_the_iso_weeks_part_of_the_data() {
    let cases = [
        (day(2026, 11, 29), "sun", 21),
        (day(2026, 11, 30), "mon", 22),
        (day(2027, 1, 3), "sun", 26),
        (day(2021, 1, 3), "sun", 26),
        (day(2024, 12, 29), "sun", 25),
        (day(2024, 12, 30), "mon", 2),
    ];
    for (today, weekday, part) in cases {
        let root = Root::new();
        configure(
            &root,
            "",
            &format!("keep_tags = [\"final-2026\"]\nprune_weekday = \"{weekday}\"\n"),
        );
        assert_eq!(back_up_on(&root, today, &[]), 0, "{today:?}");
        let mut forget = forget_args("paseka", &["final-2026"]);
        forget.insert(forget.len() - 2, "--prune".to_owned());
        let sampled = owned(&[
            "check",
            &format!("--read-data-subset={part}/28"),
            "--retry-lock",
            "10m",
        ]);
        assert_eq!(
            root.restic_calls()[2..],
            [
                on_repo(&root, &unlock_args()),
                on_repo(&root, &forget),
                on_repo(&root, &check_args()),
                on_repo(&root, &sampled),
            ],
            "{today:?}"
        );
    }
}

#[test]
fn a_failed_check_on_the_prune_day_fails_the_run_and_skips_the_data_check() {
    let root = Root::new();
    configure(&root, "", "");
    assert_eq!(
        back_up_on(&root, day(2026, 11, 29), &[("FAKE_RESTIC_CHECK_EXIT", "1")]),
        1
    );
    let calls = root.restic_calls();
    assert_eq!(calls.len(), 5);
    assert_eq!(calls[4], on_repo(&root, &check_args()));
}

#[test]
fn unlock_removes_only_stale_locks_before_forget_and_its_failure_is_one_warning_line() {
    let root = Root::new();
    configure(&root, "", "");
    let calls = |root: &Root| {
        [
            owned(&["version"]),
            on_repo(root, &backup_args(root, "paseka")),
            on_repo(root, &unlock_args()),
            on_repo(root, &forget_args("paseka", &[])),
            on_repo(root, &check_args()),
        ]
    };

    let out = root.run(&["backup"]);
    assert_eq!((out.status.code(), stderr(&out)), (Some(0), String::new()));
    assert!(
        stdout(&out).contains(&"unlock local restic: successfully removed 1 locks".to_owned()),
        "{:?}",
        stdout(&out)
    );

    let out = root.run_with(&["backup"], &[("FAKE_RESTIC_UNLOCK_EXIT", "1")]);
    assert_eq!((out.status.code(), stderr(&out)), (Some(0), String::new()));
    let warnings: Vec<String> = stdout(&out)
        .into_iter()
        .filter(|l| l.starts_with("warning: "))
        .collect();
    assert_eq!(
        warnings,
        ["warning: unlock local: restic exited 1; forget runs anyway"]
    );
    assert_eq!(
        root.restic_calls_any_day(),
        [calls(&root), calls(&root)].concat()
    );
    assert!(
        !root
            .restic_calls()
            .iter()
            .flatten()
            .any(|arg| arg == "--remove-all")
    );
}

#[test]
fn a_failed_forget_fails_the_run_and_skips_that_repositorys_check() {
    let root = Root::new();
    configure(&root, "", "");
    let out = root.run_with(&["backup"], &[("FAKE_RESTIC_FORGET_EXIT", "1")]);
    assert_eq!(
        (out.status.code(), stderr(&out)),
        (
            Some(1),
            "paseka-backup: forget: local: restic exited 1\n".to_owned()
        )
    );
    assert_eq!(
        root.restic_calls_any_day(),
        [
            owned(&["version"]),
            on_repo(&root, &backup_args(&root, "paseka")),
            on_repo(&root, &unlock_args()),
            on_repo(&root, &forget_args("paseka", &[])),
        ]
    );
    let lines = stdout(&out);
    assert!(
        lines.contains(&"forget local restic: keep 1 snapshots:".to_owned()),
        "{lines:?}"
    );
    assert!(
        lines.last().is_some_and(|l| l.contains(" s, 1 failures, ")),
        "{lines:?}"
    );
}

#[test]
fn a_failed_check_fails_the_run_with_its_line() {
    let root = Root::new();
    configure(&root, "", "");
    let out = root.run_with(&["backup"], &[("FAKE_RESTIC_CHECK_EXIT", "1")]);
    assert_eq!(
        (out.status.code(), stderr(&out)),
        (
            Some(1),
            "paseka-backup: check: local: restic exited 1\n".to_owned()
        )
    );
    assert!(
        stdout(&out).contains(&"check local restic: no errors were found".to_owned()),
        "{:?}",
        stdout(&out)
    );
}
