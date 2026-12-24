//! `paseka-intake`'s HTTP/1.1 reader (`http::read_request`), the only reader of bytes from
//! strangers on the internet (ADR-0137 section 4): arbitrary bytes as one connection, split
//! across reads as the input chooses (first byte: how many size bytes follow). Never a panic; a
//! request outside the limits is a `Refused` status, not a partial `Request`; a body is never
//! longer than `MAX_BODY` or than its `Content-Length`, and it is the bytes after the head.
#![no_main]
use libfuzzer_sys::fuzz_target;
use paseka_intake::http::{self, MAX_BODY, MAX_HEAD, Refused};

fuzz_target!(|data: &[u8]| {
    let [k, rest @ ..] = data else { return };
    let (sizes, body) = rest.split_at(usize::from(*k).min(rest.len()));
    let mut r = paseka_fuzz::Chunky { data: body, sizes, at: 0, turn: 0 };
    match http::read_request(&mut r) {
        Ok(req) => {
            let end = body.windows(4).position(|w| w == b"\r\n\r\n").expect("a head ends") + 4;
            assert!(end <= MAX_HEAD, "a head of {end} bytes > MAX_HEAD");
            assert!(req.body.len() <= MAX_BODY, "a body of {} bytes > MAX_BODY", req.body.len());
            let length = req.header("content-length").map(|v| v.parse::<usize>().expect("a number"));
            assert_eq!(req.body.len(), length.unwrap_or(0), "the body is Content-Length bytes");
            assert!(req.method != "POST" || length.is_some(), "a POST without Content-Length");
            assert_eq!(req.body, body[end..end + req.body.len()], "the body follows the head");
            assert!(req.header("transfer-encoding").is_none(), "no Transfer-Encoding");
            assert!(!req.method.is_empty() && !req.path.contains('?'), "method and path");
            assert!(
                req.headers.iter().all(|(n, _)| !n.is_empty() && *n == n.to_ascii_lowercase()),
                "header names lowercase"
            );
        }
        Err(Refused::Status(s)) => assert!((400..600).contains(&s), "status {s}"),
        Err(Refused::Gone) => {}
    }
});
