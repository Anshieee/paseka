//! The secrets at rest (ADR-0128 section 4): under the directory `<dir>` (mode 0700), the key
//! file `key` (32 random bytes, 0600, made by the first write) and `secrets.json` (0600, replaced
//! atomically): `{"v":1,"secrets":[{"name","comment","updated","nonce","ct"}]}`, each value
//! sealed with AES-256-GCM under the key, its additional data `paseka-stash v1\0` and the name.
//! A read refuses a `key` or `secrets.json` that is a symlink, not a regular file or open to
//! group or other.
//!
//! The key lies beside the store on the same host: this keeps the values out of plain-text
//! files, a grep of a backup, the chat and the model's context; it does not stop root or the
//! assistant itself.

use std::fmt;
use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{
    DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _,
};
use std::path::{Path, PathBuf};

use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Value, json};

use crate::form::{NONCE_BYTES, Secret, TAG_BYTES};
use crate::{b64, validate};

/// The file of the store key.
pub const KEY_FILE: &str = "key";
/// The file of the sealed secrets.
pub const SECRETS_FILE: &str = "secrets.json";
/// The version of `secrets.json`.
pub const FORMAT_VERSION: u64 = 1;
/// The start of every value's additional data; the name follows.
pub const AAD_PREFIX: &[u8] = b"paseka-stash v1\0";
/// Bytes of the store key.
pub const KEY_BYTES: usize = 32;
/// The reads of a store file a rename may interrupt before [`read_private`] gives up.
const READ_TRIES: usize = 3;

/// A failed store operation: one line naming the file and the cause, never a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreError(String);

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StoreError {}

fn io_error(path: &Path, e: &io::Error) -> StoreError {
    StoreError(format!("{}: {e}", path.display()))
}

/// A secret as the store lists it: everything but the value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Its name.
    pub name: String,
    /// What it is for; may be empty.
    pub comment: String,
    /// Unix time of its last write.
    pub updated: u64,
}

struct Record {
    entry: Entry,
    nonce: String,
    ct: String,
}

/// The store under one directory. Every call reads the files afresh, so a reader sees what the
/// one writer last renamed into place.
#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
    rng: SystemRandom,
}

impl Store {
    /// The store under `dir`; nothing is read or made until a call needs it.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            rng: SystemRandom::new(),
        }
    }

    /// Its directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The secrets without their values, in the order they were first added; none while
    /// `secrets.json` does not exist.
    ///
    /// # Errors
    /// `secrets.json` cannot be read or is not a version 1 store.
    pub fn list(&self) -> Result<Vec<Entry>, StoreError> {
        Ok(self.records()?.into_iter().map(|r| r.entry).collect())
    }

    /// The value of the secret `name`, `None` when there is no such secret.
    ///
    /// # Errors
    /// The files cannot be read or the value does not open under the key.
    pub fn get(&self, name: &str) -> Result<Option<String>, StoreError> {
        let records = self.records()?;
        let Some(record) = records.iter().find(|r| r.entry.name == name) else {
            return Ok(None);
        };
        let key = self.read_key()?.ok_or_else(|| self.missing_key())?;
        self.open(&key, record).map(Some)
    }

    /// Every secret's name and value, for substitution and redaction; empty without a store.
    ///
    /// # Errors
    /// The files cannot be read or a value does not open under the key.
    pub fn values(&self) -> Result<Vec<(String, String)>, StoreError> {
        let records = self.records()?;
        if records.is_empty() {
            return Ok(Vec::new());
        }
        let key = self.read_key()?.ok_or_else(|| self.missing_key())?;
        records
            .iter()
            .map(|r| Ok((r.entry.name.clone(), self.open(&key, r)?)))
            .collect()
    }

    /// Adds `secret`, or replaces the one of its name, written at unix time `updated`; true when
    /// it replaced one. The first write makes the directory and the key.
    ///
    /// # Errors
    /// The secret fails [`validate`], or a file cannot be read or written.
    pub fn put(&self, secret: &Secret, updated: u64) -> Result<bool, StoreError> {
        validate(&secret.name, &secret.comment, &secret.value)
            .map_err(|e| StoreError(e.to_string()))?;
        let mut records = self.records()?;
        let key = match self.read_key()? {
            Some(key) => key,
            None if records.is_empty() => self.create_key()?,
            None => return Err(self.missing_key()),
        };
        let mut nonce = [0u8; NONCE_BYTES];
        self.rng
            .fill(&mut nonce)
            .map_err(|_| StoreError("the system random source failed".to_owned()))?;
        let mut ct = secret.value.as_bytes().to_vec();
        key.seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad(&secret.name)),
            &mut ct,
        )
        .map_err(|_| StoreError("sealing the value failed".to_owned()))?;
        let record = Record {
            entry: Entry {
                name: secret.name.clone(),
                comment: secret.comment.clone(),
                updated,
            },
            nonce: b64::encode(&nonce),
            ct: b64::encode(&ct),
        };
        let old = records.iter_mut().find(|r| r.entry.name == secret.name);
        let replaced = old.is_some();
        if let Some(old) = old {
            *old = record;
        } else {
            records.push(record);
        }
        self.write(&records)?;
        Ok(replaced)
    }

    /// Deletes the secret `name`; true when there was one.
    ///
    /// # Errors
    /// A file cannot be read or written.
    pub fn delete(&self, name: &str) -> Result<bool, StoreError> {
        let mut records = self.records()?;
        let before = records.len();
        records.retain(|r| r.entry.name != name);
        if records.len() == before {
            return Ok(false);
        }
        self.write(&records)?;
        Ok(true)
    }

    fn missing_key(&self) -> StoreError {
        StoreError(format!(
            "{}: missing, so the secrets of {} cannot be opened",
            self.dir.join(KEY_FILE).display(),
            SECRETS_FILE
        ))
    }

    fn records(&self) -> Result<Vec<Record>, StoreError> {
        let path = self.dir.join(SECRETS_FILE);
        let Some(bytes) = read_private(&path)? else {
            return Ok(Vec::new());
        };
        let text = String::from_utf8(bytes).ok();
        text.as_deref().and_then(parse_records).ok_or_else(|| {
            StoreError(format!(
                "{}: not a stash file of version {FORMAT_VERSION}",
                path.display()
            ))
        })
    }

    fn open(&self, key: &LessSafeKey, record: &Record) -> Result<String, StoreError> {
        let broken = || {
            StoreError(format!(
                "{}: the value of {} does not open under {}",
                self.dir.join(SECRETS_FILE).display(),
                record.entry.name,
                KEY_FILE
            ))
        };
        let nonce = b64::decode(&record.nonce).ok_or_else(broken)?;
        let mut ct = b64::decode(&record.ct)
            .filter(|ct| ct.len() >= TAG_BYTES)
            .ok_or_else(broken)?;
        let nonce = Nonce::try_assume_unique_for_key(&nonce).map_err(|_| broken())?;
        let plain = key
            .open_in_place(nonce, Aad::from(aad(&record.entry.name)), &mut ct)
            .map_err(|_| broken())?;
        String::from_utf8(plain.to_vec()).map_err(|_| broken())
    }

    fn read_key(&self) -> Result<Option<LessSafeKey>, StoreError> {
        let path = self.dir.join(KEY_FILE);
        let Some(bytes) = read_private(&path)? else {
            return Ok(None);
        };
        if bytes.len() != KEY_BYTES {
            return Err(StoreError(format!(
                "{}: not a key of {KEY_BYTES} bytes",
                path.display()
            )));
        }
        let key = UnboundKey::new(&AES_256_GCM, &bytes)
            .map_err(|_| StoreError(format!("{}: unusable key", path.display())))?;
        Ok(Some(LessSafeKey::new(key)))
    }

    /// Makes the directory and a fresh key file, keeping a key another writer linked first.
    fn create_key(&self) -> Result<LessSafeKey, StoreError> {
        self.make_dir()?;
        let mut bytes = [0u8; KEY_BYTES];
        self.rng
            .fill(&mut bytes)
            .map_err(|_| StoreError("the system random source failed".to_owned()))?;
        let path = self.dir.join(KEY_FILE);
        let tmp = self.write_temp(KEY_FILE, &bytes)?;
        let linked = fs::hard_link(&tmp, &path);
        let _ = fs::remove_file(&tmp);
        match linked {
            Ok(()) => sync_dir(&self.dir)?,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(io_error(&path, &e)),
        }
        self.read_key()?.ok_or_else(|| self.missing_key())
    }

    fn make_dir(&self) -> Result<(), StoreError> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir)
            .and_then(|()| fs::set_permissions(&self.dir, Permissions::from_mode(0o700)))
            .map_err(|e| io_error(&self.dir, &e))
    }

    fn write(&self, records: &[Record]) -> Result<(), StoreError> {
        self.make_dir()?;
        let secrets: Vec<Value> = records
            .iter()
            .map(|r| {
                json!({
                    "name": r.entry.name,
                    "comment": r.entry.comment,
                    "updated": r.entry.updated,
                    "nonce": r.nonce,
                    "ct": r.ct,
                })
            })
            .collect();
        let mut text = serde_json::to_string_pretty(&json!({
            "v": FORMAT_VERSION,
            "secrets": secrets,
        }))
        .map_err(|e| StoreError(format!("{SECRETS_FILE}: {e}")))?;
        text.push('\n');
        let path = self.dir.join(SECRETS_FILE);
        let tmp = self.write_temp(SECRETS_FILE, text.as_bytes())?;
        if let Err(e) = fs::rename(&tmp, &path) {
            let _ = fs::remove_file(&tmp);
            return Err(io_error(&path, &e));
        }
        sync_dir(&self.dir)
    }

    /// A new file of mode 0600 beside `name` holding `bytes`, flushed to disk.
    fn write_temp(&self, name: &str, bytes: &[u8]) -> Result<PathBuf, StoreError> {
        let mut suffix = [0u8; 6];
        self.rng
            .fill(&mut suffix)
            .map_err(|_| StoreError("the system random source failed".to_owned()))?;
        let tmp = self
            .dir
            .join(format!(".{name}.{}.tmp", b64::encode(&suffix)));
        let written = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .and_then(|mut file| {
                file.write_all(bytes)?;
                file.sync_all()
            });
        if let Err(e) = written {
            let _ = fs::remove_file(&tmp);
            return Err(io_error(&tmp, &e));
        }
        Ok(tmp)
    }
}

/// The bytes of the store's file `path`, `None` when it does not exist. The store makes its files
/// 0600 and replaces them only by a rename, so a symlink, anything but a regular file and a mode
/// open to group or other are refused. The open file must be the one `lstat` checked: when a
/// rename replaced it in between, the read starts again, and after [`READ_TRIES`] such races it
/// fails.
fn read_private(path: &Path) -> Result<Option<Vec<u8>>, StoreError> {
    let refused = |why: String| StoreError(format!("{}: {why}", path.display()));
    for _ in 0..READ_TRIES {
        let named = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(io_error(path, &e)),
        };
        if named.file_type().is_symlink() {
            return Err(refused("must not be a symlink".to_owned()));
        }
        if !named.is_file() {
            return Err(refused("must be a regular file".to_owned()));
        }
        let mut file = match File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(io_error(path, &e)),
        };
        let opened = file.metadata().map_err(|e| io_error(path, &e))?;
        if (opened.dev(), opened.ino()) != (named.dev(), named.ino()) {
            continue;
        }
        if opened.mode() & 0o077 != 0 {
            return Err(refused(format!(
                "has mode {:04o}, it must be 0600 or stricter",
                opened.mode() & 0o7777
            )));
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)
            .map_err(|e| io_error(path, &e))?;
        return Ok(Some(bytes));
    }
    Err(refused(format!(
        "replaced while it was opened, {READ_TRIES} times in a row"
    )))
}

/// The additional data of the value of `name`.
fn aad(name: &str) -> Vec<u8> {
    let mut aad = AAD_PREFIX.to_vec();
    aad.extend_from_slice(name.as_bytes());
    aad
}

fn sync_dir(dir: &Path) -> Result<(), StoreError> {
    File::open(dir)
        .and_then(|d| d.sync_all())
        .map_err(|e| io_error(dir, &e))
}

fn parse_records(text: &str) -> Option<Vec<Record>> {
    let doc: Value = serde_json::from_slice(text.as_bytes()).ok()?;
    if doc.get("v")?.as_u64()? != FORMAT_VERSION {
        return None;
    }
    doc.get("secrets")?
        .as_array()?
        .iter()
        .map(|item| {
            let text = |key: &str| item.get(key)?.as_str().map(str::to_owned);
            Some(Record {
                entry: Entry {
                    name: text("name")?,
                    comment: text("comment")?,
                    updated: item.get("updated")?.as_u64()?,
                },
                nonce: text("nonce")?,
                ct: text("ct")?,
            })
        })
        .collect()
}
