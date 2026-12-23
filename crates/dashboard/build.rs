//! Writes each file of `src/web/` as a raw deflate stream to `$OUT_DIR/<file>.deflate` (ADR-0196).

use std::error::Error;
use std::path::PathBuf;
use std::{env, fs};

use miniz_oxide::deflate::compress_to_vec;

const FILES: &str = "src/web";
const LEVEL: u8 = 9;
/// The bytes a gzip frame adds to its deflate stream (RFC 1952).
const GZIP_FRAME: usize = 18;

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed={FILES}");
    let out = PathBuf::from(env::var_os("OUT_DIR").ok_or("OUT_DIR is not set")?);
    for entry in fs::read_dir(FILES)? {
        let path = entry?.path();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("a file name of src/web is not UTF-8")?;
        let plain = fs::read(&path)?;
        let deflated = compress_to_vec(&plain, LEVEL);
        if deflated.len() + GZIP_FRAME >= plain.len() {
            return Err(format!("{name} is not smaller as gzip").into());
        }
        fs::write(out.join(format!("{name}.deflate")), deflated)?;
    }
    Ok(())
}
