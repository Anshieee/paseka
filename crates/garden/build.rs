//! Links the static musl daemon with its relative relocations packed (`DT_RELR`): about 71 KB of
//! `.rela.dyn` become under 1 KB, with the same code and the same addresses randomised.
//!
//! A static binary relocates itself, in the start code of the musl it is linked with: Rust's
//! self-contained 1.2.5 applies `DT_RELR` (musl does since 1.2.4), so the host has no part in it.
//! A build script, because CI's `RUSTFLAGS` override the rustflags of a target.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("musl") {
        println!("cargo::rustc-link-arg-bin=paseka-garden=-Wl,-z,pack-relative-relocs");
    }
}
