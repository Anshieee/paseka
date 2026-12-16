//! `turn-tokens --inputs DIR --out FILE`: the report of `paseka_engine::turn_tokens::report` on
//! the inputs directory `DIR`, written to `FILE`; exit 0, 1 for a failure with one stderr line
//! and no file written, 2 for a usage error.

#![forbid(unsafe_code)]

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use paseka_engine::turn_tokens;

const USAGE: &str = "usage: turn-tokens --inputs DIR --out FILE";

fn main() -> ExitCode {
    let Some((inputs, out)) = parse(std::env::args_os().skip(1).collect()) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let written = match turn_tokens::report(&inputs) {
        Ok(report) => std::fs::write(&out, report).map_err(|e| format!("{}: {e}", out.display())),
        Err(e) => Err(e.to_string()),
    };
    match written {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("turn-tokens: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The paths of `--inputs` and `--out`, each given once; `None` for anything else.
fn parse(args: Vec<OsString>) -> Option<(PathBuf, PathBuf)> {
    let (mut inputs, mut out) = (None, None);
    let mut args = args.into_iter();
    while let Some(flag) = args.next() {
        let slot = match flag.to_str()? {
            "--inputs" => &mut inputs,
            "--out" => &mut out,
            _ => return None,
        };
        if slot.is_some() {
            return None;
        }
        *slot = Some(PathBuf::from(args.next()?));
    }
    Some((inputs?, out?))
}
