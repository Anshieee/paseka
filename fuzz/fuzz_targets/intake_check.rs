//! `paseka-intake`'s body checks (`check::check`, ADR-0137 section 4) over arbitrary bytes, the
//! first byte choosing the kind (even: a C14 report, odd: a C13 batch). Never a panic; a body it
//! accepts is UTF-8, parses into the generated type of its kind, has a contract version of the
//! accepted major and an install id of 32 lowercase hex digits (a report may have none).
#![no_main]
use libfuzzer_sys::fuzz_target;
use paseka_contracts::generated::{c13, c14};
use paseka_intake::check::{self, MAJOR};
use paseka_intake::store::Kind;

fuzz_target!(|data: &[u8]| {
    let [k, body @ ..] = data else { return };
    let kind = if k % 2 == 0 { Kind::Report } else { Kind::Batch };
    let Ok(checked) = check::check(kind, body) else { return };
    assert!(std::str::from_utf8(body).is_ok(), "an accepted body is UTF-8");
    let (version, id) = match kind {
        Kind::Report => {
            let r: c14::Report = serde_json::from_slice(body).expect("an accepted report is C14");
            (r.version, r.header.install_id.unwrap_or_default())
        }
        Kind::Batch => {
            let b: c13::Batch = serde_json::from_slice(body).expect("an accepted batch is C13");
            assert!(!checked.install_id.is_empty(), "a batch has its install id");
            (b.version, b.header.install_id)
        }
    };
    assert_eq!(version.split('.').next(), Some(MAJOR), "the accepted major");
    assert_eq!(checked.install_id, id, "the install id of the header");
    assert!(id.is_empty() || check::is_install_id(&id), "an install id {id:?}");
});
