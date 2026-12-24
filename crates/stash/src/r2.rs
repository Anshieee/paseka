//! The R2 backup target (ADR-0163): the stash entry [`ENTRY`] that `paseka-tg` writes from the
//! Cloudflare token and `paseka-backup` reads as its repository `r2`. Its value is the JSON object
//! of [`Target`]; the secret access key is never in an error or a `Debug` output.

use std::fmt;

use ring::digest::{SHA256, digest};
use serde_json::{Value, json};

use crate::hex;

/// The stash entry of the target.
pub const ENTRY: &str = "CLOUDFLARE_R2_BACKUP";
/// The comment the entry is saved with.
pub const COMMENT: &str = "R2 backup target, set up from CLOUDFLARE_API_TOKEN";
/// The stash entry of the token the target is derived from.
pub const TOKEN: &str = "CLOUDFLARE_API_TOKEN";
/// Most characters of a bucket name.
pub const MAX_BUCKET_CHARS: usize = 63;

/// `paseka-<host>` of the machine's `hostname`: lowercased, every character outside `[a-z0-9-]`
/// turned into `-`, cut to [`MAX_BUCKET_CHARS`], without the trailing `-` R2 refuses.
pub fn bucket_name(hostname: &str) -> String {
    let host = hostname.trim().to_lowercase();
    let mapped = host.chars().map(|c| {
        if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' {
            c
        } else {
            '-'
        }
    });
    let name: String = "paseka-"
        .chars()
        .chain(mapped)
        .take(MAX_BUCKET_CHARS)
        .collect();
    name.trim_end_matches('-').to_owned()
}

/// R2's S3 endpoint of the account `account_id`.
pub fn endpoint(account_id: &str) -> String {
    format!("https://{account_id}.r2.cloudflarestorage.com")
}

/// Where the backups go and the S3 keys that reach it.
#[derive(Clone, PartialEq, Eq)]
pub struct Target {
    /// `https://<account_id>.r2.cloudflarestorage.com`.
    pub endpoint: String,
    /// The bucket.
    pub bucket: String,
    /// The token's id.
    pub access_key_id: String,
    /// The SHA-256 hex of the token's value.
    pub secret_access_key: String,
}

impl fmt::Debug for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Target")
            .field("endpoint", &self.endpoint)
            .field("bucket", &self.bucket)
            .field("access_key_id", &self.access_key_id)
            .finish_non_exhaustive()
    }
}

impl Target {
    /// The target of `bucket` in the account `account_id` for the token `token` whose id is
    /// `token_id`: R2's S3 keys of a user API token.
    pub fn derive(account_id: &str, token_id: &str, token: &str, bucket: &str) -> Self {
        Self {
            endpoint: endpoint(account_id),
            bucket: bucket.to_owned(),
            access_key_id: token_id.to_owned(),
            secret_access_key: hex(digest(&SHA256, token.as_bytes()).as_ref()),
        }
    }

    /// The entry's value.
    pub fn to_json(&self) -> String {
        json!({
            "endpoint": self.endpoint,
            "bucket": self.bucket,
            "access_key_id": self.access_key_id,
            "secret_access_key": self.secret_access_key,
        })
        .to_string()
    }

    /// The target of an entry's value.
    ///
    /// # Errors
    /// One line naming what is wrong, never a value: not a JSON object, a field missing or not a
    /// non-empty string without whitespace, an endpoint not `https://`, a bucket outside
    /// `[a-z0-9-]`.
    pub fn parse(text: &str) -> Result<Self, String> {
        let Ok(Value::Object(fields)) = serde_json::from_slice::<Value>(text.as_bytes()) else {
            return Err("the value is not a JSON object".to_owned());
        };
        let field = |name: &str| match fields.get(name) {
            Some(Value::String(s)) if !s.is_empty() && !s.contains(char::is_whitespace) => {
                Ok(s.clone())
            }
            _ => Err(format!(
                "{name} must be a non-empty string without whitespace"
            )),
        };
        let target = Self {
            endpoint: field("endpoint")?,
            bucket: field("bucket")?,
            access_key_id: field("access_key_id")?,
            secret_access_key: field("secret_access_key")?,
        };
        if !target.endpoint.starts_with("https://") || target.endpoint.ends_with('/') {
            return Err("endpoint must be https://<host> without a trailing /".to_owned());
        }
        if !target
            .bucket
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        {
            return Err("bucket must hold only a-z, 0-9 and -".to_owned());
        }
        Ok(target)
    }

    /// restic's repository `s3:<endpoint>/<bucket>`.
    pub fn url(&self) -> String {
        format!("s3:{}/{}", self.endpoint, self.bucket)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn the_bucket_is_the_hostname_lowercased_with_other_characters_as_hyphens() {
        assert_eq!(bucket_name("Example-Host1\n"), "paseka-example-host1");
        assert_eq!(bucket_name("vm.example.org"), "paseka-vm-example-org");
        assert_eq!(bucket_name("host_ä1"), "paseka-host--1");
        assert_eq!(bucket_name("host."), "paseka-host");
        assert_eq!(bucket_name(""), "paseka");
        let long = bucket_name(&"h".repeat(80));
        assert_eq!(long.chars().count(), MAX_BUCKET_CHARS);
        assert!(long.starts_with("paseka-hhh"));
    }

    #[test]
    fn the_keys_are_the_token_id_and_the_sha256_of_its_value() {
        let target = Target::derive("0123abcd", "token-id-0000", "abc", "paseka-vm");
        assert_eq!(target.endpoint, "https://0123abcd.r2.cloudflarestorage.com");
        assert_eq!(target.access_key_id, "token-id-0000");
        // The SHA-256 test vector of "abc" (FIPS 180-2 appendix B.1).
        assert_eq!(
            target.secret_access_key,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            target.url(),
            "s3:https://0123abcd.r2.cloudflarestorage.com/paseka-vm"
        );
        assert_eq!(Target::parse(&target.to_json()).unwrap(), target);
        assert!(!format!("{target:?}").contains("ba7816bf"));
    }

    #[test]
    fn a_malformed_value_names_its_fault_and_no_value() {
        let good = Target::derive("0123abcd", "token-id-0000", "abc", "paseka-vm");
        let mut fields: Value = serde_json::from_str(&good.to_json()).unwrap();
        assert_eq!(
            Target::parse("not json"),
            Err("the value is not a JSON object".to_owned())
        );
        fields["secret_access_key"] = json!("");
        assert_eq!(
            Target::parse(&fields.to_string()),
            Err("secret_access_key must be a non-empty string without whitespace".to_owned())
        );
        fields["secret_access_key"] = json!("x");
        fields["endpoint"] = json!("http://example.invalid");
        assert!(
            Target::parse(&fields.to_string())
                .unwrap_err()
                .starts_with("endpoint")
        );
        fields["endpoint"] = json!("https://example.invalid");
        fields["bucket"] = json!("Bucket");
        assert!(
            Target::parse(&fields.to_string())
                .unwrap_err()
                .starts_with("bucket")
        );
    }

    #[test]
    fn debug_names_the_type_and_the_bucket_without_the_secret_key() {
        let target = Target::derive("0123abcd", "token-id-0000", "abc", "paseka-vm");
        let shown = format!("{target:?}");
        assert!(shown.starts_with("Target"), "{shown}");
        assert!(shown.contains("paseka-vm"), "{shown}");
        assert!(!shown.contains(&target.secret_access_key), "{shown}");
    }
}
