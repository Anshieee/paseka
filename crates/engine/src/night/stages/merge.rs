//! Stage e: the merge judge (ADR-0178). It takes the pairs of entities that may be one from
//! `merge_take`, asks the "same entity?" judge in calls of [`MERGE_BATCH`] pairs and hands its
//! verdicts to `merge_done`, from a budget of its own. A merge pass runs the same walk alone,
//! writing a line per pair to a report the operator names, and with `apply` off sends no
//! `merge_done`.

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::{Estimate, Extracted, Fail, Night, Options, Repeat, Spender, Stage, Stop, append};
use crate::night::Settings;
use crate::night::client::Garden;
use crate::night::extract::Model;
use crate::night::merge_judge::{
    self, Decision, MERGE_BATCH, MERGE_PROMPT_VERSION, MERGE_SYSTEM, Pair, Side, SideFact, Verdict,
};
use crate::night::spend::estimate_tokens;
use crate::night::state::Report;
use crate::wire::c7::{
    MergeDecision, MergeDoneItem, MergeDoneRequest, MergeItem, MergeJudged, MergeOutcome,
    MergeSide, MergeSignal, MergeTakeRequest,
};

/// Most pairs of one `merge_take`.
const MERGE_PAGE: u64 = 100;

/// The options of a merge pass, which runs no stage of the night's walk.
static PASS: Options = Options {
    dry_run: false,
    stages: Vec::new(),
    limit_sessions: None,
};

/// The `reason` of a pair an answer left undecided.
const UNDECIDED: &str = "undecided by the answer";

/// A pair by both entity ids, in either order.
type PairKey = (String, String);

/// What a merge pass does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pass {
    /// The report, a new file of mode 0600 with a JSON line per pair and a totals line.
    pub out: PathBuf,
    /// Hand the verdicts to `merge_done`; without it the pass only judges.
    pub apply: bool,
}

/// The counts of a merge pass.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PassTotals {
    /// Pairs a judge call was sent for, decided or left.
    pub pairs: u64,
    /// Pairs judged `same`.
    pub same: u64,
    /// Pairs judged `different`.
    pub different: u64,
    /// Pairs judged `unsure`.
    pub unsure: u64,
    /// Pairs a malformed or undecided answer left.
    pub left: u64,
    /// With `apply`, pairs the garden merged.
    pub merged: u64,
    /// With `apply`, pairs judged `same` the garden refused to merge.
    pub refused: u64,
    /// With `apply`, verdicts the garden recorded without a merge.
    pub recorded: u64,
    /// With `apply`, pairs an earlier merge made stale.
    pub stale: u64,
    /// USD the pass spent.
    pub usd: f64,
}

impl PassTotals {
    fn json(&self, stop: &Stop) -> Value {
        json!({
            "type": "total",
            "pairs": self.pairs,
            "same": self.same,
            "different": self.different,
            "unsure": self.unsure,
            "left": self.left,
            "merged": self.merged,
            "refused": self.refused,
            "recorded": self.recorded,
            "stale": self.stale,
            "usd": self.usd,
            "stop": stop.word(),
            "error": match stop { Stop::Failed(why) => Some(why.as_str()), _ => None },
        })
    }

    /// The one-line summary on stdout.
    #[must_use]
    pub fn line(&self, stop: &Stop, out: &Path) -> String {
        let mut line = format!(
            "paseka-engine merge-pass: {} pairs {} same {} different {} unsure {} left {} merged {} refused {} recorded {} stale {} usd {:.4}; report {}",
            stop.word(),
            self.pairs,
            self.same,
            self.different,
            self.unsure,
            self.left,
            self.merged,
            self.refused,
            self.recorded,
            self.stale,
            self.usd,
            out.display(),
        );
        if let Stop::Failed(why) = stop {
            line.push_str(": ");
            line.push_str(why);
        }
        line
    }
}

/// Runs stage e's walk once as a merge pass under `settings`, `model` answering the judge, and
/// writes its summary line to `out`. A spent `night.judge_max_usd` ends it with `spend_limit`.
///
/// # Errors
/// The report could not be created, `pass.out` existing among them; nothing was sent then.
pub fn merge_pass<'a>(
    settings: &'a Settings,
    pass: &Pass,
    model: Option<&'a mut dyn Model>,
    out: &'a mut dyn Write,
) -> Result<(Stop, PassTotals), String> {
    let report = Report::open(&pass.out).map_err(|e| format!("{}: {e}", pass.out.display()))?;
    let mut night = Night::new(settings, &PASS, model, out);
    night.pass = Some(report);
    night.apply = pass.apply;
    let mut stop = night.merge().unwrap_or_else(Stop::Failed);
    night.pass_totals.usd = night.totals.merge_usd;
    let totals = night.pass_totals.clone();
    if let Err(e) = append(night.pass.as_mut(), &totals.json(&stop)) {
        stop = Stop::Failed(e);
    }
    if let Err(e) = writeln!(night.out, "{}", totals.line(&stop, &pass.out)) {
        stop = Stop::Failed(format!("stdout: {e}"));
    }
    Ok((stop, totals))
}

fn key(item: &MergeItem) -> PairKey {
    let (a, b) = (item.a.entity.clone(), item.b.entity.clone());
    if a <= b { (a, b) } else { (b, a) }
}

fn side(side: &MergeSide) -> Side {
    Side {
        entity: side.entity.clone(),
        name: side.name.clone(),
        aliases: side.aliases.clone(),
        facts: side
            .facts
            .iter()
            .map(|f| SideFact {
                text: f.fact.clone(),
                valid_from: f.valid_from,
            })
            .collect(),
    }
}

/// The judge's pair of `item`, named by its index `at` in the page.
fn pair(at: usize, item: &MergeItem) -> Pair {
    Pair {
        id: at.to_string(),
        kind: item.kind.as_str().to_owned(),
        a: side(&item.a),
        b: side(&item.b),
    }
}

fn wire(decision: Decision) -> MergeDecision {
    match decision {
        Decision::Same => MergeDecision::Same,
        Decision::Different => MergeDecision::Different,
        Decision::Unsure => MergeDecision::Unsure,
    }
}

impl Night<'_> {
    /// Estimated prompt tokens of one merge call, the system prompt aside.
    fn merge_prompt_budget(&self) -> u64 {
        self.settings
            .max_prompt_tokens
            .saturating_sub(estimate_tokens(MERGE_SYSTEM))
    }

    /// The merge judge. A call whose answer is malformed twice is left, and so is a pair an
    /// answer leaves undecided: the garden offers them again on the next night, and this run
    /// sends no pair twice. Pairs left when the budget is spent wait too.
    pub(super) fn merge(&mut self) -> Result<Stop, Fail> {
        let garden = self.garden()?;
        self.spender = Spender::Merge;
        self.judge_model = None;
        let stop = self.merge_walk(&garden);
        self.spender = Spender::Extraction;
        stop
    }

    fn merge_walk(&mut self, garden: &Garden) -> Result<Stop, Fail> {
        let budget = self.merge_prompt_budget();
        let mut sent: HashSet<PairKey> = HashSet::new();
        loop {
            if self.merge_budget.exhausted() {
                return Ok(Stop::SpendLimit);
            }
            let page = self
                .send(Repeat::Always, || {
                    garden.merge_take(&MergeTakeRequest {
                        limit: Some(MERGE_PAGE),
                    })
                })?
                .items;
            let fresh: Vec<Pair> = page
                .iter()
                .enumerate()
                .filter(|(_, item)| sent.insert(key(item)))
                .map(|(at, item)| pair(at, item))
                .collect();
            if fresh.is_empty() {
                return Ok(Stop::Done);
            }
            for batch in merge_judge::batches(&fresh, MERGE_BATCH, budget) {
                if let Some(stop) = self.merge_batch(garden, &page, &batch)? {
                    return Ok(stop);
                }
            }
        }
    }

    /// Sends one merge call of pairs of `page` and, unless a pass's dry run, hands its verdicts
    /// to `merge_done`; `Some` stops the stage.
    fn merge_batch(
        &mut self,
        garden: &Garden,
        page: &[MergeItem],
        batch: &[&Pair],
    ) -> Result<Option<Stop>, Fail> {
        let prompt = merge_judge::render(batch);
        let (answer, attempts, usage) = self.extract(MERGE_SYSTEM, &prompt, false, |text| {
            merge_judge::parse(text, batch)
        })?;
        let mut line = json!({"type": "merge", "pairs": batch.len(), "attempts": attempts,
            "tokens_in": usage.0, "tokens_out": usage.1, "usd": usage.2});
        let answer = match answer {
            Extracted::OverBudget => return Ok(Some(Stop::SpendLimit)),
            Extracted::Failed(why) => {
                self.totals.merge_failures += 1;
                line["outcome"] = "left".into();
                line["why"] = why.into();
                self.line(&line)?;
                self.pass_pairs(page, batch, &[], &[], why)?;
                return Ok(None);
            }
            Extracted::Answer(answer) => answer,
        };
        if !self.apply {
            return self
                .pass_pairs(page, batch, &answer.verdicts, &[], UNDECIDED)
                .map(|()| None);
        }
        let items: Vec<MergeJudged> = batch
            .iter()
            .filter_map(|pair| {
                let verdict = answer.verdicts.iter().find(|v| v.pair == pair.id)?;
                Some(MergeJudged {
                    a: pair.a.entity.clone(),
                    b: pair.b.entity.clone(),
                    decision: wire(verdict.decision),
                    reason: verdict.reason.clone(),
                    into_kind: None,
                })
            })
            .collect();
        // Never sent again: each call adds a verdict row per pair, so a repeat could record a
        // verdict twice.
        let done = garden
            .merge_done(&MergeDoneRequest {
                judge: self.judge_label(MERGE_PROMPT_VERSION),
                items,
            })
            .map_err(|e| self.failure(&e, 1))?
            .items;
        self.pass_pairs(page, batch, &answer.verdicts, &done, UNDECIDED)?;
        let count =
            |what: MergeOutcome| done.iter().filter(|item| item.outcome == what).count() as u64;
        let (merged, refused) = (count(MergeOutcome::Merged), count(MergeOutcome::Refused));
        let superseded: usize = done.iter().map(|item| item.superseded.len()).sum();
        self.totals.merge_judged += done.len() as u64;
        self.totals.merged_entities += merged;
        self.totals.merge_refused += refused;
        self.totals.merge_dropped += answer.dropped;
        line["outcome"] = "done".into();
        line["merged"] = merged.into();
        line["refused"] = refused.into();
        line["recorded"] = count(MergeOutcome::Recorded).into();
        line["stale"] = count(MergeOutcome::Stale).into();
        line["dropped"] = answer.dropped.into();
        line["superseded"] = superseded.into();
        self.line(&line)?;
        Ok(None)
    }

    /// A merge pass's line per pair of `batch`, a pair of `page`: both entities, its kind and
    /// signals, its verdict among `verdicts` or `left` with `why`, and the garden's outcome among
    /// `done`. Nothing in a night.
    fn pass_pairs(
        &mut self,
        page: &[MergeItem],
        batch: &[&Pair],
        verdicts: &[Verdict],
        done: &[MergeDoneItem],
        why: &str,
    ) -> Result<(), Fail> {
        if self.pass.is_none() {
            return Ok(());
        }
        for pair in batch {
            let item = page
                .iter()
                .find(|i| i.a.entity == pair.a.entity && i.b.entity == pair.b.entity)
                .ok_or_else(|| format!("merge pair {} is not in its page", pair.id))?;
            let signals: Vec<&str> = item
                .signals
                .iter()
                .copied()
                .map(MergeSignal::as_str)
                .collect();
            let mut line = json!({"type": "pair", "kind": pair.kind, "signals": signals,
                "a": {"entity": pair.a.entity, "name": pair.a.name},
                "b": {"entity": pair.b.entity, "name": pair.b.name}});
            let totals = &mut self.pass_totals;
            totals.pairs += 1;
            if let Some(verdict) = verdicts.iter().find(|v| v.pair == pair.id) {
                match verdict.decision {
                    Decision::Same => totals.same += 1,
                    Decision::Different => totals.different += 1,
                    Decision::Unsure => totals.unsure += 1,
                }
                line["decision"] = wire(verdict.decision).as_str().into();
                line["reason"] = verdict.reason.as_str().into();
            } else {
                totals.left += 1;
                line["decision"] = "left".into();
                line["reason"] = why.into();
            }
            let outcome = done
                .iter()
                .find(|d| d.a == pair.a.entity && d.b == pair.b.entity);
            if let Some(outcome) = outcome {
                match outcome.outcome {
                    MergeOutcome::Merged => totals.merged += 1,
                    MergeOutcome::Refused => totals.refused += 1,
                    MergeOutcome::Recorded => totals.recorded += 1,
                    MergeOutcome::Stale => totals.stale += 1,
                }
                line["outcome"] = outcome.outcome.as_str().into();
                line["into"] = json!(outcome.into);
                line["merge_id"] = json!(outcome.merge_id);
                line["superseded"] = json!(outcome.superseded);
                line["why"] = json!(outcome.why);
            }
            append(self.pass.as_mut(), &line)?;
        }
        Ok(())
    }

    /// One `merge_take`, read only, and the calls it would make.
    pub(super) fn dry_merge(&mut self) -> Result<Stop, Fail> {
        let garden = self.garden()?;
        let page = self
            .send(Repeat::Always, || {
                garden.merge_take(&MergeTakeRequest {
                    limit: Some(MERGE_PAGE),
                })
            })?
            .items;
        let pairs: Vec<Pair> = page.iter().enumerate().map(|(at, i)| pair(at, i)).collect();
        let mut estimate = Estimate {
            items: pairs.len() as u64,
            ..Estimate::default()
        };
        for batch in merge_judge::batches(&pairs, MERGE_BATCH, self.merge_prompt_budget()) {
            self.estimate_call(&mut estimate, MERGE_SYSTEM, &merge_judge::render(&batch));
        }
        self.print(Stage::Merge, &estimate)?;
        Ok(Stop::Done)
    }
}
