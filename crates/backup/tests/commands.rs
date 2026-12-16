//! The `[[pre]]` commands and the command states of `paseka-backup backup` against the fake
//! restic of `tests/common` (ADR-0118 sections 4.3, 6 and 7.4).

mod common;

use std::fs::{self, File};
use std::os::unix::fs::MetadataExt;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use common::{Root, make_db, s, state, stderr, stdout, write};
use paseka_backup::spool::Spool;

const MIB: u64 = 1 << 20;
/// Well above a killed or ended child's run, well below a timeout nobody enforced.
const PROMPT: Duration = Duration::from_secs(20);

fn toml_array(argv: &[&str]) -> String {
    let items: Vec<String> = argv.iter().map(|a| format!("\"{a}\"")).collect();
    format!("[{}]", items.join(", "))
}

fn pre(argv: &[&str], extra: &str) -> String {
    format!("[[pre]]\nargv = {}\n{extra}", toml_array(argv))
}

/// A command state `example/dump.bin` labelled `/srv/example/dump`.
fn command_state(argv: &[&str], extra: &str) -> String {
    format!(
        "[[state]]\nmodule = \"example\"\npath = \"/srv/example/dump\"\nkind = \"command\"\n\
         name = \"dump.bin\"\nargv = {}\n{extra}",
        toml_array(argv)
    )
}

/// The names in the spool directory of module `example`.
fn module_files(root: &Root) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(root.spool().join("example"))
        .expect("module dir")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// A run of `backup` and how long it took.
fn timed(root: &Root) -> (Output, Duration) {
    let started = Instant::now();
    let out = root.run(&["backup"]);
    (out, started.elapsed())
}

#[test]
fn a_failed_pre_warns_or_fails_by_fatal_and_the_copies_and_the_backup_still_run() {
    let root = Root::new();
    root.initialised();
    let db = root.srv.join("app.db");
    make_db(&db, "DELETE", 1);
    let absent = root.srv.join("no-such-program");
    let script = "readlink /proc/self/fd/0; echo pre-err >&2; exit 3";
    let pres = |fatal: bool| {
        let extra = format!("fatal = {fatal}\n");
        vec![
            pre(&["sh", "-c", script], &extra),
            pre(&["sleep", "30"], &format!("timeout_s = 1\n{extra}")),
            pre(&[&s(&absent)], &extra),
            state(&db, "sqlite", ""),
        ]
    };
    let exited = format!("sh -c {script}: exited 3");
    let timed_out = "sleep 30: timed out after 1 s".to_owned();
    let not_run = format!(
        "{}: cannot be run: No such file or directory (os error 2)",
        s(&absent)
    );
    let copy = root.spool().join("example/app.db");

    root.without_core("", &pres(false).join("\n"));
    let stdin = root.srv.join("stdin.txt");
    write(&stdin, "the run's own stdin\n");
    let started = Instant::now();
    let out = root
        .command(&["backup"])
        .stdin(File::open(&stdin).expect("stdin"))
        .output()
        .expect("run");
    assert!(started.elapsed() < PROMPT);
    assert_eq!(
        (out.status.code(), stderr(&out)),
        (Some(0), String::new()),
        "{:?}",
        stdout(&out)
    );
    let lines = stdout(&out);
    let warnings: Vec<&String> = lines
        .iter()
        .filter(|l| l.starts_with("warning: "))
        .collect();
    let warned = [&exited, &timed_out, &not_run]
        .map(|p| format!("warning: pre {p}; the run goes on with the data as it is"));
    assert_eq!(warnings, warned.iter().collect::<Vec<_>>());
    let output: Vec<&String> = lines
        .iter()
        .filter(|l| l.starts_with("pre output: "))
        .collect();
    assert_eq!(output, ["pre output: /dev/null", "pre output: pre-err"]);
    assert!(copy.is_file());
    assert_eq!(root.restic_calls_any_day().len(), 5);
    assert!(root.last_files_from().contains(&s(&copy)));

    root.without_core("", &pres(true).join("\n"));
    let (out, took) = timed(&root);
    assert!(took < PROMPT);
    assert_eq!(
        (out.status.code(), stderr(&out)),
        (
            Some(1),
            [&exited, &timed_out, &not_run]
                .map(|p| format!("paseka-backup: pre: {p}\n"))
                .concat()
        )
    );
    assert!(!stdout(&out).iter().any(|l| l.starts_with("warning: ")));
    assert!(
        stdout(&out)
            .iter()
            .any(|l| l.starts_with(&format!("reused {} -> ", s(&db))))
    );
    assert_eq!(root.restic_calls_any_day().len(), 10);
    assert_eq!(root.restic_calls_any_day()[6][2], "backup");
    assert!(
        stdout(&out)
            .last()
            .is_some_and(|l| l.contains(" s, 3 failures, "))
    );
}

#[test]
fn a_timed_out_child_ends_at_its_timeout_while_a_setsid_grandchild_holds_its_pipes() {
    let root = Root::new();
    root.initialised();
    let pids = root.srv.join("pids");
    // The grandchild leaves the child's process group and keeps its stdout and stderr open.
    let script = format!("setsid sleep 30 & echo $! >> {}; sleep 30", s(&pids));
    root.without_core(
        "",
        &[
            pre(&["sh", "-c", &script], "timeout_s = 1\nfatal = true\n"),
            command_state(&["sh", "-c", &script], "max_mb = 1\ntimeout_s = 1\n"),
        ]
        .join("\n"),
    );
    let (out, took) = timed(&root);
    for pid in fs::read_to_string(&pids).expect("pids").lines() {
        Command::new("kill").arg(pid).status().expect("kill");
    }
    assert!(took < Duration::from_secs(10), "{took:?}");
    assert_eq!(
        (out.status.code(), stderr(&out)),
        (
            Some(1),
            format!(
                "paseka-backup: pre: sh -c {script}: timed out after 1 s\n\
                 paseka-backup: command: example/dump.bin: timed out after 1 s\n"
            )
        )
    );
    assert_eq!(root.restic_calls_any_day().len(), 5);
}

#[test]
fn a_command_output_within_max_mb_lands_in_the_spool_and_a_failed_one_keeps_the_previous() {
    let root = Root::new();
    root.initialised();
    let source = root.srv.join("source.bin");
    let bytes: Vec<u8> = (0..1000u32).map(|i| (i % 251) as u8).collect();
    write(&source, &bytes);
    let dest = root.spool().join("example/dump.bin");

    root.without_core(
        "",
        &command_state(&["head", "-c", "1000", &s(&source)], "max_mb = 1\n"),
    );
    let out = root.run(&["backup"]);
    assert_eq!(
        (out.status.code(), stderr(&out)),
        (Some(0), String::new()),
        "{:?}",
        stdout(&out)
    );
    assert_eq!(fs::read(&dest).expect("output"), bytes);
    assert_eq!(fs::metadata(&dest).expect("output").mode() & 0o777, 0o600);
    assert!(root.last_files_from().contains(&s(&dest)));
    assert!(
        stdout(&out).iter().any(|l| l.starts_with(&format!(
            "command example/dump.bin -> {}: 1000 B (",
            s(&dest)
        ))),
        "{:?}",
        stdout(&out)
    );

    let cases: [(&[&str], &str, &str); 4] = [
        (&["yes", "synthetic"], "", "its output is longer than 1 MiB"),
        (
            &["sh", "-c", "echo partial; echo why >&2; exit 2"],
            "",
            "exited 2",
        ),
        (&["true"], "", "its output is empty"),
        (
            &["sh", "-c", "echo started; sleep 30"],
            "timeout_s = 1\n",
            "timed out after 1 s",
        ),
    ];
    for (argv, extra, reason) in cases {
        root.without_core("", &command_state(argv, &format!("max_mb = 1\n{extra}")));
        let (out, took) = timed(&root);
        assert!(took < PROMPT, "{argv:?} took {took:?}");
        assert_eq!(
            (out.status.code(), stderr(&out)),
            (
                Some(1),
                format!(
                    "paseka-backup: command: example/dump.bin: {reason}; the previous output is kept\n"
                )
            ),
            "{argv:?}"
        );
        assert_eq!(fs::read(&dest).expect("output"), bytes, "{argv:?}");
        assert_eq!(module_files(&root), ["dump.bin"], "{argv:?}");
        assert!(root.last_files_from().contains(&s(&dest)), "{argv:?}");
        if reason == "exited 2" {
            assert!(stdout(&out).contains(&"command example/dump.bin stderr: why".to_owned()));
        }
    }
}

#[test]
fn a_command_whose_requires_is_missing_is_skipped_and_keeps_its_previous_output() {
    let root = Root::new();
    root.initialised();
    let requires = root.srv.join("docs");
    fs::create_dir_all(&requires).expect("mkdir");
    let dest = root.spool().join("example/dump.bin");
    let requires_key = format!("max_mb = 1\nrequires = \"{}\"\n", s(&requires));

    root.without_core(
        "",
        &command_state(&["echo", "synthetic dump"], &requires_key),
    );
    let out = root.run(&["backup"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(fs::read(&dest).expect("output"), b"synthetic dump\n");

    fs::remove_dir(&requires).expect("rm");
    root.without_core("", &command_state(&["false"], &requires_key));
    let out = root.run(&["backup"]);
    assert_eq!(
        (out.status.code(), stderr(&out)),
        (Some(0), String::new()),
        "{:?}",
        stdout(&out)
    );
    let skipped: Vec<String> = stdout(&out)
        .into_iter()
        .filter(|l| l.starts_with("skipped ") || l.starts_with("command "))
        .collect();
    assert_eq!(
        skipped,
        [format!(
            "skipped command example /srv/example/dump: {} does not exist",
            s(&requires)
        )]
    );
    assert_eq!(fs::read(&dest).expect("output"), b"synthetic dump\n");
    assert!(root.last_files_from().contains(&s(&dest)));
}

#[test]
fn the_free_space_check_counts_max_mb_of_each_due_command_state() {
    let root = Root::new();
    root.initialised();
    let db = root.srv.join("app.db");
    make_db(&db, "DELETE", 1);
    let size = fs::metadata(&db).expect("db").len();
    let spool = root.spool();
    let free = Spool::open(&spool)
        .expect("spool")
        .free_bytes()
        .expect("free");
    assert!(size < free, "the database alone fits");
    // Twice the free space, so that what parallel tests free meanwhile cannot make it fit.
    let max_mb = 2 * (free / MIB) + 1;
    let dump = |extra: &str| {
        command_state(
            &["echo", "synthetic dump"],
            &format!("max_mb = {max_mb}\n{extra}"),
        )
    };

    root.without_core("", &[state(&db, "sqlite", ""), dump("")].join("\n"));
    let out = root.run(&["backup"]);
    assert_eq!(out.status.code(), Some(1));
    let err = stderr(&out);
    let prefix = format!("paseka-backup: spool: {} has ", s(&spool));
    let suffix = format!(
        " MiB free, the copies of this run need up to {} MiB\n",
        (size + max_mb * MIB).div_ceil(MIB)
    );
    let mib = err
        .strip_prefix(&prefix)
        .and_then(|rest| rest.strip_suffix(&suffix))
        .unwrap_or_else(|| panic!("{err}"));
    assert!(mib.parse::<u64>().expect("MiB") <= free / MIB + 1);
    assert!(!spool.join("example").exists(), "no copy and no output");
    assert_eq!(root.restic_calls(), [vec!["version".to_owned()]]);

    let absent = root.srv.join("absent");
    root.without_core(
        "",
        &[
            state(&db, "sqlite", ""),
            dump(&format!("requires = \"{}\"\n", s(&absent))),
        ]
        .join("\n"),
    );
    let out = root.run(&["backup"]);
    assert_eq!(
        (out.status.code(), stderr(&out)),
        (Some(0), String::new()),
        "{:?}",
        stdout(&out)
    );
    assert_eq!(module_files(&root), ["app.db"]);
}
