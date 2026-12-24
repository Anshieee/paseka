//! The store at rest: put, get, replace, delete and list, the modes of its directory and files,
//! no value in clear in `secrets.json`, and a symlinked or open file refused on read.

#![allow(missing_docs, clippy::unwrap_used)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use paseka_stash::{Entry, Secret, Store};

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
