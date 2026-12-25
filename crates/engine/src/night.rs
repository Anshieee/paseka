//! The night gardener, `paseka-engine night` (ADR-0078): once per run it clears the facts the
//! garden's forget queue reaches (stage b), sorts the seedbed through the extraction model into
//! the garden's edge (stage a), sorts the history of the configured archive sources unit by
//! unit (stage c, ADR-0186), judges the new facts the garden hinted against their earlier ones
//! (stage d, ADR-0096) and the pairs of entities that may be one (stage e, ADR-0178), and writes
//! the due summaries of people (stage g). It is an owner-designed addition, not a port.

pub mod budget;
pub mod client;
pub mod extract;
pub mod inventory;
pub mod judge;
pub mod merge_judge;
pub mod people;
pub mod person_summary;
pub mod render;
pub mod spend;
pub mod stages;
pub mod state;

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

use paseka_contracts::routes;

use crate::config::{self, Config, Fault, Setting};

pub use stages::{Options, Pass, PassTotals, Stage, Stop, TRIES, Totals, merge_pass, run};

/// The C4G route alias of every extraction call.
pub const ROUTE: Setting = Setting {
    key: "night.route",
    env: "PASEKA_NIGHT_ROUTE",
};
/// The directory of the queue's files and the run reports.
pub const STATE: Setting = Setting {
    key: "night.state",
    env: "PASEKA_NIGHT_STATE",
};
/// Most USD stages a, c and g spend in one run; unset, [`budget::RunBudget`] decides.
pub const MAX_USD: Setting = Setting {
    key: "night.max_usd",
    env: "PASEKA_NIGHT_MAX_USD",
};
/// The share of the route's weekly subscription limit stages a, c and g spend in one run without
/// [`MAX_USD`].
pub const WEEKLY_SHARE: Setting = Setting {
    key: "night.weekly_share",
    env: "PASEKA_NIGHT_WEEKLY_SHARE",
};
/// USD per million uncached input tokens.
pub const PRICE_INPUT: Setting = Setting {
    key: "night.price_input",
    env: "PASEKA_NIGHT_PRICE_INPUT",
};
/// USD per million output tokens.
pub const PRICE_OUTPUT: Setting = Setting {
    key: "night.price_output",
    env: "PASEKA_NIGHT_PRICE_OUTPUT",
};
/// USD per million input tokens read from the cache.
pub const PRICE_CACHE_READ: Setting = Setting {
    key: "night.price_cache_read",
    env: "PASEKA_NIGHT_PRICE_CACHE_READ",
};
/// USD per million input tokens written to the cache.
pub const PRICE_CACHE_WRITE: Setting = Setting {
    key: "night.price_cache_write",
    env: "PASEKA_NIGHT_PRICE_CACHE_WRITE",
};
/// Most estimated input tokens of one call.
pub const MAX_PROMPT_TOKENS: Setting = Setting {
    key: "night.max_prompt_tokens",
    env: "PASEKA_NIGHT_MAX_PROMPT_TOKENS",
};
/// Output tokens of one call.
pub const MAX_TOKENS: Setting = Setting {
    key: "night.max_tokens",
    env: "PASEKA_NIGHT_MAX_TOKENS",
};
/// Seconds one call may take.
pub const TIMEOUT: Setting = Setting {
    key: "night.timeout",
    env: "PASEKA_NIGHT_TIMEOUT",
};
/// Seedbed records per call.
pub const SEED_BATCH: Setting = Setting {
    key: "night.seed_batch",
    env: "PASEKA_NIGHT_SEED_BATCH",
};
/// Most USD each judge, of stage d and of stage e, spends in one run, a budget of its own.
pub const JUDGE_MAX_USD: Setting = Setting {
    key: "night.judge_max_usd",
    env: "PASEKA_NIGHT_JUDGE_MAX_USD",
};
/// New facts per judge call.
pub const JUDGE_BATCH: Setting = Setting {
    key: "night.judge_batch",
    env: "PASEKA_NIGHT_JUDGE_BATCH",
};
/// The archive sources of stage c.
pub const SOURCES: Setting = Setting {
    key: "night.sources",
    env: "PASEKA_NIGHT_SOURCES",
};
/// Most characters of one history message.
pub const MESSAGE_CHARS: Setting = Setting {
    key: "night.message_chars",
    env: "PASEKA_NIGHT_MESSAGE_CHARS",
};

/// Parallel extraction calls of stage c.
pub const CONCURRENCY: Setting = Setting {
    key: "night.concurrency",
    env: "PASEKA_NIGHT_CONCURRENCY",
};

/// Defaults of ADR-0078.
pub const DEFAULT_ROUTE: &str = routes::SMALL;
/// USD of stages a, c and g without [`MAX_USD`] and without a weekly limit.
pub const DEFAULT_MAX_USD: f64 = 1.0;
/// Default [`WEEKLY_SHARE`].
pub const DEFAULT_WEEKLY_SHARE: f64 = 0.05;
/// Default [`MAX_PROMPT_TOKENS`].
pub const DEFAULT_MAX_PROMPT_TOKENS: u64 = 60_000;
/// Least and most [`MAX_PROMPT_TOKENS`].
pub const PROMPT_TOKENS_RANGE: (u64, u64) = (1_000, 100_000);
/// Default [`MAX_TOKENS`].
pub const DEFAULT_MAX_TOKENS: u64 = 8_192;
/// Default [`TIMEOUT`].
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(600);
/// Default [`SEED_BATCH`].
pub const DEFAULT_SEED_BATCH: usize = 20;
/// Most records of one seedbed page and so of one batch.
pub const MAX_SEED_BATCH: usize = 100;
/// Default [`JUDGE_MAX_USD`] (ADR-0096 section 3).
pub const DEFAULT_JUDGE_MAX_USD: f64 = 0.5;
/// Default [`JUDGE_BATCH`].
pub const DEFAULT_JUDGE_BATCH: usize = 25;
/// Most new facts of one judge call, and of one `reconcile_take` page.
pub const MAX_JUDGE_BATCH: usize = 100;
/// Default [`MESSAGE_CHARS`].
pub const DEFAULT_MESSAGE_CHARS: usize = 3_000;
/// Least and most [`MESSAGE_CHARS`].
pub const MESSAGE_CHARS_RANGE: (usize, usize) = (200, 16_384);
/// Default [`Settings::retry_base`].
pub const DEFAULT_RETRY_BASE: Duration = Duration::from_secs(1);
/// Default [`Settings::hint_wait`]: the slowest embedder of ADR-0091, bge-m3 at about 15 ms per
/// token, embeds about a thousand facts of 40 tokens in it.
pub const DEFAULT_HINT_WAIT: Duration = Duration::from_secs(600);

/// The facts about a person stage c holds before the person gets a card in the garden, unless a
/// fact marks the person close to the owner (ADR-0186 section 8).
pub const PERSON_MIN_FACTS: Setting = Setting {
    key: "night.person_min_facts",
    env: "PASEKA_NIGHT_PERSON_MIN_FACTS",
};

/// The facts a person who is neither the owner nor marked important needs for a summary of stage g.
pub const SUMMARY_MIN_FACTS: Setting = Setting {
    key: "night.summary_min_facts",
    env: "PASEKA_NIGHT_SUMMARY_MIN_FACTS",
};

/// Stage c's parallel extraction calls by default, and the most (ADR-0186).
pub const DEFAULT_CONCURRENCY: usize = 4;
/// See [`DEFAULT_CONCURRENCY`].
pub const MAX_CONCURRENCY: usize = 16;
/// Most estimated tokens of a pack of a group's small units sent in one call (ADR-0186).
pub const DEFAULT_PACK_TOKENS: u64 = 8_000;
/// Output tokens one unit's answer takes, thinking included, when it is sent alone: the 95th
/// percentile of 836 such answers on route `small`, 3,466 (paseka-evals `gardener-schema`,
/// 2026-12-24). A pack holds at most `max_tokens` over this many units (ADR-0186 section 7), and a
/// call of stage g counts it for each person.
pub const PACK_ANSWER_TOKENS: u64 = 3_500;
/// Default [`PERSON_MIN_FACTS`], and the most.
pub const DEFAULT_PERSON_MIN_FACTS: usize = 3;
/// See [`DEFAULT_PERSON_MIN_FACTS`].
pub const MAX_PERSON_MIN_FACTS: usize = 100;
/// Default [`SUMMARY_MIN_FACTS`]: fewer facts are read as fast as a summary of them.
pub const DEFAULT_SUMMARY_MIN_FACTS: usize = 5;
/// Most [`SUMMARY_MIN_FACTS`].
pub const MAX_SUMMARY_MIN_FACTS: usize = 100;
/// The share of the run's budget set aside for stage g before stages a and c, which beside it start
/// a call only when their own part covers the expected answer too. At [`DEFAULT_MAX_USD`] and the
/// default prices it covers three calls of [`MAX_SUMMARY_PROMPT_TOKENS`] with their answers: the
/// owner's and two for the people behind them, on a night whose history ends on its limit too.
pub const SUMMARY_SHARE: f64 = 0.1;
/// Most estimated input tokens of one call of stage g, whatever [`MAX_PROMPT_TOKENS`] allows:
/// about 250 facts, so that the owner, first in line and due after most nights, does not take
/// the money of everyone behind.
pub const MAX_SUMMARY_PROMPT_TOKENS: u64 = 12_000;
/// Estimated judge input tokens the extraction sets aside from its budget for each fact the
/// garden accepts, moved to the judge's budget (ADR-0186 section 8). Measured on one archive: a
/// fact the judge was asked about cost 470 to 600 input tokens, and about two in three accepted
/// facts got a hint the vector screen kept.
pub const DEFAULT_JUDGE_RESERVE_TOKENS: u64 = 450;
/// The least cosine of a dense hint the judge of stage d is asked about; a new fact with no
/// hint as close is compatible with all of them without a call. Measured on the e5 encoder
/// (ADR-0186 section 8): the near-duplicates of two archives were 0.92 and over, the facts of one
/// entity it called different from 0.84 up.
pub const DEFAULT_JUDGE_MIN_COSINE: f64 = 0.9;
/// The least `matters` (0 to 3) of a candidate stage c proposes; a retold one needs
/// [`DEFAULT_MIN_MATTERS_RETOLD`].
pub const DEFAULT_MIN_MATTERS: u8 = 1;
/// See [`DEFAULT_MIN_MATTERS`].
pub const DEFAULT_MIN_MATTERS_RETOLD: u8 = 2;

/// The settings of a run.
#[derive(Debug, Clone)]
pub struct Settings {
    /// The C4G socket of the gateway (`qb.socket`).
    pub gateway: Option<PathBuf>,
    /// qbd's C4 socket (`api.qbd_socket`).
    pub qbd: PathBuf,
    /// The file holding the bearer of a qbd client (`api.qbd_bearer_file`).
    pub qbd_bearer_file: Option<PathBuf>,
    /// The C7 socket of the garden (`garden.socket`).
    pub garden: Option<PathBuf>,
    /// The C10 socket of the archive (`memory.socket`).
    pub archive: Option<PathBuf>,
    /// The state directory.
    pub state: Option<PathBuf>,
    /// The route alias of every call.
    pub route: String,
    /// The spend limit of stages a, c and g in USD, when the owner set one.
    pub max_usd: Option<f64>,
    /// The share of the weekly limit they spend otherwise, above 0 and at most 1.
    pub weekly_share: f64,
    /// The prices of the route.
    pub prices: spend::Prices,
    /// Most estimated input tokens of one call.
    pub max_prompt_tokens: u64,
    /// Output tokens of one call.
    pub max_tokens: u64,
    /// Longest wait for one call.
    pub timeout: Duration,
    /// Seedbed records per call.
    pub seed_batch: usize,
    /// The judge's own spend limit of a run in USD.
    pub judge_max_usd: f64,
    /// New facts per judge call.
    pub judge_batch: usize,
    /// The archive sources of stage c, each once, in order.
    pub sources: Vec<String>,
    /// Most characters of one history message.
    pub message_chars: usize,
    /// The wait before the first repeat of a call; each later wait doubles it.
    pub retry_base: Duration,
    /// Longest wait before stage d for the hints of the facts this run proposed.
    pub hint_wait: Duration,
    /// Stage c's extraction calls in flight at once, each on a group of its own, all spending from
    /// the one budget.
    pub concurrency: usize,
    /// The builder of the thread of stage c's `n`th parallel caller, from 1. Not a key:
    /// [`caller_thread()`].
    pub caller: fn(usize) -> std::thread::Builder,
    /// Most estimated tokens of a pack of a group's small units sent in one call; 0 sends each
    /// unit alone. Not a key: [`DEFAULT_PACK_TOKENS`].
    pub pack_tokens: u64,
    /// Estimated judge input tokens set aside per accepted fact and moved from the extraction's
    /// budget to the judge's; 0 keeps the judge on its own budget alone. Not a key:
    /// [`DEFAULT_JUDGE_RESERVE_TOKENS`].
    pub judge_reserve_tokens: u64,
    /// The least cosine of a dense hint the judge is asked about; 0 asks about every hint. Not a
    /// key: [`DEFAULT_JUDGE_MIN_COSINE`].
    pub judge_min_cosine: f64,
    /// Whether stage d first judges the facts an earlier run left, before any extraction. Not a
    /// key: on.
    pub judge_backlog_first: bool,
    /// Facts about a person held before the person gets a card; 1 proposes every fact at once.
    pub person_min_facts: usize,
    /// Facts of a person neither the owner nor important who gets a summary.
    pub summary_min_facts: usize,
    /// The least `matters` of a candidate stage c proposes, and of a retold one. Not
    /// keys: [`DEFAULT_MIN_MATTERS`], [`DEFAULT_MIN_MATTERS_RETOLD`].
    pub min_matters: (u8, u8),
}

impl Settings {
    /// The settings of `config`, each `PASEKA_NIGHT_*` variable read through `env` winning over its
    /// key. A socket or the state directory left unset is `None`; a run that needs it refuses to
    /// start.
    ///
    /// # Errors
    /// [`config::Error`] of the first setting that is set but invalid.
    #[allow(
        clippy::too_many_lines,
        reason = "one validated read per key of the [night] table"
    )]
    pub fn read(
        config: &Config,
        env: &dyn Fn(&str) -> Option<OsString>,
    ) -> Result<Self, config::Error> {
        let optional_path = |setting: Setting| match config.path(setting, env) {
            Ok(path) => Ok(Some(path)),
            Err(config::Error::Missing(_)) => Ok(None),
            Err(e) => Err(e),
        };
        let invalid = |setting: Setting, rule| config::Error::Item {
            key: setting.key.to_owned(),
            env: setting.env.to_owned(),
            fault: Fault::Invalid(rule),
        };
        let route = config
            .text(ROUTE, env)?
            .unwrap_or_else(|| DEFAULT_ROUTE.to_owned());
        if !crate::serve::is_route_alias(&route) {
            return Err(invalid(ROUTE, "must be a qb route alias"));
        }
        let usd = |setting: Setting, default: f64| {
            let value = config.number(setting, env, default)?;
            if value < 0.0 {
                return Err(invalid(setting, "must be 0 or more"));
            }
            Ok(value)
        };
        let max_usd = config.optional_number(MAX_USD, env)?;
        if max_usd.is_some_and(|limit| limit < 0.0) {
            return Err(invalid(MAX_USD, "must be 0 or more"));
        }
        let weekly_share = config.number(WEEKLY_SHARE, env, DEFAULT_WEEKLY_SHARE)?;
        if weekly_share <= 0.0 || weekly_share > 1.0 {
            return Err(invalid(WEEKLY_SHARE, "must be above 0 and at most 1"));
        }
        let prices = spend::Prices {
            input: usd(PRICE_INPUT, spend::Prices::DEFAULT.input)?,
            output: usd(PRICE_OUTPUT, spend::Prices::DEFAULT.output)?,
            cache_read: usd(PRICE_CACHE_READ, spend::Prices::DEFAULT.cache_read)?,
            cache_write: usd(PRICE_CACHE_WRITE, spend::Prices::DEFAULT.cache_write)?,
        };
        let max_prompt_tokens =
            wide(config.positive(MAX_PROMPT_TOKENS, env, narrow(DEFAULT_MAX_PROMPT_TOKENS))?);
        let (low, high) = PROMPT_TOKENS_RANGE;
        if !(low..=high).contains(&max_prompt_tokens) {
            return Err(invalid(MAX_PROMPT_TOKENS, "must be 1000 to 100000"));
        }
        let max_tokens = wide(config.positive(MAX_TOKENS, env, narrow(DEFAULT_MAX_TOKENS))?);
        let timeout = config
            .timeout(TIMEOUT, env, DEFAULT_TIMEOUT)?
            .unwrap_or(config::MAX_TIMEOUT);
        let seed_batch = config.positive(SEED_BATCH, env, DEFAULT_SEED_BATCH)?;
        if seed_batch > MAX_SEED_BATCH {
            return Err(invalid(SEED_BATCH, "must be 1 to 100"));
        }
        let judge_max_usd = usd(JUDGE_MAX_USD, DEFAULT_JUDGE_MAX_USD)?;
        let judge_batch = config.positive(JUDGE_BATCH, env, DEFAULT_JUDGE_BATCH)?;
        if judge_batch > MAX_JUDGE_BATCH {
            return Err(invalid(JUDGE_BATCH, "must be 1 to 100"));
        }
        let mut sources: Vec<String> = Vec::new();
        for source in config.names(SOURCES, env) {
            if !sources.contains(&source) {
                sources.push(source);
            }
        }
        let every = sources.len() == 1 && sources[0] == inventory::ALL;
        if !every && sources.iter().any(|s| !is_source(s)) {
            return Err(invalid(SOURCES, "must list archive source names"));
        }
        let message_chars = config.positive(MESSAGE_CHARS, env, DEFAULT_MESSAGE_CHARS)?;
        let (low, high) = MESSAGE_CHARS_RANGE;
        if !(low..=high).contains(&message_chars) {
            return Err(invalid(MESSAGE_CHARS, "must be 200 to 16384"));
        }
        let concurrency = bounded(
            config,
            env,
            CONCURRENCY,
            DEFAULT_CONCURRENCY,
            MAX_CONCURRENCY,
        )?;
        let person_min_facts = bounded(
            config,
            env,
            PERSON_MIN_FACTS,
            DEFAULT_PERSON_MIN_FACTS,
            MAX_PERSON_MIN_FACTS,
        )?;
        let summary_min_facts = bounded(
            config,
            env,
            SUMMARY_MIN_FACTS,
            DEFAULT_SUMMARY_MIN_FACTS,
            MAX_SUMMARY_MIN_FACTS,
        )?;
        Ok(Self {
            gateway: optional_path(config::QB_SOCKET)?,
            qbd: optional_path(config::QBD_SOCKET)?
                .unwrap_or_else(|| PathBuf::from(config::DEFAULT_QBD_SOCKET)),
            qbd_bearer_file: optional_path(config::QBD_BEARER_FILE)?,
            garden: optional_path(config::GARDEN_SOCKET)?,
            archive: optional_path(config::MEMORY_SOCKET)?,
            state: optional_path(STATE)?,
            route,
            max_usd,
            weekly_share,
            prices,
            max_prompt_tokens,
            max_tokens,
            timeout,
            seed_batch,
            judge_max_usd,
            judge_batch,
            sources,
            message_chars,
            retry_base: DEFAULT_RETRY_BASE,
            hint_wait: DEFAULT_HINT_WAIT,
            concurrency,
            caller: caller_thread,
            pack_tokens: DEFAULT_PACK_TOKENS,
            judge_reserve_tokens: DEFAULT_JUDGE_RESERVE_TOKENS,
            judge_min_cosine: DEFAULT_JUDGE_MIN_COSINE,
            judge_backlog_first: true,
            person_min_facts,
            summary_min_facts,
            min_matters: (DEFAULT_MIN_MATTERS, DEFAULT_MIN_MATTERS_RETOLD),
        })
    }
}

/// The thread of stage c's `n`th parallel caller: named `caller-n`, the default stack.
pub fn caller_thread(n: usize) -> std::thread::Builder {
    std::thread::Builder::new().name(format!("caller-{n}"))
}

impl Settings {
    /// Whether stage c reads every source the archive names ([`inventory::ALL`]) rather than the
    /// listed ones.
    #[must_use]
    pub fn every_source(&self) -> bool {
        self.sources.len() == 1 && self.sources[0] == inventory::ALL
    }
}

/// The positive `setting` of `config`, `default` when unset, at most `most`.
fn bounded(
    config: &Config,
    env: &dyn Fn(&str) -> Option<OsString>,
    setting: Setting,
    default: usize,
    most: usize,
) -> Result<usize, config::Error> {
    let n = config.positive(setting, env, default)?;
    if n > most {
        return Err(config::Error::Item {
            key: setting.key.to_owned(),
            env: setting.env.to_owned(),
            fault: Fault::Invalid(if most == MAX_CONCURRENCY {
                "must be 1 to 16"
            } else {
                "must be 1 to 100"
            }),
        });
    }
    Ok(n)
}

fn wide(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

fn narrow(n: u64) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

/// Whether `name` is a C10 `Source`: `^[a-z][a-z0-9_-]{0,63}$`.
fn is_source(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes.next().is_some_and(|b| b.is_ascii_lowercase())
        && name.len() <= 64
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

#[cfg(test)]
mod tests {
    use super::is_source;

    #[test]
    fn source_names_follow_c10() {
        assert!(is_source("dialogue"));
        assert!(is_source("old-runtime_2"));
        assert!(!is_source("Old"));
        assert!(!is_source("1a"));
        assert!(!is_source(""));
        assert!(!is_source(&"a".repeat(65)));
    }
}
