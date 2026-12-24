//! The sealed store `secrets.json` of `paseka-stash` (ADR-0128 section 4) through `Store` over a
//! temporary directory with a fixed key that has sealed exactly one secret. Even first byte: the
//! rest is the whole file; odd: that secret's real file with the rest as patches (2-byte offset,
//! byte to xor in). The key file is 0600 and `secrets.json` keeps the store's 0600, since a read
//! refuses either one open to group or other. Never a panic; a malformed or tampered record is an
//! error, never a wrong value: every value that opens is the one secret sealed, under its name.
#![no_main]
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::PathBuf;
use std::sync::OnceLock;

use libfuzzer_sys::fuzz_target;
use paseka_stash::store::{KEY_BYTES, KEY_FILE, SECRETS_FILE};
use paseka_stash::{Secret, Store};

const NAME: &str = "fuzz_key";
const VALUE: &str = "v4lue\nsecond line";

/// The store's directory and the text of `secrets.json` holding the one sealed secret.
fn setup() -> &'static (PathBuf, Vec<u8>) {
    static SETUP: OnceLock<(PathBuf, Vec<u8>)> = OnceLock::new();
    SETUP.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("paseka-fuzz-stash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the store's directory");
        let key: Vec<u8> = (0..KEY_BYTES).map(|i| i as u8 ^ 0x5a).collect();
        // 0600: the store refuses a key open to group or other.
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(dir.join(KEY_FILE))
            .expect("the key file");
        file.write_all(&key).expect("the key's bytes");
        let secret = Secret { name: NAME.into(), comment: "c".into(), value: VALUE.into() };
        Store::new(&dir).put(&secret, 1).expect("the one secret is stored");
        let text = std::fs::read(dir.join(SECRETS_FILE)).expect("secrets.json");
        (dir, text)
    })
}

fuzz_target!(|data: &[u8]| {
    let [mode, rest @ ..] = data else { return };
    let (dir, template) = setup();
    let text = if mode % 2 == 1 {
        let mut t = template.clone();
        for patch in rest.chunks_exact(3) {
            let at = usize::from(u16::from_le_bytes([patch[0], patch[1]])) % t.len();
            t[at] ^= patch[2];
        }
        t
    } else {
        rest.to_vec()
    };
    std::fs::write(dir.join(SECRETS_FILE), &text).expect("write secrets.json");
    let store = Store::new(dir);
    let list = store.list();
    let values = store.values();
    if let Ok(values) = &values {
        let names: Vec<&str> = list.as_ref().expect("values read, so the list does").iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, values.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), "list and values agree");
        for (name, value) in values {
            assert_eq!((name.as_str(), value.as_str()), (NAME, VALUE), "a value that opens is the one sealed");
        }
        if !values.is_empty() {
            assert_eq!(store.get(NAME).expect("get after values"), Some(VALUE.to_owned()), "get agrees");
        }
    }
    if text == *template {
        assert_eq!(values.map(|v| v.len()).ok(), Some(1), "the untouched store opens");
    }
});
