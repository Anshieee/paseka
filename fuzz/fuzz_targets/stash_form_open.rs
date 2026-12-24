//! `Forms::open` of `paseka-stash` (ADR-0128), the one-time `/secret` form's payload that arrives
//! from Telegram, on a `Forms` with one fresh link. Even first byte: the rest is the payload text,
//! with `@T` and `@K` replaced by the link's token and public key so the fuzzer reaches the
//! crypto; odd: a payload `seal` made for the link, with the rest as patches (2-byte offset,
//! byte to xor in). Never a panic; only a payload `seal` made for the link opens, to exactly the
//! secret sealed; a link is spent by its first payload that names its token, opened or not, and
//! by no other payload.
#![no_main]
use std::time::Instant;

use libfuzzer_sys::fuzz_target;
use paseka_stash::form::{self, FormError, MAX_PAYLOAD_BYTES, VERSION};
use paseka_stash::{Forms, Secret};

const NAME: &str = "fuzz_key";
const COMMENT: &str = "a comment";
const VALUE: &str = "v4lue\nsecond line";

/// Whether `payload` names `token` as `open` reads it: within the size, a JSON object of
/// version 1 whose `t` is that string.
fn names_token(payload: &str, token: &str) -> bool {
    payload.len() <= MAX_PAYLOAD_BYTES
        && serde_json::from_str::<serde_json::Value>(payload).is_ok_and(|v| {
            v.get("v").and_then(serde_json::Value::as_u64) == Some(VERSION)
                && v.get("t").and_then(serde_json::Value::as_str) == Some(token)
        })
}

fuzz_target!(|data: &[u8]| {
    let [mode, rest @ ..] = data else { return };
    let now = Instant::now();
    let mut forms = Forms::new();
    let link = forms.create(now).expect("a link");
    let sealed = mode % 2 == 1;
    let mut patched = false;
    let payload = if sealed {
        let mut p = form::seal(&link.token, &link.public_key, NAME, COMMENT, VALUE)
            .expect("seal for a fresh link")
            .into_bytes();
        for patch in rest.chunks_exact(3) {
            let at = usize::from(u16::from_le_bytes([patch[0], patch[1]])) % p.len();
            p[at] ^= patch[2];
            patched |= patch[2] != 0;
        }
        String::from_utf8_lossy(&p).into_owned()
    } else {
        String::from_utf8_lossy(rest).replace("@T", &link.token).replace("@K", &link.public_key)
    };
    let spends = names_token(&payload, &link.token);
    let opened = forms.open(&payload, now);
    let want = Secret { name: NAME.into(), comment: COMMENT.into(), value: VALUE.into() };
    match &opened {
        Ok(secret) => {
            assert!(sealed, "a payload seal did not make opened");
            assert_eq!(secret, &want, "a sealed payload opens to the secret sealed");
        }
        Err(e) => assert!(!sealed || patched, "an untouched sealed payload refused: {e:?}"),
    }
    assert_eq!(forms.pending(now), usize::from(!spends), "spent by a payload naming its token only");
    if spends {
        assert_eq!(forms.open(&payload, now), Err(FormError::UnknownLink), "a link opens once");
    }
});
