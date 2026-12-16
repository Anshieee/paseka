//! The repository `r2` from the stash entry `CLOUDFLARE_R2_BACKUP` (ADR-0163) against a scratch
//! stash and the fake restic of `tests/common`: `plan` lists it as a copy of the first repository,
//! `backup` probes, initialises and copies to it with its S3 keys only in the environment of its
//! own commands, a malformed entry fails it alone, and without the entry nothing changes.

mod common;

use std::path::PathBuf;

use common::{
    KEY, Root, SNAPSHOT, backup_args, check_args, forget_args, s, state, stderr, stdout,
    unlock_args, write,
};

const ENDPOINT: &str = "https://0123456789abcdef0123456789abcdef.r2.cloudflarestorage.com";
const URL: &str =
    "s3:https://0123456789abcdef0123456789abcdef.r2.cloudflarestorage.com/paseka-example";
const KEY_ID: &str = "synthid0000";
const S3_SECRET: &str = "r2-secret-0000";

/// The entry's value as `paseka-tg` writes it.
fn entry() -> String {
    serde_json::json!({
        "endpoint": ENDPOINT,
        "bucket": "paseka-example",
        "access_key_id": KEY_ID,
        "secret_access_key": S3_SECRET,
    })
    .to_string()
}

/// `backup.toml` without the core's manifest holding the existing local repository `near` with
/// its key, and one `dir` state; returns the repository's path.
fn configure(root: &Root) -> String {
    let notes = root.srv.join("notes");
    write(&notes.join("a.txt"), "a");
    write(&root.password(), KEY);
    let near: PathBuf = root.path.join("repos/near");
    write(&near.join("config"), "");
    root.backup_toml(&format!(
        "[backup]\ncore = false\n\n[[repository]]\nname = \"near\"\nurl = \"{}\"\n",
        s(&near)
    ));
    root.manifest("m.toml", &state(&notes, "dir", ""));
    s(&near)
}

/// A restic call on `url` with `args`.
fn on(url: &str, args: Vec<String>) -> Vec<String> {
    let mut call = vec!["--repo".to_owned(), url.to_owned()];
    call.extend(args);
    call
}

fn words(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn plan_lists_r2_as_a_copy_of_the_first_repository_from_the_stash_of_paseka_toml() {
    let root = Root::new();
    let near = configure(&root);
    let stash = root.path.join("elsewhere/stash");
    write(
        &root.dirs.paseka_toml,
        format!("[stash]\ndir = \"{}\"\n", s(&stash)),
    );
    let secret = paseka_stash::Secret {
        name: "CLOUDFLARE_R2_BACKUP".to_owned(),
        comment: String::new(),
        value: entry(),
    };
    paseka_stash::Store::new(&stash).put(&secret, 1).unwrap();

    let out = root.run(&["plan"]);

    assert_eq!((out.status.code(), stderr(&out)), (Some(0), String::new()));
    let lines = stdout(&out);
    let repositories: Vec<&String> = lines
        .iter()
        .filter(|l| l.starts_with("repository "))
        .collect();
    assert_eq!(
        repositories,
        [
            &format!("repository near {near}"),
            &format!(
                "repository r2 {URL} (copy from near) (from the stash entry CLOUDFLARE_R2_BACKUP)"
            ),
        ]
    );
    assert!(!lines.iter().any(|l| l.contains(S3_SECRET)), "{lines:?}");
}

#[test]
fn without_the_entry_the_plan_is_unchanged_and_a_token_without_it_says_it_is_not_set_up() {
    let root = Root::new();
    configure(&root);
    let before = root.run(&["plan"]);
    root.put_secret("GITHUB_TOKEN", "github-github-0000");

    let other = root.run(&["plan"]);

    assert_eq!(other.status.code(), Some(0));
    assert_eq!(
        (stdout(&other), stderr(&other)),
        (stdout(&before), stderr(&before))
    );

    root.put_secret("CLOUDFLARE_API_TOKEN", "cloudflare-cloudflare-0000");
    let token = root.run(&["plan"]);
    assert_eq!(token.status.code(), Some(0));
    let mut expected = stdout(&before);
    let at = expected
        .iter()
        .position(|l| l.starts_with("retention "))
        .unwrap();
    expected.insert(
        at,
        "r2: not set up: the stash holds CLOUDFLARE_API_TOKEN without CLOUDFLARE_R2_BACKUP; the \
         bot's answer to /secret CLOUDFLARE_API_TOKEN said why, and saving the token again retries"
            .to_owned(),
    );
    assert_eq!(stdout(&token), expected);
}

#[test]
fn backup_probes_inits_and_copies_to_r2_with_its_keys_only_in_its_commands_environment() {
    let root = Root::new();
    let near = configure(&root);
    root.put_secret("CLOUDFLARE_R2_BACKUP", &entry());

    let out = root.run_with(&["backup"], &[("FAKE_RESTIC_NEW_REPOS", URL)]);

    assert_eq!(
        (out.status.code(), stderr(&out)),
        (Some(0), String::new()),
        "{:?}",
        stdout(&out)
    );
    let password = s(&root.password());
    assert_eq!(
        root.restic_calls_any_day(),
        [
            words(&["version"]),
            on(&near, backup_args(&root, "paseka")),
            on(&near, unlock_args()),
            on(&near, forget_args("paseka", &[])),
            on(&near, check_args()),
            on(URL, words(&["cat", "config", "--retry-lock", "10m"])),
            on(
                URL,
                words(&[
                    "init",
                    "--from-repo",
                    &near,
                    "--from-password-file",
                    &password,
                    "--copy-chunker-params",
                ])
            ),
            on(
                URL,
                words(&[
                    "copy",
                    "--from-repo",
                    &near,
                    "--from-password-file",
                    &password,
                    SNAPSHOT,
                    "--retry-lock",
                    "10m",
                ])
            ),
            on(URL, unlock_args()),
            on(URL, forget_args("paseka", &[])),
            on(URL, check_args()),
        ]
    );
    let keys = [
        format!("AWS_ACCESS_KEY_ID={KEY_ID}"),
        format!("AWS_SECRET_ACCESS_KEY={S3_SECRET}"),
    ];
    for (n, call) in root.restic_calls().iter().enumerate() {
        let env = root.recorded_lines("env", n + 1);
        let on_r2 = call.get(1).is_some_and(|url| url == URL);
        for key in &keys {
            assert_eq!(env.contains(key), on_r2, "call {call:?}");
        }
        assert!(!call.iter().any(|a| a.contains(S3_SECRET)), "{call:?}");
    }
    let shown = stdout(&out);
    assert!(
        shown
            .iter()
            .any(|l| l.starts_with(&format!("init r2: {URL} ("))),
        "{shown:?}"
    );
    assert!(
        shown.contains(&format!("copy r2: snapshot {SNAPSHOT} of near")),
        "{shown:?}"
    );
    assert!(!shown.iter().any(|l| l.contains(S3_SECRET)), "{shown:?}");
}

#[test]
fn a_malformed_entry_is_one_failure_line_and_the_other_repositories_still_run() {
    let root = Root::new();
    let near = configure(&root);
    root.put_secret("CLOUDFLARE_R2_BACKUP", "not json");
    let line = "paseka-backup: r2: stash entry CLOUDFLARE_R2_BACKUP: the value is not a JSON \
                object; the repository r2 is left out\n";

    let plan = root.run(&["plan"]);
    assert_eq!(
        (plan.status.code(), stderr(&plan)),
        (Some(1), line.to_owned())
    );

    let out = root.run(&["backup"]);
    assert_eq!(
        (out.status.code(), stderr(&out)),
        (Some(1), line.to_owned())
    );
    assert_eq!(
        root.restic_calls_any_day(),
        [
            words(&["version"]),
            on(&near, backup_args(&root, "paseka")),
            on(&near, unlock_args()),
            on(&near, forget_args("paseka", &[])),
            on(&near, check_args()),
        ]
    );
}
