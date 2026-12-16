//! Stage c over the whole archive (ADR-0186): with `night.sources`
//! set to `*` the night takes stock of every source the archive names, screens duplicates and
//! machine output without the model, has the model label samples of each group within a share
//! of the budget, ranks the groups, spends the rest of the budget across them by rank and
//! writes the queue of what is left to the state directory: `queue.json` (the groups by rank),
//! `queue-units.tsv` (the units left, in the order a later night takes them), `entries.tsv`
//! (what became of each entry) and `queue-done.txt` (the units done, read by the next night).

#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "token counts, shares and scores are estimates"
)]

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;
use std::sync::{Mutex, mpsc};
use std::time::Duration;

use serde_json::{Value, json};

use super::{
    Extracted, Fail, MAX_TOKENS, Night, Repeat, STATE, Screened, Stop, TRIES, Usage,
    history_proposal, need, tally, tried,
};
use crate::night::client::{Archive, Garden};
use crate::night::extract::{
    self, About, CallError, Candidate, History, Model, QUEUE_SYSTEM, Reply,
};
use crate::night::inventory::{
    self, DOC_CHARS, Group, Groups, HEAD_CHARS, LABEL_BATCH, LABEL_FULL_SHARE, LABEL_MIN_TOKENS,
    LABEL_SHARE, LABEL_SYSTEM, PART_BYTES, SHORT_BATCH, Seen, Shape, UNIT_TOKENS, Verdict,
};
use crate::night::people;
use crate::night::render::{self, Message};
use crate::night::spend::{Prices, estimate_tokens};
use crate::wire::c4g::StopReason;
use crate::wire::c7::{self, ProposalStatus, ProposeRequest, SeedbedDoneItem, SourceKind};
use crate::wire::c10::{ForestLink, ForestPutRequest, ListRequest, Listed, Producer, ReadRequest};
use crate::zone;

/// Entries per stock page.
const STOCK_PAGE: u64 = 500;
/// The file of the units done, one `source<TAB>unit` per line.
const DONE: &str = "queue-done.txt";
/// Most share of the extraction budget the units that ask to remember take before the rest.
const REMEMBER_SHARE: f64 = 0.15;
/// Share of the extraction budget kept for the curated retellings ([`curated`]) after the units
/// that ask to remember: a breadth-first walk of their own over them, so the circle of the
/// first-hand groups does not crowd them out (v1.3 sent 7 units of them where v1.2 sent 121).
const CURATED_SHARE: f64 = 0.25;
/// Characters of one line of a document's text.
const LINE_CHARS: usize = 600;
/// Estimated tokens under which a unit is sent in a pack with the next small units of its group.
const PACK_SMALL: u64 = 2_500;
/// Most units of one pack.
const PACK_UNITS: usize = 16;

/// Least estimated input tokens the merge judge must leave unspent for the extraction's tail.
const TAIL_LEAST_TOKENS: u64 = 20_000;
/// Units of each group the circle of a breadth-first night is sized for: as many groups by rank
/// join it as the budget reaches with this many units each.
const RING_DEPTH: usize = 6;
/// Least groups of the circle.
const RING_LEAST: usize = 8;
/// The factor of a document part's value for each part before it.
const PART_DECAY: f64 = 0.85;

/// The stock and the order of the first walk of stage c, kept for its tail.
pub(super) struct Kept {
    stock: Stock,
    order: Vec<usize>,
}

/// What became of a unit in this run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Pending,
    /// In a call in flight.
    Taken,
    Done,
    Failed,
    /// The same text as a unit of another source the night keeps (a chat-month both in
    /// `brain` and in `legacy-library`, say): never sent.
    Copy,
}

/// One unit of the queue: a run of a session's or dialogue's messages, a whole document, a
/// part of a longer document, or a run of a file's slices.
#[derive(Debug, Clone)]
struct Unit {
    group: u32,
    source: u16,
    key: String,
    shape: Shape,
    seqs: Vec<u64>,
    /// The item of a document part, read by range.
    id: String,
    /// The part of a document read by range, from 1; 0 for any other unit.
    part: u32,
    tokens: u64,
    at: f64,
    remember: bool,
    state: State,
    /// Estimated tokens of the owner's messages in a unit of messages.
    owner_tokens: u64,
    /// The owner's share of the lines of a chat export's head; negative when unknown.
    owner_share: f64,
    /// Whether a head of its entries names a milestone ([`inventory::milestone`]).
    milestone: bool,
    /// Its value in its group ([`inventory::unit_value`]), set once the stock is whole.
    value: f64,
}

/// One entry of the stock.
#[derive(Debug, Clone, Copy)]
struct Row {
    seq: u64,
    source: u16,
    group: u32,
    /// Its first unit; `u32::MAX` for none.
    unit: u32,
    /// The units of a document read in parts.
    parts: u32,
    verdict: Verdict,
}

/// A kept slice, resolved once every whole file is known.
struct SliceRow {
    row: usize,
    file: String,
    number: u64,
    head: u64,
    tokens: u64,
    at: f64,
}

/// The stock of the archive.
#[derive(Default)]
struct Stock {
    sources: Vec<String>,
    groups: Groups,
    units: Vec<Unit>,
    rows: Vec<Row>,
    /// The open message unit of each session or dialogue.
    open: HashMap<String, u32>,
    /// The head of each kept whole file.
    files: HashMap<String, u64>,
    slices: Vec<SliceRow>,
}

impl Stock {
    fn unit(&mut self, unit: Unit) -> u32 {
        self.units.push(unit);
        (self.units.len() - 1) as u32
    }

    /// Adds `seq` of `tokens` to the open unit of `session`, or to a new one when it would pass
    /// [`UNIT_TOKENS`]; the unit's index.
    fn message(&mut self, open: &str, base: Unit, seq: u64, tokens: u64) -> u32 {
        if let Some(&at) = self.open.get(open) {
            let unit = &mut self.units[at as usize];
            if unit.tokens + tokens <= UNIT_TOKENS || unit.seqs.is_empty() {
                unit.seqs.push(seq);
                unit.tokens += tokens;
                unit.remember |= base.remember;
                unit.owner_tokens += base.owner_tokens;
                unit.milestone |= base.milestone;
                return at;
            }
        }
        let n = self
            .open
            .get(open)
            .map_or(1, |&at| self.units[at as usize].part + 1);
        let key = if n == 1 {
            base.key.clone()
        } else {
            format!("{}#{n}", base.key)
        };
        let at = self.unit(Unit {
            key,
            part: n,
            seqs: vec![seq],
            tokens,
            ..base
        });
        self.open.insert(open.to_owned(), at);
        at
    }
}

impl Night<'_> {
    /// Stage c over the whole archive.
    pub(super) fn queue(&mut self) -> Result<Stop, Fail> {
        let garden = self.garden()?;
        let archive = self.archive()?;
        let dir = need(self.state.as_ref(), STATE)?;
        self.pull(&archive);
        let done = read_done(&dir).map_err(|e| format!("{}: {e}", dir.join(DONE).display()))?;
        self.people = people::Ledger::read(&dir)
            .map_err(|e| format!("{}: {e}", dir.join(people::FILE).display()))?;
        let mut stock = self.stock(&archive, &done)?;
        self.totals.stock_entries = stock.rows.len() as u64;
        self.totals.stock_groups = stock.groups.list.len() as u64;
        self.label(&mut stock)?;
        let order = self.rank(&mut stock);
        let stop = self.queue_walk(&garden, &archive, &mut stock, &order, &dir);
        if matches!(stop, Ok(Stop::SpendLimit)) {
            self.queue_kept = Some(Box::new(Kept { stock, order }));
        }
        stop
    }

    /// The tail of stage c over the whole archive (ADR-0186 section 8): once stage e is through,
    /// the share of the merge judge it left unspent goes back to the extraction, which walks
    /// on over the stock kept from the first walk; `None` when nothing is kept (the first walk
    /// did not stop at its budget) or the share left is too small for a call.
    pub(super) fn queue_tail(&mut self) -> Option<Result<Stop, Fail>> {
        let left = (self.merge_budget.limit - self.merge_budget.spent).max(0.0);
        let least = self.settings.prices.input_cost(TAIL_LEAST_TOKENS);
        if left < least {
            return None;
        }
        let mut kept = self.queue_kept.take()?;
        self.merge_budget.limit -= left;
        self.budget.limit += left;
        self.totals.tail_usd += left;
        Some(self.walk_tail(&mut kept, left))
    }

    fn walk_tail(&mut self, kept: &mut Kept, left: f64) -> Result<Stop, Fail> {
        let garden = self.garden()?;
        let archive = self.archive()?;
        let dir = need(self.state.as_ref(), STATE)?;
        self.line(&json!({"type": "tail", "usd": left}))?;
        let before = self.totals.sessions;
        let stop = self.queue_walk(&garden, &archive, &mut kept.stock, &kept.order, &dir);
        self.totals.tail_units += self.totals.sessions - before;
        stop
    }

    /// One walk of stage c over the stock with what is left of the extraction budget, then the
    /// ledger of people counted again, and the queue and ledger written.
    fn queue_walk(
        &mut self,
        garden: &Garden,
        archive: &Archive,
        stock: &mut Stock,
        order: &[usize],
        dir: &Path,
    ) -> Result<Stop, Fail> {
        let stop = self.spend(garden, archive, stock, order, dir);
        let released = match stop {
            Ok(_) => self.release_people(garden),
            Err(_) => Ok(()),
        };
        write_queue(stock, order, dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        self.people
            .write(dir)
            .map_err(|e| format!("{}: {e}", dir.join(people::FILE).display()))?;
        self.count_sources(stock);
        self.totals.people_unslotted = self.people.unslotted;
        let stop = stop?;
        released?;
        let waiting = stock
            .units
            .iter()
            .filter(|u| u.state == State::Failed)
            .count() as u64;
        self.totals.waiting = waiting;
        match stop {
            Stop::Done if waiting > 0 => Ok(Stop::DoneWithFailures),
            stop => Ok(stop),
        }
    }

    /// Takes stock of every source the archive names, page by page with the head of each text.
    fn stock(&mut self, archive: &Archive, done: &HashSet<String>) -> Result<Stock, Fail> {
        let sources = self.send(Repeat::Always, || archive.sources())?;
        let mut stock = Stock::default();
        let mut seen = Seen::default();
        let message_chars = self.settings.message_chars as u64;
        for (s, source) in sources.sources.iter().enumerate() {
            let s = s as u16;
            stock.sources.push(source.source.clone());
            let mut after = 0;
            loop {
                let page = self.send(Repeat::Always, || {
                    archive.list(&ListRequest {
                        source: source.source.clone(),
                        after: Some(after),
                        limit: Some(STOCK_PAGE),
                        text_chars: Some(HEAD_CHARS),
                        lengths: Some(true),
                    })
                })?;
                for entry in &page.entries {
                    after = entry.seq;
                    take(
                        &mut stock,
                        &mut seen,
                        s,
                        &source.source,
                        entry,
                        message_chars,
                    );
                }
                if !page.more || page.entries.is_empty() {
                    break;
                }
            }
        }
        resolve_slices(&mut stock);
        for unit in &mut stock.units {
            if done.contains(&done_key(&stock.sources[unit.source as usize], &unit.key)) {
                unit.state = State::Done;
            }
        }
        let (copies, copy_tokens) = resolve_copies(&mut stock);
        self.totals.copies += copies;
        self.totals.copy_tokens += copy_tokens;
        value_units(&mut stock, crate::journal::unix_now() as f64);
        let line = json!({
            "type": "stock",
            "sources": stock.sources,
            "entries": stock.rows.len(),
            "groups": stock.groups.list.len(),
            "units": stock.units.len(),
            "done_before": stock.units.iter().filter(|u| u.state == State::Done).count(),
            "copies": copies,
            "copy_tokens": copy_tokens,
        });
        self.line(&line)?;
        Ok(stock)
    }

    /// Labels every group with kept text, the likeliest first (ADR-0186 section 8): full cards
    /// of the groups of [`LABEL_MIN_TOKENS`] or more in calls of [`LABEL_BATCH`] until the label
    /// calls spent [`LABEL_FULL_SHARE`] of the extraction budget, then short cards of one sample
    /// of every group left in calls of [`SHORT_BATCH`] until they spent [`LABEL_SHARE`], then
    /// the label of the labelled group nearest by key for any group still without one. No call
    /// when every unit left fits the budget.
    fn label(&mut self, stock: &mut Stock) -> Result<(), Fail> {
        // Labels only rank the groups: when every unit left fits the budget, none is needed.
        let left: u64 = stock
            .units
            .iter()
            .filter(|u| u.state == State::Pending)
            .map(|u| u.tokens)
            .sum();
        let price = self.settings.prices.input.max(f64::MIN_POSITIVE);
        let budget = ((self.budget.limit - self.budget.spent).max(0.0) / price * 1e6) as u64;
        if left <= budget {
            return Ok(());
        }
        let now = crate::journal::unix_now() as f64;
        let mut todo: Vec<usize> = (0..stock.groups.list.len())
            .filter(|&g| stock.groups.list[g].kept() > 0)
            .collect();
        let prior: Vec<f64> = stock
            .groups
            .list
            .iter()
            .map(|g| inventory::score(g, now) * (g.kept() as f64).ln_1p())
            .collect();
        crate::sort::sort_by(&mut todo, |&a, &b| prior[b].total_cmp(&prior[a]));
        let start = self.budget.spent;
        let full: Vec<usize> = todo
            .iter()
            .copied()
            .filter(|&g| stock.groups.list[g].kept() >= LABEL_MIN_TOKENS)
            .collect();
        let cap = start + self.budget.limit * LABEL_FULL_SHARE;
        self.totals.labelled_groups += self.label_calls(stock, &full, false, cap)?;
        let rest: Vec<usize> = todo
            .iter()
            .copied()
            .filter(|&g| stock.groups.list[g].label.is_none())
            .collect();
        let cap = start + self.budget.limit * LABEL_SHARE;
        self.totals.labelled_short += self.label_calls(stock, &rest, true, cap)?;
        self.totals.labelled_kin += inventory::kin_labels(&mut stock.groups.list, &todo);
        Ok(())
    }

    /// Label calls over `groups` in their order, full or `short` cards, while the extraction
    /// budget's spend is under `cap`; the groups labelled.
    fn label_calls(
        &mut self,
        stock: &mut Stock,
        groups: &[usize],
        short: bool,
        cap: f64,
    ) -> Result<u64, Fail> {
        let size = if short { SHORT_BATCH } else { LABEL_BATCH };
        let mut done = 0u64;
        for batch in groups.chunks(size) {
            if self.budget.spent >= cap {
                break;
            }
            let prompt: String = batch
                .iter()
                .enumerate()
                .map(|(n, &g)| {
                    let group = &stock.groups.list[g];
                    let card = if short {
                        group.short_card(n + 1)
                    } else {
                        group.card(n + 1)
                    };
                    card + "\n"
                })
                .collect();
            let count = batch.len();
            let (answer, attempts, usage) = self.extract(LABEL_SYSTEM, &prompt, false, |t| {
                inventory::parse_labels(t, count)
            })?;
            let cards = if short { "short" } else { "card" };
            let labels = match answer {
                Extracted::Answer(labels) => labels,
                Extracted::OverBudget => break,
                Extracted::Failed(why) => {
                    self.line(&json!({"type": "label", "cards": cards, "groups": count,
                        "outcome": "left", "why": why, "attempts": attempts,
                        "tokens_in": usage.0, "tokens_out": usage.1, "usd": usage.2}))?;
                    continue;
                }
            };
            let labelled = labels.len();
            for (n, mut label) in labels {
                label.from = cards;
                stock.groups.list[batch[n - 1]].label = Some(label);
            }
            done += labelled as u64;
            self.line(
                &json!({"type": "label", "cards": cards, "groups": count, "labelled": labelled,
                "outcome": "done", "attempts": attempts, "tokens_in": usage.0,
                "tokens_out": usage.1, "usd": usage.2}),
            )?;
        }
        Ok(done)
    }

    /// Scores and ranks the groups and gives each its quota of the budget left; the groups by
    /// rank.
    fn rank(&mut self, stock: &mut Stock) -> Vec<usize> {
        let now = crate::journal::unix_now() as f64;
        let groups = &mut stock.groups.list;
        for group in groups.iter_mut() {
            group.score = inventory::score(group, now);
        }
        let mut order: Vec<usize> = (0..groups.len()).collect();
        crate::sort::sort_by(&mut order, |&a, &b| {
            groups[b]
                .score
                .total_cmp(&groups[a].score)
                .then(groups[b].kept().cmp(&groups[a].kept()))
        });
        for (rank, &g) in order.iter().enumerate() {
            groups[g].rank = rank as u32 + 1;
        }
        let mut left = vec![0u64; groups.len()];
        for unit in stock.units.iter().filter(|u| u.state == State::Pending) {
            left[unit.group as usize] += unit.tokens;
        }
        let price = self.settings.prices.input.max(f64::MIN_POSITIVE);
        let budget = ((self.budget.limit - self.budget.spent).max(0.0) / price * 1e6) as u64;
        let scores: Vec<f64> = groups.iter().map(|g| g.score).collect();
        let quotas = inventory::quotas(&scores, &left, budget);
        for (group, quota) in groups.iter_mut().zip(quotas) {
            group.quota = quota;
        }
        order
    }

    /// Sends the units: first those that ask to remember, within [`REMEMBER_SHARE`] of the
    /// budget, by rank; then breadth-first over the circle of the groups that matter most
    /// ([`Ring`]), each visit sending its group's most valuable unit left ([`value_units`]). Up
    /// to `night.concurrency` calls are in flight, each on a group of its own, when the model
    /// can be called from several threads; the callers only call the model.
    fn spend(
        &mut self,
        garden: &Garden,
        archive: &Archive,
        stock: &mut Stock,
        order: &[usize],
        dir: &Path,
    ) -> Result<Stop, Fail> {
        let width = self
            .settings
            .concurrency
            .clamp(1, crate::night::MAX_CONCURRENCY);
        let forks: Vec<Box<dyn Model + Send>> = if width > 1 {
            (1..=width)
                .map_while(|n| self.model.as_deref().and_then(|m| m.fork(n)))
                .collect()
        } else {
            Vec::new()
        };
        if forks.len() < 2 {
            let mut pool = Pool::Inline(VecDeque::new());
            return self.walk_queue(garden, archive, stock, order, dir, &mut pool, 1);
        }
        let width = forks.len();
        let (jobs, taken) = mpsc::channel::<(usize, String)>();
        let (answered, answers) = mpsc::channel::<Answered>();
        let taken = Mutex::new(taken);
        let retry_base = self.settings.retry_base;
        std::thread::scope(|scope| {
            for model in forks {
                let answered = answered.clone();
                let taken = &taken;
                scope.spawn(move || work(model, taken, &answered, retry_base));
            }
            drop(answered);
            let mut pool = Pool::Threads { jobs, answers };
            self.walk_queue(garden, archive, stock, order, dir, &mut pool, width)
        })
    }

    /// The walk of [`Night::spend`] over `pool` with at most `width` calls in flight.
    #[allow(
        clippy::too_many_arguments,
        reason = "the stage's clients, stock and state with the pool"
    )]
    fn walk_queue(
        &mut self,
        garden: &Garden,
        archive: &Archive,
        stock: &mut Stock,
        order: &[usize],
        dir: &Path,
        pool: &mut Pool,
        width: usize,
    ) -> Result<Stop, Fail> {
        let mut walk = self.walk_of(stock, order);
        let mut flight = Flight::default();
        let mut stop: Option<Stop> = None;
        loop {
            while stop.is_none() && flight.count < width {
                let Some(units) = self.next_units(&mut walk, stock, order, &flight) else {
                    break;
                };
                if self.budget.exhausted() {
                    stop = Some(Stop::SpendLimit);
                    break;
                }
                if self.options.limit_sessions.is_some_and(|n| self.tried >= n) {
                    stop = Some(Stop::SessionLimit);
                    break;
                }
                let Some(job) = self.prepare(archive, stock, &units)? else {
                    continue;
                };
                let cost = self.settings.prices.input_cost(job.estimate);
                if !self.budget.allows(flight.reserved + cost) {
                    stop = Some(Stop::SpendLimit);
                    break;
                }
                for &u in &job.units {
                    stock.units[u].state = State::Taken;
                }
                flight.submit(pool, job, cost)?;
            }
            if flight.count == 0 {
                // Nothing in flight and nothing more to send: a limit, or every group is through.
                return Ok(stop.unwrap_or(Stop::Done));
            }
            let (id, reply, tries) = pool.answer(self)?;
            if let Err(e) = self.settle(
                garden,
                archive,
                stock,
                dir,
                pool,
                &mut flight,
                id,
                reply,
                tries,
            ) {
                // The calls still in flight are charged before the run stops.
                while flight.count > 0 {
                    let Ok((id, reply, _)) = pool.answer(self) else {
                        break;
                    };
                    let job = flight.take(id, &self.settings.prices);
                    if let (Some(job), Ok(reply)) = (job, reply) {
                        let _ = self.charge(&reply, job.estimate);
                    }
                }
                return Err(e);
            }
        }
    }

    /// The state of a walk of [`Night::walk_queue`] over `stock` with its groups by rank in
    /// `order`: the units that ask to remember, the circle of the curated retellings and the
    /// circle of every group.
    fn walk_of(&self, stock: &Stock, order: &[usize]) -> Walk {
        let queues = unit_order(stock);
        let mut first: Vec<usize> = queues
            .iter()
            .flatten()
            .copied()
            .filter(|&u| stock.units[u].remember)
            .collect();
        crate::sort::sort_by(&mut first, |&a, &b| {
            let (a, b) = (&stock.units[a], &stock.units[b]);
            stock.groups.list[a.group as usize]
                .rank
                .cmp(&stock.groups.list[b.group as usize].rank)
        });
        let price = self.settings.prices.input.max(f64::MIN_POSITIVE);
        let reach = ((self.budget.limit - self.budget.spent).max(0.0) / price * 1e6) as u64;
        let ring = Ring::new(stock, order, &queues, reach);
        let curated_order: Vec<usize> = order
            .iter()
            .copied()
            .filter(|&g| curated(&stock.groups.list[g]))
            .collect();
        let curated_share = self.budget.limit * CURATED_SHARE;
        let curated_ring = Ring::new(
            stock,
            &curated_order,
            &queues,
            (curated_share / price * 1e6) as u64,
        );
        Walk {
            next: vec![0usize; queues.len()],
            queues,
            first,
            remember_cap: self.budget.spent + self.budget.limit * REMEMBER_SHARE,
            ring,
            curated_ring,
            curated_order,
            curated_share,
            curated_cap: None,
            phase: Phase::Remember,
        }
    }

    /// The units of the next call of `walk`, moving it on through its phases; `None` when the
    /// walk must wait for a call in flight or has nothing more to send.
    fn next_units(
        &mut self,
        walk: &mut Walk,
        stock: &Stock,
        order: &[usize],
        flight: &Flight,
    ) -> Option<Vec<usize>> {
        self.totals.ring_groups = self.totals.ring_groups.max(walk.ring.members.len() as u64);
        loop {
            match walk.phase {
                Phase::Remember => {
                    let open = self.budget.spent + flight.reserved < walk.remember_cap;
                    let pick = walk.first.iter().copied().find(|&u| {
                        stock.units[u].state == State::Pending
                            && !flight.busy.contains(&stock.units[u].group)
                    });
                    match pick {
                        Some(u) if open => return Some(vec![u]),
                        None if open
                            && flight.count > 0
                            && walk
                                .first
                                .iter()
                                .any(|&u| stock.units[u].state == State::Pending) =>
                        {
                            // The rest ask in groups of calls in flight: wait for one.
                            return None;
                        }
                        _ => walk.phase = Phase::Curated,
                    }
                }
                Phase::Curated => {
                    let cap = *walk
                        .curated_cap
                        .get_or_insert(self.budget.spent + walk.curated_share);
                    if self.budget.spent + flight.reserved >= cap {
                        walk.phase = Phase::Ring;
                        continue;
                    }
                    let found = walk.curated_ring.next(
                        stock,
                        &walk.curated_order,
                        &walk.queues,
                        &mut walk.next,
                        &flight.busy,
                    );
                    match found {
                        Some(g) => {
                            let units = self.pack(stock, &walk.queues[g], &mut walk.next[g]);
                            self.totals.curated_units += units.len() as u64;
                            return Some(units);
                        }
                        // The curated groups left are in calls in flight: wait for one.
                        None if !walk.curated_ring.members.is_empty() && flight.count > 0 => {
                            return None;
                        }
                        None => walk.phase = Phase::Ring,
                    }
                }
                Phase::Ring => {
                    let g =
                        walk.ring
                            .next(stock, order, &walk.queues, &mut walk.next, &flight.busy)?;
                    return Some(self.pack(stock, &walk.queues[g], &mut walk.next[g]));
                }
            }
        }
    }

    /// The units of one call from the next unit of a group's `queue`: that unit alone, or with
    /// the next small units of its group and source as a pack within
    /// [`Settings::pack_tokens`].
    fn pack(&self, stock: &Stock, queue: &[usize], next: &mut usize) -> Vec<usize> {
        let u = queue[*next];
        *next += 1;
        let unit = &stock.units[u];
        let limit = self.settings.pack_tokens;
        if limit == 0 || unit.tokens >= PACK_SMALL || unit.remember {
            return vec![u];
        }
        let mut units = vec![u];
        let mut tokens = unit.tokens;
        while *next < queue.len() && units.len() < PACK_UNITS {
            let v = queue[*next];
            let other = &stock.units[v];
            if other.state != State::Pending {
                *next += 1;
                continue;
            }
            if other.tokens >= PACK_SMALL
                || other.remember
                || other.source != unit.source
                || tokens + other.tokens > limit
            {
                break;
            }
            tokens += other.tokens;
            units.push(v);
            *next += 1;
        }
        units
    }

    /// Reads `units` and makes their call; `None` when none holds a message (each is done).
    fn prepare(
        &mut self,
        archive: &Archive,
        stock: &mut Stock,
        units: &[usize],
    ) -> Result<Option<Job>, Fail> {
        let first = &stock.units[units[0]];
        let (group, source) = (first.group, first.source);
        let source = stock.sources[source as usize].clone();
        let mut job = Job {
            units: Vec::new(),
            group,
            source,
            retelling: false,
            messages: Vec::new(),
            ends: Vec::new(),
            prompt: String::new(),
            kept: 0,
            attempt: 1,
            usage: (0, 0, 0.0),
            estimate: 0,
            why: "",
        };
        for &u in units {
            let unit = stock.units[u].clone();
            let messages = self.read_unit(archive, &job.source, &unit)?;
            if messages.is_empty() {
                stock.units[u].state = State::Done;
                continue;
            }
            job.units.push(u);
            job.messages.extend(messages);
            job.ends.push(job.messages.len());
        }
        if job.units.is_empty() {
            return Ok(None);
        }
        let group = &stock.groups.list[group as usize];
        job.retelling = group.label.as_ref().is_some_and(|l| l.primary <= 1);
        let keys: Vec<&str> = job
            .units
            .iter()
            .map(|&u| stock.units[u].key.as_str())
            .collect();
        let header = header(&job.source, group, &keys, job.retelling);
        let budget = self
            .settings
            .max_prompt_tokens
            .saturating_sub(estimate_tokens(QUEUE_SYSTEM));
        let marks: Vec<(usize, &str)> = if keys.len() > 1 {
            std::iter::once(0)
                .chain(job.ends.iter().copied())
                .zip(keys.iter().copied())
                .collect()
        } else {
            Vec::new()
        };
        let (prompt, kept) = transcript_marked(&header, &job.messages, &marks, budget);
        job.prompt = prompt;
        job.kept = kept;
        job.estimate = estimate_tokens(QUEUE_SYSTEM) + estimate_tokens(&job.prompt);
        self.tried += 1;
        Ok(Some(job))
    }

    /// Takes the answer of call `id`: charges it, asks once more after a malformed answer (as
    /// [`Night::extract`] does), and stores the facts and records of an answer that parses.
    #[allow(
        clippy::too_many_arguments,
        reason = "the stage's clients, stock and state with the pool and one answer"
    )]
    fn settle(
        &mut self,
        garden: &Garden,
        archive: &Archive,
        stock: &mut Stock,
        dir: &Path,
        pool: &mut Pool,
        flight: &mut Flight,
        id: usize,
        reply: Result<Reply, CallError>,
        tries: u32,
    ) -> Result<(), Fail> {
        let Some(mut job) = flight.take(id, &self.settings.prices) else {
            return Err(format!("night: an answer to no call ({id})"));
        };
        self.totals.repeated += u64::from(tries - 1);
        let reply = match reply {
            Ok(reply) => reply,
            Err(CallError::TooLong(_)) => {
                return self.leave(stock, &job, "too long for the model");
            }
            Err(CallError::Timeout(e) | CallError::Gateway(e)) => return Err(e),
            Err(CallError::Lost(e)) => return Err(tried(e, tries)),
        };
        let (tokens_in, tokens_out, usd) = self.charge(&reply, job.estimate);
        job.usage = (
            job.usage.0 + tokens_in,
            job.usage.1 + tokens_out,
            job.usage.2 + usd,
        );
        stock.groups.list[job.group as usize].spent += tokens_in;
        let why = if reply.stop == StopReason::MaxTokens {
            MAX_TOKENS
        } else if reply.stop == StopReason::Refusal {
            "the model refused"
        } else {
            match extract::parse_history(&reply.text, job.kept) {
                Ok(history) => return self.store(garden, archive, stock, dir, &job, history),
                Err(e) => {
                    if job.attempt == 1 {
                        job.prompt = extract::retry_prompt(&job.prompt, e);
                    }
                    e
                }
            }
        };
        job.why = why;
        if job.attempt >= 2 {
            return self.leave(stock, &job, why);
        }
        job.attempt += 1;
        job.estimate = estimate_tokens(QUEUE_SYSTEM) + estimate_tokens(&job.prompt);
        let cost = self.settings.prices.input_cost(job.estimate);
        if !self.budget.allows(flight.reserved + cost) {
            return self.leave(stock, &job, why);
        }
        flight.submit(pool, job, cost)
    }

    /// Leaves the units of `job` failed for a later night, with its line.
    fn leave(&mut self, stock: &mut Stock, job: &Job, why: &'static str) -> Result<(), Fail> {
        self.totals.malformed += 1;
        for &u in &job.units {
            stock.units[u].state = State::Failed;
        }
        let mut line = call_line(stock, job);
        line["outcome"] = "left".into();
        line["why"] = why.into();
        self.line(&line)
    }

    /// Proposes the candidates of `job`'s answer, hands the seeded ones to `seedbed_done`, and
    /// writes a forest record of each unit the transcript held whole (the first always), each
    /// unit then done.
    fn store(
        &mut self,
        garden: &Garden,
        archive: &Archive,
        stock: &mut Stock,
        dir: &Path,
        job: &Job,
        history: History,
    ) -> Result<(), Fail> {
        let History {
            summary,
            candidates,
            dropped,
        } = history;
        let mut line = call_line(stock, job);
        let kept = job.kept;
        let messages = &job.messages[..kept];
        let mut seeded: Vec<String> = Vec::new();
        let mut refused = 0u64;
        let now = crate::journal::unix_now() as f64;
        for candidate in &candidates {
            let Some(message) = candidate.message.and_then(|n| messages.get(n - 1)) else {
                continue;
            };
            let retold = candidate.retold || job.retelling;
            let proposal = history_proposal(candidate, &message.id, message.at)
                .and_then(|request| weigh(candidate, retold, self.settings.min_matters, request));
            let Some(mut request) = self.totals.screen(proposal) else {
                continue;
            };
            if retold {
                request.source_kind = Some(SourceKind::Agent);
                self.totals.retold += 1;
            }
            let slotted = request
                .attribute
                .as_deref()
                .is_some_and(|a| people::SLOTS.contains(&a));
            if slotted && retold && candidate.valid_from.is_none() {
                // A retelling dates its states by when it was told, not when they began: such a
                // state would close a later one, so it takes no slot.
                request.attribute = None;
            } else if slotted {
                self.totals.slotted += 1;
            }
            let requests = if candidate.about == About::Person {
                let at = message.at;
                match self.person_requests(garden, candidate, retold, at, now, request) {
                    Some(requests) => requests,
                    None => continue,
                }
            } else {
                vec![request]
            };
            for request in &requests {
                self.propose_one(garden, request, &mut seeded, &mut refused)?;
            }
        }
        let stats = self.seeded_done(garden, &seeded)?;
        let mut forest = None;
        let mut start = 0;
        let mut whole = 0u64;
        for (n, (&u, &end)) in job.units.iter().zip(&job.ends).enumerate() {
            if n > 0 && end > kept {
                stock.units[u].state = State::Pending;
                start = end;
                continue;
            }
            let unit = stock.units[u].clone();
            let record = self.unit_record(
                &job.source,
                &unit,
                &job.messages[start..end.min(kept)],
                summary.clone(),
            );
            let put = self.send(Repeat::Always, || archive.forest_put(&record))?;
            forest.get_or_insert(put.id);
            stock.units[u].state = State::Done;
            whole += 1;
            append_done(dir, &done_key(&job.source, &unit.key))
                .map_err(|e| format!("{}: {e}", dir.join(DONE).display()))?;
            start = end;
        }
        self.totals.sessions += whole;
        self.totals.messages += kept as u64;
        line["outcome"] = "done".into();
        line["forest"] = forest.into();
        line["candidates"] = candidates.len().into();
        line["refused_at_propose"] = refused.into();
        line["outcomes"] = stats;
        self.drops(&mut line, &dropped);
        self.line(&line)
    }
    /// The requests a fact about a person other than the owner becomes: none when the person's
    /// card already states it or when the ledger holds it, else the fact and the ledger's
    /// released ones.
    fn person_requests(
        &mut self,
        garden: &Garden,
        candidate: &Candidate,
        retold: bool,
        at: Option<f64>,
        now: f64,
        mut request: ProposeRequest,
    ) -> Option<Vec<ProposeRequest>> {
        let topic = candidate.topic.unwrap_or("other");
        if matches!(topic, "preference" | "state") && people::age(&mut request, at, now) {
            self.totals.people_aged += 1;
        }
        if self.settings.person_min_facts <= 1 {
            return Some(vec![request]);
        }
        let had_card = self
            .people
            .people
            .get(&people::key(&candidate.entity))
            .is_some_and(|p| p.card);
        // Only a first-hand fact that matters most gives a card at once.
        let close = candidate.close && !retold && candidate.matters.unwrap_or(3) >= 3;
        if had_card && restated_in_garden(garden, &candidate.entity, &request.fact) {
            self.totals.people_repeated += 1;
            return None;
        }
        match self.people.admit(&candidate.entity, topic, close, request) {
            people::Admitted::Propose(requests) => {
                if !had_card {
                    self.totals.people_cards += 1;
                    self.totals.people_released += requests.len() as u64 - 1;
                }
                Some(requests)
            }
            people::Admitted::Restated => {
                self.totals.people_repeated += 1;
                None
            }
            people::Admitted::Held | people::Admitted::Repeated => {
                self.totals.people_held += 1;
                None
            }
        }
    }

    /// Proposes `request`: a seeded record joins `seeded` for `seedbed_done`, any other answer
    /// is counted and joins `refused`.
    fn propose_one(
        &mut self,
        garden: &Garden,
        request: &ProposeRequest,
        seeded: &mut Vec<String>,
        refused: &mut u64,
    ) -> Result<(), Fail> {
        let answer = self.send(Repeat::Busy, || garden.propose(request))?;
        if answer.status == ProposalStatus::Seeded {
            if !seeded.contains(&answer.proposal_id) {
                seeded.push(answer.proposal_id);
            }
        } else {
            self.totals.proposed += 1;
            self.totals.count(&answer);
            *refused += 1;
        }
        Ok(())
    }

    /// `seedbed_done` of the records `seeded`, with their counts; nothing when there are none.
    fn seeded_done(&mut self, garden: &Garden, seeded: &[String]) -> Result<Value, Fail> {
        let items: Vec<SeedbedDoneItem> = seeded
            .iter()
            .map(|r| SeedbedDoneItem {
                r#ref: r.clone(),
                candidates: None,
            })
            .collect();
        if items.is_empty() {
            Ok(json!({}))
        } else {
            self.done(garden, &items)
        }
    }

    /// Counts the ledger of people again at the end of the walk: every person whose held facts
    /// reached `night.person_min_facts` gets a card, and their facts go to the garden.
    fn release_people(&mut self, garden: &Garden) -> Result<(), Fail> {
        let released = self.people.release(self.settings.person_min_facts);
        let mut seeded = Vec::new();
        let mut refused = 0u64;
        let mut facts = 0u64;
        for (_, requests) in &released {
            for request in requests {
                self.propose_one(garden, request, &mut seeded, &mut refused)?;
                facts += 1;
            }
        }
        let stats = self.seeded_done(garden, &seeded)?;
        self.totals.people_cards += released.len() as u64;
        self.totals.people_released += facts;
        let (cards, waiting, held) = self.people.counts();
        self.line(
            &json!({"type": "people", "released": released.len(), "facts": facts,
            "refused_at_propose": refused, "outcomes": stats, "cards": cards,
            "waiting": waiting, "held": held}),
        )
    }

    /// The messages of `unit`: its entries' texts, a document's lines, or a part's lines.
    fn read_unit(
        &mut self,
        archive: &Archive,
        source: &str,
        unit: &Unit,
    ) -> Result<Vec<Message>, Fail> {
        if unit.part > 0 && unit.shape == Shape::Document {
            let offset = u64::from(unit.part - 1) * PART_BYTES;
            let request = ReadRequest {
                id: unit.id.clone(),
                offset: Some(offset),
                length: Some(PART_BYTES),
            };
            let answer = match self.send(Repeat::Always, || archive.read(&request)) {
                Ok(answer) => answer,
                // A part past the end of a text shorter than the stock guessed holds nothing.
                Err(e) if e.contains("invalid") || e.contains("offset") => return Ok(Vec::new()),
                Err(e) => return Err(e),
            };
            let bytes = crate::tools::archive::decode(&answer.bytes_b64)
                .ok_or("archive: bytes_b64 is not base64")?;
            let text = String::from_utf8_lossy(&bytes);
            let seq = unit.seqs.first().copied().unwrap_or_default();
            return Ok(lines_of(&text, seq, &unit.id, Some(unit.at), &unit.key));
        }
        let entries = self.entries(archive, source, &unit.seqs, unit.shape)?;
        let chars = self.settings.message_chars;
        let mut messages = Vec::new();
        for entry in entries {
            match unit.shape {
                Shape::Message => messages.push(Message {
                    seq: entry.seq,
                    id: entry.id.clone(),
                    who: entry.who.clone().unwrap_or_default(),
                    at: entry.at,
                    text: render::cut(&entry.text, chars, entry.text_truncated == Some(true)),
                }),
                Shape::Document | Shape::Slice => messages.extend(lines_of(
                    &entry.text,
                    entry.seq,
                    &entry.id,
                    entry.at,
                    &entry.external_id,
                )),
            }
        }
        Ok(messages)
    }

    /// The entries of `seqs` of `source`, read from the first to the last in pages.
    fn entries(
        &mut self,
        archive: &Archive,
        source: &str,
        seqs: &[u64],
        shape: Shape,
    ) -> Result<Vec<Listed>, Fail> {
        let (Some(&first), Some(&last)) = (seqs.first(), seqs.last()) else {
            return Ok(Vec::new());
        };
        let text_chars = if shape == Shape::Message {
            self.settings.message_chars as u64
        } else {
            DOC_CHARS
        };
        let mut out = Vec::new();
        let mut after = first - 1;
        loop {
            let page = self.send(Repeat::Always, || {
                archive.list(&ListRequest {
                    source: source.to_owned(),
                    after: Some(after),
                    limit: Some(STOCK_PAGE.min(last - after)),
                    text_chars: Some(text_chars),
                    lengths: None,
                })
            })?;
            for entry in page.entries {
                after = entry.seq;
                if entry.seq > last {
                    return Ok(out);
                }
                if seqs.binary_search(&entry.seq).is_ok() {
                    out.push(entry);
                }
            }
            if !page.more || after >= last {
                return Ok(out);
            }
        }
    }

    /// The forest record of `unit`: its summary and each linked entry once.
    fn unit_record(
        &self,
        source: &str,
        unit: &Unit,
        messages: &[Message],
        summary: String,
    ) -> ForestPutRequest {
        let mut links: Vec<ForestLink> = Vec::new();
        for m in messages {
            if !links.iter().any(|l| l.seq == m.seq) {
                links.push(ForestLink {
                    seq: m.seq,
                    id: m.id.clone(),
                });
            }
        }
        let times: Vec<f64> = messages.iter().filter_map(|m| m.at).collect();
        let from = times.iter().copied().reduce(f64::min);
        let to = times.iter().copied().reduce(f64::max);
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
            session: unit.key.clone(),
            text: summary,
            from,
            to: from.and(to),
            links,
            producer: Producer {
                run,
                route: self.settings.route.clone(),
            },
        }
    }
}

/// The screen of stage c over the whole archive on the model's own marks (ADR-0186 section 8):
/// a fact the model says concerns neither the owner nor a close person, or that will matter in a
/// month less than `least` (the second of it for a retold fact), never reaches the garden.
fn weigh(
    candidate: &Candidate,
    retold: bool,
    least: (u8, u8),
    request: ProposeRequest,
) -> Result<ProposeRequest, Screened> {
    if candidate.mine == Some(false) {
        return Err(Screened::Foreign);
    }
    let least = if retold { least.1 } else { least.0 };
    if candidate.matters.is_some_and(|m| m < least) {
        return Err(Screened::Minor);
    }
    Ok(request)
}

/// Facts of the garden a dossier check reads for one new fact.
const DOSSIER_HITS: u64 = 8;

/// Whether a live fact of the garden about the person `name` states `fact` in nearly the same
/// words (ADR-0186 section 8): the garden's search for the fact's words, its hits on that
/// person's entity, and the stem rule of the ledger ([`people::restates`]). A search that fails
/// finds nothing: the check only spares the judge a repeat.
fn restated_in_garden(garden: &Garden, name: &str, fact: &str) -> bool {
    let request = c7::SearchRequest {
        q: fact.to_owned(),
        k: Some(DOSSIER_HITS),
        as_of: None,
        private: Some(true),
        no_miss: Some(true),
        view: None,
    };
    let Ok(found) = garden.search(&request) else {
        return false;
    };
    let said: Vec<String> = found
        .facts
        .into_iter()
        .filter(|f| people::is_entity_of(&f.entity, name))
        .map(|f| f.fact)
        .collect();
    people::restates(&said, fact)
}

/// Writes the queue: the groups by rank, the units left in order, and each entry's fate.
fn write_queue(stock: &Stock, order: &[usize], dir: &Path) -> std::io::Result<()> {
    let queues = unit_order(stock);
    let mut units_of = vec![(0usize, 0usize); stock.groups.list.len()];
    for unit in &stock.units {
        let at = &mut units_of[unit.group as usize];
        at.0 += 1;
        at.1 += usize::from(unit.state == State::Done);
    }
    let groups: Vec<Value> = order
        .iter()
        .map(|&g| stock.groups.list[g].json(units_of[g].0, units_of[g].1))
        .collect();
    let queue = json!({
        "version": 1,
        "sources": stock.sources,
        "entries": stock.rows.len(),
        "units": stock.units.len(),
        "units_done": stock.units.iter().filter(|u| u.state == State::Done).count(),
        "groups": groups,
    });
    write_file(dir, "queue.json", &serde_json::to_vec_pretty(&queue)?)?;
    let mut text = String::from("place\trank\tsource\tunit\ttokens\n");
    let mut place = 0u64;
    for &g in order {
        for &u in &queues[g] {
            let unit = &stock.units[u];
            if unit.state == State::Done {
                continue;
            }
            place += 1;
            let _ = writeln!(
                text,
                "{place}\t{}\t{}\t{}\t{}",
                stock.groups.list[g].rank,
                stock.sources[unit.source as usize],
                unit.key.replace(['\t', '\n'], " "),
                unit.tokens
            );
        }
    }
    write_file(dir, "queue-units.tsv", text.as_bytes())?;
    let mut text = String::from("source\tseq\tstate\trank\n");
    for row in &stock.rows {
        let state = if row.verdict == Verdict::Kept && row.unit < u32::MAX {
            let first = row.unit as usize;
            let parts = &stock.units[first..first + row.parts.max(1) as usize];
            let done = parts.iter().filter(|u| u.state == State::Done).count();
            if done == parts.len() {
                "sent"
            } else if done > 0 {
                "partial"
            } else if parts.iter().any(|u| u.state == State::Failed) {
                "failed"
            } else {
                "pending"
            }
        } else if row.verdict == Verdict::Kept {
            "pending"
        } else {
            row.verdict.word()
        };
        let _ = writeln!(
            text,
            "{}\t{}\t{state}\t{}",
            stock.sources[row.source as usize], row.seq, stock.groups.list[row.group as usize].rank
        );
    }
    write_file(dir, "entries.tsv", text.as_bytes())
}

impl Night<'_> {
    /// The counts of each source for the summary line: entries sent and entries screened.
    fn count_sources(&mut self, stock: &Stock) {
        let mut counts: Vec<tally::SourceCounts> = stock
            .sources
            .iter()
            .map(String::as_str)
            .map(tally::SourceCounts::new)
            .collect();
        for row in &stock.rows {
            let c = &mut counts[row.source as usize];
            let sent = row.unit != u32::MAX
                && stock.units[row.unit as usize].state == State::Done
                && row.verdict == Verdict::Kept;
            if sent {
                c.taken += 1;
            } else if row.verdict == Verdict::Kept {
                c.skip(tally::Skip::NotReached, 1);
            } else {
                c.skip(tally::Skip::Role, 1);
            }
        }
        for c in &mut counts {
            c.reach = if c.count(tally::Skip::NotReached) == 0 {
                tally::Reach::Walked
            } else {
                tally::Reach::Stopped
            };
        }
        self.totals.sources = counts;
    }
}

/// Takes one entry into the stock.
#[allow(
    clippy::too_many_lines,
    reason = "one entry's stock by its shape, in order"
)]
fn take(
    stock: &mut Stock,
    seen: &mut Seen,
    s: u16,
    source: &str,
    entry: &Listed,
    message_chars: u64,
) {
    let key = inventory::key(source, &entry.external_id);
    let len = entry
        .text_len
        .unwrap_or_else(|| entry.text.chars().count() as u64);
    let tokens = inventory::tokens_of(&entry.text, len);
    let mut verdict = inventory::screen(&key, entry.who.as_deref(), &entry.kind, len);
    if verdict == Verdict::Kept && seen.again(&entry.id) {
        verdict = Verdict::Duplicate;
    }
    let g = stock.groups.of(&key.group);
    let at = entry.at.unwrap_or(entry.put_at);
    stock.groups.list[g].count(source, verdict, tokens, entry.at);
    let row = stock.rows.len();
    stock.rows.push(Row {
        seq: entry.seq,
        source: s,
        group: g as u32,
        unit: u32::MAX,
        parts: 1,
        verdict,
    });
    if verdict != Verdict::Kept {
        return;
    }
    let owner = inventory::owner_role(entry.who.as_deref());
    let remember = owner && key.shape == Shape::Message && inventory::asks_to_remember(&entry.text);
    let export_share = inventory::owner_share_of_export(&entry.text);
    {
        let group = &mut stock.groups.list[g];
        group.sample(&entry.text, entry.who.as_deref());
        group.remember |= remember;
        if key.shape == Shape::Message {
            group.firsthand_tokens += tokens;
            if owner {
                group.owner_tokens += tokens as f64;
            }
        } else if let Some(share) = export_share {
            group.firsthand_tokens += tokens;
            group.owner_tokens += share * tokens as f64;
        }
    }
    let base = Unit {
        group: g as u32,
        source: s,
        key: key.unit.clone(),
        shape: key.shape,
        seqs: Vec::new(),
        id: String::new(),
        part: 0,
        tokens: 0,
        at,
        remember,
        state: State::Pending,
        owner_tokens: 0,
        owner_share: export_share.unwrap_or(-1.0),
        milestone: inventory::milestone(&entry.text),
        value: 0.0,
    };
    match key.shape {
        Shape::Message => {
            let unit_tokens = inventory::tokens_of(&entry.text, len.min(message_chars));
            let base = Unit {
                owner_tokens: if owner { unit_tokens } else { 0 },
                ..base
            };
            let base = Unit {
                key: if key.unit.is_empty() {
                    source.to_owned()
                } else {
                    key.unit.clone()
                },
                ..base
            };
            let open = format!("{s}\u{1f}{}", base.key);
            let u = stock.message(&open, base, entry.seq, unit_tokens);
            stock.rows[row].unit = u;
        }
        Shape::Document => {
            let texty = inventory::texty(&entry.kind, &key.unit);
            stock
                .files
                .insert(key.unit.clone(), inventory::head_hash(&entry.text));
            if texty && len > DOC_CHARS {
                let head_chars = entry.text.chars().count().max(1) as f64;
                let per_char = entry.text.len() as f64 / head_chars;
                let bytes = (len as f64 * per_char) as u64;
                let parts = bytes.div_ceil(PART_BYTES).max(1) as u32;
                let first = stock.units.len() as u32;
                for part in 1..=parts {
                    stock.unit(Unit {
                        key: format!("{}#p{part}", key.unit),
                        seqs: vec![entry.seq],
                        id: entry.id.clone(),
                        part,
                        tokens: tokens / u64::from(parts),
                        ..base.clone()
                    });
                }
                stock.rows[row].unit = first;
                stock.rows[row].parts = parts;
            } else {
                let u = stock.unit(Unit {
                    seqs: vec![entry.seq],
                    tokens: inventory::tokens_of(&entry.text, len.min(DOC_CHARS)),
                    ..base
                });
                stock.rows[row].unit = u;
            }
        }
        Shape::Slice => {
            let number = entry
                .external_id
                .rsplit('/')
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
            stock.slices.push(SliceRow {
                row,
                file: key.unit,
                number,
                head: inventory::head_hash(&entry.text),
                tokens,
                at,
            });
        }
    }
}

/// Screens the slices of a file whose whole text the stock holds with the same head as the
/// file's first slice; puts the others into units of slices.
fn resolve_slices(stock: &mut Stock) {
    let mut first: HashMap<String, (u64, u64)> = HashMap::new();
    for slice in &stock.slices {
        let entry = first.entry(slice.file.clone()).or_insert((u64::MAX, 0));
        if slice.number < entry.0 {
            *entry = (slice.number, slice.head);
        }
    }
    let slices = std::mem::take(&mut stock.slices);
    for slice in slices {
        let whole = stock.files.get(&slice.file).copied();
        let row = stock.rows[slice.row];
        let same = whole.is_some_and(|h| first.get(&slice.file).is_some_and(|f| f.1 == h));
        if same {
            stock.rows[slice.row].verdict = Verdict::Slice;
            stock.groups.list[row.group as usize].recount(
                Verdict::Kept,
                Verdict::Slice,
                slice.tokens,
            );
            continue;
        }
        let base = Unit {
            group: row.group,
            source: row.source,
            key: slice.file.clone(),
            shape: Shape::Slice,
            seqs: Vec::new(),
            id: String::new(),
            part: 0,
            tokens: 0,
            at: slice.at,
            remember: false,
            state: State::Pending,
            owner_tokens: 0,
            owner_share: -1.0,
            milestone: false,
            value: 0.0,
        };
        let open = format!("{}\u{1f}{}", row.source, slice.file);
        let u = stock.message(&open, base, row.seq, slice.tokens);
        stock.rows[slice.row].unit = u;
    }
    for unit in &mut stock.units {
        if unit.shape == Shape::Slice {
            crate::sort::sort(&mut unit.seqs);
        }
    }
}

/// One call of stage c: a unit, or a pack of a group's small units, with its transcript.
struct Job {
    units: Vec<usize>,
    group: u32,
    source: String,
    retelling: bool,
    /// The messages of every unit in turn.
    messages: Vec<Message>,
    /// The end of each unit's messages in `messages`.
    ends: Vec<usize>,
    prompt: String,
    /// The messages the transcript holds.
    kept: usize,
    attempt: u32,
    usage: Usage,
    /// The estimated input of the attempt in flight.
    estimate: u64,
    /// Why the last attempt failed.
    why: &'static str,
}

/// What a caller hands back: the call's id, the model's reply and the tries a lost connection
/// took.
type Answered = (usize, Result<Reply, CallError>, u32);

/// Where the calls of stage c go.
enum Pool {
    /// The night's own model, one call at a time, made when its answer is asked for.
    Inline(VecDeque<(usize, String)>),
    /// Callers on threads of their own, each with a fork of the model.
    Threads {
        jobs: mpsc::Sender<(usize, String)>,
        answers: mpsc::Receiver<Answered>,
    },
}

impl Pool {
    fn send(&mut self, id: usize, prompt: String) -> Result<(), Fail> {
        match self {
            Self::Inline(queue) => {
                queue.push_back((id, prompt));
                Ok(())
            }
            Self::Threads { jobs, .. } => jobs
                .send((id, prompt))
                .map_err(|_| "night: the extraction callers stopped".to_owned()),
        }
    }

    /// The next answer: the inline call made now, else the first a caller hands back.
    fn answer(&mut self, night: &mut Night<'_>) -> Result<Answered, Fail> {
        match self {
            Self::Inline(queue) => {
                let Some((id, prompt)) = queue.pop_front() else {
                    return Err("night: no call in flight".to_owned());
                };
                let (reply, tries) = night.call_model(QUEUE_SYSTEM, &prompt)?;
                Ok((id, reply, tries))
            }
            Self::Threads { answers, .. } => answers
                .recv()
                .map_err(|_| "night: the extraction callers stopped".to_owned()),
        }
    }
}

/// The calls in flight.
#[derive(Default)]
struct Flight {
    jobs: Vec<Option<Job>>,
    count: usize,
    /// The groups of the calls in flight.
    busy: HashSet<u32>,
    /// The estimated input cost of the calls in flight, reserved from the budget.
    reserved: f64,
}

impl Flight {
    fn submit(&mut self, pool: &mut Pool, job: Job, cost: f64) -> Result<(), Fail> {
        let id = self
            .jobs
            .iter()
            .position(Option::is_none)
            .unwrap_or_else(|| {
                self.jobs.push(None);
                self.jobs.len() - 1
            });
        pool.send(id, job.prompt.clone())?;
        self.busy.insert(job.group);
        self.reserved += cost;
        self.count += 1;
        self.jobs[id] = Some(job);
        Ok(())
    }

    fn take(&mut self, id: usize, prices: &Prices) -> Option<Job> {
        let job = self.jobs.get_mut(id)?.take()?;
        self.busy.remove(&job.group);
        self.reserved = (self.reserved - prices.input_cost(job.estimate)).max(0.0);
        self.count -= 1;
        Some(job)
    }
}

/// A caller: takes calls from `jobs` until it closes, calls `model` (again after a lost
/// connection, until [`TRIES`] tries, waiting `retry_base` doubled for each), hands the answers
/// to `answers`.
#[allow(
    clippy::needless_pass_by_value,
    reason = "the caller owns its fork of the model"
)]
fn work(
    mut model: Box<dyn Model + Send>,
    jobs: &Mutex<mpsc::Receiver<(usize, String)>>,
    answers: &mpsc::Sender<Answered>,
    retry_base: Duration,
) {
    loop {
        let job = match jobs.lock() {
            Ok(jobs) => jobs.recv(),
            Err(_) => return,
        };
        let Ok((id, prompt)) = job else { return };
        let mut tries = 1;
        let reply = loop {
            match model.call(QUEUE_SYSTEM, &prompt) {
                Err(CallError::Lost(_)) if tries < TRIES => {
                    std::thread::sleep(retry_base * 2_u32.pow(tries - 1));
                    tries += 1;
                }
                reply => break reply,
            }
        };
        if answers.send((id, reply, tries)).is_err() {
            return;
        }
    }
}

/// The report line of `job`'s call, before its outcome.
fn call_line(stock: &Stock, job: &Job) -> Value {
    let group = &stock.groups.list[job.group as usize];
    let unit = &stock.units[job.units[0]];
    let seqs: usize = job.units.iter().map(|&u| stock.units[u].seqs.len()).sum();
    let mut line = json!({
        "type": "session",
        "source": job.source,
        "session": unit.key,
        "group": group.key,
        "rank": group.rank,
        "messages": job.kept,
        "seqs": seqs,
        "from": job.messages.first().and_then(|m| m.at).map(zone::rfc3339_f64),
        "attempts": job.attempt,
        "tokens_in": job.usage.0,
        "tokens_out": job.usage.1,
        "usd": job.usage.2,
    });
    if job.units.len() > 1 {
        line["units"] = job.units.len().into();
    }
    line
}

/// The circle of a breadth-first night (ADR-0186 section 8): the groups by rank, as many as the
/// budget reaches with [`RING_DEPTH`] units each (at least [`RING_LEAST`]), visited in turn, each
/// visit taking its group's most valuable unit left; a group that runs out leaves the circle
/// and the next group by rank joins it. So the budget goes to the groups that matter most and,
/// within each, to its best units first, instead of thin quotas over thousands of groups.
struct Ring {
    members: Vec<usize>,
    /// The member visited next.
    at: usize,
    /// The place in the order of the next group to join.
    joining: usize,
}

impl Ring {
    fn new(stock: &Stock, order: &[usize], queues: &[Vec<usize>], reach: u64) -> Self {
        let mut members = Vec::new();
        let mut covered = 0u64;
        let mut joining = 0;
        while joining < order.len() && (members.len() < RING_LEAST || covered < reach) {
            let g = order[joining];
            joining += 1;
            if !open(stock, g, &queues[g]) {
                continue;
            }
            covered += queues[g]
                .iter()
                .filter(|&&u| stock.units[u].state == State::Pending)
                .take(RING_DEPTH)
                .map(|&u| stock.units[u].tokens)
                .sum::<u64>();
            members.push(g);
        }
        Self {
            members,
            at: 0,
            joining,
        }
    }

    /// The next member in turn that is not `busy` and has a pending unit; `next` moves past the
    /// units no longer pending. `None` when every member left is busy or none is left.
    fn next(
        &mut self,
        stock: &Stock,
        order: &[usize],
        queues: &[Vec<usize>],
        next: &mut [usize],
        busy: &HashSet<u32>,
    ) -> Option<usize> {
        let mut tried = 0;
        while tried < self.members.len() {
            if self.at >= self.members.len() {
                self.at = 0;
            }
            let g = self.members[self.at];
            let queue = &queues[g];
            while next[g] < queue.len() && stock.units[queue[next[g]]].state != State::Pending {
                next[g] += 1;
            }
            if next[g] >= queue.len() {
                self.members.remove(self.at);
                while let Some(&h) = order.get(self.joining) {
                    self.joining += 1;
                    if open(stock, h, &queues[h]) && !self.members.contains(&h) {
                        self.members.insert(self.at, h);
                        break;
                    }
                }
                continue;
            }
            self.at += 1;
            if busy.contains(&(g as u32)) {
                tried += 1;
                continue;
            }
            return Some(g);
        }
        None
    }
}

/// A walk of [`Night::walk_queue`] ([`Night::walk_of`]).
struct Walk {
    /// Each group's units in the order it sends them ([`unit_order`]).
    queues: Vec<Vec<usize>>,
    /// The place in each group's queue of its next unit.
    next: Vec<usize>,
    /// The units that ask to remember, by their group's rank.
    first: Vec<usize>,
    /// The spend up to which they go first ([`REMEMBER_SHARE`]).
    remember_cap: f64,
    /// The circle of every group by rank.
    ring: Ring,
    /// The circle of the curated retellings ([`curated`]) by rank.
    curated_ring: Ring,
    /// The curated retellings by rank.
    curated_order: Vec<usize>,
    /// Their share of the budget ([`CURATED_SHARE`]).
    curated_share: f64,
    /// The spend up to which they go, set when their phase starts.
    curated_cap: Option<f64>,
    /// Where the walk is.
    phase: Phase,
}

/// The steps of the walk of [`Night::walk_queue`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// The units that ask to remember, within [`REMEMBER_SHARE`].
    Remember,
    /// The curated retellings, within [`CURATED_SHARE`].
    Curated,
    /// The circle of every group by rank.
    Ring,
}

/// Whether `group` is a curated retelling of the owner's life: by its label, notes, a document
/// or a digest someone wrote over the originals (first-hand at most 1) that is personal and
/// holds lasting knowledge (2 or more each), not a log or code. Such a group answers many
/// questions per token, yet one unit of it rarely outweighs a chat's burst month, so it walks
/// within a share of its own ([`CURATED_SHARE`]).
fn curated(group: &Group) -> bool {
    group.label.as_ref().is_some_and(|l| {
        l.primary <= 1
            && l.personal >= 2
            && l.lasting >= 2
            && !matches!(l.kind.as_str(), "log" | "code" | "bot_dialogue")
    })
}

/// Whether group `g` scores and has a pending unit in `queue`.
fn open(stock: &Stock, g: usize, queue: &[usize]) -> bool {
    stock.groups.list[g].score > 0.0
        && queue
            .iter()
            .any(|&u| stock.units[u].state == State::Pending)
}

/// The path of a document unit without its part (`#p2`).
fn whole_key(key: &str) -> &str {
    match key.rsplit_once("#p") {
        Some((path, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => path,
        _ => key,
    }
}

/// Keeps one copy of a document that several sources hold under the same path (a chat-month
/// both in `brain` and in `legacy-library`): the copy already sent by an earlier night, else the
/// copy of the most estimated tokens (the fuller one), the first source on a tie. The other
/// copies' units become [`State::Copy`], never sent, and their entries duplicates. The units
/// and estimated tokens screened.
fn resolve_copies(stock: &mut Stock) -> (u64, u64) {
    // Per path: per source, its tokens and whether every unit of it is done.
    let mut by: HashMap<&str, Vec<(u16, u64, bool)>> = HashMap::new();
    for unit in stock.units.iter().filter(|u| u.shape == Shape::Document) {
        let list = by.entry(whole_key(&unit.key)).or_default();
        let done = unit.state == State::Done;
        match list.iter_mut().find(|c| c.0 == unit.source) {
            Some(c) => {
                c.1 += unit.tokens;
                c.2 &= done;
            }
            None => list.push((unit.source, unit.tokens, done)),
        }
    }
    let keep: HashMap<String, u16> = by
        .into_iter()
        .filter(|(_, list)| list.len() > 1)
        .filter_map(|(path, list)| {
            let best = list
                .iter()
                .copied()
                .max_by(|a, b| a.2.cmp(&b.2).then(a.1.cmp(&b.1)).then(b.0.cmp(&a.0)))?;
            Some((path.to_owned(), best.0))
        })
        .collect();
    if keep.is_empty() {
        return (0, 0);
    }
    let (mut units, mut tokens) = (0u64, 0u64);
    for unit in &mut stock.units {
        let copy = unit.shape == Shape::Document
            && unit.state == State::Pending
            && keep
                .get(whole_key(&unit.key))
                .is_some_and(|&s| s != unit.source);
        if copy {
            unit.state = State::Copy;
            units += 1;
            tokens += unit.tokens;
        }
    }
    for row in &mut stock.rows {
        if row.verdict != Verdict::Kept || row.unit == u32::MAX {
            continue;
        }
        let first = row.unit as usize;
        let parts = &stock.units[first..first + row.parts.max(1) as usize];
        if parts.iter().all(|u| u.state == State::Copy) {
            let tokens = parts.iter().map(|u| u.tokens).sum();
            row.verdict = Verdict::Duplicate;
            stock.groups.list[row.group as usize].recount(
                Verdict::Kept,
                Verdict::Duplicate,
                tokens,
            );
        }
    }
    (units, tokens)
}

/// Sets each unit's value in its group ([`inventory::unit_value`]) at `now`: a document's whole
/// text against the median text of its group, the owner's share of its lines (of a unit of
/// messages, else of a chat export's head, else of its group), its time and its milestone
/// marks; each part of a document after the first is worth [`PART_DECAY`] of the one before.
fn value_units(stock: &mut Stock, now: f64) {
    let mut whole: HashMap<(u16, &str), u64> = HashMap::new();
    for unit in &stock.units {
        if unit.shape == Shape::Document && unit.part > 0 {
            *whole.entry((unit.source, unit.id.as_str())).or_default() += unit.tokens;
        }
    }
    let wholes: Vec<u64> = stock
        .units
        .iter()
        .map(|u| {
            if u.shape == Shape::Document && u.part > 0 {
                whole
                    .get(&(u.source, u.id.as_str()))
                    .copied()
                    .unwrap_or(u.tokens)
            } else {
                u.tokens
            }
        })
        .collect();
    let mut sizes: Vec<Vec<u64>> = vec![Vec::new(); stock.groups.list.len()];
    for (unit, &w) in stock.units.iter().zip(&wholes) {
        if unit.part <= 1 && unit.state != State::Copy {
            sizes[unit.group as usize].push(w);
        }
    }
    let medians: Vec<u64> = sizes
        .into_iter()
        .map(|mut s| {
            crate::sort::sort(&mut s);
            s.get(s.len() / 2).copied().unwrap_or(1)
        })
        .collect();
    for (unit, w) in stock.units.iter_mut().zip(wholes) {
        let group = &stock.groups.list[unit.group as usize];
        let owner = if unit.shape == Shape::Message && unit.tokens > 0 {
            unit.owner_tokens as f64 / unit.tokens as f64
        } else if unit.owner_share >= 0.0 {
            unit.owner_share
        } else {
            group.owner_tokens / group.kept().max(1) as f64
        };
        let value = inventory::unit_value(
            w,
            medians[unit.group as usize],
            owner,
            unit.at,
            now,
            unit.milestone,
        );
        let before = i32::try_from(unit.part.saturating_sub(1)).unwrap_or(i32::MAX);
        unit.value = value * PART_DECAY.powi(before);
    }
}

/// The units of each group in the order it sends them: those asking to remember, then by value
/// ([`value_units`]), the latest first on a tie.
fn unit_order(stock: &Stock) -> Vec<Vec<usize>> {
    let mut of: Vec<Vec<usize>> = vec![Vec::new(); stock.groups.list.len()];
    for (u, unit) in stock.units.iter().enumerate() {
        of[unit.group as usize].push(u);
    }
    for units in &mut of {
        crate::sort::sort_by(units, |&a, &b| {
            let (a, b) = (&stock.units[a], &stock.units[b]);
            b.remember
                .cmp(&a.remember)
                .then(b.value.total_cmp(&a.value))
                .then(b.at.total_cmp(&a.at))
        });
    }
    of
}

/// The header of a call's transcript: source, group, what the stock says of it, the unit, or
/// the count of the units of a pack (each then opened by its own line).
fn header(source: &str, group: &Group, keys: &[&str], retelling: bool) -> String {
    let mut text = format!("Source: {source}\nGroup: {}\n", group.key);
    if let Some(label) = &group.label {
        let _ = writeln!(text, "The stock says: {} ({})", label.what, label.kind);
    }
    let _ = writeln!(
        text,
        "First-hand: {}",
        if retelling { "no, a retelling" } else { "yes" }
    );
    if let [key] = keys {
        let _ = writeln!(text, "Unit: {key}");
    } else {
        let _ = writeln!(
            text,
            "Units: {} short units of the group, each opened by its line `Unit: ...`",
            keys.len()
        );
    }
    text
}

/// The transcript of `messages` under `header`, as many as fit `budget` estimated tokens (at
/// least one), and how many it holds.
#[cfg(test)]
fn transcript(header: &str, messages: &[Message], budget: u64) -> (String, usize) {
    transcript_marked(header, messages, &[], budget)
}

/// [`transcript`] with an unnumbered line `Unit: key` before the message of each of `marks`.
fn transcript_marked(
    header: &str,
    messages: &[Message],
    marks: &[(usize, &str)],
    budget: u64,
) -> (String, usize) {
    let mut text = format!("{header}\n");
    let mut used = estimate_tokens(&text);
    let mut kept = 0;
    for (n, m) in messages.iter().enumerate() {
        let mark = marks
            .iter()
            .find(|(at, _)| *at == n)
            .map(|(_, key)| format!("Unit: {key}\n"))
            .unwrap_or_default();
        let when = m.at.map_or_else(String::new, |at| {
            let stamp = zone::rfc3339_f64(at);
            format!(" {} {}", &stamp[..10], &stamp[11..16])
        });
        let who = if m.who.is_empty() {
            String::new()
        } else {
            format!(" {}:", m.who)
        };
        let line = format!("{mark}[{}]{when}{who} {}\n", n + 1, m.text);
        let cost = estimate_tokens(&line);
        if kept > 0 && used + cost > budget {
            break;
        }
        used += cost;
        kept += 1;
        text.push_str(&line);
    }
    (text, kept)
}

/// The lines of a document's text as messages of its item: a chat export one line per message,
/// any other text in blocks of at most [`LINE_CHARS`] characters at line ends.
fn lines_of(text: &str, seq: u64, id: &str, at: Option<f64>, name: &str) -> Vec<Message> {
    let compact = inventory::compact_chat(text);
    let body = compact.as_deref().unwrap_or(text);
    let who = name.rsplit('/').next().unwrap_or(name).to_owned();
    let mut out: Vec<Message> = Vec::new();
    let mut block = String::new();
    let mut flush = |block: &mut String| {
        if !block.trim().is_empty() {
            out.push(Message {
                seq,
                id: id.to_owned(),
                who: if compact.is_some() {
                    String::new()
                } else {
                    who.clone()
                },
                at,
                text: block.trim().to_owned(),
            });
        }
        block.clear();
    };
    for line in body.lines() {
        if compact.is_some() {
            block.push_str(line);
            flush(&mut block);
            continue;
        }
        if !block.is_empty() && block.chars().count() + line.chars().count() > LINE_CHARS {
            flush(&mut block);
        }
        block.push_str(line);
        block.push('\n');
    }
    flush(&mut block);
    out
}

fn done_key(source: &str, unit: &str) -> String {
    format!("{source}\t{unit}")
}

fn read_done(dir: &Path) -> std::io::Result<HashSet<String>> {
    match std::fs::read_to_string(dir.join(DONE)) {
        Ok(text) => Ok(text.lines().map(str::to_owned).collect()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(HashSet::new()),
        Err(e) => Err(e),
    }
}

fn append_done(dir: &Path, key: &str) -> std::io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(DONE))?;
    writeln!(file, "{}", key.replace('\n', " "))
}

fn write_file(dir: &Path, name: &str, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = dir.join(format!("{name}.tmp"));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, dir.join(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(seq: u64, source_id: &str, who: Option<&str>, kind: &str, text: &str) -> Listed {
        Listed {
            seq,
            id: format!("{seq:064x}"),
            external_id: source_id.to_owned(),
            who: who.map(str::to_owned),
            at: Some(1_700_000_000.0 + seq as f64),
            kind: kind.to_owned(),
            put_at: 1.0,
            text: text.to_owned(),
            text_truncated: None,
            text_len: Some(text.chars().count() as u64),
        }
    }

    #[test]
    fn the_stock_groups_screens_and_makes_units() {
        let mut stock = Stock::default();
        let mut seen = Seen::default();
        stock.sources = vec!["dialogue".to_owned(), "notes".to_owned()];
        let entries = [
            listed(
                1,
                "chat:1/s1/1",
                Some("user"),
                "application/json",
                "Please remember that I moved",
            ),
            listed(2, "chat:1/s1/2", Some("tool"), "application/json", "exit 0"),
            listed(
                3,
                "chat:1/s1/3",
                Some("assistant"),
                "application/json",
                "Noted",
            ),
        ];
        for e in &entries {
            take(&mut stock, &mut seen, 0, "dialogue", e, 3000);
        }
        let notes = [
            listed(
                4,
                "life/a.md",
                None,
                "text/markdown",
                "Ada lives in Sample Town.",
            ),
            listed(
                5,
                "life/a.md/0001",
                Some("user"),
                "text/markdown",
                "Ada lives in Sample Town.",
            ),
            listed(
                6,
                "life/b.md/0001",
                Some("user"),
                "text/markdown",
                "Bob likes tea.",
            ),
        ];
        for e in &notes {
            take(&mut stock, &mut seen, 1, "notes", e, 3000);
        }
        resolve_slices(&mut stock);
        let verdicts: Vec<Verdict> = stock.rows.iter().map(|r| r.verdict).collect();
        assert_eq!(
            verdicts,
            [
                Verdict::Kept,
                Verdict::Service,
                Verdict::Kept,
                Verdict::Kept,
                Verdict::Slice,
                Verdict::Kept
            ]
        );
        assert_eq!(stock.groups.list.len(), 2, "the chat and the folder life");
        let chat = &stock.units[stock.rows[0].unit as usize];
        assert_eq!(
            (chat.key.as_str(), chat.seqs.as_slice()),
            ("chat:1/s1", &[1, 3][..])
        );
        assert!(chat.remember);
        let slice = &stock.units[stock.rows[5].unit as usize];
        assert_eq!(
            (slice.key.as_str(), slice.shape),
            ("life/b.md", Shape::Slice)
        );
    }

    #[test]
    fn a_long_session_is_cut_into_units() {
        let mut stock = Stock::default();
        let mut seen = Seen::default();
        stock.sources = vec!["d".to_owned()];
        let text = "a".repeat(3000);
        for seq in 1..=60 {
            let e = listed(
                seq,
                &format!("s/{seq}"),
                Some("user"),
                "application/json",
                &text,
            );
            take(&mut stock, &mut seen, 0, "d", &e, 3000);
        }
        let keys: Vec<&str> = stock.units.iter().map(|u| u.key.as_str()).collect();
        assert!(keys.len() >= 5, "{keys:?}");
        assert_eq!(keys[0], "s");
        assert_eq!(keys[1], "s#2");
        assert!(stock.units.iter().all(|u| u.tokens <= UNIT_TOKENS));
    }

    #[test]
    fn transcripts_number_lines_and_stop_at_the_budget() {
        let m = |n: u64, text: &str| Message {
            seq: n,
            id: "i".to_owned(),
            who: "user".to_owned(),
            at: None,
            text: text.to_owned(),
        };
        let messages = [m(1, "one"), m(2, &"x".repeat(4000)), m(3, "three")];
        let (text, kept) = transcript("Source: s\n", &messages, 200);
        assert_eq!(kept, 1);
        assert!(text.contains("[1] user: one"));
        let docs = lines_of("# Title\nline\n\nmore", 7, "id", None, "notes/a.md");
        assert_eq!(docs.len(), 1);
        assert_eq!(docs[0].who, "a.md");
    }
}
