//! The build script of every package with a shipped binary: links its static musl binaries with
//! their relative relocations packed (`DT_RELR`, ADR-0027 section 6), the code and ASLR unchanged.
//!
//! The musl a binary is linked with applies the table. Rust's own does since [`PACKS_SINCE`]; an
//! older Rust links the binaries unpacked, as packed they would start with no address relocated.
//! A build script, because CI's `RUSTFLAGS` override the rustflags of a target.

// Cargo reads the directives from stdout; clippy exempts only a script named `build.rs` itself.
#![allow(clippy::print_stdout)]

use std::env;
use std::process::Command;

/// The minor version of the first Rust 1.x whose musl applies `DT_RELR`.
const PACKS_SINCE: u32 = 93;

fn main() {
    println!("cargo::rerun-if-changed=../pack_relocs.rs");
    let musl = env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("musl");
    if musl && rust_minor().is_some_and(|minor| minor >= PACKS_SINCE) {
        println!("cargo::rustc-link-arg-bins=-Wl,-z,pack-relative-relocs");
    }
}

/// The minor version of the compiler that builds the binaries, from `rustc 1.93.0 (...)`.
fn rust_minor() -> Option<u32> {
    let out = Command::new(env::var_os("RUSTC")?)
        .arg("--version")
        .output()
        .ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    let version = text.split_whitespace().nth(1)?;
    version.strip_prefix("1.")?.split('.').next()?.parse().ok()
}
