//! The form protocol v1 (ADR-0128 section 3), server side, and [`seal`], the page's half in Rust.
//!
//! A link is a token of 16 random bytes and a fresh ECDH P-256 key; the form URL carries both
//! (`?v=1&t=<token>&k=<public key>&l=<ru|en>`). The page makes its own key, derives
//! `HKDF-SHA256(ikm = the shared x-coordinate, salt = the raw token, info = "paseka-stash-form v1")`
//! and seals the JSON `{"name", "comment", "value"}` with AES-256-GCM, the token text as its
//! additional data. `Telegram.WebApp.sendData` delivers `{"v":1,"t","k","n","c"}`; the link's key
//! opens it once, and a link is spent by its first payload, opened or not.

use std::fmt;
use std::time::{Duration, Instant};

use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::agreement::{self, ECDH_P256, EphemeralPrivateKey, UnparsedPublicKey};
use ring::hkdf::{HKDF_SHA256, Salt};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Map, Value, json};

use crate::{Invalid, b64, validate};

/// The protocol version, `v` of the URL and of the payload.
pub const VERSION: u64 = 1;
/// The HKDF `info` of the form key.
pub const INFO: &[u8] = b"paseka-stash-form v1";
/// How long a link may be used after it was made.
pub const LINK_TTL: Duration = Duration::from_secs(15 * 60);
/// Most links waiting for their form; a new one drops the oldest.
pub const MAX_PENDING: usize = 5;
/// Most bytes `Telegram.WebApp.sendData` delivers.
pub const MAX_PAYLOAD_BYTES: usize = 4096;
/// Bytes of a token.
pub const TOKEN_BYTES: usize = 16;
/// Bytes of an uncompressed P-256 public key.
pub const PUBLIC_KEY_BYTES: usize = 65;
/// Bytes of an AES-GCM nonce.
pub const NONCE_BYTES: usize = 12;
/// Bytes of an AES-GCM tag.
pub const TAG_BYTES: usize = 16;

const INFO_PARTS: &[&[u8]] = &[INFO];

/// Why a link could not be made or a payload was refused. None of them carries payload bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormError {
    /// The system random source failed.
    Random,
    /// The payload is longer than [`MAX_PAYLOAD_BYTES`].
    TooLarge,
    /// The payload is not a version 1 payload of the expected shape.
    Malformed,
    /// No pending link has the payload's token: never made, already used or dropped.
    UnknownLink,
    /// The link was older than [`LINK_TTL`]; it is spent now.
    Expired,
    /// The payload does not open with the link's key: tampered with or sealed to another key.
    Undecryptable,
    /// The opened secret fails a check of [`validate`].
    Invalid(Invalid),
}

impl fmt::Display for FormError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Random => f.write_str("the system random source failed"),
            Self::TooLarge => write!(f, "the payload is over {MAX_PAYLOAD_BYTES} bytes"),
            Self::Malformed => f.write_str("the payload is malformed"),
            Self::UnknownLink => f.write_str("the link is unknown or already used"),
            Self::Expired => f.write_str("the link expired"),
            Self::Undecryptable => f.write_str("the payload does not decrypt"),
            Self::Invalid(invalid) => fmt::Display::fmt(invalid, f),
        }
    }
}

impl std::error::Error for FormError {}

/// A secret the owner typed. `Debug` shows the name and the comment, never the value.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret {
    /// Its name, the `NAME` of `{{secret:NAME}}`.
    pub name: String,
    /// What it is for; may be empty.
    pub comment: String,
    /// The value.
    pub value: String,
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Secret")
            .field("name", &self.name)
            .field("comment", &self.comment)
            .finish_non_exhaustive()
    }
}

/// A link just made: what the form URL carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewLink {
    /// The token, base64url of 16 bytes without padding (22 characters).
    pub token: String,
    /// The link's uncompressed P-256 public key, base64url without padding.
    pub public_key: String,
}

impl NewLink {
    /// The form URL: `form_url` with `v=1&t=<token>&k=<public key>&l=<language>`.
    pub fn url(&self, form_url: &str, language: &str) -> String {
        let join = if form_url.contains('?') { '&' } else { '?' };
        format!(
            "{form_url}{join}v={VERSION}&t={}&k={}&l={language}",
            self.token, self.public_key
        )
    }
}

struct Pending {
    token: String,
    salt: [u8; TOKEN_BYTES],
    key: EphemeralPrivateKey,
    created: Instant,
}

impl Pending {
    fn expired(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.created) > LINK_TTL
    }
}

/// The links waiting for their form, in memory only: a restart spends them all.
pub struct Forms {
    pending: Vec<Pending>,
    rng: SystemRandom,
}

impl Default for Forms {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for Forms {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Forms")
            .field("pending", &self.pending.len())
            .finish_non_exhaustive()
    }
}

impl Forms {
    /// No link pending.
    pub fn new() -> Self {
        Self {
            pending: Vec::new(),
            rng: SystemRandom::new(),
        }
    }

    /// Links pending and not expired at `now`.
    pub fn pending(&self, now: Instant) -> usize {
        self.pending.iter().filter(|p| !p.expired(now)).count()
    }

    /// Makes a link at `now`: expired links are dropped, and the oldest while
    /// [`MAX_PENDING`] are pending.
    ///
    /// # Errors
    /// [`FormError::Random`] when the random source fails.
    pub fn create(&mut self, now: Instant) -> Result<NewLink, FormError> {
        self.pending.retain(|p| !p.expired(now));
        while self.pending.len() >= MAX_PENDING {
            self.pending.remove(0);
        }
        let mut salt = [0u8; TOKEN_BYTES];
        self.rng.fill(&mut salt).map_err(|_| FormError::Random)?;
        let key =
            EphemeralPrivateKey::generate(&ECDH_P256, &self.rng).map_err(|_| FormError::Random)?;
        let public = key.compute_public_key().map_err(|_| FormError::Random)?;
        let link = NewLink {
            token: b64::encode(&salt),
            public_key: b64::encode(public.as_ref()),
        };
        self.pending.push(Pending {
            token: link.token.clone(),
            salt,
            key,
            created: now,
        });
        Ok(link)
    }

    /// Opens the payload `sendData` delivered at `now` and checks the secret. The link of its
    /// token is spent whatever the outcome; a payload too large or without a readable token
    /// spends none.
    ///
    /// # Errors
    /// See [`FormError`].
    pub fn open(&mut self, payload: &str, now: Instant) -> Result<Secret, FormError> {
        if payload.len() > MAX_PAYLOAD_BYTES {
            return Err(FormError::TooLarge);
        }
        let Ok(Value::Object(fields)) = serde_json::from_slice::<Value>(payload.as_bytes()) else {
            return Err(FormError::Malformed);
        };
        if fields.get("v").and_then(Value::as_u64) != Some(VERSION) {
            return Err(FormError::Malformed);
        }
        let token = text(&fields, "t")?;
        let found = self.pending.iter().position(|p| p.token == token);
        let pending = found.map(|at| self.pending.remove(at));
        self.pending.retain(|p| !p.expired(now));
        let pending = pending.ok_or(FormError::UnknownLink)?;
        if pending.expired(now) {
            return Err(FormError::Expired);
        }
        let peer = bytes(&fields, "k")?;
        let nonce = bytes(&fields, "n")?;
        let mut sealed = bytes(&fields, "c")?;
        if peer.len() != PUBLIC_KEY_BYTES || nonce.len() != NONCE_BYTES || sealed.len() < TAG_BYTES
        {
            return Err(FormError::Malformed);
        }
        let key = agreement::agree_ephemeral(
            pending.key,
            &UnparsedPublicKey::new(&ECDH_P256, &peer),
            |shared| form_key(shared, &pending.salt),
        )
        .map_err(|_| FormError::Undecryptable)??;
        let nonce = Nonce::try_assume_unique_for_key(&nonce).map_err(|_| FormError::Malformed)?;
        let plain = key
            .open_in_place(nonce, Aad::from(token.as_bytes()), &mut sealed)
            .map_err(|_| FormError::Undecryptable)?;
        let secret = parse_secret(plain)?;
        validate(&secret.name, &secret.comment, &secret.value).map_err(FormError::Invalid)?;
        Ok(secret)
    }
}

/// The page's half of the protocol: `name`, `comment` and `value` sealed to the link of `token`
/// and `public_key` (as the form URL carries them) under a fresh key of this call, as the
/// payload string `sendData` delivers. `docs/stash/seal.mjs` does the same in the browser; the
/// tests use this one to drive the server side.
///
/// # Errors
/// [`FormError::Malformed`] for a token or key that does not decode, [`FormError::Random`] when
/// the random source fails, [`FormError::Undecryptable`] when the key agreement fails.
pub fn seal(
    token: &str,
    public_key: &str,
    name: &str,
    comment: &str,
    value: &str,
) -> Result<String, FormError> {
    let rng = SystemRandom::new();
    let salt = b64::decode(token)
        .filter(|s| s.len() == TOKEN_BYTES)
        .ok_or(FormError::Malformed)?;
    let server = b64::decode(public_key).ok_or(FormError::Malformed)?;
    let mine = EphemeralPrivateKey::generate(&ECDH_P256, &rng).map_err(|_| FormError::Random)?;
    let public = mine.compute_public_key().map_err(|_| FormError::Random)?;
    let key = agreement::agree_ephemeral(mine, &UnparsedPublicKey::new(&ECDH_P256, &server), |s| {
        form_key(s, &salt)
    })
    .map_err(|_| FormError::Undecryptable)??;
    let mut nonce = [0u8; NONCE_BYTES];
    rng.fill(&mut nonce).map_err(|_| FormError::Random)?;
    let mut sealed = json!({"name": name, "comment": comment, "value": value})
        .to_string()
        .into_bytes();
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::from(token.as_bytes()),
        &mut sealed,
    )
    .map_err(|_| FormError::Undecryptable)?;
    Ok(json!({
        "v": VERSION,
        "t": token,
        "k": b64::encode(public.as_ref()),
        "n": b64::encode(&nonce),
        "c": b64::encode(&sealed),
    })
    .to_string())
}

/// The AES-256-GCM key of a form: HKDF-SHA256 of the shared secret, salted with the raw token.
fn form_key(shared: &[u8], salt: &[u8]) -> Result<LessSafeKey, FormError> {
    let prk = Salt::new(HKDF_SHA256, salt).extract(shared);
    let okm = prk
        .expand(INFO_PARTS, &AES_256_GCM)
        .map_err(|_| FormError::Undecryptable)?;
    Ok(LessSafeKey::new(UnboundKey::from(okm)))
}

fn text<'a>(fields: &'a Map<String, Value>, key: &str) -> Result<&'a str, FormError> {
    fields
        .get(key)
        .and_then(Value::as_str)
        .ok_or(FormError::Malformed)
}

fn bytes(fields: &Map<String, Value>, key: &str) -> Result<Vec<u8>, FormError> {
    b64::decode(text(fields, key)?).ok_or(FormError::Malformed)
}

/// The secret of an opened form: an object with the strings `name` and `value` and, optionally,
/// `comment`.
fn parse_secret(plain: &[u8]) -> Result<Secret, FormError> {
    let text = std::str::from_utf8(plain).map_err(|_| FormError::Malformed)?;
    let Ok(Value::Object(fields)) = serde_json::from_slice::<Value>(text.as_bytes()) else {
        return Err(FormError::Malformed);
    };
    let field = |key: &str| fields.get(key).and_then(Value::as_str).map(str::to_owned);
    let comment = match fields.get("comment") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(comment)) => comment.clone(),
        Some(_) => return Err(FormError::Malformed),
    };
    Ok(Secret {
        name: field("name").ok_or(FormError::Malformed)?,
        comment,
        value: field("value").ok_or(FormError::Malformed)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_url_carries_the_version_token_key_and_language() {
        let mut forms = Forms::new();
        let link = forms.create(Instant::now()).unwrap();
        assert_eq!(link.token.len(), 22);
        assert_eq!(b64::decode(&link.public_key).unwrap().len(), 65);
        assert_eq!(b64::decode(&link.public_key).unwrap()[0], 4);
        let url = link.url("https://example.invalid/stash/", "ru");
        assert_eq!(
            url,
            format!(
                "https://example.invalid/stash/?v=1&t={}&k={}&l=ru",
                link.token, link.public_key
            )
        );
        assert!(
            link.url("https://x.invalid/?a=b", "en")
                .contains("?a=b&v=1&t=")
        );
    }

    #[test]
    fn at_most_five_links_wait_and_a_new_one_drops_the_oldest() {
        let mut forms = Forms::new();
        let now = Instant::now();
        let first = forms.create(now).unwrap();
        for _ in 0..5 {
            forms.create(now).unwrap();
        }
        assert_eq!(forms.pending(now), MAX_PENDING);
        let payload = seal(&first.token, &first.public_key, "n", "", "v").unwrap();
        assert_eq!(forms.open(&payload, now), Err(FormError::UnknownLink));
    }
}
