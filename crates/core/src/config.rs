//! Typed reads of the `paseka.toml` values the core's binaries take from
//! `paseka_contracts::config`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use paseka_contracts::config::{Config, Value};

/// The non-empty string of `key`; an error is one line naming the key.
///
/// # Errors
/// The key is missing, empty or not a string.
pub fn string(config: &Config, key: &str) -> Result<String, String> {
    match config.get(key).map(|e| &e.value) {
        Some(Value::String(s)) if s.is_empty() => Err(format!("{key} is empty")),
        Some(Value::String(s)) => Ok(s.clone()),
        Some(_) => Err(format!("{key} must be a string")),
        None => Err(format!("missing {key}")),
    }
}

/// The string of `key`, none when unset; an error names a key of another kind.
///
/// # Errors
/// `key` is set to a value that is not a string.
pub fn optional(config: &Config, key: &str) -> Result<Option<String>, String> {
    match config.get(key).map(|e| &e.value) {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(format!("{key} must be a string")),
    }
}

/// `stash.dir`, else the stash's default under the state home of `env`; none when the
/// environment gives no home. Every reader of the owner's secrets in this crate finds it here.
///
/// # Errors
/// `stash.dir` is empty, not a string or not an absolute path; one line.
pub fn stash_dir(
    config: &Config,
    env: &dyn Fn(&str) -> Option<OsString>,
) -> Result<Option<PathBuf>, String> {
    match config.get("stash.dir").map(|e| &e.value) {
        None => Ok(paseka_stash::default_dir(
            env("XDG_STATE_HOME").as_deref(),
            env("HOME").as_deref(),
        )),
        Some(Value::String(text)) if text.is_empty() => Err("stash.dir is empty".to_owned()),
        Some(Value::String(text)) if Path::new(text).is_absolute() => Ok(Some(PathBuf::from(text))),
        Some(Value::String(_)) => Err("stash.dir must be an absolute path".to_owned()),
        Some(_) => Err("stash.dir must be a string".to_owned()),
    }
}
