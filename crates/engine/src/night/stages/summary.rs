//! Stage g: the summaries of people (ADR-0078 section 2). It takes the people the garden says
//! are due a summary from `summary_take`, asks the model for a few statements about each and
//! hands them to `summary_done`, from its share of the run's budget. It proposes no fact.

use serde_json::{Value, json};

use super::{Estimate, Extracted, Fail, Night, Repeat, Spender, Stage, Stop};
use crate::night::client::Garden;
use crate::night::judge::date;
use crate::night::person_summary::{self, Card, SUMMARY_PROMPT_VERSION, SUMMARY_SYSTEM, render};
use crate::night::spend::{estimate_tokens, pack};
use crate::night::{MAX_SUMMARY_PROMPT_TOKENS, PACK_ANSWER_TOKENS};
use crate::wire::c4g::Usage;
use crate::wire::c7::{
    SummaryDoneRequest, SummaryOutcome, SummaryPerson, SummaryTakeRequest, SummaryTakeResponse,
};

/// Most people of one `summary_take`.
const SUMMARY_PAGE: u64 = 100;

/// Stage g's counts of a run.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Summaries {
    /// People whose summary the garden stored.
    pub written: u64,
    /// People whose summary the garden refused; they are due again on the next night.
    pub refused: u64,
    /// People without a readable summary in the answer, or none of whose facts fits a prompt;
    /// they are due again on the next night.
    pub left: u64,
    /// Model calls.
    pub calls: u64,
    /// USD spent, part of the run's `usd`.
    pub usd: f64,
}

impl Summaries {
    /// The stage's segment of the summary line, from `; ` on.
    #[must_use]
    pub fn segment(&self) -> String {
        format!(
            "; summaries written {} refused {} left {} calls {} usd {:.4}",
            self.written, self.refused, self.left, self.calls, self.usd
        )
    }

    /// The `summaries` of the report's `total` line.
    #[must_use]
    pub fn json(&self) -> Value {
        json!({"written": self.written, "refused": self.refused, "left": self.left,
            "calls": self.calls, "usd": self.usd})
    }
}

/// The cards of `people` within `budget` estimated tokens each, named by their place; a person
/// none of whose facts fits has none.
fn cards(people: &[SummaryPerson], budget: u64) -> Vec<Card<'_>> {
    people
        .iter()
        .enumerate()
        .filter_map(|(at, person)| Card::new(format!("p{at}"), person, budget))
        .collect()
}

impl Night<'_> {
    /// Stage g over everyone due, until its money ends. A person is sent once a run whatever
    /// became of the answer; who got no summary stays due.
    pub(super) fn summaries(&mut self) -> Result<Stop, Fail> {
        let garden = self.garden()?;
        // Output past the estimates may take stages a and c over their part of the budget.
        self.summary_budget.limit -= (self.budget.spent - self.budget.limit).max(0.0);
        self.totals.summaries = Some(Summaries::default());
        self.spender = Spender::Summary;
        self.judge_model = None;
        let stop = self.summary_walk(&garden);
        self.spender = Spender::Extraction;
        stop
    }

    fn summary_walk(&mut self, garden: &Garden) -> Result<Stop, Fail> {
        let budget = self.summary_prompt_budget();
        let mut asked = Vec::new();
        loop {
            let page = self.summary_page(garden, &mut asked)?;
            let cards = cards(&page.people, budget);
            let unfit = page.people.len() - cards.len();
            if unfit > 0 {
                let line = json!({"type": "summary", "people": unfit, "outcome": "left",
                    "why": "no fact fits the prompt"});
                self.leave_people(unfit, &line)?;
            }
            for batch in pack(&cards, self.summary_batch(), budget, Card::weight) {
                let size = if self.covers(&batch) { batch.len() } else { 1 };
                for part in batch.chunks(size) {
                    if let Some(stop) = self.summary_call(garden, part)? {
                        return Ok(stop);
                    }
                }
            }
            if !page.more {
                return Ok(Stop::Done);
            }
        }
    }

    /// The next people due whom this run has not `asked` yet, added to it; `more` is false once
    /// there is none.
    fn summary_page(
        &mut self,
        garden: &Garden,
        asked: &mut Vec<String>,
    ) -> Result<SummaryTakeResponse, Fail> {
        let request = SummaryTakeRequest {
            min_facts: self.settings.summary_min_facts as u64,
            limit: Some(SUMMARY_PAGE),
            skip: Some(asked.clone()),
        };
        let mut page = self.send(Repeat::Always, || garden.summary_take(&request))?;
        page.people.retain(|person| !asked.contains(&person.entity));
        page.more &= !page.people.is_empty();
        asked.extend(page.people.iter().map(|person| person.entity.clone()));
        Ok(page)
    }

    /// The date of the run's start.
    fn today(&self) -> String {
        #[allow(clippy::cast_precision_loss, reason = "a Unix time is far below 2^52")]
        let now = self.started as f64;
        date(now)
    }

    /// Estimated prompt tokens the cards of one call may take.
    fn summary_prompt_budget(&self) -> u64 {
        let fixed = estimate_tokens(SUMMARY_SYSTEM) + estimate_tokens(&render(&self.today(), &[]));
        self.settings
            .max_prompt_tokens
            .min(MAX_SUMMARY_PROMPT_TOKENS)
            .saturating_sub(fixed)
    }

    /// People per call: as many as [`PACK_ANSWER_TOKENS`] each fit `max_tokens`.
    fn summary_batch(&self) -> usize {
        usize::try_from(self.settings.max_tokens / PACK_ANSWER_TOKENS)
            .unwrap_or(usize::MAX)
            .max(1)
    }

    /// Whether the stage's money covers a call of `batch`, its answer included.
    fn covers(&self, batch: &[&Card<'_>]) -> bool {
        let answer = PACK_ANSWER_TOKENS.saturating_mul(batch.len() as u64);
        let usage = Usage {
            input: estimate_tokens(SUMMARY_SYSTEM) + estimate_tokens(&render(&self.today(), batch)),
            output: answer.min(self.settings.max_tokens),
            cache_read: 0,
            cache_write: 0,
        };
        self.summary_budget
            .allows(self.settings.prices.cost(&usage))
    }

    /// Counts `people` as left and writes the report `line` that says why.
    fn leave_people(&mut self, people: usize, line: &Value) -> Result<(), Fail> {
        self.totals.summaries.get_or_insert_default().left += people as u64;
        self.line(line)
    }

    /// Asks once for the summaries of `batch` and hands them to `summary_done`; `Some` stops the
    /// stage.
    fn summary_call(&mut self, garden: &Garden, batch: &[&Card<'_>]) -> Result<Option<Stop>, Fail> {
        if !self.covers(batch) {
            return Ok(Some(Stop::SpendLimit));
        }
        let prompt = render(&self.today(), batch);
        let (answer, _, usage) = self.extract(SUMMARY_SYSTEM, &prompt, true, |text| {
            person_summary::parse(text, batch)
        })?;
        let mut line = json!({"type": "summary", "people": batch.len(), "tokens_in": usage.0,
            "tokens_out": usage.1, "usd": usage.2});
        let items = match answer {
            Extracted::OverBudget => return Ok(Some(Stop::SpendLimit)),
            Extracted::Failed(why) => {
                line["outcome"] = "left".into();
                line["why"] = why.into();
                self.leave_people(batch.len(), &line)?;
                return Ok(None);
            }
            Extracted::Answer(items) => items,
        };
        let left = batch.len() - items.len();
        let request = SummaryDoneRequest {
            model: self.answered_by().to_owned(),
            prompt_version: SUMMARY_PROMPT_VERSION.to_owned(),
            items,
        };
        // A repeat stores the same summary again.
        let done = self
            .send(Repeat::Always, || garden.summary_done(&request))?
            .items;
        let reasons: Vec<Value> = done
            .iter()
            .filter(|item| item.outcome == SummaryOutcome::Refused)
            .map(|item| json!(item.reason))
            .collect();
        let written = done.len() - reasons.len();
        let counts = self.totals.summaries.get_or_insert_default();
        counts.written += written as u64;
        counts.refused += reasons.len() as u64;
        line["outcome"] = "done".into();
        line["written"] = written.into();
        line["refused"] = reasons.len().into();
        line["reasons"] = reasons.into();
        line["left"] = left.into();
        self.leave_people(left, &line)?;
        Ok(None)
    }

    /// Everyone due, read only, and the calls the run would make for them.
    pub(super) fn dry_summaries(&mut self) -> Result<Stop, Fail> {
        let garden = self.garden()?;
        let budget = self.summary_prompt_budget();
        let mut estimate = Estimate::default();
        let mut asked = Vec::new();
        loop {
            let page = self.summary_page(&garden, &mut asked)?;
            estimate.items += page.people.len() as u64;
            let cards = cards(&page.people, budget);
            for batch in pack(&cards, self.summary_batch(), budget, Card::weight) {
                let prompt = render(&self.today(), &batch);
                self.estimate_call(&mut estimate, SUMMARY_SYSTEM, &prompt);
            }
            if !page.more {
                break;
            }
        }
        self.print(Stage::PersonSummaries, &estimate)?;
        Ok(Stop::Done)
    }
}
