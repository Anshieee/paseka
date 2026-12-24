//! The store at rest: put, get, replace, delete and list, the modes of its directory and files,
//! no value in clear in `secrets.json`, and a symlinked or open file refused on read.

#![allow(missing_docs, clippy::unwrap_used)]

use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use paseka_stash::{Entry, Secret, Store, StoreError};

/// A fresh directory under the system temp directory, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("paseka-stash-{}-{tag}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn secret(name: &str, comment: &str, value: &str) -> Secret {
    Secret {
        name: name.to_owned(),
        comment: comment.to_owned(),
        value: value.to_owned(),
    }
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

#[test]
fn an_absent_store_is_empty_and_reading_makes_nothing() {
    let scratch = Scratch::new("absent");
    let store = Store::new(scratch.0.join("stash"));
    assert_eq!(store.list().unwrap(), Vec::<Entry>::new());
    assert_eq!(store.values().unwrap(), Vec::<(String, String)>::new());
    assert_eq!(store.get("x").unwrap(), None);
    assert!(!scratch.0.join("stash").exists());
    assert!(!store.delete("x").unwrap());
}

#[test]
fn put_get_replace_delete_and_list_keep_values_sealed_with_private_modes() {
    let scratch = Scratch::new("cycle");
    let dir = scratch.0.join("state").join("stash");
    let store = Store::new(&dir);
    let key_text = "-----BEGIN KEY-----\nAAAA-plain-marker\n-----END KEY-----\n";
    assert!(
        !store
            .put(&secret("deploy_key", "the VM", key_text), 100)
            .unwrap()
    );
    assert!(
        !store
            .put(&secret("github_token", "", "plain-marker-2"), 101)
            .unwrap()
    );

    assert_eq!(mode(&dir), 0o700);
    assert_eq!(mode(&dir.join("key")), 0o600);
    assert_eq!(mode(&dir.join("secrets.json")), 0o600);
    assert_eq!(fs::read(dir.join("key")).unwrap().len(), 32);
    let file = fs::read_to_string(dir.join("secrets.json")).unwrap();
    assert!(!file.contains("plain-marker"), "{file}");
    assert!(file.contains("\"deploy_key\""));
    let doc: serde_json::Value = serde_json::from_str(&file).unwrap();
    assert_eq!(doc["v"], 1);
    for field in ["name", "comment", "updated", "nonce", "ct"] {
        assert!(doc["secrets"][0].get(field).is_some(), "{field}");
    }
    let names: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names.len(), 2, "{names:?}");

    assert_eq!(store.get("deploy_key").unwrap().as_deref(), Some(key_text));
    assert_eq!(
        store.list().unwrap(),
        [
            Entry {
                name: "deploy_key".into(),
                comment: "the VM".into(),
                updated: 100
            },
            Entry {
                name: "github_token".into(),
                comment: String::new(),
                updated: 101
            },
        ]
    );

    assert!(
        store
            .put(&secret("deploy_key", "new", "second"), 200)
            .unwrap()
    );
    assert_eq!(store.get("deploy_key").unwrap().as_deref(), Some("second"));
    assert_eq!(store.list().unwrap()[0].updated, 200);
    assert_eq!(store.list().unwrap()[0].comment, "new");
    assert_eq!(
        store.values().unwrap(),
        [
            ("deploy_key".to_owned(), "second".to_owned()),
            ("github_token".to_owned(), "plain-marker-2".to_owned()),
        ]
    );

    assert!(store.delete("deploy_key").unwrap());
    assert!(!store.delete("deploy_key").unwrap());
    assert_eq!(store.get("deploy_key").unwrap(), None);
    assert_eq!(store.list().unwrap().len(), 1);
    // Another store over the same directory reads what this one wrote.
    let reader = Store::new(&dir);
    assert_eq!(
        reader.get("github_token").unwrap().as_deref(),
        Some("plain-marker-2")
    );
}

#[test]
fn an_invalid_secret_is_not_written() {
    let scratch = Scratch::new("invalid");
    let store = Store::new(scratch.0.join("stash"));
    assert!(store.put(&secret("two words", "", "v"), 1).is_err());
    assert!(store.put(&secret("n", "", ""), 1).is_err());
    assert!(!scratch.0.join("stash").exists());
}

#[test]
fn a_value_under_another_key_or_a_lost_key_is_an_error_naming_no_value() {
    let scratch = Scratch::new("tamper");
    let dir = scratch.0.join("stash");
    let store = Store::new(&dir);
    store.put(&secret("n", "", "hidden-value"), 1).unwrap();
    fs::write(dir.join("key"), [7u8; 32]).unwrap();
    let error = store.get("n").unwrap_err().to_string();
    assert!(error.contains("does not open"), "{error}");
    assert!(!error.contains("hidden-value"));
    fs::remove_file(dir.join("key")).unwrap();
    assert!(store.values().is_err());
    // A lost key is never replaced while sealed values remain.
    assert!(store.put(&secret("m", "", "v"), 2).is_err());
    assert!(!dir.join("key").exists());
}

/// Replaces `path` by a symlink to `target`.
fn link(target: &Path, path: &Path) {
    fs::remove_file(path).unwrap();
    std::os::unix::fs::symlink(target, path).unwrap();
}

#[test]
fn a_symlinked_key_or_secrets_file_is_refused_on_read() {
    let scratch = Scratch::new("symlink");
    let dir = scratch.0.join("stash");
    let store = Store::new(&dir);
    store
        .put(&secret("github_token", "", "own-value"), 1)
        .unwrap();
    // A store elsewhere, whose files are linked into this one.
    let planted = scratch.0.join("planted");
    Store::new(&planted)
        .put(&secret("github_token", "", "planted-value"), 1)
        .unwrap();

    let refused = |name: &str| format!("{}: must not be a symlink", dir.join(name).display());
    link(&planted.join("secrets.json"), &dir.join("secrets.json"));
    for error in [
        store.list().unwrap_err(),
        store.get("github_token").unwrap_err(),
        store.values().unwrap_err(),
        store.put(&secret("other", "", "v"), 2).unwrap_err(),
    ] {
        assert_eq!(error.to_string(), refused("secrets.json"));
    }

    fs::remove_file(dir.join("secrets.json")).unwrap();
    fs::copy(planted.join("secrets.json"), dir.join("secrets.json")).unwrap();
    link(&planted.join("key"), &dir.join("key"));
    for error in [
        store.get("github_token").unwrap_err(),
        store.values().unwrap_err(),
        // Nor does the linked key seal a new value.
        store.put(&secret("other", "", "v"), 2).unwrap_err(),
    ] {
        assert_eq!(error.to_string(), refused("key"));
    }
}

#[test]
fn a_key_or_secrets_file_open_to_group_or_other_is_refused_on_read() {
    let scratch = Scratch::new("open-mode");
    let dir = scratch.0.join("stash");
    let store = Store::new(&dir);
    store.put(&secret("n", "", "hidden-value"), 1).unwrap();
    let chmod = |name: &str, mode: u32| {
        fs::set_permissions(dir.join(name), fs::Permissions::from_mode(mode)).unwrap();
    };
    let refused = |name: &str, mode: &str| {
        format!(
            "{}: has mode {mode}, it must be 0600 or stricter",
            dir.join(name).display()
        )
    };

    chmod("secrets.json", 0o644);
    let error = store.list().unwrap_err().to_string();
    assert_eq!(error, refused("secrets.json", "0644"));
    chmod("secrets.json", 0o600);
    assert_eq!(store.list().unwrap().len(), 1);

    chmod("key", 0o640);
    let error = store.get("n").unwrap_err().to_string();
    assert_eq!(error, refused("key", "0640"));
    chmod("key", 0o400);
    assert_eq!(store.get("n").unwrap().as_deref(), Some("hidden-value"));
}

#[test]
fn a_value_moved_under_another_name_does_not_open() {
    let scratch = Scratch::new("moved");
    let dir = scratch.0.join("stash");
    let store = Store::new(&dir);
    store.put(&secret("first", "", "value-1"), 1).unwrap();
    store.put(&secret("second", "", "value-2"), 2).unwrap();
    let path = dir.join("secrets.json");
    let mut doc: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    doc["secrets"][0]["name"] = "second".into();
    doc["secrets"][1]["name"] = "first".into();
    fs::write(&path, doc.to_string()).unwrap();
    for name in ["first", "second"] {
        let error = store.get(name).unwrap_err().to_string();
        assert!(error.contains("does not open"), "{error}");
    }
}

#[test]
fn a_file_that_cannot_be_looked_up_or_opened_is_an_error_with_its_cause() {
    let scratch = Scratch::new("unreadable");
    // Below a regular file every lookup fails, for root too.
    let file = scratch.0.join("file");
    fs::write(&file, "").unwrap();
    let below = file.join("secrets.json");
    let cause = fs::read(&below).unwrap_err();
    assert_eq!(
        Store::new(&file).list().unwrap_err().to_string(),
        format!("{}: {cause}", below.display())
    );

    let dir = scratch.0.join("stash");
    let store = Store::new(&dir);
    store.put(&secret("n", "", "v"), 1).unwrap();
    let key = dir.join("key");
    fs::set_permissions(&key, Permissions::from_mode(0o000)).unwrap();
    let Err(cause) = fs::read(&key) else {
        return; // root opens every file.
    };
    assert_eq!(
        store.get("n").unwrap_err().to_string(),
        format!("{}: {cause}", key.display())
    );
}

#[test]
fn a_file_that_vanishes_between_its_check_and_its_open_is_looked_up_again() {
    let scratch = Scratch::new("vanishing");
    let dir = scratch.0.join("stash");
    let store = Store::new(&dir);
    store.put(&secret("n", "", "v"), 1).unwrap();
    let (path, aside) = (dir.join("secrets.json"), dir.join("aside"));
    let done = AtomicBool::new(false);
    let failed = thread::scope(|s| {
        s.spawn(|| {
            while !done.load(Ordering::SeqCst) {
                fs::rename(&path, &aside).unwrap();
                fs::rename(&aside, &path).unwrap();
            }
        });
        // Enough reads to meet the gap between the check and the open many times.
        let failed = (0..50_000).find_map(|_| store.list().err());
        done.store(true, Ordering::SeqCst);
        failed
    });
    // Only a file gone at three opens in a row may fail the read.
    if let Some(error) = failed {
        assert_eq!(
            error.to_string(),
            format!(
                "{}: replaced while it was opened, 3 times in a row",
                path.display()
            )
        );
    }
}

/// The store key a rival writer links.
const RIVAL_KEY: [u8; 32] = [9; 32];

/// The temporary key file in `dir`, once a first write made it.
fn temp_key(dir: &Path) -> Option<PathBuf> {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.file_name()
                .unwrap()
                .as_encoded_bytes()
                .starts_with(b".key.")
        })
}

/// First writes into fresh stores under `scratch`, each beside a thread that calls `rival` with
/// the store's directory and its temporary key file as soon as that is there. Returns the first
/// write that `rival` was in time for, one that failed or found [`RIVAL_KEY`] linked, and its
/// directory.
fn put_against(
    scratch: &Scratch,
    rival: impl Fn(&Path, &Path) + Sync,
) -> (PathBuf, Result<bool, StoreError>) {
    let until = Instant::now() + Duration::from_secs(30);
    let mut round = 0;
    while Instant::now() < until {
        let dir = scratch.0.join(format!("stash-{round}"));
        round += 1;
        fs::create_dir(&dir).unwrap();
        let done = AtomicBool::new(false);
        let put = thread::scope(|s| {
            s.spawn(|| {
                while !done.load(Ordering::SeqCst) {
                    if let Some(temp) = temp_key(&dir) {
                        rival(&dir, &temp);
                        break;
                    }
                }
            });
            let put = Store::new(&dir).put(&secret("n", "", "v"), 1);
            done.store(true, Ordering::SeqCst);
            put
        });
        if put.is_err() || fs::read(dir.join("key")).unwrap() == RIVAL_KEY {
            return (dir, put);
        }
        fs::set_permissions(&dir, Permissions::from_mode(0o700)).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }
    panic!("the rival was late for all {round} writes");
}

#[test]
fn a_first_write_keeps_the_key_another_writer_linked_first() {
    let scratch = Scratch::new("rival-key");
    let ready = scratch.0.join("rival-key");
    fs::write(&ready, RIVAL_KEY).unwrap();
    fs::set_permissions(&ready, Permissions::from_mode(0o600)).unwrap();
    let (dir, put) = put_against(&scratch, |dir, _| {
        let _ = fs::hard_link(&ready, dir.join("key"));
    });
    assert_eq!(put, Ok(false));
    assert_eq!(fs::read(dir.join("key")).unwrap(), RIVAL_KEY);
    assert_eq!(Store::new(&dir).get("n").unwrap().as_deref(), Some("v"));
}

#[test]
fn a_key_that_cannot_be_linked_fails_the_write_with_its_cause() {
    let scratch = Scratch::new("lost-key");
    let (dir, put) = put_against(&scratch, |_, temp| {
        let _ = fs::remove_file(temp);
    });
    let key = dir.join("key");
    let cause = fs::read(&key).unwrap_err();
    assert_eq!(
        put.unwrap_err().to_string(),
        format!("{}: {cause}", key.display())
    );
}

#[test]
fn a_directory_that_cannot_be_flushed_fails_the_write_with_its_cause() {
    let scratch = Scratch::new("unflushed");
    let unreadable = || Permissions::from_mode(0o300);
    let probe = scratch.0.join("probe");
    fs::create_dir(&probe).unwrap();
    fs::set_permissions(&probe, unreadable()).unwrap();
    if fs::read_dir(&probe).is_ok() {
        return; // root opens every directory.
    }
    // Files are still made and linked there, but it cannot be opened for its flush.
    let (dir, put) = put_against(&scratch, |dir, _| {
        fs::set_permissions(dir, unreadable()).unwrap();
    });
    let cause = fs::read_dir(&dir).unwrap_err();
    fs::set_permissions(&dir, Permissions::from_mode(0o700)).unwrap();
    assert_eq!(
        put.unwrap_err().to_string(),
        format!("{}: {cause}", dir.display())
    );
}
