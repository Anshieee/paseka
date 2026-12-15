//! The R2 backup target set up when /secret saves the Cloudflare token (ADR-0163): the token's id,
//! the one account it reaches, the bucket `paseka-<host>` and the stash entry
//! `CLOUDFLARE_R2_BACKUP` that `paseka-backup` reads. Only the token's header carries it; no
//! outcome or log line holds a value.

use std::io::Read as _;

use paseka_contracts::config::Language;
use paseka_stash::connectors::{self, AccountTokens, Check, TokenOwner};
use paseka_stash::r2::{COMMENT, ENTRY, Target, bucket_name};
use paseka_stash::{Secret, Store};
use serde_json::{Value, json};

use super::locale;
use crate::connector::{agent, base_url};

/// The Cloudflare API host.
const HOST: &str = "api.cloudflare.com";
/// Most bytes of one answer read.
const MAX_ANSWER_BYTES: u64 = 256 * 1024;
/// Where the machine's hostname is read.
const HOSTNAME_FILE: &str = "/proc/sys/kernel/hostname";

/// The outcome lines, one `key = text` per line.
const EN: &str = include_str!("r2.en.txt");
/// The same in Russian (ADR-0155).
const RU: &str = include_str!("r2.ru.txt");

/// How a setup ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Outcome {
    /// The bucket exists and the entry holds its keys.
    Ready(String),
    /// Why there is no entry.
    NotSetUp(Reason),
}

/// Why a setup failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Reason {
    /// The token verification answered this status.
    Verify(u16),
    /// The verification gave no usable token id.
    TokenId,
    /// The account list answered this status.
    Accounts(u16),
    /// The token reaches no account.
    NoAccount,
    /// The token reaches these accounts.
    ManyAccounts(Vec<String>),
    /// The bucket call answered 403.
    Permission,
    /// The bucket call answered this status.
    Bucket(u16),
    /// An answer was not the JSON Cloudflare documents.
    Unreadable,
    /// A call failed before an answer, with the transport error.
    Unreachable(String),
    /// The hostname could not be read.
    Hostname,
    /// The stash could not be written.
    Store,
}

impl Outcome {
    /// The one line of the answer and the event in `language`.
    pub(super) fn line(&self, language: Language) -> String {
        let reason = match self {
            Self::Ready(bucket) => return words(language, "ready").replace("{bucket}", bucket),
            Self::NotSetUp(reason) => reason,
        };
        let (key, fill) = match reason {
            Reason::Verify(status) => ("verify", status.to_string()),
            Reason::TokenId => ("token_id", String::new()),
            Reason::Accounts(status) => ("accounts", status.to_string()),
            Reason::NoAccount => ("no_account", String::new()),
            Reason::ManyAccounts(names) => ("many_accounts", names.join(", ")),
            Reason::Permission => ("permission", String::new()),
            Reason::Bucket(status) => ("bucket", status.to_string()),
            Reason::Unreadable => ("unreadable", String::new()),
            Reason::Unreachable(error) => ("unreachable", error.clone()),
            Reason::Hostname => ("hostname", String::new()),
            Reason::Store => ("store", String::new()),
        };
        words(language, "not_set_up")
            .replace("{reason}", &words(language, key).replace("{value}", &fill))
    }
}

/// The text of `key` in `language`, else in English.
fn words(language: Language, key: &'static str) -> &'static str {
    locale::words(EN, RU, language, key)
}

/// Sets up the target for `token` and saves it into `store` at unix time `updated`; a failure
/// removes an entry left from an earlier token, so the entry always derives from the token in the
/// stash.
pub(super) fn set_up(store: &Store, token: &str, updated: u64) -> Outcome {
    let outcome = match std::fs::read_to_string(HOSTNAME_FILE) {
        Ok(hostname) => target(token, &bucket_name(&hostname)).and_then(|target| {
            let secret = Secret {
                name: ENTRY.to_owned(),
                comment: COMMENT.to_owned(),
                value: target.to_json(),
            };
            match store.put(&secret, updated) {
                Ok(_) => Ok(target.bucket),
                Err(e) => {
                    eprintln!("paseka-tg: stash: {ENTRY} not stored: {e}");
                    Err(Reason::Store)
                }
            }
        }),
        Err(e) => {
            eprintln!("paseka-tg: r2: {HOSTNAME_FILE}: {e}");
            Err(Reason::Hostname)
        }
    };
    match outcome {
        Ok(bucket) => {
            eprintln!("paseka-tg: r2: bucket {bucket} ready, {ENTRY} saved");
            Outcome::Ready(bucket)
        }
        Err(reason) => {
            eprintln!(
                "paseka-tg: r2: not set up: {}",
                Outcome::NotSetUp(reason.clone()).line(Language::En)
            );
            if let Err(e) = store.delete(ENTRY) {
                eprintln!("paseka-tg: stash: {ENTRY} not deleted: {e}");
            }
            Outcome::NotSetUp(reason)
        }
    }
}

/// The token's id, its one account and the bucket `bucket` made or found there. A user's token
/// verifies at the user path, an account's token at its account's path, and one without a known
/// prefix at the user path, then, refused there, at the account's (the `cloudflare` connector's
/// `AccountTokens`).
fn target(token: &str, bucket: &str) -> Result<Target, Reason> {
    let (token_id, account) = match verify(token)? {
        (token_id, Some(account)) => (token_id, account),
        (token_id, None) => (token_id, reached_account(token)?),
    };
    let path = format!("/client/v4/accounts/{account}/r2/buckets");
    // 409 is R2's BucketConflict: the name exists in this account.
    match call(token, "POST", &path, Some(json!({ "name": bucket })))? {
        (200..=299 | 409, _) => Ok(Target::derive(&account, &token_id, token, bucket)),
        (403, _) => Err(Reason::Permission),
        (status, _) => Err(Reason::Bucket(status)),
    }
}

/// The token's id and, for an account's token, its account: a user's token verifies at the user
/// path, an account's token at its account's path, and one without a known prefix at the user
/// path, then, refused there with a 4xx, at the account's. The `cloudflare` connector's check
/// (`crate::connector`) is this verification.
pub(crate) fn verify(token: &str) -> Result<(String, Option<String>), Reason> {
    let owner = account_tokens().map(|tokens| tokens.owner(token));
    if owner != Some(TokenOwner::Account) {
        match user_verify(token) {
            Ok(token_id) => return Ok((token_id, None)),
            Err(Reason::Verify(status))
                if owner == Some(TokenOwner::Either) && status != 429 && status / 100 == 4 => {}
            Err(reason) => return Err(reason),
        }
    }
    account_token(token).map(|(token_id, account)| (token_id, Some(account)))
}

/// How the `cloudflare` connector tells an account's token from a user's.
fn account_tokens() -> Option<&'static AccountTokens> {
    match connectors::find("cloudflare")?.check {
        Check::Header(header) => header.account,
        Check::OAuth(_) => None,
    }
}

/// The id of a user's token from the user verification.
fn user_verify(token: &str) -> Result<String, Reason> {
    verified(call(token, "GET", "/client/v4/user/tokens/verify", None)?)
}

/// The id of an account's token and its account: the token's one account from the account
/// list, then the verification at that account.
fn account_token(token: &str) -> Result<(String, String), Reason> {
    let tokens = account_tokens().ok_or(Reason::Unreadable)?;
    let account = reached_account(token)?;
    let token_id = verified(call(token, "GET", &tokens.path_of(&account), None)?)?;
    Ok((token_id, account))
}

/// The token id of a verification's answer.
fn verified(answer: (u16, Value)) -> Result<String, Reason> {
    match answer {
        (200..=299, answer) => word(&answer["result"]["id"]).ok_or(Reason::TokenId),
        (status, _) => Err(Reason::Verify(status)),
    }
}

/// The one account the token reaches.
fn reached_account(token: &str) -> Result<String, Reason> {
    match call(token, "GET", "/client/v4/accounts?per_page=50", None)? {
        (200..=299, answer) => one_account(&answer),
        (status, _) => Err(Reason::Accounts(status)),
    }
}

/// The id of the one account of the list `answer`.
fn one_account(answer: &Value) -> Result<String, Reason> {
    let accounts = answer["result"].as_array().ok_or(Reason::Unreadable)?;
    match accounts.as_slice() {
        [] => Err(Reason::NoAccount),
        [account] => word(&account["id"]).ok_or(Reason::Unreadable),
        several => Err(Reason::ManyAccounts(
            several
                .iter()
                .map(|a| {
                    let name = a["name"].as_str().or_else(|| a["id"].as_str());
                    name.unwrap_or("an account without a name or id").to_owned()
                })
                .collect(),
        )),
    }
}

/// `value` when it is a non-empty string of ASCII letters and digits, as Cloudflare's ids are.
fn word(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
        .map(str::to_owned)
}

/// One API call with the token; its status and JSON answer, `Value::Null` for a non-JSON one.
fn call(
    token: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Result<(u16, Value), Reason> {
    let mut request = ureq::http::Request::builder()
        .method(method)
        .uri(format!("{}{path}", base_url(HOST)))
        .header("Accept", "application/json")
        .header("Authorization", format!("Bearer {token}"));
    if body.is_some() {
        request = request.header("Content-Type", "application/json");
    }
    let body = body.map(|b| b.to_string()).unwrap_or_default();
    let request = request
        .body(body.into_bytes())
        .map_err(|_| Reason::Unreadable)?;
    let mut response = agent()
        .run(request)
        .map_err(|e| Reason::Unreachable(crate::bot_api::transport(e).1))?;
    let status = response.status().as_u16();
    let mut bytes = Vec::new();
    response
        .body_mut()
        .with_config()
        .limit(MAX_ANSWER_BYTES)
        .reader()
        .read_to_end(&mut bytes)
        .map_err(|_| Reason::Unreadable)?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_outcome_has_its_line_in_both_languages() {
        let outcomes = [
            Outcome::Ready("paseka-vm".to_owned()),
            Outcome::NotSetUp(Reason::Verify(401)),
            Outcome::NotSetUp(Reason::TokenId),
            Outcome::NotSetUp(Reason::Accounts(500)),
            Outcome::NotSetUp(Reason::NoAccount),
            Outcome::NotSetUp(Reason::ManyAccounts(vec!["a".to_owned(), "b".to_owned()])),
            Outcome::NotSetUp(Reason::Permission),
            Outcome::NotSetUp(Reason::Bucket(500)),
            Outcome::NotSetUp(Reason::Unreadable),
            Outcome::NotSetUp(Reason::Unreachable("connection failed".to_owned())),
            Outcome::NotSetUp(Reason::Hostname),
            Outcome::NotSetUp(Reason::Store),
        ];
        for outcome in &outcomes {
            let (en, ru) = (outcome.line(Language::En), outcome.line(Language::Ru));
            assert!(en.starts_with("R2 backups"), "{en}");
            assert!(!en.contains('{') && !ru.contains('{'), "{en} / {ru}");
            assert!(!ru.starts_with("R2 backups"), "{ru}");
            let (en_reason, ru_reason) = (en.split_once(": "), ru.split_once(": "));
            assert_ne!(
                en_reason.map(|r| r.1),
                ru_reason.map(|r| r.1),
                "{en} / {ru}"
            );
        }
        assert_eq!(
            outcomes[6].line(Language::En),
            "R2 backups not set up: the token lacks Account -> Workers R2 Storage -> Edit"
        );
        assert_eq!(
            outcomes[5].line(Language::En),
            "R2 backups not set up: the token reaches several accounts (a, b); limit the token to \
             one account"
        );
    }
}
