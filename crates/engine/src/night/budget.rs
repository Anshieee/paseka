//! The budget of stages a and c of one run and where it comes from: `night.max_usd` when the
//! owner set it, else `night.weekly_share` of the weekly limit of the route's subscriptions, by
//! its estimate of now or its stored one, else [`DEFAULT_MAX_USD`].

use std::fmt;

use serde_json::{Value, json};

use crate::config::{QB_SOCKET, QBD_BEARER_FILE, Setting};
use crate::night::{DEFAULT_MAX_USD, STATE, Settings};
use crate::weekly_limit::{Limit, Query, weekly_limit};
use crate::zone::rfc3339;

/// Where a [`RunBudget`] comes from.
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    /// `night.max_usd` or its variable.
    MaxUsd,
    /// The estimate of the weekly limit made now.
    Estimate {
        /// The used share of the week, from 0 to 1.
        used: f64,
        /// Logins of the route's vendors that are not in the limit.
        left_out: usize,
    },
    /// The weekly limit with at least one stored estimate.
    LastEstimate {
        /// The Unix time of the oldest stored estimate used.
        oldest: u64,
        /// Logins of the route's vendors that are not in the limit.
        left_out: usize,
    },
    /// [`DEFAULT_MAX_USD`], with the reason no limit is known.
    Default(String),
}

/// The budget of stages a and c of one run.
#[derive(Debug, Clone, PartialEq)]
pub struct RunBudget {
    /// The budget in USD.
    pub usd: f64,
    /// Where it comes from.
    pub source: Source,
}

impl RunBudget {
    /// The budget of a run started at the Unix time `now`. Asks the gateway and qbd for the
    /// weekly limit only when `settings` holds no `max_usd`; a limit they do not give is a
    /// reason, never an error.
    #[must_use]
    pub fn decide(settings: &Settings, now: u64) -> Self {
        if let Some(usd) = settings.max_usd {
            return Self {
                usd,
                source: Source::MaxUsd,
            };
        }
        let limit = query(settings, now).map_or_else(Limit::Unknown, |query| weekly_limit(&query));
        let share = settings.weekly_share;
        match limit {
            Limit::Current {
                usd: week,
                used,
                left_out,
            } => Self {
                usd: week * share,
                source: Source::Estimate { used, left_out },
            },
            Limit::Stored {
                usd: week,
                oldest,
                left_out,
            } => Self {
                usd: week * share,
                source: Source::LastEstimate { oldest, left_out },
            },
            Limit::Unknown(reason) => Self {
                usd: DEFAULT_MAX_USD,
                source: Source::Default(reason),
            },
        }
    }

    /// The `budget` of the report's `total` line.
    pub(super) fn json(&self) -> Value {
        let (mut value, left_out) = match &self.source {
            Source::MaxUsd => (json!({"source": "max_usd"}), 0),
            Source::Estimate { used, left_out } => {
                (json!({"source": "estimate", "used": used}), *left_out)
            }
            Source::LastEstimate { oldest, left_out } => (
                json!({"source": "last estimate", "date": date(*oldest)}),
                *left_out,
            ),
            Source::Default(reason) => (json!({"source": "default", "reason": reason}), 0),
        };
        value["usd"] = self.usd.into();
        if left_out > 0 {
            value["left_out"] = left_out.into();
        }
        value
    }
}

/// `<usd> (<source>)` as the summary line names it.
impl fmt::Display for RunBudget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:.4} (", self.usd)?;
        let left_out = match &self.source {
            Source::MaxUsd => {
                f.write_str("max_usd")?;
                0
            }
            Source::Estimate { used, left_out } => {
                write!(f, "estimate, {:.0}% of the week used", used * 100.0)?;
                *left_out
            }
            Source::LastEstimate { oldest, left_out } => {
                write!(f, "last estimate of {}", date(*oldest))?;
                *left_out
            }
            Source::Default(reason) => {
                write!(f, "default: {reason}")?;
                0
            }
        };
        if left_out > 0 {
            write!(f, ", logins left out: {left_out}")?;
        }
        f.write_str(")")
    }
}

/// The UTC date of the Unix time `at`, `YYYY-MM-DD`.
fn date(at: u64) -> String {
    rfc3339(at.cast_signed()).chars().take(10).collect()
}

/// The question for the weekly limit of the night's route at the night's prices; the reason when
/// a setting it needs is unset.
fn query(settings: &Settings, now: u64) -> Result<Query<'_>, String> {
    let unset = |setting: Setting| format!("{} is not set", setting.key);
    Ok(Query {
        bearer_file: settings
            .qbd_bearer_file
            .as_deref()
            .ok_or_else(|| unset(QBD_BEARER_FILE))?,
        gateway: settings
            .gateway
            .as_deref()
            .ok_or_else(|| unset(QB_SOCKET))?,
        qbd: &settings.qbd,
        route: &settings.route,
        prices: settings.prices,
        state: settings.state.as_deref().ok_or_else(|| unset(STATE))?,
        now,
    })
}
