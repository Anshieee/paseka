//! The weekly limit of the subscriptions a route runs on, in USD at given prices. For one login
//! it is the cost of the tokens the gateway's ledger counts since the login's weekly window
//! opened, over the share of that window qbd says is used. The last valid estimate of each login
//! is kept with its vendor in [`FILE`] of the state directory and stands in for at most 14 days.
//!
//! When qbd answers, only the logins it names count, each by its estimate of now, else by its
//! stored one. When its state cannot be had, the stored estimates of the route's vendors count
//! alone. A login without either estimate is left out of the limit and counted.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use crate::gateway::{Client, Error};
use crate::journal;
use crate::night::spend::Prices;
use crate::wire::c4::{ErrorBody, LoginState, Source, StateResponse};
use crate::wire::c4g::{ConfigRoutes, LadderAnswer, Usage, UsageAnswer, UsageRow};

/// The file of the last valid estimates in the state directory.
pub const FILE: &str = "weekly-limits.json";
/// The version of the format of [`FILE`].
const VERSION: u64 = 1;
/// The weekly window's name in C4.
const WINDOW: &str = "seven_day";
/// The weekly window's length in seconds.
const WINDOW_S: u64 = 604_800;
/// The least used share of the window that gives an estimate.
const MIN_SHARE: f64 = 0.05;
/// The oldest stored estimate that still counts, in seconds.
const MAX_AGE_S: u64 = 14 * 86_400;
/// How far before the window the ledger is searched for a line: the longest span C4G answers.
const LOOKBACK_S: u64 = 400 * 86_400;
/// The connect deadline of a call.
const CONNECT: Duration = Duration::from_secs(5);
/// The deadline of every read and write: the gateway reads its whole ledger before it answers.
const IDLE: Duration = Duration::from_secs(30);

/// What an estimate is asked for and where it reads.
#[derive(Debug, Clone, Copy)]
pub struct Query<'a> {
    /// The gateway's socket.
    pub gateway: &'a Path,
    /// qbd's socket.
    pub qbd: &'a Path,
    /// The file holding the bearer of a qbd client.
    pub bearer_file: &'a Path,
    /// The route alias whose subscriptions count.
    pub route: &'a str,
    /// The prices of the tokens.
    pub prices: Prices,
    /// The directory of [`FILE`].
    pub state: &'a Path,
    /// The Unix time of the estimate.
    pub now: u64,
}

/// The weekly limit of a route's subscriptions.
#[derive(Debug, Clone, PartialEq)]
pub enum Limit {
    /// Every login that counts has a valid estimate now.
    Current {
        /// The limit in USD.
        usd: f64,
        /// The used share of the limit, from 0 to 1.
        used: f64,
        /// How many logins of the route's vendors have no estimate, or only a stored one that is
        /// too old, and are not in the limit.
        left_out: usize,
    },
    /// At least one login counts by its stored estimate; every one does without qbd's state.
    Stored {
        /// The limit in USD.
        usd: f64,
        /// The Unix time of the oldest stored estimate used.
        oldest: u64,
        /// How many logins of the route's vendors have no estimate, or only a stored one that is
        /// too old, and are not in the limit. Without qbd's state only the stored ones are known.
        left_out: usize,
    },
    /// No login counts: the reason, never holding the bearer.
    Unknown(String),
}

/// The last valid estimate of a login.
#[derive(Debug, Clone)]
struct Estimate {
    /// The login's vendor.
    vendor: String,
    /// The limit in USD.
    usd: f64,
    /// The Unix time it was made.
    at: u64,
}

impl Estimate {
    /// Whether it still stands in at `now`.
    fn counts_at(&self, now: u64) -> bool {
        now.saturating_sub(self.at) <= MAX_AGE_S
    }
}

/// The weekly limit of the logins of the vendors `query.route` runs on. Valid estimates are
/// stored; a store that cannot be written is one stderr line and does not change the answer.
pub fn weekly_limit(query: &Query<'_>) -> Limit {
    let gateway = Client::new(query.gateway, CONNECT, IDLE);
    let vendors = match vendors(&gateway, query.route) {
        Ok(vendors) => vendors,
        Err(reason) => return Limit::Unknown(reason),
    };
    let mut logins = match logins(query) {
        Ok(logins) => logins,
        Err(reason) => return stored(&vendors, reason, query),
    };
    logins.retain(|login| vendors.contains(&login.vendor));
    if logins.is_empty() {
        return Limit::Unknown("qbd has no login of the route's vendors".to_owned());
    }
    sum(&gateway, &logins, query)
}

/// The limit over the stored estimates of `vendors` alone; `reason` is why qbd's state cannot be
/// had.
fn stored(vendors: &BTreeSet<String>, reason: String, query: &Query<'_>) -> Limit {
    let known = match load(query.state) {
        Ok(known) => known,
        Err(unread) => return Limit::Unknown(format!("{reason}; {unread}")),
    };
    let (mut usd, mut left_out) = (0.0, 0);
    let mut oldest: Option<u64> = None;
    for last in known.values().filter(|e| vendors.contains(&e.vendor)) {
        if last.counts_at(query.now) {
            usd += last.usd;
            oldest = Some(oldest.map_or(last.at, |at| at.min(last.at)));
        } else {
            left_out += 1;
        }
    }
    match oldest {
        Some(oldest) => Limit::Stored {
            usd,
            oldest,
            left_out,
        },
        None => Limit::Unknown(reason),
    }
}

/// The limit over `logins`, each by its estimate of now, else by its stored one.
fn sum(gateway: &Client, logins: &[LoginState], query: &Query<'_>) -> Limit {
    let (mut known, mut reasons) = match load(query.state) {
        Ok(known) => (known, Vec::new()),
        Err(reason) => (BTreeMap::new(), vec![reason]),
    };
    let (mut total, mut spent) = (0.0, 0.0);
    let mut fresh = false;
    let mut left_out = 0;
    let mut oldest: Option<u64> = None;
    for login in logins {
        let reason = match spending(gateway, login, query) {
            Ok((cost, share)) => {
                let estimate = Estimate {
                    vendor: login.vendor.clone(),
                    usd: cost / share,
                    at: query.now,
                };
                total += estimate.usd;
                spent += cost;
                fresh = true;
                known.insert(login.login.clone(), estimate);
                continue;
            }
            Err(reason) => reason,
        };
        let last = known.get(&login.login);
        let reason = match last.filter(|last| last.vendor == login.vendor) {
            Some(last) if last.counts_at(query.now) => {
                total += last.usd;
                oldest = Some(oldest.map_or(last.at, |at| at.min(last.at)));
                continue;
            }
            Some(_) => format!("{reason}; its stored estimate is over 14 days old"),
            None => reason,
        };
        left_out += 1;
        if !reasons.contains(&reason) {
            reasons.push(reason);
        }
    }
    if fresh && let Err(e) = save(query.state, &known) {
        eprintln!("paseka-engine: weekly limit: {FILE} is not written: {e}");
    }
    match oldest {
        Some(oldest) => Limit::Stored {
            usd: total,
            oldest,
            left_out,
        },
        None if fresh => Limit::Current {
            usd: total,
            used: spent / total,
            left_out,
        },
        None => Limit::Unknown(reasons.join("; ")),
    }
}

/// The vendors `route` runs on: those of its ladder step, or the one it pins.
fn vendors(gateway: &Client, route: &str) -> Result<BTreeSet<String>, String> {
    match gateway.call(&format!("GET /v1/model/ladder?route={route}"), None, None) {
        Ok(body) => {
            let ladder: LadderAnswer = serde_json::from_slice(&body)
                .map_err(|_| "the gateway's ladder is malformed".to_owned())?;
            let candidates = ladder.steps.into_iter().flat_map(|step| step.candidates);
            return Ok(candidates.map(|candidate| candidate.vendor).collect());
        }
        // The gateway's answer for a route that pins its models.
        Err(Error::Rejected { status: 400, .. }) => {}
        Err(e) => return Err(e.to_string()),
    }
    // The routes answer names one vendor of a ready chain as if it were a pin's.
    let body = gateway
        .call("GET /v1/model/config/routes", None, None)
        .map_err(|e| e.to_string())?;
    let config: ConfigRoutes = serde_json::from_slice(&body)
        .map_err(|_| "the gateway's config routes are malformed".to_owned())?;
    if config
        .routes
        .iter()
        .any(|r| r.alias == route && r.chain.is_some())
    {
        return Err(format!("route `{route}` is a chain of pins"));
    }
    let answer = gateway.routes().map_err(|e| e.to_string())?;
    answer
        .routes
        .into_iter()
        .find(|r| r.alias == route)
        .and_then(|r| r.vendor)
        .map(|vendor| BTreeSet::from([vendor]))
        .ok_or_else(|| format!("the gateway names no vendor of route `{route}`"))
}

/// The logins of qbd's state.
fn logins(query: &Query<'_>) -> Result<Vec<LoginState>, String> {
    let text = fs::read_to_string(query.bearer_file)
        .map_err(|e| format!("the qbd bearer file cannot be read: {}", e.kind()))?;
    let bearer = text.trim();
    if bearer.is_empty() || !bearer.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("the qbd bearer file holds no bearer".to_owned());
    }
    let (status, body) = Client::new(query.qbd, CONNECT, IDLE)
        .get_with_bearer("/v1/state", bearer)
        .map_err(|e| match e {
            Error::Io(e) => format!("qbd cannot be reached: {}", e.kind()),
            Error::Timeout => "qbd timed out".to_owned(),
            _ => "qbd's answer is malformed".to_owned(),
        })?;
    if status != 200 {
        // Only the code: the message is qbd's own text about a request that held the bearer.
        let code = serde_json::from_slice::<ErrorBody>(&body)
            .map_or("without a C4 error", |answer| answer.error.as_str());
        return Err(format!("qbd answered {status} {code}"));
    }
    let state: StateResponse =
        serde_json::from_slice(&body).map_err(|_| "qbd's state is malformed".to_owned())?;
    Ok(state.logins)
}

/// The cost of the tokens of `login` since its weekly window opened and the used share of that
/// window, both above 0; the reason when they give no valid estimate.
fn spending(gateway: &Client, login: &LoginState, query: &Query<'_>) -> Result<(f64, f64), String> {
    let window = login
        .windows
        .iter()
        .find(|window| window.name == WINDOW)
        .ok_or("qbd names no weekly window")?;
    if window.source == Source::Assumed {
        return Err("the weekly window is assumed".to_owned());
    }
    if window.stale {
        return Err("the weekly window is stale".to_owned());
    }
    let opened = window
        .resets_at
        .filter(|at| *at > query.now)
        .ok_or("the weekly window has no reset ahead")?
        .saturating_sub(WINDOW_S);
    if opened >= query.now {
        return Err("the weekly window is not open yet".to_owned());
    }
    if window.used < MIN_SHARE {
        return Err(format!(
            "the used share of the weekly window is {}, under {MIN_SHARE}",
            window.used
        ));
    }
    let before = opened.saturating_sub(LOOKBACK_S);
    if usage(gateway, &format!("from={before}&to={opened}"))?.is_empty() {
        return Err("the usage ledger begins inside the weekly window".to_owned());
    }
    let span = format!("from={opened}&to={}&group_by=login", query.now);
    let cost: f64 = usage(gateway, &span)?
        .iter()
        .filter(|row| row.group.as_ref() == Some(&login.login))
        .map(|row| {
            query.prices.cost(&Usage {
                input: row.input,
                output: row.output,
                cache_read: row.cache_read,
                cache_write: row.cache_write,
            })
        })
        .sum();
    if cost > 0.0 {
        Ok((cost, window.used))
    } else {
        Err("the login spent nothing in the weekly window".to_owned())
    }
}

/// The rows of `GET /v1/model/usage` for the query string `span`.
fn usage(gateway: &Client, span: &str) -> Result<Vec<UsageRow>, String> {
    let body = gateway
        .call(&format!("GET /v1/model/usage?{span}"), None, None)
        .map_err(|e| e.to_string())?;
    serde_json::from_slice::<UsageAnswer>(&body)
        .map(|answer| answer.rows)
        .map_err(|_| "the gateway's usage is malformed".to_owned())
}

/// The estimates stored in `dir` by login, none without the file.
fn load(dir: &Path) -> Result<BTreeMap<String, Estimate>, String> {
    let bytes = match fs::read(dir.join(FILE)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => return Err(format!("{FILE} cannot be read: {}", e.kind())),
    };
    parse(&bytes).ok_or_else(|| format!("{FILE} is not a file of estimates"))
}

fn parse(bytes: &[u8]) -> Option<BTreeMap<String, Estimate>> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    if value.get("version")?.as_u64()? != VERSION {
        return None;
    }
    let logins = value.get("logins")?.as_object()?;
    logins
        .iter()
        .map(|(login, entry)| {
            let estimate = Estimate {
                vendor: entry.get("vendor")?.as_str()?.to_owned(),
                usd: entry.get("usd")?.as_f64().filter(|usd| *usd > 0.0)?,
                at: entry.get("at")?.as_u64()?,
            };
            Some((login.clone(), estimate))
        })
        .collect()
}

/// Replaces [`FILE`] in `dir` whole with `known`.
fn save(dir: &Path, known: &BTreeMap<String, Estimate>) -> io::Result<()> {
    let logins: serde_json::Map<String, Value> = known
        .iter()
        .map(|(login, last)| {
            let entry = json!({"vendor": last.vendor, "usd": last.usd, "at": last.at});
            (login.clone(), entry)
        })
        .collect();
    let mut bytes = serde_json::to_vec(&json!({"version": VERSION, "logins": logins}))?;
    bytes.push(b'\n');
    journal::replace_file(dir, FILE, &bytes)
}
