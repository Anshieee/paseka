//! The env-file reader of `paseka-contracts` (`env_file::read`, the `.env` of the reference) over
//! arbitrary bytes as the file: never a panic; at most one assignment a line, each name stripped
//! of whitespace, no name or value across a line break.
#![no_main]
use std::path::PathBuf;
use std::sync::OnceLock;

use libfuzzer_sys::fuzz_target;
use paseka_contracts::env_file;

fn path() -> &'static PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| std::env::temp_dir().join(format!("paseka-fuzz-env-{}", std::process::id())))
}

fuzz_target!(|data: &[u8]| {
    std::fs::write(path(), data).expect("write the env file");
    let entries = env_file::read(path()).expect("read the env file");
    let lines = data.split(|&b| b == b'\n').count();
    assert!(entries.len() <= lines, "{} assignments in {lines} lines", entries.len());
    for (name, value) in &entries {
        assert_eq!(name.trim(), name, "a name stripped");
        assert!(!name.contains('\n') && !value.contains('\n'), "one line: {name:?}={value:?}");
    }
});
