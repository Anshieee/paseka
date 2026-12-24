//! Base64url without padding of `paseka-stash` (`b64`, every binary field of the `/secret` form
//! and the store, ADR-0128): decoding arbitrary text never panics, a decoded text is as long as
//! the encoding of its bytes, and any bytes encode to a text that decodes back to them.
#![no_main]
use libfuzzer_sys::fuzz_target;
use paseka_stash::b64;

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    if let Some(bytes) = b64::decode(&text) {
        let again = b64::encode(&bytes);
        assert_eq!(again.len(), text.len(), "the encoding of the decoded bytes is as long");
        assert_eq!(b64::decode(&again).as_deref(), Some(&bytes[..]), "re-encoded bytes decode the same");
    }
    let encoded = b64::encode(data);
    assert!(
        encoded.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
        "base64url without padding: {encoded:?}"
    );
    assert_eq!(b64::decode(&encoded).as_deref(), Some(data), "encode then decode round-trips");
});
