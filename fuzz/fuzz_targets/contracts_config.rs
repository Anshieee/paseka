//! The decoder of `paseka.toml` (C9, `paseka_contracts::config::Config::load`) over arbitrary
//! bytes as the file: never a panic. A file it accepts has only keys of the catalogue
//! (`c9::KEYS`, `*` one bare item name) with values of their kind, each key once, on lines of the
//! file; a refused one is one line of error.
#![no_main]
use std::path::PathBuf;
use std::sync::OnceLock;

use libfuzzer_sys::fuzz_target;
use paseka_contracts::config::{Config, Error, Value};
use paseka_contracts::generated::c9::{KEYS, Kind};

fn path() -> &'static PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| std::env::temp_dir().join(format!("paseka-fuzz-config-{}.toml", std::process::id())))
}

fn kind_of(key: &str) -> Option<Kind> {
    KEYS.iter().find_map(|&(pattern, kind)| {
        (pattern.split('.').count() == key.split('.').count()
            && pattern.split('.').zip(key.split('.')).all(|(p, k)| p == "*" || p == k))
        .then_some(kind)
    })
}

fuzz_target!(|data: &[u8]| {
    std::fs::write(path(), data).expect("write the config file");
    let lines = data.split(|&b| b == b'\n').count();
    match Config::load(path()) {
        Ok(config) => {
            for (i, e) in config.entries.iter().enumerate() {
                let kind = kind_of(&e.key).unwrap_or_else(|| panic!("a key outside the catalogue: {:?}", e.key));
                let fits = matches!(
                    (kind, &e.value),
                    (Kind::String | Kind::IntegerOrString | Kind::Any, Value::String(_))
                        | (Kind::Integer | Kind::IntegerOrString | Kind::Any, Value::Integer(_))
                        | (Kind::Boolean | Kind::Any, Value::Bool(_))
                        | (Kind::Strings, Value::Strings(_))
                );
                assert!(fits, "{:?} is no {kind:?}", e.key);
                assert!(e.line >= 1 && e.line <= lines, "line {} of {lines}", e.line);
                assert!(config.entries[..i].iter().all(|o| o.key != e.key), "{:?} twice", e.key);
            }
            let _ = config.language();
        }
        Err(e @ Error::Line { .. }) => {
            assert!(!e.to_string().contains('\n'), "an error of one line: {e}");
        }
        Err(_) => {}
    }
});
