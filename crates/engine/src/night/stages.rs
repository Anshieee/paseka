//! One night run (ADR-0078 sections 2 to 6): stage b clears the forget queue, stage a sorts the
//! seedbed, stage c has the archive pull the engine's dialogue and sorts the history of the
//! configured archive sources into the garden and its session summaries into the forest
//! (ADR-0079), all within the spend limit, stage d waits for the hints of the facts this run
//! proposed and judges the new facts the garden hinted within a spend limit of its own
//! (ADR-0096), and stage e judges the pairs of entities that may be one within another
//! (ADR-0178); or, with `--dry-run`, the same walk read only with estimates. A merge pass runs stage e alone with a report of its own.

mod merge;
mod queue;
mod tally;

pub use merge::{Pass, PassTotals, merge_pass};
pub use tally::{Reach, Skip, SourceCounts};

use std::borrow::Cow;
use std::fmt::Write as _;
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::config::{self, Setting};
use crate::night::client::{self, Archive, Garden};
use crate::night::extract::{
    self, About, CallError, Candidate, Dropped, HISTORY_SYSTEM, History, MAX_FACT_CHARS, Model,
    Reply, SEED_SYSTEM, Seed,
};
use crate::night::judge::{self, JUDGE_SYSTEM, PROMPT_VERSION};
use crate::night::render::{self, Part, Session};
use crate::night::spend::{Budget, estimate_output, estimate_tokens};
use crate::night::state::{self, Cursor, Report, Source};
use crate::night::{MAX_JUDGE_BATCH, MAX_SEED_BATCH, STATE, Settings};
use crate::wire::c4g::StopReason;
use crate::wire::c7::{
    DenseState, EntityKind, ForgetDoneRequest, ForgetTakeRequest, Health, JudgeStats,
    ProposalStatus, ProposeRequest, ProposeResponse, ReconcileApplied, ReconcileDoneRequest,
    ReconcileItem, ReconcileJudged, ReconcileTakeRequest, SeedRecord, SeedbedDoneItem,
    SeedbedDoneRequest, SeedbedTakeRequest, SourceKind,
};
use crate::wire::c10::{ForestLink, ForestPutRequest, ListRequest, Listed, Producer};
use crate::zone;

/// Most entries of one window of a history walk.
pub const WINDOW: usize = 1_000;
/// Entries per `list` page.
const LIST_PAGE: u64 = 500;
/// The `why` of an answer that hit `max_tokens`.
const MAX_TOKENS: &str = "the answer hit max_tokens";
/// Rows per forget page.
const FORGET_PAGE: u64 = 100;
/// Runs a session may fail in before the cursor passes it.
pub const GIVE_UP_AFTER: u32 = 3;
/// Most tries of one call to the garden, the archive or the gateway: the waits between them
/// total at most 31 times [`Settings::retry_base`].
pub const TRIES: u32 = 6;
/// The interval of the `health` polls before stage d.
const HINT_POLL: Duration = Duration::from_secs(1);

/// A stage of the night.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// `a`: the seedbed.
    Seedbed,
    /// `b`: the forget queue.
    Forget,
    /// `c`: the archive history.
    History,
    /// `d`: the judge of the new facts the garden hinted (ADR-0096).
    Judge,
    /// `e`: the judge of the pairs of entities that may be one (ADR-0178).
    Merge,
}

impl Stage {
    /// The stage of its letter.
    #[must_use]
    pub fn parse(letter: &str) -> Option<Self> {
        match letter {
            "a" => Some(Self::Seedbed),
            "b" => Some(Self::Forget),
            "c" => Some(Self::History),
            "d" => Some(Self::Judge),
            "e" => Some(Self::Merge),
            _ => None,
        }
    }

    /// Its letter.
    #[must_use]
    pub fn letter(self) -> &'static str {
        match self {
            Self::Seedbed => "a",
            Self::Forget => "b",
            Self::History => "c",
            Self::Judge => "d",
            Self::Merge => "e",
        }
    }
}

/// What a run does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// Call no model and write nothing; print the estimates.
    pub dry_run: bool,
    /// The stages to run; they run in the order b, a, c, d, e whatever the order given.
    pub stages: Vec<Stage>,
    /// Most sessions or parts stage c sends.
    pub limit_sessions: Option<u64>,
}

/// Why a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// Every selected stage ran to its end.
    Done,
    /// Every selected stage ran to its end, but sessions or parts of the history failed and wait
    /// for a later run (`waiting` in the totals).
    DoneWithFailures,
    /// The spend reached the limit, or the next call would pass it.
    SpendLimit,
    /// Stage c sent `--limit-sessions` sessions.
    SessionLimit,
    /// A daemon, the gateway or the state directory failed.
    Failed(String),
}

impl Stop {
    /// The word of the summary line and the report.
    #[must_use]
    pub fn word(&self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::DoneWithFailures => "done_with_failures",
            Self::SpendLimit => "spend_limit",
            Self::SessionLimit => "session_limit",
            Self::Failed(_) => "failed",
        }
    }
}

/// The counts of a run.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Totals {
    /// Seedbed records taken into a batch or passed straight to the edge.
    pub taken: u64,
    /// Candidates handed to the garden.
    pub proposed: u64,
    /// Candidates the edge accepted.
    pub accepted: u64,
    /// Candidates the edge queued into the digest.
    pub digest: u64,
    /// Candidates the garden refused.
    pub refused: u64,
    /// Candidates the garden already held.
    pub duplicate: u64,
    /// Calls whose answer was malformed twice, or did not fit the model.
    pub malformed: u64,
    /// Candidates dropped from an answer for breaking their schema.
    pub dropped: u64,
    /// Candidates about the assistant's own operation, dropped before the garden.
    pub screened_assistant: u64,
    /// Candidates about a person outside the owner's life, dropped before the garden.
    pub screened_outsider: u64,
    /// Candidates that state a passing state, dropped before the garden (stage c over the whole
    /// archive).
    pub screened_moment: u64,
    /// Candidates describing code, scripts or configs, dropped before the garden (stage c over
    /// the whole archive).
    pub screened_code: u64,
    /// Candidates the model marked as not concerning the owner or a close person (`mine` false),
    /// dropped before the garden.
    pub screened_foreign: u64,
    /// Candidates the model marked as mattering too little in a month (`matters` under the
    /// threshold, a stricter one for a retold fact), dropped before the garden.
    pub screened_minor: u64,
    /// Proposals marked as retold, with the agent as their source kind.
    pub retold: u64,
    /// Facts about a person without a card yet, held in the night's ledger of people instead of
    /// the garden.
    pub people_held: u64,
    /// People who got a card in this run: a fact marked them close, or their held facts reached
    /// `night.person_min_facts`.
    pub people_cards: u64,
    /// Held facts proposed to the garden when their person got a card.
    pub people_released: u64,
    /// Facts about a person whose old preference or state the night dated into the past.
    pub people_aged: u64,
    /// Groups labelled from a short card of one sample.
    pub labelled_short: u64,
    /// Groups that took the label of the nearest labelled group by key.
    pub labelled_kin: u64,
    /// New facts the judge's vector screen found no close hint for: compatible without a call.
    pub judge_screened: u64,
    /// New facts judged before extraction, left from an earlier run.
    pub judge_backlog: u64,
    /// USD the extraction moved to the judge's budget, a reserve per accepted fact.
    pub judge_reserved: f64,
    /// Entries the stock of the whole archive took (stage c over the whole archive).
    pub stock_entries: u64,
    /// Groups of the stock.
    pub stock_groups: u64,
    /// Groups the model labelled.
    pub labelled_groups: u64,
    /// Seedbed records left unprocessed for the next night.
    pub left: u64,
    /// Seedbed batches split in two after their answer hit `max_tokens`.
    pub split: u64,
    /// Forget queue rows taken.
    pub forget_rows: u64,
    /// Facts the forget queue closed.
    pub cleared: u64,
    /// Sessions or parts sent.
    pub sessions: u64,
    /// Sessions or parts given up.
    pub given_up: u64,
    /// Sessions or parts of the history that failed and wait for a later run, as the run ends.
    pub waiting: u64,
    /// History messages sent.
    pub messages: u64,
    /// Model calls.
    pub calls: u64,
    /// Input tokens, cached ones included.
    pub tokens_in: u64,
    /// Output tokens.
    pub tokens_out: u64,
    /// USD spent.
    pub usd: f64,
    /// New facts the judge's verdicts were applied to.
    pub judged: u64,
    /// Of them, merged into an earlier fact.
    pub merged: u64,
    /// Earlier facts a new one superseded.
    pub superseded: u64,
    /// Contradictions recorded for the digest.
    pub contradictions: u64,
    /// Verdicts on facts no longer current.
    pub stale: u64,
    /// Judge calls whose answer was malformed twice, refused or too long; their facts wait.
    pub judge_failures: u64,
    /// New facts a judge answer otherwise read left undecided (not named, or named by a
    /// malformed item); they wait, none of their verdicts applied.
    pub judge_dropped: u64,
    /// Judge calls that timed out.
    pub judge_timeouts: u64,
    /// Of `usd`, what the judge spent.
    pub judge_usd: f64,
    /// Pairs of entities the merge judge decided and handed to `merge_done`.
    pub merge_judged: u64,
    /// Of them, pairs the garden merged into one entity.
    pub merged_entities: u64,
    /// Of them, pairs judged `same` the garden still refused to merge.
    pub merge_refused: u64,
    /// Merge judge calls whose answer was malformed twice or too long; their pairs wait.
    pub merge_failures: u64,
    /// Pairs a merge judge answer otherwise read left undecided; they wait.
    pub merge_dropped: u64,
    /// Of `usd`, what the merge judge spent.
    pub merge_usd: f64,
    /// Merge judge calls that timed out.
    pub merge_timeouts: u64,
    /// Calls to the garden, the archive or the gateway sent again after a `busy` answer or a
    /// lost connection.
    pub repeated: u64,
    /// Dialogue items the archive's pull before stage c put.
    pub pulled: u64,
    /// Why that pull failed, with the archive's `sync_error`; stage c then read the archive as it
    /// was.
    pub pull_error: Option<String>,
    /// Stage c's counts of every configured source, in configuration order; empty when stage c
    /// is not selected.
    pub sources: Vec<SourceCounts>,
    /// Seconds stage d waited for the hints of the facts this run proposed.
    pub hint_wait: f64,
    /// The facts still waiting for hints when that wait ran out; `None` when it ended in time
    /// or did not run.
    pub hint_timeout: Option<u64>,
    /// Units of a document another source holds under the same path, never sent (stage c over
    /// the whole archive).
    pub copies: u64,
    /// Their estimated tokens.
    pub copy_tokens: u64,
    /// Groups of the circle of the breadth-first walk (stage c over the whole archive).
    pub ring_groups: u64,
    /// Units of the curated retellings sent within their own share of the budget (stage c
    /// over the whole archive).
    pub curated_units: u64,
    /// USD the merge judge left unspent, given back to the extraction's tail.
    pub tail_usd: f64,
    /// Units sent in that tail.
    pub tail_units: u64,
    /// Facts of a state the night put in one of the slots of a person or the owner (where they
    /// live, study, work, whom they are with), so that a newer one closes it.
    pub slotted: u64,
    /// Facts about a person with a card that the card's live facts already state in nearly the
    /// same words, dropped at propose.
    pub people_repeated: u64,
    /// Facts of a slot a person's card already had one of, proposed without the slot so the
    /// judge compares them with the card's facts.
    pub people_unslotted: u64,
}

impl Totals {
    fn count(&mut self, outcome: &ProposeResponse) {
        match outcome.status {
            ProposalStatus::Accepted => self.accepted += 1,
            ProposalStatus::Queued => self.digest += 1,
            ProposalStatus::Rejected => self.refused += 1,
            ProposalStatus::Duplicate => self.duplicate += 1,
            ProposalStatus::Seeded => {}
        }
    }

    /// The request of `proposal`, or `None` with the reason counted when the screen dropped it.
    fn screen(&mut self, proposal: Result<ProposeRequest, Screened>) -> Option<ProposeRequest> {
        match proposal {
            Ok(request) => Some(request),
            Err(Screened::Assistant) => {
                self.screened_assistant += 1;
                None
            }
            Err(Screened::Outsider) => {
                self.screened_outsider += 1;
                None
            }
            Err(Screened::Moment) => {
                self.screened_moment += 1;
                None
            }
            Err(Screened::Code) => {
                self.screened_code += 1;
                None
            }
            Err(Screened::Foreign) => {
                self.screened_foreign += 1;
                None
            }
            Err(Screened::Minor) => {
                self.screened_minor += 1;
                None
            }
        }
    }

    /// The one-line summary on stderr.
    #[must_use]
    pub fn line(&self, stop: &Stop, seconds: f64) -> String {
        let repeated = if self.repeated > 0 {
            format!(" repeated {}", self.repeated)
        } else {
            String::new()
        };
        let mut line = format!(
            "paseka-engine night: {} taken {} proposed {} accepted {} digest {} refused {} malformed {} dropped {} cleared {} sessions {} waiting {} judged {} tokens {}/{} usd {:.4}{repeated} in {seconds:.0} s",
            stop.word(),
            self.taken,
            self.proposed,
            self.accepted,
            self.digest,
            self.refused,
            self.malformed,
            self.dropped,
            self.cleared,
            self.sessions,
            self.waiting,
            self.judged,
            self.tokens_in,
            self.tokens_out,
            self.usd,
        );
        if let Stop::Failed(why) = stop {
            line.push_str(": ");
            line.push_str(why);
        }
        if let Some(why) = &self.pull_error {
            line.push_str("; archive pull failed: ");
            line.push_str(why);
        }
        if let Some(waiting) = self.hint_timeout {
            let _ = write!(
                line,
                "; hint wait timed out after {:.0} s with {waiting} waiting",
                self.hint_wait
            );
        }
        for source in &self.sources {
            line.push_str(&source.segment());
        }
        line
    }

    fn json(&self, stop: &Stop, seconds: f64) -> Value {
        let mut total = json!({
            "type": "total",
            "stop": stop.word(),
            "error": match stop { Stop::Failed(why) => Some(why.as_str()), _ => None },
            "taken": self.taken,
            "proposed": self.proposed,
            "accepted": self.accepted,
            "digest": self.digest,
            "refused": self.refused,
            "duplicate": self.duplicate,
            "malformed": self.malformed,
            "screened_assistant": self.screened_assistant,
            "screened_outsider": self.screened_outsider,
            "left": self.left,
            "split": self.split,
            "forget_rows": self.forget_rows,
            "cleared": self.cleared,
            "sessions": self.sessions,
            "given_up": self.given_up,
            "waiting": self.waiting,
            "messages": self.messages,
            "calls": self.calls,
            "tokens_in": self.tokens_in,
            "tokens_out": self.tokens_out,
            "usd": self.usd,
            "judged": self.judged,
            "merged": self.merged,
            "superseded": self.superseded,
            "contradictions": self.contradictions,
            "stale": self.stale,
            "judge_failures": self.judge_failures,
            "judge_dropped": self.judge_dropped,
            "judge_timeouts": self.judge_timeouts,
            "judge_usd": self.judge_usd,
            "merge_judged": self.merge_judged,
            "merged_entities": self.merged_entities,
            "merge_refused": self.merge_refused,
            "merge_failures": self.merge_failures,
            "merge_dropped": self.merge_dropped,
            "merge_usd": self.merge_usd,
            "seconds": seconds,
            "merge_timeouts": self.merge_timeouts,
        });
        // One more key in the macro passes its default recursion limit.
        total["dropped"] = self.dropped.into();
        total["repeated"] = self.repeated.into();
        total["pulled"] = self.pulled.into();
        total["pull_error"] = self.pull_error.clone().into();
        total["sources"] = Value::Array(self.sources.iter().map(SourceCounts::json).collect());
        total["hint_wait"] = self.hint_wait.into();
        total["hint_wait_timed_out"] = self.hint_timeout.is_some().into();
        total["hint_waiting"] = self.hint_timeout.unwrap_or(0).into();
        total["screened_moment"] = self.screened_moment.into();
        total["retold"] = self.retold.into();
        total["stock_entries"] = self.stock_entries.into();
        total["stock_groups"] = self.stock_groups.into();
        total["labelled_groups"] = self.labelled_groups.into();
        total["labelled_short"] = self.labelled_short.into();
        total["labelled_kin"] = self.labelled_kin.into();
        total["screened_code"] = self.screened_code.into();
        total["screened_foreign"] = self.screened_foreign.into();
        total["screened_minor"] = self.screened_minor.into();
        total["people_held"] = self.people_held.into();
        total["people_cards"] = self.people_cards.into();
        total["people_released"] = self.people_released.into();
        total["people_aged"] = self.people_aged.into();
        total["judge_screened"] = self.judge_screened.into();
        total["judge_backlog"] = self.judge_backlog.into();
        total["judge_reserved"] = self.judge_reserved.into();
        total["copies"] = self.copies.into();
        total["copy_tokens"] = self.copy_tokens.into();
        total["ring_groups"] = self.ring_groups.into();
        total["curated_units"] = self.curated_units.into();
        total["tail_usd"] = self.tail_usd.into();
        total["tail_units"] = self.tail_units.into();
        total["slotted"] = self.slotted.into();
        total["people_repeated"] = self.people_repeated.into();
        total["people_unslotted"] = self.people_unslotted.into();
        total
    }
}

/// The estimates of one stage of a dry run.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Estimate {
    /// Seedbed records, forget rows or history entries walked.
    pub items: u64,
    /// Sessions or parts.
    pub sessions: u64,
    /// Of `sessions`, those that failed in an earlier run and are tried again (stage c).
    pub waiting: u64,
    /// History messages.
    pub messages: u64,
    /// Model calls.
    pub calls: u64,
    /// Estimated input tokens.
    pub tokens_in: u64,
    /// Estimated output tokens.
    pub tokens_out: u64,
    /// Estimated USD.
    pub usd: f64,
}

/// A failure that ends the run.
type Fail = String;

/// Appends `value` to `report` when there is one.
fn append(report: Option<&mut Report>, value: &Value) -> Result<(), Fail> {
    match report {
        Some(report) => report
            .line(value)
            .map_err(|e| format!("{}: {e}", report.path().display())),
        None => Ok(()),
    }
}

/// The judge's own counts since the last `reconcile_done`, for the garden's local counters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct JudgeCounts {
    calls: u64,
    failures: u64,
    timeouts: u64,
    tokens_in: u64,
    tokens_out: u64,
}

impl JudgeCounts {
    /// The counts as C7 sends them; `None` when there is nothing to send.
    fn wire(self) -> Option<JudgeStats> {
        let some = |n: u64| (n > 0).then_some(n);
        (self != Self::default()).then(|| JudgeStats {
            calls: some(self.calls),
            failures: some(self.failures),
            timeouts: some(self.timeouts),
            tokens_in: some(self.tokens_in),
            tokens_out: some(self.tokens_out),
        })
    }
}

/// Tokens in, tokens out and USD of the attempts of one extraction.
type Usage = (u64, u64, f64);

/// The outcome of one extraction with its retry.
enum Extracted<T> {
    Answer(T),
    /// Malformed twice, or too long for the model.
    Failed(&'static str),
    /// The budget does not allow the call.
    OverBudget,
}

/// Which failures a call to the garden or the archive is sent again after.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Repeat {
    /// The call reads, or a unit of work it already applied answers as before: sent again after
    /// `busy` and after a lost connection.
    Always,
    /// One unit of work that `busy` rolled back but a lost answer may have applied: sent again
    /// after `busy` only.
    Busy,
}

/// `why` with the number of tries when there was more than one.
fn tried(why: String, tries: u32) -> Fail {
    if tries > 1 {
        format!("{why} after {tries} tries")
    } else {
        why
    }
}

/// The budget a model call spends from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spender {
    /// Stages a and c: `budget`.
    Extraction,
    /// Stage d: `judge_budget`, counted into `judge_stats`.
    Judge,
    /// Stage e: `merge_budget`.
    Merge,
}

/// One run's state.
struct Night<'a> {
    settings: &'a Settings,
    options: &'a Options,
    model: Option<&'a mut dyn Model>,
    budget: Budget,
    /// The judge's own spend limit (ADR-0096 section 3).
    judge_budget: Budget,
    /// The merge judge's own spend limit (ADR-0178 section 6).
    merge_budget: Budget,
    /// The budget the running stage's calls spend from.
    spender: Spender,
    /// The judge's counts not yet handed to the garden.
    judge_stats: JudgeCounts,
    /// The vendor model that last answered a judge, from the gateway's route event.
    judge_model: Option<String>,
    totals: Totals,
    report: Option<Report>,
    state: Option<PathBuf>,
    started: i64,
    /// Sessions and parts stage c has tried in this run, for `--limit-sessions`.
    tried: u64,
    out: &'a mut dyn Write,
    /// The report of a merge pass, with a line per pair; `None` in a night.
    pass: Option<Report>,
    /// Whether stage e hands its verdicts to `merge_done`; `false` only in a merge pass's dry run.
    apply: bool,
    /// The counts of a merge pass.
    pass_totals: PassTotals,
    /// The garden's facts waiting for hints before this run proposed any; `None` when stage d
    /// does not wait for hints.
    hint_baseline: Option<u64>,
    /// The ledger of people of stage c over the whole archive (ADR-0186 section 8).
    people: crate::night::people::Ledger,
    /// The facts this run accepted, counted against the judge's reserve.
    reserved_facts: u64,
    /// The stock of stage c over the whole archive when its walk stopped at the budget, for the
    /// tail the merge judge's unspent share pays for.
    queue_kept: Option<Box<queue::Kept>>,
}

fn need(path: Option<&PathBuf>, setting: Setting) -> Result<PathBuf, Fail> {
    path.cloned()
        .ok_or_else(|| config::Error::Missing(setting).to_string())
}

fn daemon(e: &client::Error) -> Fail {
    e.to_string()
}

/// Runs the night under `settings`: `model` answers the extraction calls (unused and may be
/// `None` in a dry run); a dry run prints its estimates to `out`. Returns why it stopped, the
/// counts and the report's file.
pub fn run<'a>(
    settings: &'a Settings,
    options: &'a Options,
    model: Option<&'a mut dyn Model>,
    out: &'a mut dyn Write,
) -> (Stop, Totals, Option<PathBuf>) {
    let clock = Instant::now();
    let mut night = Night::new(settings, options, model, out);
    let stop = night.stages();
    let seconds = clock.elapsed().as_secs_f64();
    if let Some(report) = night.report.as_mut() {
        let _ = report.line(&night.totals.json(&stop, seconds));
    }
    let path = night.report.as_ref().map(|r| r.path().to_owned());
    (stop, night.totals, path)
}

impl<'a> Night<'a> {
    fn new(
        settings: &'a Settings,
        options: &'a Options,
        model: Option<&'a mut dyn Model>,
        out: &'a mut dyn Write,
    ) -> Self {
        Self {
            settings,
            options,
            model,
            budget: Budget::new(settings.max_usd),
            judge_budget: Budget::new(settings.judge_max_usd),
            merge_budget: Budget::new(settings.judge_max_usd),
            spender: Spender::Extraction,
            judge_stats: JudgeCounts::default(),
            judge_model: None,
            totals: Totals {
                sources: if options.stages.contains(&Stage::History) {
                    settings
                        .sources
                        .iter()
                        .map(String::as_str)
                        .map(SourceCounts::new)
                        .collect()
                } else {
                    Vec::new()
                },
                ..Totals::default()
            },
            report: None,
            state: settings.state.clone(),
            started: crate::journal::unix_now(),
            tried: 0,
            out,
            pass: None,
            apply: true,
            pass_totals: PassTotals::default(),
            hint_baseline: None,
            people: crate::night::people::Ledger::default(),
            reserved_facts: 0,
            queue_kept: None,
        }
    }
}

impl Night<'_> {
    fn stages(&mut self) -> Stop {
        if !self.options.dry_run {
            let dir = match need(self.state.as_ref(), STATE) {
                Ok(dir) => dir,
                Err(e) => return Stop::Failed(e),
            };
            let report = state::prepare(&dir)
                .and_then(|()| Report::create(&dir, self.started, std::process::id()));
            match report {
                Ok(report) => self.report = Some(report),
                Err(e) => return Stop::Failed(format!("{}: {e}", dir.display())),
            }
        }
        if self.proposes_before_judge()
            && let Err(e) = self.read_hint_baseline()
        {
            return Stop::Failed(e);
        }
        if self.settings.judge_backlog_first
            && self.proposes_before_judge()
            && let Err(e) = self.judge_backlog()
        {
            return Stop::Failed(e);
        }
        let mut failures = false;
        // A limit of stage a or c ends the extraction, not the judges, which spend from budgets
        // of their own: a history import cannot starve them (ADR-0096 section 3). So does a
        // failure of stage a or c (a gateway out of quota, say): the facts it proposed before
        // still get judged, and the run then reports the failure.
        let mut limited = None;
        let mut failed = None;
        for stage in [
            Stage::Forget,
            Stage::Seedbed,
            Stage::History,
            Stage::Judge,
            Stage::Merge,
        ] {
            let judge = matches!(stage, Stage::Judge | Stage::Merge);
            if !self.options.stages.contains(&stage) || (limited.is_some() && !judge) {
                continue;
            }
            let result = match (stage, self.options.dry_run) {
                (Stage::Forget, false) => self.forget(),
                (Stage::Forget, true) => self.dry_forget(),
                (Stage::Seedbed, false) => self.seedbed(),
                (Stage::Seedbed, true) => self.dry_seedbed(),
                (Stage::History, false) => self.history(),
                (Stage::History, true) => self.dry_history(),
                (Stage::Judge, false) => self.judge(),
                (Stage::Judge, true) => self.dry_judge(),
                (Stage::Merge, false) => self.merge(),
                (Stage::Merge, true) => self.dry_merge(),
            };
            match result {
                Ok(Stop::Done) => {}
                Ok(Stop::DoneWithFailures) => failures = true,
                Ok(stop) => {
                    if limited.is_none() {
                        limited = Some(stop);
                    }
                }
                Err(e) if !judge && failed.is_none() => {
                    limited.get_or_insert(Stop::Failed(e.clone()));
                    failed = Some(e);
                }
                Err(e) => return Stop::Failed(failed.unwrap_or(e)),
            }
        }
        // The merge judge's unspent share goes back to the extraction (ADR-0186 section 8): stage
        // c walks on over its stock, and stage d judges what that tail accepted.
        if failed.is_none()
            && self.options.stages.contains(&Stage::Merge)
            && let Some(tail) = self.queue_tail()
        {
            match tail {
                Ok(stop) => {
                    if !matches!(stop, Stop::Done | Stop::DoneWithFailures) {
                        limited = Some(stop);
                    }
                    if self.options.stages.contains(&Stage::Judge) {
                        match self.judge() {
                            Ok(Stop::DoneWithFailures) => failures = true,
                            Ok(_) => {}
                            Err(e) => return Stop::Failed(e),
                        }
                    }
                }
                Err(e) => failed = Some(e),
            }
        }
        if let Some(e) = failed {
            Stop::Failed(e)
        } else if let Some(stop) = limited {
            stop
        } else if failures {
            Stop::DoneWithFailures
        } else {
            Stop::Done
        }
    }

    fn line(&mut self, value: &Value) -> Result<(), Fail> {
        append(self.report.as_mut(), value)
    }

    /// Whether this run may propose facts that stage d judges later in it.
    fn proposes_before_judge(&self) -> bool {
        let stages = &self.options.stages;
        !self.options.dry_run
            && stages.contains(&Stage::Judge)
            && (stages.contains(&Stage::Seedbed) || stages.contains(&Stage::History))
    }

    /// Reads the garden's count of facts waiting for hints before this run proposes any.
    fn read_hint_baseline(&mut self) -> Result<(), Fail> {
        let garden = self.garden()?;
        let health = self.send(Repeat::Always, || garden.health())?;
        self.hint_baseline = hint_waiting(&health)?;
        Ok(())
    }

    /// The answer of `call` to the garden or the archive, sent again after a failure `repeat`
    /// covers until [`TRIES`] tries; the last failure ends the run.
    fn send<T>(
        &mut self,
        repeat: Repeat,
        mut call: impl FnMut() -> Result<T, client::Error>,
    ) -> Result<T, Fail> {
        let mut tries = 1;
        loop {
            match call() {
                Ok(answer) => return Ok(answer),
                Err(e) if tries < TRIES && (e.busy() || (repeat == Repeat::Always && e.lost())) => {
                    self.back_off(tries);
                    tries += 1;
                }
                Err(e) => return Err(tried(daemon(&e), tries)),
            }
        }
    }

    /// Counts a repeat and waits before the try after `tries`: [`Settings::retry_base`],
    /// doubled for each try after the first.
    fn back_off(&mut self, tries: u32) {
        self.totals.repeated += 1;
        std::thread::sleep(self.settings.retry_base * 2_u32.pow(tries - 1));
    }

    fn garden(&self) -> Result<Garden, Fail> {
        need(self.settings.garden.as_ref(), config::GARDEN_SOCKET).map(Garden::new)
    }

    fn archive(&self) -> Result<Archive, Fail> {
        need(self.settings.archive.as_ref(), config::MEMORY_SOCKET).map(Archive::new)
    }

    fn print(&mut self, stage: Stage, estimate: &Estimate) -> Result<(), Fail> {
        let mut line = json!({
            "stage": stage.letter(),
            "items": estimate.items,
            "sessions": estimate.sessions,
            "messages": estimate.messages,
            "calls": estimate.calls,
            "tokens_in": estimate.tokens_in,
            "tokens_out": estimate.tokens_out,
            "usd": estimate.usd,
        });
        if stage == Stage::History {
            line["waiting"] = estimate.waiting.into();
        }
        writeln!(self.out, "{line}").map_err(|e| format!("stdout: {e}"))
    }

    /// Adds one call of `prompt` under `system` to `estimate`.
    fn estimate_call(&self, estimate: &mut Estimate, system: &str, prompt: &str) {
        let input = estimate_tokens(system) + estimate_tokens(prompt);
        let output = estimate_output(input, self.settings.max_tokens);
        estimate.calls += 1;
        estimate.tokens_in += input;
        estimate.tokens_out += output;
        let prices = self.settings.prices;
        estimate.usd += prices.input_cost(input)
            + prices.cost(&crate::wire::c4g::Usage {
                input: 0,
                output,
                cache_read: 0,
                cache_write: 0,
            });
    }

    // Stage b.

    fn forget(&mut self) -> Result<Stop, Fail> {
        let garden = self.garden()?;
        let mut after = None;
        loop {
            let rows = self
                .send(Repeat::Always, || {
                    garden.forget_take(&ForgetTakeRequest {
                        limit: Some(FORGET_PAGE),
                        after,
                    })
                })?
                .rows;
            let Some(last) = rows.last() else {
                return Ok(Stop::Done);
            };
            after = Some(last.id);
            let ids: Vec<u64> = rows.iter().map(|r| r.id).collect();
            let done = self.send(Repeat::Always, || {
                garden.forget_done(&ForgetDoneRequest { ids: ids.clone() })
            })?;
            let closed = done.items.iter().filter(|i| i.closed).count() as u64;
            self.totals.forget_rows += rows.len() as u64;
            self.totals.cleared += closed;
            self.line(&json!({"type": "forget", "rows": rows.len(), "closed": closed}))?;
        }
    }

    fn dry_forget(&mut self) -> Result<Stop, Fail> {
        let garden = self.garden()?;
        let mut estimate = Estimate::default();
        let mut after = None;
        loop {
            let rows = self
                .send(Repeat::Always, || {
                    garden.forget_take(&ForgetTakeRequest {
                        limit: Some(FORGET_PAGE),
                        after,
                    })
                })?
                .rows;
            let Some(last) = rows.last() else { break };
            after = Some(last.id);
            estimate.items += rows.len() as u64;
        }
        self.print(Stage::Forget, &estimate)?;
        Ok(Stop::Done)
    }

    // Stage a.

    /// The batches of the records of `page` that go to the model, by `seed_batch` and the prompt
    /// budget, and the records that go to the edge as they are: a secret pointer or a pin.
    fn batches(&self, page: Vec<SeedRecord>) -> (Vec<Vec<SeedRecord>>, Vec<SeedRecord>) {
        let budget = self
            .settings
            .max_prompt_tokens
            .saturating_sub(estimate_tokens(SEED_SYSTEM));
        let (mut batches, mut straight) = (vec![Vec::new()], Vec::new());
        let mut used = 0;
        for record in page {
            if record.candidate.secret_ref.is_some() || record.candidate.pin.is_some() {
                straight.push(record);
                continue;
            }
            let cost = estimate_tokens(&extract::seed_line(&record));
            let current = batches.last().map_or(0, Vec::len);
            if current > 0 && (current >= self.settings.seed_batch || used + cost > budget) {
                batches.push(Vec::new());
                used = 0;
            }
            used += cost;
            if let Some(batch) = batches.last_mut() {
                batch.push(record);
            }
        }
        batches.retain(|b| !b.is_empty());
        (batches, straight)
    }

    fn take(&mut self, garden: &Garden, after: Option<&str>) -> Result<Vec<SeedRecord>, Fail> {
        #[allow(clippy::cast_precision_loss)]
        let until = Some(self.started as f64);
        self.send(Repeat::Always, || {
            garden.seedbed_take(&SeedbedTakeRequest {
                limit: Some(MAX_SEED_BATCH as u64),
                until,
                after: after.map(str::to_owned),
            })
        })
        .map(|r| r.records)
    }

    fn seedbed(&mut self) -> Result<Stop, Fail> {
        let garden = self.garden()?;
        let mut after = None;
        loop {
            if self.budget.exhausted() {
                return Ok(Stop::SpendLimit);
            }
            let page = self.take(&garden, after.as_deref())?;
            let Some(last) = page.last() else {
                return Ok(Stop::Done);
            };
            after = Some(last.r#ref.clone());
            let (batches, straight) = self.batches(page);
            if !straight.is_empty() {
                self.totals.taken += straight.len() as u64;
                let items: Vec<SeedbedDoneItem> = straight
                    .iter()
                    .map(|r| SeedbedDoneItem {
                        r#ref: r.r#ref.clone(),
                        candidates: None,
                    })
                    .collect();
                let stats = self.done(&garden, &items)?;
                self.line(&json!({"type": "seedbed", "records": straight.len(),
                    "outcome": "as_written", "outcomes": stats}))?;
            }
            for batch in batches {
                if let Some(stop) = self.seed_batch(&garden, &batch)? {
                    return Ok(stop);
                }
            }
        }
    }

    /// Sends one batch; `Some` stops the run. An answer that hits `max_tokens` is not asked
    /// again: the batch is split in two halves sent in turn, down to one record, which is left.
    fn seed_batch(&mut self, garden: &Garden, batch: &[SeedRecord]) -> Result<Option<Stop>, Fail> {
        let prompt: String = batch.iter().map(extract::seed_line).collect();
        let refs: Vec<String> = batch.iter().map(|r| r.r#ref.clone()).collect();
        let (answer, attempts, usage) = self.extract(SEED_SYSTEM, &prompt, true, |text| {
            extract::parse_seed(text, &refs)
        })?;
        let first = refs.first().cloned().unwrap_or_default();
        let last = refs.last().cloned().unwrap_or_default();
        let Seed { records, dropped } = match answer {
            Extracted::Failed(MAX_TOKENS) if batch.len() > 1 => {
                self.totals.split += 1;
                self.line(
                    &json!({"type": "seedbed", "records": batch.len(), "first": first,
                    "last": last, "outcome": "split", "why": MAX_TOKENS, "attempts": attempts,
                    "tokens_in": usage.0, "tokens_out": usage.1, "usd": usage.2}),
                )?;
                let (head, tail) = batch.split_at(batch.len() / 2);
                for half in [head, tail] {
                    if let Some(stop) = self.seed_batch(garden, half)? {
                        return Ok(Some(stop));
                    }
                }
                return Ok(None);
            }
            Extracted::OverBudget => return Ok(Some(Stop::SpendLimit)),
            Extracted::Failed(why) => {
                self.totals.malformed += 1;
                self.totals.left += batch.len() as u64;
                self.line(
                    &json!({"type": "seedbed", "records": batch.len(), "first": first,
                    "last": last, "outcome": "left", "why": why, "attempts": attempts,
                    "tokens_in": usage.0, "tokens_out": usage.1, "usd": usage.2}),
                )?;
                return Ok(None);
            }
            Extracted::Answer(seed) => seed,
        };
        self.totals.taken += batch.len() as u64;
        let items: Vec<SeedbedDoneItem> = batch
            .iter()
            .zip(records)
            .map(|(record, candidates)| SeedbedDoneItem {
                r#ref: record.r#ref.clone(),
                candidates: Some(
                    candidates
                        .iter()
                        .filter_map(|c| self.totals.screen(seed_proposal(record, c)))
                        .collect(),
                ),
            })
            .collect();
        let count: usize = items
            .iter()
            .map(|i| i.candidates.as_ref().map_or(0, Vec::len))
            .sum();
        let stats = self.done(garden, &items)?;
        let mut line = json!({"type": "seedbed", "records": batch.len(), "first": first,
            "last": last, "outcome": "done", "candidates": count, "outcomes": stats,
            "attempts": attempts, "tokens_in": usage.0, "tokens_out": usage.1,
            "usd": usage.2});
        self.drops(&mut line, &dropped);
        self.line(&line)?;
        Ok(None)
    }

    /// `seedbed_done` of `items`, counted; the counts of their outcomes.
    fn done(&mut self, garden: &Garden, items: &[SeedbedDoneItem]) -> Result<Value, Fail> {
        let mut stats = Totals::default();
        for chunk in items.chunks(MAX_SEED_BATCH) {
            let answer = self.send(Repeat::Always, || {
                garden.seedbed_done(&SeedbedDoneRequest {
                    items: chunk.to_vec(),
                })
            })?;
            for outcome in answer.items.iter().flat_map(|i| &i.outcomes) {
                stats.proposed += 1;
                stats.count(outcome);
            }
        }
        self.totals.proposed += stats.proposed;
        self.totals.accepted += stats.accepted;
        self.reserve_judge(stats.accepted);
        self.totals.digest += stats.digest;
        self.totals.refused += stats.refused;
        self.totals.duplicate += stats.duplicate;
        Ok(
            json!({"proposed": stats.proposed, "accepted": stats.accepted,
            "digest": stats.digest, "refused": stats.refused, "duplicate": stats.duplicate}),
        )
    }

    /// Counts `dropped` and lists it on the report `line` when there is any.
    fn drops(&mut self, line: &mut Value, dropped: &[Dropped]) {
        if !dropped.is_empty() {
            self.totals.dropped += dropped.len() as u64;
            line["dropped"] = dropped.iter().map(Dropped::json).collect();
        }
    }

    fn dry_seedbed(&mut self) -> Result<Stop, Fail> {
        let garden = self.garden()?;
        let mut estimate = Estimate::default();
        let mut after = None;
        loop {
            let page = self.take(&garden, after.as_deref())?;
            let Some(last) = page.last() else { break };
            after = Some(last.r#ref.clone());
            estimate.items += page.len() as u64;
            let (batches, _) = self.batches(page);
            for batch in batches {
                let prompt: String = batch.iter().map(extract::seed_line).collect();
                self.estimate_call(&mut estimate, SEED_SYSTEM, &prompt);
            }
        }
        self.print(Stage::Seedbed, &estimate)?;
        Ok(Stop::Done)
    }

    /// One extraction of `prompt` under `system`, asked once more when the answer is malformed;
    /// with the attempts and the tokens in, out and USD of all of them. With `split`, an answer
    /// that hits `max_tokens` fails at once instead of being asked again. In stages a and c, an
    /// answer that breaks the schema is asked again with a line naming the parse error.
    fn extract<T>(
        &mut self,
        system: &str,
        prompt: &str,
        split: bool,
        parse: impl Fn(&str) -> Result<T, extract::Malformed>,
    ) -> Result<(Extracted<T>, u32, Usage), Fail> {
        let mut prompt = Cow::Borrowed(prompt);
        let mut usage = (0, 0, 0.0);
        let mut why = "";
        for attempt in 1..=2 {
            let estimate = estimate_tokens(system) + estimate_tokens(&prompt);
            let cost = self.settings.prices.input_cost(estimate);
            if !self.spending().allows(cost) {
                if attempt == 1 {
                    return Ok((Extracted::OverBudget, 0, usage));
                }
                return Ok((Extracted::Failed(why), 1, usage));
            }
            let (reply, tries) = self.call_model(system, &prompt)?;
            let reply = match reply {
                Ok(reply) => reply,
                Err(CallError::TooLong(_)) => {
                    return Ok((Extracted::Failed("too long for the model"), attempt, usage));
                }
                Err(CallError::Timeout(e)) => {
                    match self.spender {
                        Spender::Extraction => {}
                        Spender::Judge => {
                            self.totals.judge_timeouts += 1;
                            self.judge_stats.timeouts += 1;
                        }
                        Spender::Merge => self.totals.merge_timeouts += 1,
                    }
                    return Err(e);
                }
                Err(CallError::Gateway(e)) => return Err(e),
                Err(CallError::Lost(e)) => return Err(tried(e, tries)),
            };
            let (tokens_in, tokens_out, usd) = self.charge(&reply, estimate);
            if self.spender != Spender::Extraction && reply.model.is_some() {
                self.judge_model.clone_from(&reply.model);
            }
            usage = (usage.0 + tokens_in, usage.1 + tokens_out, usage.2 + usd);
            if reply.stop == StopReason::MaxTokens {
                why = MAX_TOKENS;
                if split {
                    return Ok((Extracted::Failed(why), attempt, usage));
                }
                continue;
            }
            if reply.stop == StopReason::Refusal {
                why = "the model refused";
                continue;
            }
            match parse(&reply.text) {
                Ok(answer) => return Ok((Extracted::Answer(answer), attempt, usage)),
                Err(e) => why = e,
            }
            if attempt == 1 && self.spender == Spender::Extraction {
                prompt = Cow::Owned(extract::retry_prompt(&prompt, why));
            }
        }
        Ok((Extracted::Failed(why), 2, usage))
    }

    /// One call of `system` and `prompt` on the night's model, sent again after a lost
    /// connection until [`TRIES`] tries; the reply and the tries it took.
    fn call_model(
        &mut self,
        system: &str,
        prompt: &str,
    ) -> Result<(Result<Reply, CallError>, u32), Fail> {
        let mut tries = 1;
        loop {
            let Some(model) = self.model.as_deref_mut() else {
                return Err("no model".to_owned());
            };
            match model.call(system, prompt) {
                Err(CallError::Lost(_)) if tries < TRIES => {
                    self.back_off(tries);
                    tries += 1;
                }
                reply => return Ok((reply, tries)),
            }
        }
    }

    /// The budget of the running stage.
    fn spending(&mut self) -> &mut Budget {
        match self.spender {
            Spender::Extraction => &mut self.budget,
            Spender::Judge => &mut self.judge_budget,
            Spender::Merge => &mut self.merge_budget,
        }
    }

    /// The label a judge's verdicts carry: the model that answered it, else the route, and the
    /// prompt's `version`.
    fn judge_label(&self, version: &str) -> String {
        format!(
            "{} {version}",
            self.judge_model.as_deref().unwrap_or(&self.settings.route)
        )
    }

    /// Counts the tokens and cost of `reply`, priced from its usage, else from the estimates.
    fn charge(&mut self, reply: &Reply, estimate: u64) -> (u64, u64, f64) {
        let prices = self.settings.prices;
        let (tokens_in, tokens_out, usd) = if let Some(u) = &reply.usage {
            (
                u.input + u.cache_read + u.cache_write,
                u.output,
                prices.cost(u),
            )
        } else {
            let output = estimate_tokens(&reply.text);
            let usage = crate::wire::c4g::Usage {
                input: estimate,
                output,
                cache_read: 0,
                cache_write: 0,
            };
            (estimate, output, prices.cost(&usage))
        };
        self.spending().charge(usd);
        match self.spender {
            Spender::Extraction => {}
            Spender::Judge => {
                self.totals.judge_usd += usd;
                let s = &mut self.judge_stats;
                s.calls += 1;
                s.tokens_in += tokens_in;
                s.tokens_out += tokens_out;
            }
            Spender::Merge => self.totals.merge_usd += usd,
        }
        self.totals.calls += 1;
        self.totals.tokens_in += tokens_in;
        self.totals.tokens_out += tokens_out;
        self.totals.usd += usd;
        (tokens_in, tokens_out, usd)
    }

    /// Counts `accepted` new facts against the judge's reserve, [`Settings::judge_reserve_tokens`]
    /// each: once the reserve of every fact this run accepted passes the judge's budget, the
    /// excess moves from the extraction's budget to the judge's, as far as the extraction has
    /// budget left, so the extraction stops sooner rather than leave its facts unjudged and a
    /// light night keeps its whole budget (ADR-0186 section 8). Nothing when stage d does not
    /// run.
    fn reserve_judge(&mut self, accepted: u64) {
        let tokens = self.settings.judge_reserve_tokens;
        if accepted == 0 || tokens == 0 || !self.options.stages.contains(&Stage::Judge) {
            return;
        }
        self.reserved_facts += accepted;
        let each = self.settings.prices.cost(&crate::wire::c4g::Usage {
            input: tokens,
            output: tokens / 8,
            cache_read: 0,
            cache_write: 0,
        });
        #[allow(clippy::cast_precision_loss, reason = "a count of facts")]
        let want = (each * self.reserved_facts as f64 - self.judge_budget.limit).max(0.0);
        let moved = want.min((self.budget.limit - self.budget.spent).max(0.0));
        self.budget.limit -= moved;
        self.judge_budget.limit += moved;
        self.totals.judge_reserved += moved;
    }

    // Stage d.

    /// Stage d over the facts an earlier run left hinted, before any extraction of this run:
    /// the tail the judge's budget did not reach is judged first (ADR-0186 section 8).
    fn judge_backlog(&mut self) -> Result<(), Fail> {
        let garden = self.garden()?;
        let before = self.totals.judged + self.totals.judge_screened;
        self.spender = Spender::Judge;
        self.judge_model = None;
        let stop = self.judge_walk(&garden);
        self.spender = Spender::Extraction;
        let flushed = self.judge_done(&garden, &[]).map(drop);
        stop?;
        flushed?;
        self.totals.judge_backlog = self.totals.judged + self.totals.judge_screened - before;
        if self.totals.judge_backlog > 0 {
            let line = json!({"type": "judge_backlog", "facts": self.totals.judge_backlog,
                "usd": self.judge_budget.spent});
            self.line(&line)?;
        }
        Ok(())
    }

    /// The judge: takes the facts the garden hinted page by page, sends them in calls of whole
    /// entities, and hands the verdicts to `reconcile_done`, from a budget of its own. A batch
    /// whose answer is malformed twice is left for the next night, and so is a fact an answer
    /// leaves undecided while it decides the others; facts left when the budget
    /// is spent wait too. The judge's counts reach the garden with each `reconcile_done`, and a
    /// last one carries what is left when the stage ends.
    fn judge(&mut self) -> Result<Stop, Fail> {
        let garden = self.garden()?;
        self.await_hints(&garden)?;
        self.spender = Spender::Judge;
        self.judge_model = None;
        let stop = self.judge_walk(&garden);
        self.spender = Spender::Extraction;
        let flushed = self.judge_done(&garden, &[]).map(drop);
        let stop = stop?;
        flushed?;
        Ok(stop)
    }

    /// Polls `health` every [`HINT_POLL`] until the garden has no more facts waiting for hints
    /// than before this run proposed any, or [`Settings::hint_wait`] runs out; the facts still
    /// waiting then are counted. No wait when this run accepted no fact.
    fn await_hints(&mut self, garden: &Garden) -> Result<(), Fail> {
        let Some(baseline) = self.hint_baseline else {
            return Ok(());
        };
        if self.totals.accepted == 0 {
            return Ok(());
        }
        let clock = Instant::now();
        loop {
            let health = self.send(Repeat::Always, || garden.health())?;
            let left = hint_waiting(&health)?.map_or(0, |w| w.saturating_sub(baseline));
            let spent = clock.elapsed();
            let rest = self.settings.hint_wait.saturating_sub(spent);
            if left == 0 || rest.is_zero() {
                self.totals.hint_wait = spent.as_secs_f64();
                self.totals.hint_timeout = (left > 0).then_some(left);
                return Ok(());
            }
            std::thread::sleep(HINT_POLL.min(rest));
        }
    }

    /// Walks the hinted facts page by page: a fact whose dense hints are all farther than
    /// [`Settings::judge_min_cosine`] is compatible with them without a call, the rest go to the
    /// model in calls of whole entities with their close hints only. Once the budget is spent
    /// the walk goes on screening, without calls.
    fn judge_walk(&mut self, garden: &Garden) -> Result<Stop, Fail> {
        let mut after = None;
        let mut spent = false;
        loop {
            spent |= self.judge_budget.exhausted();
            if spent && self.settings.judge_min_cosine <= 0.0 {
                return Ok(Stop::SpendLimit);
            }
            let page = self
                .send(Repeat::Always, || {
                    garden.reconcile_take(&ReconcileTakeRequest {
                        limit: Some(MAX_JUDGE_BATCH as u64),
                        after,
                        hint: None,
                    })
                })?
                .items;
            let Some(last) = page.last() else {
                return Ok(if spent { Stop::SpendLimit } else { Stop::Done });
            };
            after = Some(last.seq);
            let (asked, compatible) = judge::screen(
                &page,
                self.settings.judge_min_cosine,
                self.settings.judge_min_cosine_person,
            );
            if !compatible.is_empty() {
                let label = format!(
                    "cosine<{:.2} {}",
                    self.settings.judge_min_cosine,
                    last.embedder.as_deref().unwrap_or("dense")
                );
                self.judge_done_as(garden, &compatible, &label)?;
                self.totals.judge_screened += compatible.len() as u64;
                self.line(&json!({"type": "judge_screen", "facts": compatible.len(),
                    "asked": asked.len()}))?;
            }
            if spent {
                continue;
            }
            let budget = self
                .settings
                .max_prompt_tokens
                .saturating_sub(estimate_tokens(JUDGE_SYSTEM));
            for batch in judge::batches(&asked, self.settings.judge_batch, budget) {
                if let Some(limit) = self.judge_batch(garden, &batch)? {
                    if self.settings.judge_min_cosine <= 0.0 {
                        return Ok(limit);
                    }
                    spent = true;
                    break;
                }
            }
        }
    }

    /// Sends one judge call; `Some` stops the stage. An answer that hits `max_tokens` is split
    /// in halves down to one fact, as in stage a.
    fn judge_batch(
        &mut self,
        garden: &Garden,
        batch: &[&ReconcileItem],
    ) -> Result<Option<Stop>, Fail> {
        let prompt = judge::render(batch);
        let (answer, attempts, usage) = self.extract(JUDGE_SYSTEM, &prompt, true, |text| {
            judge::parse(text, batch)
        })?;
        let first = batch.first().map_or(0, |i| i.seq);
        let last = batch.last().map_or(0, |i| i.seq);
        let mut line = json!({"type": "judge", "facts": batch.len(), "first": first, "last": last,
            "attempts": attempts, "tokens_in": usage.0, "tokens_out": usage.1, "usd": usage.2});
        let answer = match answer {
            Extracted::Failed(MAX_TOKENS) if batch.len() > 1 => {
                line["outcome"] = "split".into();
                self.line(&line)?;
                let (head, tail) = batch.split_at(batch.len() / 2);
                for half in [head, tail] {
                    if let Some(stop) = self.judge_batch(garden, half)? {
                        return Ok(Some(stop));
                    }
                }
                return Ok(None);
            }
            Extracted::OverBudget => return Ok(Some(Stop::SpendLimit)),
            Extracted::Failed(why) => {
                self.totals.judge_failures += 1;
                self.judge_stats.failures += 1;
                line["outcome"] = "left".into();
                line["why"] = why.into();
                self.line(&line)?;
                return Ok(None);
            }
            Extracted::Answer(answer) => answer,
        };
        self.totals.judge_dropped += answer.dropped;
        line["dropped"] = answer.dropped.into();
        let done = self.judge_done(garden, &answer.judged)?;
        let count = |what: ReconcileApplied| {
            done.iter()
                .flat_map(|i| &i.outcomes)
                .filter(|o| o.applied == what)
                .count() as u64
        };
        let (merged, superseded, contradictions, stale) = (
            count(ReconcileApplied::Merged),
            count(ReconcileApplied::Superseded),
            count(ReconcileApplied::Contradiction),
            count(ReconcileApplied::Stale),
        );
        self.totals.judged += done.len() as u64;
        self.totals.merged += merged;
        self.totals.superseded += superseded;
        self.totals.contradictions += contradictions;
        self.totals.stale += stale;
        line["outcome"] = "done".into();
        line["merged"] = merged.into();
        line["superseded"] = superseded.into();
        line["contradictions"] = contradictions.into();
        line["stale"] = stale.into();
        self.line(&line)?;
        Ok(None)
    }

    /// `reconcile_done` of `items` with the judge's counts not yet sent; nothing when both are
    /// empty. The outcomes.
    fn judge_done(
        &mut self,
        garden: &Garden,
        items: &[ReconcileJudged],
    ) -> Result<Vec<crate::wire::c7::ReconcileDoneItem>, Fail> {
        let label = self.judge_label(PROMPT_VERSION);
        self.judge_done_as(garden, items, &label)
    }

    /// [`Night::judge_done`] under the judge's label `label`.
    fn judge_done_as(
        &mut self,
        garden: &Garden,
        items: &[ReconcileJudged],
        label: &str,
    ) -> Result<Vec<crate::wire::c7::ReconcileDoneItem>, Fail> {
        let mut stats = self.judge_stats.wire();
        if items.is_empty() && stats.is_none() {
            return Ok(Vec::new());
        }
        let label = label.to_owned();
        // The garden adds the counts in a unit of work before the items, so a repeat leaves them
        // out: it may lose them, never count them twice.
        let answer = self.send(Repeat::Always, || {
            garden.reconcile_done(&ReconcileDoneRequest {
                judge: label.clone(),
                items: items.to_vec(),
                stats: stats.take(),
            })
        })?;
        self.judge_stats = JudgeCounts::default();
        Ok(answer.items)
    }

    fn dry_judge(&mut self) -> Result<Stop, Fail> {
        let garden = self.garden()?;
        let mut estimate = Estimate::default();
        let mut after = None;
        let budget = self
            .settings
            .max_prompt_tokens
            .saturating_sub(estimate_tokens(JUDGE_SYSTEM));
        loop {
            let page = self
                .send(Repeat::Always, || {
                    garden.reconcile_take(&ReconcileTakeRequest {
                        limit: Some(MAX_JUDGE_BATCH as u64),
                        after,
                        hint: Some(false),
                    })
                })?
                .items;
            let Some(last) = page.last() else { break };
            after = Some(last.seq);
            estimate.items += page.len() as u64;
            for batch in judge::batches(&page, self.settings.judge_batch, budget) {
                self.estimate_call(&mut estimate, JUDGE_SYSTEM, &judge::render(&batch));
            }
        }
        self.print(Stage::Judge, &estimate)?;
        Ok(Stop::Done)
    }

    // Stage c.

    fn transcript_budget(&self) -> u64 {
        self.settings
            .max_prompt_tokens
            .saturating_sub(estimate_tokens(HISTORY_SYSTEM))
    }

    /// The entries of `source` after `after`: up to `end` when given, else a new window of at
    /// most [`WINDOW`] entries.
    fn window(
        &mut self,
        archive: &Archive,
        source: &str,
        after: u64,
        end: Option<u64>,
    ) -> Result<Vec<Listed>, Fail> {
        let mut entries: Vec<Listed> = Vec::new();
        let mut cursor = after;
        loop {
            let text_chars = Some(self.settings.message_chars as u64);
            let page = self.send(Repeat::Always, || {
                archive.list(&ListRequest {
                    source: source.to_owned(),
                    after: Some(cursor),
                    limit: Some(LIST_PAGE),
                    text_chars,
                    lengths: None,
                })
            })?;
            let more = page.more;
            for entry in page.entries {
                if end.is_some_and(|end| entry.seq > end) {
                    return Ok(entries);
                }
                cursor = entry.seq;
                entries.push(entry);
                if end.is_none() && entries.len() >= WINDOW {
                    return Ok(entries);
                }
            }
            if !more || end.is_some_and(|end| cursor >= end) {
                return Ok(entries);
            }
        }
    }

    fn sessions(&self, entries: &[Listed]) -> Vec<Session> {
        let s = self.settings;
        render::group(entries, &s.separator, &s.roles, s.message_chars)
    }

    fn parts(&self, source: &str, sessions: &[Session]) -> Vec<Part> {
        sessions
            .iter()
            .flat_map(|session| render::parts(source, session, self.transcript_budget()))
            .collect()
    }

    fn history(&mut self) -> Result<Stop, Fail> {
        if self.settings.sources.is_empty() {
            return Ok(Stop::Done);
        }
        if self.settings.every_source() {
            return self.queue();
        }
        let garden = self.garden()?;
        let archive = self.archive()?;
        let dir = need(self.state.as_ref(), STATE)?;
        let mut cursor = Cursor::load(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let save = |cursor: &Cursor| {
            cursor
                .save(&dir)
                .map_err(|e| format!("{}: {e}", dir.join(state::CURSOR).display()))
        };
        self.pull(&archive);
        let stop = self.walk(&garden, &archive, &mut cursor, &save);
        let sources = &self.settings.sources;
        self.totals.waiting = sources
            .iter()
            .filter_map(|s| cursor.get(s))
            .map(Source::waiting)
            .sum();
        match stop? {
            Stop::Done if self.totals.waiting > 0 => Ok(Stop::DoneWithFailures),
            stop => Ok(stop),
        }
    }

    /// Has the archive pull the engine's dialogue, so the walk reads it up to the run's start. A
    /// pull is idempotent, so it is sent again after either failure. A failed pull is kept with
    /// the archive's `sync_error` in `pull_error`, and the walk reads the archive as it is.
    fn pull(&mut self, archive: &Archive) {
        let mut errors = Vec::new();
        match self.send(Repeat::Always, || archive.sync()) {
            Ok(pulled) => {
                self.totals.pulled = pulled.put;
                if pulled.synced {
                    return;
                }
            }
            Err(e) => errors.push(e),
        }
        match self.send(Repeat::Always, || archive.health()) {
            Ok(health) => errors.extend(health.sync_error.map(|e| format!("sync_error: {e}"))),
            Err(e) => errors.push(format!("health: {e}")),
        }
        if errors.is_empty() {
            errors.push("not synced, and health names no sync_error".to_owned());
        }
        self.totals.pull_error = Some(errors.join("; "));
    }

    /// Walks every source: first the failed sessions and parts of closed windows, then the
    /// windows after the cursor. A failed one does not stop the walk; its window closes with
    /// it kept for the next run.
    fn walk(
        &mut self,
        garden: &Garden,
        archive: &Archive,
        cursor: &mut Cursor,
        save: &dyn Fn(&Cursor) -> Result<(), Fail>,
    ) -> Result<Stop, Fail> {
        for at in 0..self.settings.sources.len() {
            // Stopped until the walk reads the source to its end.
            self.totals.sources[at].reach = Reach::Stopped;
            if let Some(stop) = self.retries(garden, archive, cursor, save, at)? {
                return Ok(stop);
            }
            if let Some(stop) = self.windows(garden, archive, cursor, save, at)? {
                return Ok(stop);
            }
            self.totals.sources[at].reach = Reach::Walked;
        }
        Ok(Stop::Done)
    }

    /// Tries again the failed sessions and parts of the closed windows of source `at`; the stop
    /// when the session limit or the budget ends the run first.
    fn retries(
        &mut self,
        garden: &Garden,
        archive: &Archive,
        cursor: &mut Cursor,
        save: &dyn Fn(&Cursor) -> Result<(), Fail>,
        at: usize,
    ) -> Result<Option<Stop>, Fail> {
        let settings = self.settings;
        let source = &settings.sources[at];
        // A snapshot: the cursor drops each key once it is done or given up.
        for retry in cursor.source(source).retry.clone() {
            let entries = self.window(archive, source, retry.after, Some(retry.end))?;
            let parts = self.parts(source, &self.sessions(&entries));
            // A key no longer in its window (its entries were deleted) has no part and is dropped.
            let tried: Vec<_> = retry
                .failed
                .iter()
                .map(|(key, failures)| (key, *failures, parts.iter().find(|p| &p.key == key)))
                .collect();
            for part in tried.iter().filter_map(|t| t.2) {
                self.totals.sources[at].pending(part);
            }
            for (key, failures, part) in tried {
                let done = match part {
                    Some(part) => match self.attempt(garden, archive, source, part, failures)? {
                        Ok(done) => done,
                        Err(stop) => return Ok(Some(stop)),
                    },
                    None => true,
                };
                let given_up = !done && failures + 1 >= GIVE_UP_AFTER;
                self.totals.given_up += u64::from(given_up);
                if let Some(part) = part {
                    self.totals.sources[at].settle(part, outcome(done, given_up));
                }
                cursor
                    .source(source)
                    .retried(retry.end, key, done || given_up);
                save(cursor)?;
            }
        }
        Ok(None)
    }

    /// Walks the windows of source `at` after its cursor; the stop when the session limit or the
    /// budget ends the run first.
    fn windows(
        &mut self,
        garden: &Garden,
        archive: &Archive,
        cursor: &mut Cursor,
        save: &dyn Fn(&Cursor) -> Result<(), Fail>,
        at: usize,
    ) -> Result<Option<Stop>, Fail> {
        let settings = self.settings;
        let source = &settings.sources[at];
        loop {
            let st = cursor.source(source).clone();
            let entries = self.window(archive, source, st.after, st.window_end)?;
            let Some(last) = entries.last().map(|e| e.seq) else {
                if st.window_end.is_some() {
                    cursor.source(source).close();
                    save(cursor)?;
                }
                return Ok(None);
            };
            if st.window_end.is_none() {
                cursor.source(source).open(last);
                save(cursor)?;
            }
            let sessions = self.sessions(&entries);
            let parts = self.parts(source, &sessions);
            self.totals.sources[at].window(entries.len(), &sessions, &parts, &st.done);
            for part in &parts {
                if cursor.source(source).is_done(&part.key) {
                    continue;
                }
                let failures = cursor.source(source).failures(&part.key);
                let done = match self.attempt(garden, archive, source, part, failures)? {
                    Ok(done) => done,
                    Err(stop) => return Ok(Some(stop)),
                };
                let st = cursor.source(source);
                let given_up = !done && st.fail(&part.key) >= GIVE_UP_AFTER;
                if done || given_up {
                    st.done.push(part.key.clone());
                }
                self.totals.given_up += u64::from(given_up);
                self.totals.sources[at].settle(part, outcome(done, given_up));
                save(cursor)?;
            }
            // Every part of the window was tried in this run: the failed ones move to the
            // retries of the next run.
            cursor.source(source).close();
            save(cursor)?;
        }
    }

    /// Sends `part`: whether it is done, or the stop when the session limit or the budget ends
    /// the run first.
    fn attempt(
        &mut self,
        garden: &Garden,
        archive: &Archive,
        source: &str,
        part: &Part,
        failures: u32,
    ) -> Result<Result<bool, Stop>, Fail> {
        if self.options.limit_sessions.is_some_and(|n| self.tried >= n) {
            return Ok(Err(Stop::SessionLimit));
        }
        if self.budget.exhausted() {
            return Ok(Err(Stop::SpendLimit));
        }
        self.tried += 1;
        Ok(
            match self.session(garden, archive, source, part, failures)? {
                Sent::Done => Ok(true),
                Sent::Failed => Ok(false),
                Sent::OverBudget => Err(Stop::SpendLimit),
            },
        )
    }

    /// Sends one session or part, hands its candidates to the garden and stores its summary in
    /// the forest.
    fn session(
        &mut self,
        garden: &Garden,
        archive: &Archive,
        source: &str,
        part: &Part,
        failures: u32,
    ) -> Result<Sent, Fail> {
        let count = part.messages.len();
        let (answer, attempts, usage) =
            self.extract(HISTORY_SYSTEM, &part.transcript, false, |text| {
                extract::parse_history(text, count)
            })?;
        let span = part.span();
        let time = zone::rfc3339_f64;
        let mut line = json!({
            "type": "session",
            "source": source,
            "session": part.session,
            "part": part.index,
            "parts": part.count,
            "messages": count,
            "from": span.map(|(from, _)| time(from)),
            "to": span.map(|(_, to)| time(to)),
            "attempts": attempts,
            "tokens_in": usage.0,
            "tokens_out": usage.1,
            "usd": usage.2,
        });
        let History {
            summary,
            candidates,
            dropped,
        } = match answer {
            Extracted::OverBudget => return Ok(Sent::OverBudget),
            Extracted::Failed(why) => {
                self.totals.malformed += 1;
                let given_up = failures + 1 >= GIVE_UP_AFTER;
                line["outcome"] = if given_up { "given_up" } else { "left" }.into();
                line["why"] = why.into();
                self.line(&line)?;
                return Ok(Sent::Failed);
            }
            Extracted::Answer(history) => history,
        };
        self.totals.sessions += 1;
        self.totals.messages += count as u64;
        let mut seeded: Vec<String> = Vec::new();
        let mut refused = 0u64; // answered `rejected` by `propose`
        for candidate in &candidates {
            let Some(message) = candidate.message.and_then(|n| part.messages.get(n - 1)) else {
                continue;
            };
            let proposal = history_proposal(candidate, &message.id, message.at);
            let Some(request) = self.totals.screen(proposal) else {
                continue;
            };
            let answer = self.send(Repeat::Busy, || garden.propose(&request))?;
            if answer.status == ProposalStatus::Seeded {
                if !seeded.contains(&answer.proposal_id) {
                    seeded.push(answer.proposal_id);
                }
            } else {
                self.totals.proposed += 1;
                self.totals.count(&answer);
                refused += 1;
            }
        }
        let items: Vec<SeedbedDoneItem> = seeded
            .iter()
            .map(|r| SeedbedDoneItem {
                r#ref: r.clone(),
                candidates: None,
            })
            .collect();
        let stats = if items.is_empty() {
            json!({})
        } else {
            self.done(garden, &items)?
        };
        let record = self.forest_record(source, part, summary, span);
        let forest = self.send(Repeat::Always, || archive.forest_put(&record))?;
        line["outcome"] = "done".into();
        line["forest"] = forest.id.into();
        line["forest_status"] = forest.status.as_str().into();
        if let Some(replaced) = forest.replaced {
            line["forest_replaced"] = replaced.into();
        }
        line["candidates"] = candidates.len().into();
        line["refused_at_propose"] = refused.into();
        line["outcomes"] = stats;
        self.drops(&mut line, &dropped);
        self.line(&line)?;
        Ok(Sent::Done)
    }

    /// The forest record of `part` of `source`: its summary, span and messages, made by this run
    /// on the night's route.
    fn forest_record(
        &self,
        source: &str,
        part: &Part,
        summary: String,
        span: Option<(f64, f64)>,
    ) -> ForestPutRequest {
        let run = self
            .report
            .as_ref()
            .and_then(|r| r.path().file_stem())
            .and_then(|stem| stem.to_str())
            .map_or_else(
                || format!("{}-{}", self.started, std::process::id()),
                str::to_owned,
            );
        ForestPutRequest {
            source: source.to_owned(),
            session: part.session.clone(),
            text: summary,
            from: span.map(|(from, _)| from),
            to: span.map(|(_, to)| to),
            links: part
                .messages
                .iter()
                .map(|m| ForestLink {
                    seq: m.seq,
                    id: m.id.clone(),
                })
                .collect(),
            producer: Producer {
                run,
                route: self.settings.route.clone(),
            },
        }
    }

    fn dry_history(&mut self) -> Result<Stop, Fail> {
        let mut estimate = Estimate::default();
        if self.settings.sources.is_empty() || self.settings.every_source() {
            self.print(Stage::History, &estimate)?;
            return Ok(Stop::Done);
        }
        let archive = self.archive()?;
        let cursor = match self.state.as_ref() {
            Some(dir) => Cursor::load(dir).map_err(|e| format!("{}: {e}", dir.display()))?,
            None => Cursor::default(),
        };
        let limit = self.options.limit_sessions.unwrap_or(u64::MAX);
        let settings = self.settings;
        'sources: for (at, source) in settings.sources.iter().enumerate() {
            // Stopped until the walk reads the source to its end.
            self.totals.sources[at].reach = Reach::Stopped;
            let mut st = cursor.get(source).cloned().unwrap_or_default();
            for retry in &st.retry {
                let entries = self.window(&archive, source, retry.after, Some(retry.end))?;
                let parts: Vec<Part> = self
                    .parts(source, &self.sessions(&entries))
                    .into_iter()
                    .filter(|p| retry.failed.iter().any(|(k, _)| *k == p.key))
                    .collect();
                for part in &parts {
                    self.totals.sources[at].pending(part);
                }
                for part in &parts {
                    if estimate.sessions >= limit {
                        break 'sources;
                    }
                    estimate.sessions += 1;
                    estimate.waiting += 1;
                    estimate.messages += part.messages.len() as u64;
                    self.estimate_call(&mut estimate, HISTORY_SYSTEM, &part.transcript);
                    self.totals.sources[at].settle(part, None);
                }
            }
            loop {
                let entries = self.window(&archive, source, st.after, st.window_end)?;
                let Some(last) = entries.last().map(|e| e.seq) else {
                    break;
                };
                estimate.items += entries.len() as u64;
                let sessions = self.sessions(&entries);
                let parts = self.parts(source, &sessions);
                self.totals.sources[at].window(entries.len(), &sessions, &parts, &st.done);
                for part in &parts {
                    if st.is_done(&part.key) {
                        continue;
                    }
                    if estimate.sessions >= limit {
                        break 'sources;
                    }
                    estimate.sessions += 1;
                    estimate.waiting += u64::from(st.failures(&part.key) > 0);
                    estimate.messages += part.messages.len() as u64;
                    self.estimate_call(&mut estimate, HISTORY_SYSTEM, &part.transcript);
                    self.totals.sources[at].settle(part, None);
                }
                st.window_end = Some(last);
                st.close();
            }
            self.totals.sources[at].reach = Reach::Walked;
        }
        self.print(Stage::History, &estimate)?;
        Ok(Stop::Done)
    }
}

/// The garden's facts waiting for hints; `None` while its dense side is `off`, since
/// `reconcile_take` then hints every waiting fact lexically.
fn hint_waiting(health: &Health) -> Result<Option<u64>, Fail> {
    if health.dense == DenseState::Off {
        return Ok(None);
    }
    health
        .reconcile
        .as_ref()
        .map(|r| Some(r.waiting))
        .ok_or_else(|| "garden: health has no reconcile counts".to_owned())
}

/// The skip reason of a tried part's messages: `None` when the part is done.
fn outcome(done: bool, given_up: bool) -> Option<Skip> {
    if done {
        None
    } else if given_up {
        Some(Skip::GivenUp)
    } else {
        Some(Skip::Waiting)
    }
}

/// How sending one session or part ended.
enum Sent {
    Done,
    Failed,
    OverBudget,
}

fn fact_text(fact: &str) -> String {
    match fact.char_indices().nth(MAX_FACT_CHARS) {
        Some((at, _)) => fact[..at].to_owned(),
        None => fact.to_owned(),
    }
}

/// Why the screen drops a candidate before the garden.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screened {
    /// The fact is about the assistant's own operation.
    Assistant,
    /// The fact is about a person outside the owner's life.
    Outsider,
    /// The fact is a passing state, not a lasting fact.
    Moment,
    /// The fact describes code, a script or a config.
    Code,
    /// The fact concerns neither the owner nor a person close to the owner.
    Foreign,
    /// The fact will matter too little in a month.
    Minor,
}

/// The C7 id of the owner's entity.
const OWNER_ENTITY: &str = "owner";

/// The proposal of `candidate` with `source_ref` as its evidence and the model's typing; the
/// screen of both stages: a fact about the assistant or an outsider never reaches the garden.
/// A fact about the owner names the entity [`OWNER_ENTITY`] as a person, whatever name and kind
/// the model gave it.
fn proposal(candidate: &Candidate, source_ref: String) -> Result<ProposeRequest, Screened> {
    let (entity, kind) = match candidate.about {
        About::Assistant => return Err(Screened::Assistant),
        About::Outsider => return Err(Screened::Outsider),
        About::Moment => return Err(Screened::Moment),
        About::Code => return Err(Screened::Code),
        About::Owner => (OWNER_ENTITY.to_owned(), EntityKind::Person),
        About::Person | About::World => (candidate.entity.clone(), candidate.kind),
    };
    Ok(ProposeRequest {
        fact: fact_text(&candidate.fact),
        entity: Some(entity),
        source_ref,
        valid_from: candidate.valid_from,
        kind: Some(kind),
        domain: None,
        attribute: match candidate.about {
            // A state of a slot closes the older state of the same slot (ADR-0186 section 8).
            // A move or another milestone takes no slot.
            About::Owner | About::Person => crate::night::people::attribute(
                candidate.attribute.as_deref(),
                candidate.topic,
                &candidate.fact,
            ),
            _ => candidate.attribute.clone(),
        },
        valid_to: candidate.valid_to,
        source_kind: None,
        observed_at: None,
        confidence: candidate.confidence,
        ttl_kind: candidate.ttl_kind,
        secret_ref: None,
        private: None,
        pin: None,
    })
}

/// The proposal of `candidate` from seedbed record `record`: the record's evidence, source kind,
/// observation time and privacy, the model's typing. A record from a dated section
/// ([`extract::section_date`]) was observed on that date at the latest, and a fact the model
/// gave no start starts on it, not on the date the file was saved.
///
/// # Errors
/// [`Screened`] when the screen drops the candidate.
pub fn seed_proposal(
    record: &SeedRecord,
    candidate: &Candidate,
) -> Result<ProposeRequest, Screened> {
    let own = &record.candidate;
    let section = extract::section_date(&own.source_ref);
    let mut request = proposal(candidate, own.source_ref.clone())?;
    request.valid_from = candidate.valid_from.or(section);
    request.source_kind = own.source_kind;
    request.observed_at = match (own.observed_at, section) {
        (Some(at), Some(section)) => Some(at.min(section)),
        (at, section) => at.or(section),
    };
    request.private = own.private;
    Ok(request)
}

/// The proposal of `candidate` from the archive item `id` written at `at`: raw material with
/// the item as its evidence (ADR-0055 section 6).
///
/// # Errors
/// [`Screened`] when the screen drops the candidate.
pub fn history_proposal(
    candidate: &Candidate,
    id: &str,
    at: Option<f64>,
) -> Result<ProposeRequest, Screened> {
    let mut request = proposal(candidate, format!("archive:{id}"))?;
    request.source_kind = Some(SourceKind::Raw);
    request.observed_at = at;
    Ok(request)
}
