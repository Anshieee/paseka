//! Links the static musl binaries of the package with their relative relocations packed
//! (`DT_RELR`, ADR-0027 section 5, R1): the 150 KB of `.rela.dyn` that `paseka-engine` reads at
//! every start become about 2 KB, with the same code and the same addresses randomised. The
//! table is resident from the first instruction on, so the engine's peak RSS drops by as much.
//!
//! A static binary relocates itself, in the start code of the musl it is linked with, so the host
//! has no part in it. musl applies `DT_RELR` since 1.2.4; the one Rust brings is 1.2.5 since
//! [`PACKS_SINCE`] and 1.2.3 before. An older Rust therefore links the binaries as before, larger
//! and working: packed, they would start with no address relocated. The same script as
//! `crates/garden/build.rs`; a build script, because CI's `RUSTFLAGS` override the rustflags of a
//! target.

use std::env;
use std::process::Command;

/// The minor version of the first Rust 1.x whose musl applies `DT_RELR`.
const PACKS_SINCE: u32 = 93;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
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
