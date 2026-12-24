//! What the test files of `paseka-intake` share.

use std::fs;
use std::path::Path;

/// The bytes of the contract fixture `name`.
pub(crate) fn fixture(name: &str) -> Vec<u8> {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../contracts/fixtures");
    fs::read(fixtures.join(name)).unwrap()
}
