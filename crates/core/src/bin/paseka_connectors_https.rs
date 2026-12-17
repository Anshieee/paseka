//! `paseka-connectors-https`: the holder of a run's grant (ADR-0191). The broker of
//! `paseka-connectors` starts it with stdin and stdout as pipes, sends the grant's secrets as the
//! first line and each call it allowed after it; the holder answers each with the response.

#![forbid(unsafe_code)]

use std::process::ExitCode;

use paseka_core::connectors::holder;

fn main() -> ExitCode {
    #[cfg(feature = "connectors-loopback-http")]
    let loopback = std::env::var(holder::LOOPBACK).ok();
    #[cfg(not(feature = "connectors-loopback-http"))]
    let loopback: Option<String> = None;
    holder::main(loopback.as_deref())
}
