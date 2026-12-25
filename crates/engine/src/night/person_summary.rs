//! The people of stage g, rendered as JSON lines under the system prompt `person_summary.txt`,
//! and the reading of the model's answer, person by person, into the summaries `summary_done`
//! takes. Whether a citation holds is the garden's decision (ADR-0199 section 7).

use serde_json::{Map, Value};

use crate::night::extract::{MAX_FACT_CHARS, Malformed, only};
use crate::night::judge::{answer_object, cut, date, object_of, text};
use crate::night::spend::{WEIGHT_PER_TOKEN, weight};
use crate::wire::c7::{Fact, SummaryPerson, SummaryStatement, SummaryWritten};

/// The system prompt of stage g.
pub const SUMMARY_SYSTEM: &str = include_str!("person_summary.txt");

/// The version of [`SUMMARY_SYSTEM`], kept with every summary.
pub const SUMMARY_PROMPT_VERSION: &str = "summary-v1";

/// Other names of one person shown at most.
pub const MAX_ALIASES: usize = 10;

/// Characters of one name shown at most.
pub const MAX_NAME_CHARS: usize = 200;

/// One person as a call shows them.
#[derive(Debug, Clone, PartialEq)]
pub struct Card<'a> {
    /// The id the prompt and the answer name the person by.
    pub id: String,
    /// The person as the garden offered them.
    pub person: &'a SummaryPerson,
    lines: String,
}

impl<'a> Card<'a> {
    /// The card of `person` under `id` within `budget` estimated tokens: one `person` line, then
    /// the facts that fit, in their order. `None` when no fact fits.
    #[must_use]
    pub fn new(id: String, person: &'a SummaryPerson, budget: u64) -> Option<Self> {
        let mut lines = person_line(&id, person);
        let mut used = weight(&lines);
        let mut shown = false;
        for line in person.facts.iter().filter_map(fact_line) {
            let size = weight(&line);
            if (used + size).div_ceil(WEIGHT_PER_TOKEN) <= budget {
                lines.push_str(&line);
                used += size;
                shown = true;
            }
        }
        shown.then_some(Self { id, person, lines })
    }

    /// The size of the card's lines in units of [`weight`].
    #[must_use]
    pub fn weight(&self) -> u64 {
        weight(&self.lines)
    }
}

/// The line of `person` under `id`, its keys sorted.
fn person_line(id: &str, person: &SummaryPerson) -> String {
    let aliases: Vec<String> = person
        .aliases
        .iter()
        .take(MAX_ALIASES)
        .map(|alias| cut(alias, MAX_NAME_CHARS))
        .collect();
    let mut pairs = vec![
        ("aliases", Value::from(aliases).to_string()),
        ("id", text(id)),
        ("name", text(&cut(&person.name, MAX_NAME_CHARS))),
    ];
    if person.owner {
        pairs.push(("owner", "true".to_owned()));
    }
    let mut line = object_of(&[("person", object_of(&pairs))]);
    line.push('\n');
    line
}

/// The line of `fact`, its keys sorted; `None` without an id, since no statement could cite it.
fn fact_line(fact: &Fact) -> Option<String> {
    let mut pairs = Vec::with_capacity(5);
    if fact.disputed == Some(true) {
        pairs.push(("disputed", "true".to_owned()));
    }
    pairs.push(("from", text(&date(fact.valid_from))));
    pairs.push(("id", text(fact.fact_id.as_deref()?)));
    pairs.push(("text", text(&cut(&fact.fact, MAX_FACT_CHARS))));
    if let Some(until) = fact.valid_to {
        pairs.push(("until", text(&date(until))));
    }
    let mut line = object_of(&[("fact", object_of(&pairs))]);
    line.push('\n');
    Some(line)
}

/// The prompt of one call on the date `today`: that date, then the lines of each card of
/// `batch`.
#[must_use]
pub fn render(today: &str, batch: &[&Card<'_>]) -> String {
    let mut out = object_of(&[("today", text(today))]);
    out.push('\n');
    for card in batch {
        out.push_str(&card.lines);
    }
    out
}

/// The statements of one item of an answer: only the keys `person` and `statements`, each
/// statement a `text` and the list `facts` of ids; `None` otherwise.
fn statements_of(item: &Map<String, Value>) -> Option<Vec<SummaryStatement>> {
    only(item, &["person", "statements"], "").ok()?;
    let statements = item.get("statements")?.as_array()?;
    statements
        .iter()
        .map(|value| {
            let statement = value.as_object()?;
            only(statement, &["text", "facts"], "").ok()?;
            let ids = statement.get("facts")?.as_array()?;
            Some(SummaryStatement {
                text: statement.get("text")?.as_str()?.trim().to_owned(),
                facts: ids
                    .iter()
                    .map(|id| id.as_str().map(str::to_owned))
                    .collect::<Option<_>>()?,
            })
        })
        .collect()
}

/// The summaries of an answer to `batch`, in its order. The answer is one JSON object
/// `{"people": [...]}`, alone, in a code fence or within prose; each item names one person by
/// `person`. A person named by a defective item, named twice or not named has none; an item
/// naming no person of the batch is ignored.
///
/// # Errors
///
/// [`Malformed`] when the answer holds no such object, or no summary of a person of the batch.
pub fn parse(text: &str, batch: &[&Card<'_>]) -> Result<Vec<SummaryWritten>, Malformed> {
    let root = answer_object(text)?;
    only(&root, &["people"], "answer has keys other than people")?;
    let Some(Value::Array(items)) = root.get("people") else {
        return Err("answer lacks the people list");
    };
    let written: Vec<SummaryWritten> = batch
        .iter()
        .filter_map(|card| {
            let mut named = items.iter().filter_map(Value::as_object).filter(|item| {
                item.get("person").and_then(Value::as_str) == Some(card.id.as_str())
            });
            let (Some(item), None) = (named.next(), named.next()) else {
                return None;
            };
            Some(SummaryWritten {
                entity: card.person.entity.clone(),
                basis: card.person.basis.clone(),
                statements: statements_of(item)?,
            })
        })
        .collect();
    if written.is_empty() {
        return Err("the answer holds no summary");
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::night::spend::estimate_tokens;

    fn person(entity: &str, facts: usize) -> SummaryPerson {
        let facts: Vec<Value> = (0..facts)
            .map(|n| {
                json!({"fact": format!("{entity} keeps {n} bees."), "entity": entity,
                    "valid_from": 1_764_115_200, "source_ref": "msg:1", "score": 0,
                    "fact_id": format!("{entity}-f{n}")})
            })
            .collect();
        serde_json::from_value(json!({"entity": entity, "name": format!("{entity} name"),
            "aliases": [], "aliases_cut": false, "owner": false, "facts": facts,
            "facts_cut": false, "basis": format!("{entity}-basis")}))
        .unwrap()
    }

    #[test]
    fn a_card_shows_the_person_and_their_facts_with_dates_and_marks() {
        let mut ada = person("ada", 2);
        ada.owner = true;
        ada.aliases = vec!["Ada \"the first\"\nExample".to_owned()];
        ada.facts[0].valid_to = Some(1_764_201_600.0);
        ada.facts[1].disputed = Some(true);
        let card = Card::new("p0".to_owned(), &ada, 1_000).unwrap();
        assert_eq!(
            render("2026-01-02", &[&card]).lines().collect::<Vec<_>>(),
            [
                r#"{"today":"2026-01-02"}"#,
                r#"{"person":{"aliases":["Ada \"the first\"\nExample"],"id":"p0","name":"ada name","owner":true}}"#,
                r#"{"fact":{"from":"2025-11-26","id":"ada-f0","text":"ada keeps 0 bees.","until":"2025-11-27"}}"#,
                r#"{"fact":{"disputed":true,"from":"2025-11-26","id":"ada-f1","text":"ada keeps 1 bees."}}"#,
            ]
        );
    }

    #[test]
    fn a_card_keeps_the_facts_that_fit_its_budget_and_is_none_without_one() {
        let mut ada = person("ada", 40);
        ada.facts[1].fact = "x".repeat(MAX_FACT_CHARS);
        let whole = Card::new("p0".to_owned(), &ada, 100_000).unwrap();
        let budget = 200;
        let card = Card::new("p0".to_owned(), &ada, budget).unwrap();
        assert!(estimate_tokens(&card.lines) <= budget);
        assert!(card.lines.contains("ada-f0") && card.lines.contains("ada-f2"));
        assert!(!card.lines.contains("ada-f1\""), "too long for the budget");
        assert!(card.weight() < whole.weight());
        assert_eq!(Card::new("p0".to_owned(), &ada, 20), None);
    }

    #[test]
    fn a_defective_item_costs_only_its_own_person() {
        let (ada, bo) = (person("ada", 1), person("bo", 1));
        let cards = [
            Card::new("p0".to_owned(), &ada, 1_000).unwrap(),
            Card::new("p1".to_owned(), &bo, 1_000).unwrap(),
        ];
        let batch: Vec<&Card> = cards.iter().collect();
        let good = r#"{"person":"p0","statements":[{"text":" Ada keeps bees. ","facts":["f1"]}]}"#;
        for bad in [
            r#"{"person":"p1"}"#,
            r#"{"person":"p1","statements":"Bo keeps bees."}"#,
            r#"{"person":"p1","statements":["Bo keeps bees."]}"#,
            r#"{"person":"p1","statements":[{"text":"Bo keeps bees."}]}"#,
            r#"{"person":"p1","statements":[{"text":"Bo keeps bees.","facts":[1]}]}"#,
            r#"{"person":"p1","statements":[],"note":"x"}"#,
            r#"{"person":"p1","statements":[]},{"person":"p1","statements":[]}"#,
            r#"{"person":"p9","statements":[]}"#,
        ] {
            let answer = format!("Here:\n```json\n{{\"people\":[{bad},{good}]}}\n```");
            assert_eq!(
                parse(&answer, &batch).unwrap(),
                [SummaryWritten {
                    entity: "ada".to_owned(),
                    basis: "ada-basis".to_owned(),
                    statements: vec![SummaryStatement {
                        text: "Ada keeps bees.".to_owned(),
                        facts: vec!["f1".to_owned()],
                    }],
                }],
                "{bad}"
            );
        }
    }

    #[test]
    fn an_answer_without_any_summary_is_malformed() {
        let ada = person("ada", 1);
        let card = Card::new("p0".to_owned(), &ada, 1_000).unwrap();
        for answer in [
            "I cannot tell.",
            r#"{"items":[]}"#,
            r#"{"people":[]}"#,
            r#"{"people":[{"person":"p0"}]}"#,
        ] {
            assert!(parse(answer, &[&card]).is_err(), "{answer}");
        }
    }
}
