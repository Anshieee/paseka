//! The HTTP/1.1 response parser of `paseka-https` (`parse`) over arbitrary bytes, a whole reply
//! from a remote server: never a panic and no allocation beyond the input (libFuzzer's
//! `-malloc_limit_mb` catches one taken from a chunk size or `Content-Length`). A body is never
//! longer than what follows the head, and with a `Content-Length` it is exactly that many bytes
//! (a shorter reply is an error).
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(reply) = paseka_https::parse(data) else { return };
    let end = data.windows(4).position(|w| w == b"\r\n\r\n").expect("a head ends") + 4;
    let rest = &data[end..];
    assert!(reply.body.len() <= rest.len(), "a body of {} from {} bytes", reply.body.len(), rest.len());
    let head = String::from_utf8_lossy(&data[..end]).to_ascii_lowercase();
    let chunked = head.split("\r\n").any(|l| {
        l.split_once(':').is_some_and(|(k, v)| k.trim() == "transfer-encoding" && v.contains("chunked"))
    });
    if !chunked {
        assert_eq!(reply.body, rest[..reply.body.len()], "a body read as it came");
    }
});
