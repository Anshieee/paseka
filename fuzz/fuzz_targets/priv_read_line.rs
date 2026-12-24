//! `wire::read_line` of `paseka-priv serve` over arbitrary bytes split across reads as the input
//! chooses (first byte: how many size bytes follow, as `canonical_seal`): never a panic; a line it
//! returns is the input up to its first newline, without it, and that line with its newline fits
//! in `MAX_REQUEST`; a longer line is `TooLarge`, EOF before a newline `Malformed`.
#![no_main]
use libfuzzer_sys::fuzz_target;
use paseka_priv::wire::{self, Fault, MAX_REQUEST};

fuzz_target!(|data: &[u8]| {
    let [k, rest @ ..] = data else { return };
    let (sizes, body) = rest.split_at(usize::from(*k).min(rest.len()));
    let mut r = paseka_fuzz::Chunky { data: body, sizes, at: 0, turn: 0 };
    let got = wire::read_line(&mut r);
    let newline = body.iter().position(|&b| b == b'\n');
    match got {
        Ok(line) => {
            let end = newline.expect("a line only up to a newline");
            assert_eq!(line, &body[..end], "the line is the input before its first newline");
            assert!(line.len() < MAX_REQUEST, "{} bytes with the newline > MAX_REQUEST", line.len() + 1);
        }
        Err(Fault::TooLarge) => {
            assert!(newline.is_none_or(|end| end + 1 > MAX_REQUEST), "a line that fits refused as too large");
            assert!(body.len() >= MAX_REQUEST, "too large from fewer than MAX_REQUEST bytes");
        }
        Err(Fault::Malformed) => {
            assert!(newline.is_none(), "EOF before the newline only");
            assert!(body.len() < MAX_REQUEST, "MAX_REQUEST bytes without a newline are too large");
        }
    }
});
