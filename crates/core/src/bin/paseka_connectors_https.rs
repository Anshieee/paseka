//! `paseka-connectors-https`: the holder of a run's grant (ADR-0191). The broker of
//! `paseka-connectors` starts it with stdin and stdout as pipes, sends the grant's secrets as the
//! first line and each call it allowed after it; the holder answers each with the response.
//! `--version` alone prints the build identity, as every released binary does (ADR-0109).

#![forbid(unsafe_code)]
#![cfg_attr(not(test), warn(clippy::disallowed_methods))]

use std::process::ExitCode;

use paseka_core::cli::version;
use paseka_core::connectors::holder;

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    match (args.next(), args.next()) {
        (None, _) => {}
        (Some(flag), None) if flag == "--version" => return version(holder::PROGRAM),
        _ => {
            eprintln!("usage: {} [--version]", holder::PROGRAM);
            return ExitCode::from(2);
        }
    }
    #[cfg(feature = "connectors-loopback-http")]
    let loopback = std::env::var(holder::LOOPBACK).ok();
    #[cfg(not(feature = "connectors-loopback-http"))]
    let loopback: Option<String> = None;
    holder::main(loopback.as_deref())
}
