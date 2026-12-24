//! The form protocol v1 end to end with ring on both sides: a link, the page's sealing of
//! `paseka_stash::form::seal`, the server's opening, and every refusal.

#![allow(missing_docs, clippy::unwrap_used)]

use std::time::{Duration, Instant};

use paseka_stash::form::{FormError, LINK_TTL, MAX_PAYLOAD_BYTES, seal};
use paseka_stash::{Forms, Invalid, NewLink};
use serde_json::{Value, json};

fn link(forms: &mut Forms, now: Instant) -> NewLink {
    forms.create(now).unwrap()
}

fn sealed(link: &NewLink, name: &str, comment: &str, value: &str) -> String {
    seal(&link.token, &link.public_key, name, comment, value).unwrap()
}

#[test]
fn a_sealed_form_opens_once_with_its_fields_and_the_payload_has_the_v1_shape() {
    let mut forms = Forms::new();
    let now = Instant::now();
    let link = link(&mut forms, now);
    let value = "line one\nline \"two\" ключ";
    let payload = sealed(&link, "github_token", "CI pushes", value);
    assert!(payload.len() <= MAX_PAYLOAD_BYTES);
    let fields: Value = serde_json::from_str(&payload).unwrap();
    let mut keys: Vec<&String> = fields.as_object().unwrap().keys().collect();
    keys.sort();
    assert_eq!(keys, ["c", "k", "n", "t", "v"]);
    assert_eq!(fields["v"], json!(1));
    assert_eq!(fields["t"], json!(link.token));
    assert!(!payload.contains("line one"));

    let secret = forms.open(&payload, now + Duration::from_secs(60)).unwrap();
    assert_eq!(secret.name, "github_token");
    assert_eq!(secret.comment, "CI pushes");
    assert_eq!(secret.value, value);
    assert!(!format!("{secret:?}").contains("line one"));
    assert_eq!(forms.pending(now), 0);

    assert_eq!(forms.open(&payload, now), Err(FormError::UnknownLink));
}

#[test]
fn a_tampered_ciphertext_fails_and_spends_the_link() {
    let mut forms = Forms::new();
    let now = Instant::now();
    let link = link(&mut forms, now);
    let payload = sealed(&link, "n", "", "value");
    let mut fields: Value = serde_json::from_str(&payload).unwrap();
    let c = fields["c"].as_str().unwrap().to_owned();
    let flipped = if c.starts_with('A') { "B" } else { "A" };
    fields["c"] = json!(format!("{flipped}{}", &c[1..]));
    assert_eq!(
        forms.open(&fields.to_string(), now),
        Err(FormError::Undecryptable)
    );
    assert_eq!(forms.open(&payload, now), Err(FormError::UnknownLink));
}

#[test]
fn a_payload_sealed_to_another_link_or_with_another_token_fails() {
    let mut forms = Forms::new();
    let now = Instant::now();
    let first = link(&mut forms, now);
    let second = link(&mut forms, now);
    let mixed = seal(&first.token, &second.public_key, "n", "", "v").unwrap();
    assert_eq!(forms.open(&mixed, now), Err(FormError::Undecryptable));
    let unknown = NewLink {
        token: "AAAAAAAAAAAAAAAAAAAAAA".to_owned(),
        public_key: second.public_key.clone(),
    };
    let payload = sealed(&unknown, "n", "", "v");
    assert_eq!(forms.open(&payload, now), Err(FormError::UnknownLink));
    // The second link is still pending: an unknown token spends nothing.
    let payload = sealed(&second, "n", "", "v");
    assert_eq!(forms.open(&payload, now).unwrap().value, "v");
}

#[test]
fn an_expired_link_is_refused_and_spent() {
    let mut forms = Forms::new();
    let now = Instant::now();
    let link = link(&mut forms, now);
    let payload = sealed(&link, "n", "", "v");
    let later = now + LINK_TTL + Duration::from_secs(1);
    assert_eq!(forms.open(&payload, later), Err(FormError::Expired));
    assert_eq!(forms.open(&payload, now), Err(FormError::UnknownLink));
    let fresh = self::link(&mut forms, now);
    let payload = sealed(&fresh, "n", "", "v");
    assert!(forms.open(&payload, now + LINK_TTL).is_ok());
}

#[test]
fn an_oversize_or_malformed_payload_is_refused_before_any_link_is_spent() {
    let mut forms = Forms::new();
    let now = Instant::now();
    let link = link(&mut forms, now);
    let big = format!(
        "{{\"v\":1,\"t\":\"{}\",\"pad\":\"{}\"}}",
        link.token,
        "x".repeat(4096)
    );
    assert_eq!(forms.open(&big, now), Err(FormError::TooLarge));
    for bad in ["", "[]", "{\"v\":2}", "{\"v\":1}", "not json"] {
        assert_eq!(forms.open(bad, now), Err(FormError::Malformed), "{bad}");
    }
    assert_eq!(forms.pending(now), 1);
    let wrong_version = format!("{{\"v\":2,\"t\":\"{}\"}}", link.token);
    assert_eq!(forms.open(&wrong_version, now), Err(FormError::Malformed));
    let bad_fields = format!(
        "{{\"v\":1,\"t\":\"{}\",\"k\":\"!!\",\"n\":\"AA\",\"c\":\"AA\"}}",
        link.token
    );
    assert_eq!(forms.open(&bad_fields, now), Err(FormError::Malformed));
    assert_eq!(forms.pending(now), 0);
}

#[test]
fn an_invalid_secret_inside_a_good_payload_is_refused_by_field() {
    let mut forms = Forms::new();
    let now = Instant::now();
    for (name, comment, value, invalid) in [
        ("bad name", "", "v", Invalid::Name),
        ("", "", "v", Invalid::Name),
        ("n", &*"c".repeat(201), "v", Invalid::Comment),
        ("n", "", "", Invalid::Value),
        ("n", "", &*"v".repeat(2049), Invalid::Value),
    ] {
        let link = link(&mut forms, now);
        let payload = sealed(&link, name, comment, value);
        assert_eq!(
            forms.open(&payload, now),
            Err(FormError::Invalid(invalid)),
            "{name}"
        );
    }
}

/// `payload` with the field `key` set to `value`.
fn with_field(payload: &str, key: &str, value: &str) -> String {
    let mut fields: Value = serde_json::from_str(payload).unwrap();
    fields[key] = json!(value);
    fields.to_string()
}

#[test]
fn a_link_opens_until_fifteen_minutes_after_it_was_made() {
    let mut forms = Forms::new();
    let now = Instant::now();
    let first = link(&mut forms, now);
    let second = link(&mut forms, now);
    let last_moment = now + Duration::from_secs(15 * 60);
    let payload = sealed(&first, "n", "", "v");
    assert_eq!(forms.open(&payload, last_moment).unwrap().value, "v");
    let payload = sealed(&second, "n", "", "v");
    assert_eq!(
        forms.open(&payload, last_moment + Duration::from_secs(1)),
        Err(FormError::Expired)
    );
}

#[test]
fn a_payload_of_the_largest_size_opens_and_one_byte_more_is_refused() {
    let mut forms = Forms::new();
    let now = Instant::now();
    let link = link(&mut forms, now);
    let payload = sealed(&link, "n", "", "v");
    // Spaces after the object leave the JSON as it is.
    let largest = format!("{payload:<MAX_PAYLOAD_BYTES$}");
    assert_eq!(largest.len(), MAX_PAYLOAD_BYTES);
    assert_eq!(
        forms.open(&format!("{largest} "), now),
        Err(FormError::TooLarge)
    );
    assert_eq!(forms.open(&largest, now).unwrap().value, "v");
}

#[test]
fn a_key_or_ciphertext_of_a_wrong_length_is_malformed_and_a_forged_one_does_not_open() {
    let mut forms = Forms::new();
    let now = Instant::now();
    // Base64url of zero bytes: 64 where a key has 65, 15 and 16 where a tag alone has 16.
    for (key, zeros, refusal) in [
        ("k", 86, FormError::Malformed),
        ("c", 20, FormError::Malformed),
        ("c", 22, FormError::Undecryptable),
    ] {
        let link = link(&mut forms, now);
        let payload = with_field(&sealed(&link, "n", "", "v"), key, &"A".repeat(zeros));
        assert_eq!(forms.open(&payload, now), Err(refusal), "{key} {zeros}");
    }
}

#[test]
fn a_refusal_says_why() {
    assert_eq!(
        FormError::TooLarge.to_string(),
        "the payload is over 4096 bytes"
    );
    assert_eq!(
        FormError::Invalid(Invalid::Value).to_string(),
        "the value must be 1 to 2048 bytes"
    );
}

#[test]
fn debug_names_the_type_without_the_value_or_the_token() {
    let mut forms = Forms::new();
    let now = Instant::now();
    let link = link(&mut forms, now);
    let shown = format!("{forms:?}");
    assert!(shown.starts_with("Forms"), "{shown}");
    assert!(shown.contains("pending: 1"), "{shown}");
    assert!(!shown.contains(&link.token), "{shown}");
    let payload = sealed(&link, "github_token", "CI pushes", "hidden-value");
    let shown = format!("{:?}", forms.open(&payload, now).unwrap());
    assert!(shown.starts_with("Secret"), "{shown}");
    assert!(shown.contains("github_token"), "{shown}");
    assert!(!shown.contains("hidden-value"), "{shown}");
}
