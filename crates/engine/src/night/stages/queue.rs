//! Stage c (ADR-0186): the night takes stock of the sources `night.sources` lists, or of every
//! source the archive names when it is `*`, screens duplicates and machine output without the
//! model, has the model label samples of each group within a share of the budget, ranks the
//! groups, spends the rest of the budget across them by rank and writes the queue of what is left
//! to the state directory: `queue.json` (the groups by rank), `queue-units.tsv` (the units left,
//! in the order a later night takes them), `entries.tsv` (what became of each entry) and
//! `queue-done.txt` (the units done, read by the next night).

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
    Estimate, Extracted, Fail, MAX_TOKENS, Night, Repeat, STATE, Screened, Stage, Stop, TRIES,
    Usage, history_proposal, need, tally, tried,
};
use crate::night::PACK_ANSWER_TOKENS;
use crate::night::client::{Archive, Garden, LIST_PAGE, runs};
use crate::night::extract::{
    self, About, CallError, Candidate, History, Model, QUEUE_SYSTEM, Reply,
};
use crate::night::inventory::{
    self, DOC_CHARS, Group, Groups, HEAD_CHARS, LABEL_BATCH, LABEL_FULL_SHARE, LABEL_MIN_TOKENS,
    LABEL_SHARE, LABEL_SYSTEM, PART_BYTES, SHORT_BATCH, Seen, Shape, UNIT_TOKENS, Verdict,
};
use crate::night::people;
use crate::night::render::{self, Message};
use crate::night::spend::estimate_tokens;
use crate::night::state::{Cursor, Source};
use crate::wire::c4g::StopReason;
use crate::wire::c7::{ProposalStatus, ProposeRequest, SeedbedDoneItem, SourceKind};
use crate::wire::c10::{ForestLink, ForestPutRequest, ListRequest, Listed, Producer, ReadRequest};
use crate::zone;

/// The file of the units done, one `source<TAB>unit<TAB>seq` per line: a unit and the highest
/// entry `seq` it covered. A line `source<TAB>unit<TAB>@time` covers the unit's entries stored by
/// `time`, in seconds since the epoch, until a night takes stock of the source.
const DONE: &str = "queue-done.txt";
/// Most share of the extraction budget the units that ask to remember take before the rest.
const REMEMBER_SHARE: f64 = 0.15;
/// Characters of one line of a document's text.
const LINE_CHARS: usize = 600;
/// Estimated tokens under which a unit is sent in a pack with the next small units of its group.
const PACK_SMALL: u64 = 2_500;
/// Most units of one pack.
const PACK_UNITS: usize = 16;

/// What became of a unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Pending,
    /// In a call in flight.
    Taken,
    /// Done before this run, by an earlier night or the walk.
    Earlier,
    /// Sent by this run; in a dry run, estimated.
    Sent,
    /// Read by this run and without a text to send.
    Blank,
    Failed,
}

impl State {
    /// Whether nothing of the unit is left to send.
    fn done(self) -> bool {
        matches!(self, Self::Earlier | Self::Sent | Self::Blank)
    }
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
    /// Sent alone: its pack's answer hit `max_tokens` in this run.
    alone: bool,
    state: State,
}

impl Unit {
    /// The session of a unit of messages: its key without the number of its part.
    fn session(&self) -> &str {
        if self.part > 1
            && let Some((session, _)) = self.key.rsplit_once('#')
        {
            return session;
        }
        &self.key
    }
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
    /// Left out of its unit by [`leave_walked`].
    walked: bool,
}

/// A kept message of the source being cut, for [`leave_walked`].
struct MessageRow {
    row: usize,
    tokens: u64,
    remember: bool,
    /// Whether it is of the kind the walk sent: the owner's or the assistant's, in a session.
    turn: bool,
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
    /// The messages of the source being cut.
    messages: Vec<MessageRow>,
}

impl Stock {
    fn unit(&mut self, unit: Unit) -> u32 {
        self.units.push(unit);
        (self.units.len() - 1) as u32
    }

    /// The units `row` is in: its one unit, or every part of a document read in parts.
    fn units_of(&self, row: &Row) -> &[Unit] {
        if row.unit == u32::MAX {
            return &[];
        }
        let first = row.unit as usize;
        &self.units[first..first + row.parts.max(1) as usize]
    }

    /// Adds `seq` of `tokens` to the open unit of `session`, or to a new part when it would pass
    /// [`UNIT_TOKENS`] or when the open unit is done and `cover` does not cover `seq`; the unit's
    /// index. A new part is done when `cover` covers `seq` for its key.
    fn message(&mut self, open: &str, base: Unit, seq: u64, tokens: u64, cover: &Cover) -> u32 {
        if let Some(&at) = self.open.get(open) {
            let unit = &mut self.units[at as usize];
            let fits = unit.tokens + tokens <= UNIT_TOKENS || unit.seqs.is_empty();
            if fits && (!unit.state.done() || cover.covers(&unit.key, seq)) {
                unit.seqs.push(seq);
                unit.tokens += tokens;
                unit.remember |= base.remember;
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
        let state = cover.state(&key, seq);
        let at = self.unit(Unit {
            key,
            part: n,
            seqs: vec![seq],
            tokens,
            state,
            ..base
        });
        self.open.insert(open.to_owned(), at);
        at
    }
}

impl Night<'_> {
    /// Stage c.
    pub(super) fn queue(&mut self) -> Result<Stop, Fail> {
        let garden = self.garden()?;
        let archive = self.archive()?;
        let dir = need(self.state.as_ref(), STATE)?;
        let floor = self.cursor()?;
        self.pull(&archive);
        let mut done = self.done_before()?;
        self.people = people::Ledger::read(&dir)
            .map_err(|e| format!("{}: {e}", dir.join(people::FILE).display()))?;
        let unsettled = !done.legacy.is_empty();
        let mut stock = self.stock(&archive, &mut done, &floor)?;
        if unsettled {
            if self.settings.every_source() {
                done.settle_rest();
            }
            write_done(&dir, &done).map_err(|e| format!("{}: {e}", dir.join(DONE).display()))?;
        }
        self.totals.stock_entries = stock.rows.len() as u64;
        self.totals.stock_groups = stock.groups.list.len() as u64;
        self.label(&mut stock)?;
        let order = self.rank(&mut stock);
        let stop = self.spend(&garden, &archive, &mut stock, &order, &dir);
        let released = match stop {
            Ok(_) => self.release_people(&garden),
            Err(_) => Ok(()),
        };
        write_queue(&stock, &order, &dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        self.people
            .write(&dir)
            .map_err(|e| format!("{}: {e}", dir.join(people::FILE).display()))?;
        self.count_sources(&stock);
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

    /// The dry run of [`Night::queue`]: the same stock, then the calls of every pending unit by
    /// rank, each read and priced by its prompt, up to `--limit-sessions` calls. The groups are
    /// ranked without labels, and neither the budget nor the quotas stop it.
    pub(super) fn dry_queue(&mut self) -> Result<Stop, Fail> {
        let archive = self.archive()?;
        let floor = self.cursor()?;
        let mut done = self.done_before()?;
        let mut stock = self.stock(&archive, &mut done, &floor)?;
        let order = self.rank(&mut stock);
        let queues = unit_order(&stock);
        let mut estimate = Estimate {
            items: stock.rows.len() as u64,
            ..Estimate::default()
        };
        let limit = self.options.limit_sessions.unwrap_or(u64::MAX);
        for &g in &order {
            let mut next = 0;
            while let Some(&u) = queues[g].get(next).filter(|_| self.tried < limit) {
                if stock.units[u].state != State::Pending {
                    next += 1;
                    continue;
                }
                let units = self.pack(&stock, &queues[g], &mut next);
                let Some(job) = self.prepare(&archive, &mut stock, &units)? else {
                    continue;
                };
                estimate.sessions += job.units.len() as u64;
                estimate.messages += job.kept as u64;
                self.estimate_call(&mut estimate, QUEUE_SYSTEM, &job.prompt);
                for &sent in &job.units {
                    stock.units[sent].state = State::Sent;
                }
            }
        }
        self.count_sources(&stock);
        self.print(Stage::History, &estimate)?;
        Ok(Stop::Done)
    }

    /// The walk's cursor; a fresh one without a state directory or a cursor in it.
    fn cursor(&self) -> Result<Cursor, Fail> {
        self.state.as_ref().map_or_else(
            || Ok(Cursor::default()),
            |dir| Cursor::load(dir).map_err(|e| format!("{}: {e}", dir.display())),
        )
    }

    /// The units earlier nights marked done; none without a state directory.
    fn done_before(&self) -> Result<Done, Fail> {
        self.state.as_ref().map_or_else(
            || Ok(Done::default()),
            |dir| read_done(dir).map_err(|e| format!("{}: {e}", dir.join(DONE).display())),
        )
    }

    /// The sources stage c reads: those `night.sources` lists, in its order, or every source the
    /// archive names.
    fn sources(&mut self, archive: &Archive) -> Result<Vec<String>, Fail> {
        if !self.settings.every_source() {
            return Ok(self.settings.sources.clone());
        }
        let named = self.send(Repeat::Always, || archive.sources())?;
        Ok(named.sources.into_iter().map(|s| s.source).collect())
    }

    /// Takes stock of [`Night::sources`], page by page with the head of each text, each unit
    /// `done` covers already done, and leaves out what the walk's cursor `floor` covers; settles
    /// the lines of `done` that cover a time of every source read.
    fn stock(&mut self, archive: &Archive, done: &mut Done, floor: &Cursor) -> Result<Stock, Fail> {
        let sources = self.sources(archive)?;
        let mut stock = Stock::default();
        let mut seen = Seen::default();
        let message_chars = self.settings.message_chars as u64;
        for (s, source) in sources.iter().enumerate() {
            let s = s as u16;
            stock.sources.push(source.clone());
            let written = done.written(source);
            let mut after = 0;
            let mut legacy = 0;
            loop {
                let page = self.send(Repeat::Always, || {
                    archive.list(&ListRequest {
                        source: source.clone(),
                        after: Some(after),
                        limit: Some(LIST_PAGE),
                        text_chars: Some(HEAD_CHARS),
                        lengths: Some(true),
                    })
                })?;
                for entry in &page.entries {
                    after = entry.seq;
                    if written.is_some_and(|at| entry.put_at <= at) {
                        legacy = entry.seq;
                    }
                    let cover = Cover {
                        done,
                        source,
                        legacy,
                    };
                    take(
                        &mut stock,
                        &mut seen,
                        s,
                        source,
                        entry,
                        message_chars,
                        &cover,
                    );
                }
                if !page.more || page.entries.is_empty() {
                    break;
                }
            }
            leave_walked(&mut stock, floor.get(source));
            done.settle(source, legacy);
        }
        resolve_slices(&mut stock, done);
        let line = json!({
            "type": "stock",
            "sources": stock.sources,
            "entries": stock.rows.len(),
            "groups": stock.groups.list.len(),
            "units": stock.units.len(),
            "done_before": stock.units.iter().filter(|u| u.state.done()).count(),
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
        let budget = (self.budget.left() / price * 1e6) as u64;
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
        let budget = (self.budget.left() / price * 1e6) as u64;
        let scores: Vec<f64> = groups.iter().map(|g| g.score).collect();
        let quotas = inventory::quotas(&scores, &left, budget);
        for (group, quota) in groups.iter_mut().zip(quotas) {
            group.quota = quota;
        }
        order
    }

    /// Sends the units: first those that ask to remember, within [`REMEMBER_SHARE`] of the
    /// budget, by rank; then always the next unit of the group whose spend with that unit is
    /// the smallest share of its quota (ties by rank), so that the budget follows the quotas;
    /// a group whose next unit passes its quota waits until every other group's does too. Up
    /// to `night.concurrency` calls are in flight, each on a group of its own, when the model
    /// can be called from several threads; the callers only call the model. A caller thread the
    /// OS refuses leaves the stage on the callers already running, or on its own thread when none
    /// runs, with one `callers` report line.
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
        let asked = forks.len();
        let (jobs, taken) = mpsc::channel::<(usize, String)>();
        let (answered, answers) = mpsc::channel::<Answered>();
        let taken = Mutex::new(taken);
        let retry_base = self.settings.retry_base;
        let caller = self.settings.caller;
        std::thread::scope(|scope| {
            let mut running = 0;
            let mut refused = None;
            for (n, model) in (1..).zip(forks) {
                let answered = answered.clone();
                let taken = &taken;
                let spawned = caller(n)
                    .spawn_scoped(scope, move || work(model, taken, &answered, retry_base));
                if let Err(e) = spawned {
                    refused = Some(e);
                    break;
                }
                running += 1;
            }
            drop(answered);
            if let Some(e) = refused {
                self.line(
                    &json!({"type": "callers", "asked": asked, "running": running,
                    "why": format!("failed to spawn thread: {e}")}),
                )?;
            }
            if running == 0 {
                let mut pool = Pool::Inline(VecDeque::new());
                return self.walk_queue(garden, archive, stock, order, dir, &mut pool, 1);
            }
            let mut pool = Pool::Threads { jobs, answers };
            self.walk_queue(garden, archive, stock, order, dir, &mut pool, running)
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
        let cap = self.budget.spent + self.budget.limit * REMEMBER_SHARE;
        let mut next = vec![0usize; queues.len()];
        let mut flight = Flight::default();
        let mut stop: Option<Stop> = None;
        let mut remembering = true;
        loop {
            while stop.is_none() && flight.count < width {
                let units = if remembering {
                    let open = self.budget.spent + self.budget.reserved < cap;
                    let pick = first.iter().copied().find(|&u| {
                        stock.units[u].state == State::Pending
                            && !flight.busy.contains(&stock.units[u].group)
                    });
                    match pick {
                        Some(u) if open => vec![u],
                        None if open
                            && flight.count > 0
                            && first
                                .iter()
                                .any(|&u| stock.units[u].state == State::Pending) =>
                        {
                            // The rest ask in groups of calls in flight: wait for one.
                            break;
                        }
                        _ => {
                            remembering = false;
                            continue;
                        }
                    }
                } else {
                    let Some(g) = next_group(stock, order, &queues, &mut next, &flight.busy) else {
                        break;
                    };
                    self.pack(stock, &queues[g], &mut next[g])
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
                if !self.budget.allows(job.cost) {
                    stop = Some(Stop::SpendLimit);
                    break;
                }
                for &u in &job.units {
                    stock.units[u].state = State::Taken;
                }
                self.submit(pool, &mut flight, job)?;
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
                &mut next,
                id,
                reply,
                tries,
            ) {
                // The calls still in flight are charged before the run stops.
                while flight.count > 0 {
                    let Ok((id, reply, _)) = pool.answer(self) else {
                        break;
                    };
                    let job = self.land(&mut flight, id);
                    if let (Some(job), Ok(reply)) = (job, reply) {
                        let _ = self.charge(&reply, job.estimate);
                    }
                }
                return Err(e);
            }
        }
    }

    /// The units of one call from the next unit of a group's `queue`: that unit alone, or with
    /// the next small units of its group and source as a pack within
    /// [`Settings::pack_tokens`] and as many units as [`PACK_ANSWER_TOKENS`] each fit
    /// `max_tokens`.
    fn pack(&self, stock: &Stock, queue: &[usize], next: &mut usize) -> Vec<usize> {
        let u = queue[*next];
        *next += 1;
        let unit = &stock.units[u];
        let limit = self.settings.pack_tokens;
        if limit == 0 || unit.tokens >= PACK_SMALL || unit.remember || unit.alone {
            return vec![u];
        }
        let most = usize::try_from(self.settings.max_tokens / PACK_ANSWER_TOKENS)
            .unwrap_or(PACK_UNITS)
            .min(PACK_UNITS);
        let mut units = vec![u];
        let mut tokens = unit.tokens;
        while *next < queue.len() && units.len() < most {
            let v = queue[*next];
            let other = &stock.units[v];
            if other.state != State::Pending {
                *next += 1;
                continue;
            }
            if other.tokens >= PACK_SMALL
                || other.remember
                || other.alone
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
            cost: 0.0,
            why: "",
        };
        for &u in units {
            let unit = stock.units[u].clone();
            let messages = self.read_unit(archive, &job.source, &unit)?;
            if messages.is_empty() {
                stock.units[u].state = State::Blank;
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
        self.price(&mut job);
        self.tried += 1;
        Ok(Some(job))
    }

    /// Sets the estimated input of `job`'s next attempt and what the attempt reserves.
    fn price(&self, job: &mut Job) {
        job.estimate = estimate_tokens(QUEUE_SYSTEM) + estimate_tokens(&job.prompt);
        job.cost = self.call_cost(job.estimate, job.units.len());
    }

    /// Sends `job` and reserves its cost while it is in flight.
    fn submit(&mut self, pool: &mut Pool, flight: &mut Flight, job: Job) -> Result<(), Fail> {
        self.budget.reserve(job.cost);
        flight.submit(pool, job)
    }

    /// Takes the answered call `id` out of `flight` and gives back what it reserved.
    fn land(&mut self, flight: &mut Flight, id: usize) -> Option<Job> {
        let job = flight.take(id)?;
        self.budget.release(job.cost);
        Some(job)
    }

    /// Takes the answer of call `id`: charges it, asks once more after a malformed answer (as
    /// [`Night::extract`] does), puts the units of a pack whose answer hit `max_tokens` back in
    /// their group's queue (rewinding its `next`), and stores the facts and records of an answer
    /// that parses.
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
        next: &mut [usize],
        id: usize,
        reply: Result<Reply, CallError>,
        tries: u32,
    ) -> Result<(), Fail> {
        let Some(mut job) = self.land(flight, id) else {
            return Err(format!("night: an answer to no call ({id})"));
        };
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
            if job.units.len() > 1 {
                return self.split(stock, &job, next);
            }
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
        self.price(&mut job);
        if !self.budget.allows(job.cost) {
            return self.leave(stock, &job, why);
        }
        self.submit(pool, flight, job)
    }

    /// Puts the units of the pack `job`, whose answer hit `max_tokens`, back in the queue, each to
    /// be sent alone in this run instead of the same pack again, with its line.
    fn split(&mut self, stock: &mut Stock, job: &Job, next: &mut [usize]) -> Result<(), Fail> {
        self.totals.split += 1;
        for &u in &job.units {
            stock.units[u].state = State::Pending;
            stock.units[u].alone = true;
        }
        // Every unit before a group's `next` was taken, so the walk finds them again from 0.
        next[job.group as usize] = 0;
        let mut line = call_line(stock, job);
        line["outcome"] = "split".into();
        line["why"] = MAX_TOKENS.into();
        self.line(&line)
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
            self.totals
                .age_owner(candidate, &mut request, message.at, now);
            let requests = if candidate.about == About::Person {
                let topic = candidate.topic.unwrap_or("other");
                if matches!(topic, "preference" | "state")
                    && people::age(&mut request, message.at, now)
                {
                    self.totals.people_aged += 1;
                }
                if self.settings.person_min_facts > 1 {
                    let had_card = self
                        .people
                        .people
                        .get(&people::key(&candidate.entity))
                        .is_some_and(|p| p.card);
                    // Only a first-hand fact that matters most gives a card at once.
                    let close = candidate.close && !retold && candidate.matters.unwrap_or(3) >= 3;
                    match self.people.admit(&candidate.entity, topic, close, request) {
                        people::Admitted::Propose(requests) => {
                            if !had_card {
                                self.totals.people_cards += 1;
                                self.totals.people_released += requests.len() as u64 - 1;
                            }
                            requests
                        }
                        people::Admitted::Held | people::Admitted::Repeated => {
                            self.totals.people_held += 1;
                            continue;
                        }
                    }
                } else {
                    vec![request]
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
            stock.units[u].state = State::Sent;
            whole += 1;
            append_done(dir, &job.source, &unit)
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

    /// The entries of the ascending `seqs` of `source`, read over their [`runs`].
    fn entries(
        &mut self,
        archive: &Archive,
        source: &str,
        seqs: &[u64],
        shape: Shape,
    ) -> Result<Vec<Listed>, Fail> {
        let text_chars = if shape == Shape::Message {
            self.settings.message_chars as u64
        } else {
            DOC_CHARS
        };
        let mut out = Vec::new();
        for (first, last) in runs(seqs) {
            let mut after = first - 1;
            while after < last {
                let page = self.send(Repeat::Always, || {
                    archive.list(&ListRequest {
                        source: source.to_owned(),
                        after: Some(after),
                        limit: Some(last - after),
                        text_chars: Some(text_chars),
                        lengths: None,
                    })
                })?;
                let end = page.entries.last().map(|e| e.seq);
                // A page of a sparse source reaches past the run, into the next one's entries.
                out.extend(
                    page.entries
                        .into_iter()
                        .filter(|e| e.seq <= last && seqs.binary_search(&e.seq).is_ok()),
                );
                let Some(end) = end.filter(|_| page.more) else {
                    break;
                };
                after = end;
            }
        }
        Ok(out)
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

/// The screen of stage c on the model's own marks (ADR-0186 section 8):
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

/// Writes the queue: the groups by rank, the units left in order, and each entry's fate.
fn write_queue(stock: &Stock, order: &[usize], dir: &Path) -> std::io::Result<()> {
    let queues = unit_order(stock);
    let mut units_of = vec![(0usize, 0usize); stock.groups.list.len()];
    for unit in &stock.units {
        let at = &mut units_of[unit.group as usize];
        at.0 += 1;
        at.1 += usize::from(unit.state.done());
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
        "units_done": stock.units.iter().filter(|u| u.state.done()).count(),
        "groups": groups,
    });
    write_file(dir, "queue.json", &serde_json::to_vec_pretty(&queue)?)?;
    let mut text = String::from("place\trank\tsource\tunit\ttokens\n");
    let mut place = 0u64;
    for &g in order {
        for &u in &queues[g] {
            let unit = &stock.units[u];
            if unit.state.done() {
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
        let parts = stock.units_of(row);
        let state = if row.verdict == Verdict::Kept && !parts.is_empty() {
            let done = parts.iter().filter(|u| u.state.done()).count();
            if row.walked || done == parts.len() {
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
    /// The counts of each source for the summary line. An entry the walk sent is earlier; any
    /// other counts by its units: not reached while one is left, taken when this run sent one,
    /// else earlier.
    fn count_sources(&mut self, stock: &Stock) {
        let mut counts: Vec<tally::SourceCounts> = stock
            .sources
            .iter()
            .map(String::as_str)
            .map(tally::SourceCounts::new)
            .collect();
        for row in &stock.rows {
            let c = &mut counts[row.source as usize];
            let units = stock.units_of(row);
            let any = |state: State| units.iter().any(|u| u.state == state);
            if row.verdict != Verdict::Kept {
                c.skip(tally::Skip::Role, 1);
            } else if row.walked {
                c.skip(tally::Skip::Earlier, 1);
            } else if units.is_empty() || units.iter().any(|u| !u.state.done()) {
                c.skip(tally::Skip::NotReached, 1);
            } else if any(State::Sent) {
                c.taken += 1;
            } else if any(State::Earlier) {
                c.skip(tally::Skip::Earlier, 1);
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
    cover: &Cover,
) {
    let key = inventory::key(source, &entry.external_id, &entry.kind, &entry.text);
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
        walked: false,
    });
    if verdict != Verdict::Kept {
        return;
    }
    let owner = inventory::owner_role(entry.who.as_deref());
    let remember = owner && key.shape == Shape::Message && inventory::asks_to_remember(&entry.text);
    {
        let group = &mut stock.groups.list[g];
        group.sample(&entry.text, entry.who.as_deref());
        group.remember |= remember;
        if key.shape == Shape::Message {
            group.firsthand_tokens += tokens;
            if owner {
                group.owner_tokens += tokens as f64;
            }
        } else if let Some(share) = inventory::owner_share_of_export(&entry.text) {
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
        alone: false,
        state: State::Pending,
    };
    match key.shape {
        Shape::Message => {
            let unit_tokens = inventory::tokens_of(&entry.text, len.min(message_chars));
            let base = Unit {
                key: if key.unit.is_empty() {
                    source.to_owned()
                } else {
                    key.unit.clone()
                },
                ..base
            };
            let open = format!("{s}\u{1f}{}", base.key);
            let u = stock.message(&open, base, entry.seq, unit_tokens, cover);
            stock.rows[row].unit = u;
            stock.messages.push(MessageRow {
                row,
                tokens: unit_tokens,
                remember,
                turn: key.needs_who
                    && !key.unit.is_empty()
                    && matches!(entry.who.as_deref(), Some("user" | "assistant")),
            });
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
                    let name = format!("{}#p{part}", key.unit);
                    let state = cover.state(&name, entry.seq);
                    stock.unit(Unit {
                        key: name,
                        seqs: vec![entry.seq],
                        id: entry.id.clone(),
                        part,
                        tokens: tokens / u64::from(parts),
                        state,
                        ..base.clone()
                    });
                }
                stock.rows[row].unit = first;
                stock.rows[row].parts = parts;
            } else {
                let u = stock.unit(Unit {
                    seqs: vec![entry.seq],
                    tokens: inventory::tokens_of(&entry.text, len.min(DOC_CHARS)),
                    state: cover.state(&key.unit, entry.seq),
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

/// Leaves out of each pending unit of the source just cut the messages the walk of ADR-0078 sent
/// before the unit's first one it did not send; a unit it sent whole is done. The cut is over, so
/// a line of [`DONE`] names the same part whatever `floor`, the walk's place in the source, says.
fn leave_walked(stock: &mut Stock, floor: Option<&Source>) {
    let messages = std::mem::take(&mut stock.messages);
    let Some(floor) = floor else { return };
    for message in messages {
        let row = &mut stock.rows[message.row];
        let unit = &mut stock.units[row.unit as usize];
        if unit.state != State::Pending {
            continue;
        }
        // The first one left in the unit only while every message before it was left out.
        let first = unit.seqs.first() == Some(&row.seq);
        if first && message.turn && walked(floor, unit.session(), row.seq) {
            row.walked = true;
            unit.seqs.remove(0);
            unit.tokens -= message.tokens;
            unit.remember = false;
            if unit.seqs.is_empty() {
                unit.state = State::Earlier;
            }
        } else {
            unit.remember |= message.remember;
        }
    }
}

/// Whether the walk at `floor` sent the message `seq` of `session` by the owner or the assistant:
/// up to its `after`, outside the closed windows the session or a part of it failed in.
fn walked(floor: &Source, session: &str, seq: u64) -> bool {
    seq <= floor.after
        && !floor.retry.iter().any(|window| {
            window.after < seq
                && seq <= window.end
                && window.failed.iter().any(|key| names(key, session))
        })
}

/// Whether the walk's `key` is `session` or a part `<session>#<n>` of it.
fn names(key: &str, session: &str) -> bool {
    key.strip_prefix(session).is_some_and(|part| {
        part.is_empty()
            || part
                .strip_prefix('#')
                .is_some_and(|n| n.parse::<u64>().is_ok())
    })
}

/// Screens the slices of a file whose whole text the stock holds with the same head as the
/// file's first slice; puts the others into units of slices, each unit `done` covers done.
fn resolve_slices(stock: &mut Stock, done: &Done) {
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
            alone: false,
            state: State::Pending,
        };
        let open = format!("{}\u{1f}{}", row.source, slice.file);
        let source = stock.sources[row.source as usize].clone();
        let cover = Cover {
            done,
            source: &source,
            legacy: 0,
        };
        let u = stock.message(&open, base, row.seq, slice.tokens, &cover);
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
    /// The USD that attempt reserves from the budget.
    cost: f64,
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

    /// The next answer: the inline call made now, else the first a caller hands back, whose
    /// repeats are counted here as [`Night::call_model`] counts the inline ones.
    fn answer(&mut self, night: &mut Night<'_>) -> Result<Answered, Fail> {
        match self {
            Self::Inline(queue) => {
                let Some((id, prompt)) = queue.pop_front() else {
                    return Err("night: no call in flight".to_owned());
                };
                let (reply, tries) = night.call_model(QUEUE_SYSTEM, &prompt)?;
                Ok((id, reply, tries))
            }
            Self::Threads { answers, .. } => {
                let answered = answers
                    .recv()
                    .map_err(|_| "night: the extraction callers stopped".to_owned())?;
                night.totals.repeated += u64::from(answered.2 - 1);
                Ok(answered)
            }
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
}

impl Flight {
    fn submit(&mut self, pool: &mut Pool, job: Job) -> Result<(), Fail> {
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
        self.count += 1;
        self.jobs[id] = Some(job);
        Ok(())
    }

    fn take(&mut self, id: usize) -> Option<Job> {
        let job = self.jobs.get_mut(id)?.take()?;
        self.busy.remove(&job.group);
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

/// The group whose spend with its next pending unit is the smallest share of its quota (ties by
/// rank), skipping `busy` groups; `next` moves past the units no longer pending.
fn next_group(
    stock: &Stock,
    order: &[usize],
    queues: &[Vec<usize>],
    next: &mut [usize],
    busy: &HashSet<u32>,
) -> Option<usize> {
    let mut best: Option<(f64, usize)> = None;
    for &g in order {
        let group = &stock.groups.list[g];
        if group.score <= 0.0 || busy.contains(&(g as u32)) {
            continue;
        }
        let queue = &queues[g];
        while next[g] < queue.len() && stock.units[queue[next[g]]].state != State::Pending {
            next[g] += 1;
        }
        let Some(&u) = queue.get(next[g]) else {
            continue;
        };
        let share = (group.spent + stock.units[u].tokens) as f64 / group.quota.max(1) as f64;
        if best.is_none_or(|(b, _)| share < b) {
            best = Some((share, g));
        }
    }
    best.map(|(_, g)| g)
}

/// The units of each group in the order it sends them.
fn unit_order(stock: &Stock) -> Vec<Vec<usize>> {
    let mut of: Vec<Vec<usize>> = vec![Vec::new(); stock.groups.list.len()];
    for (u, unit) in stock.units.iter().enumerate() {
        of[unit.group as usize].push(u);
    }
    of.into_iter()
        .map(|units| {
            let at: Vec<f64> = units.iter().map(|&u| stock.units[u].at).collect();
            let first: Vec<bool> = units.iter().map(|&u| stock.units[u].remember).collect();
            inventory::spread(&at, &first)
                .into_iter()
                .map(|i| units[i])
                .collect()
        })
        .collect()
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

/// The units earlier nights marked done, from [`DONE`].
#[derive(Default)]
struct Done {
    /// The highest entry `seq` each unit covered, by [`done_key`].
    seqs: HashMap<String, u64>,
    /// The time each line not yet settled covers its unit up to, by [`done_key`]; a two-field
    /// line covers it up to the last write of [`DONE`].
    legacy: HashMap<String, f64>,
}

impl Done {
    fn mark(&mut self, key: String, seq: u64) {
        let at = self.seqs.entry(key).or_insert(seq);
        *at = (*at).max(seq);
    }

    /// The time the lines of `source` not yet settled cover, the earliest when they differ.
    fn written(&self, source: &str) -> Option<f64> {
        let prefix = format!("{source}\t");
        self.legacy
            .iter()
            .filter(|(key, _)| key.starts_with(&prefix))
            .map(|(_, &at)| at)
            .reduce(f64::min)
    }

    /// Gives each line of `source` not yet settled the `seq` of `legacy`.
    fn settle(&mut self, source: &str, legacy: u64) {
        let prefix = format!("{source}\t");
        let keys: Vec<String> = self
            .legacy
            .keys()
            .filter(|k| k.starts_with(&prefix))
            .cloned()
            .collect();
        for key in keys {
            self.legacy.remove(&key);
            self.mark(key, legacy);
        }
    }

    /// Gives each line still not settled once the stock read every source the archive names the
    /// `seq` 0: it covers no entry.
    fn settle_rest(&mut self) {
        for key in std::mem::take(&mut self.legacy).into_keys() {
            self.mark(key, 0);
        }
    }
}

/// What earlier nights did of the entries of one source.
struct Cover<'a> {
    done: &'a Done,
    source: &'a str,
    /// The last `seq` of the source the archive stored by [`Done::written`].
    legacy: u64,
}

impl Cover<'_> {
    /// Whether the unit `unit` was done with the entry `seq`: a line of the unit covers every
    /// `seq` up to its own, one not yet settled every `seq` up to [`Cover::legacy`].
    fn covers(&self, unit: &str, seq: u64) -> bool {
        let key = done_key(self.source, unit);
        self.done.seqs.get(&key).is_some_and(|&at| seq <= at)
            || (seq <= self.legacy && self.done.legacy.contains_key(&key))
    }

    fn state(&self, unit: &str, seq: u64) -> State {
        if self.covers(unit, seq) {
            State::Earlier
        } else {
            State::Pending
        }
    }
}

/// `source<TAB>unit`, the unit's tabs and line ends made spaces so that a line parses back.
fn done_key(source: &str, unit: &str) -> String {
    format!("{source}\t{}", unit.replace(['\t', '\n'], " "))
}

/// Reads [`DONE`]: `source<TAB>unit<TAB>seq` lines, `source<TAB>unit<TAB>@time` lines and
/// two-field `source<TAB>unit` lines, the latter covering what the archive stored until the file
/// was last written.
fn read_done(dir: &Path) -> std::io::Result<Done> {
    let path = dir.join(DONE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Done::default()),
        Err(e) => return Err(e),
    };
    let mut done = Done::default();
    let mut bare = Vec::new();
    for line in text.lines().filter(|l| !l.is_empty()) {
        let Some((source, rest)) = line.split_once('\t') else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("a line without a unit: {line:?}"),
            ));
        };
        let Some((unit, mark)) = rest.rsplit_once('\t') else {
            bare.push(done_key(source, rest));
            continue;
        };
        if let Ok(seq) = mark.parse::<u64>() {
            done.mark(done_key(source, unit), seq);
        } else if let Some(at) = mark.strip_prefix('@').and_then(|at| at.parse().ok()) {
            done.legacy.insert(done_key(source, unit), at);
        } else {
            bare.push(done_key(source, rest));
        }
    }
    if !bare.is_empty() {
        let written = std::fs::metadata(&path)?
            .modified()?
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(std::io::Error::other)?
            .as_secs_f64();
        done.legacy
            .extend(bare.into_iter().map(|key| (key, written)));
    }
    Ok(done)
}

/// Appends `unit` of `source` to [`DONE`] with the highest `seq` it covers.
fn append_done(dir: &Path, source: &str, unit: &Unit) -> std::io::Result<()> {
    let Some(last) = unit.seqs.iter().max() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("unit {} holds no entry", unit.key),
        ));
    };
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(DONE))?;
    writeln!(file, "{}\t{last}", done_key(source, &unit.key))
}

/// Writes [`DONE`] anew from `done`, each line not yet settled with the time it covers, which
/// the write itself would move for a two-field line.
fn write_done(dir: &Path, done: &Done) -> std::io::Result<()> {
    let settled = done.seqs.iter().map(|(key, seq)| format!("{key}\t{seq}"));
    let timed = done.legacy.iter().map(|(key, at)| format!("{key}\t@{at}"));
    let mut lines: Vec<String> = settled.chain(timed).collect();
    crate::sort::sort(&mut lines);
    let mut text = lines.join("\n");
    text.push('\n');
    write_file(dir, DONE, text.as_bytes())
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
        let done = Done::default();
        let dialogue = Cover {
            done: &done,
            source: "dialogue",
            legacy: 0,
        };
        let notes_cover = Cover {
            done: &done,
            source: "notes",
            legacy: 0,
        };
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
            take(&mut stock, &mut seen, 0, "dialogue", e, 3000, &dialogue);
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
            take(&mut stock, &mut seen, 1, "notes", e, 3000, &notes_cover);
        }
        resolve_slices(&mut stock, &done);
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
        let done = Done::default();
        let cover = Cover {
            done: &done,
            source: "d",
            legacy: 0,
        };
        let text = "a".repeat(3000);
        for seq in 1..=60 {
            let e = listed(
                seq,
                &format!("s/{seq}"),
                Some("user"),
                "application/json",
                &text,
            );
            take(&mut stock, &mut seen, 0, "d", &e, 3000, &cover);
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
