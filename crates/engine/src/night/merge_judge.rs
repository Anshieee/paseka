//! The "same entity?" judge of the night: pairs of garden entities that may be one, rendered as
//! JSON lines under the system prompt `merge_judge.txt`, and the reading of the model's answer,
//! pair by pair, into `same`, `different` or `unsure` with a reason.

use serde_json::Value;

use crate::night::extract::{Malformed, only};
use crate::night::judge::{MAX_NOTE_CHARS, answer_object, cut, date, object_of, text};
use crate::night::spend::{pack, weight};
use crate::sort;

/// The system prompt of the merge judge.
pub const MERGE_SYSTEM: &str = include_str!("merge_judge.txt");

/// The version of [`MERGE_SYSTEM`], kept with every verdict.
pub const MERGE_PROMPT_VERSION: &str = "merge-v1";

/// Pairs per call of stage e.
pub const MERGE_BATCH: usize = 10;

/// Facts of one side shown at most, the newest.
pub const MAX_FACTS_PER_SIDE: usize = 20;

/// Two entities of one kind that may be one.
#[derive(Debug, Clone, PartialEq)]
pub struct Pair {
    /// The pair's id, unique within a batch; the answer names the pair by it.
    pub id: String,
    /// The kind of both entities.
    pub kind: String,
    /// The first entity.
    pub a: Side,
    /// The second entity.
    pub b: Side,
}

/// One entity of a pair.
#[derive(Debug, Clone, PartialEq)]
pub struct Side {
    /// The entity's id.
    pub entity: String,
    /// The entity's name.
    pub name: String,
    /// The entity's other names.
    pub aliases: Vec<String>,
    /// The entity's facts, in any order.
    pub facts: Vec<SideFact>,
}

/// One fact of a side.
#[derive(Debug, Clone, PartialEq)]
pub struct SideFact {
    /// The fact's text.
    pub text: String,
    /// The Unix time the fact holds from.
    pub valid_from: f64,
}

/// The fields of a side line, keys sorted, its newest [`MAX_FACTS_PER_SIDE`] facts first.
fn side_line(side: &Side) -> String {
    let mut facts: Vec<&SideFact> = side.facts.iter().collect();
    sort::sort_by(&mut facts, |x, y| y.valid_from.total_cmp(&x.valid_from));
    let facts: Vec<String> = facts
        .iter()
        .take(MAX_FACTS_PER_SIDE)
        .map(|f| {
            object_of(&[
                ("text", text(&f.text)),
                ("valid_from", text(&date(f.valid_from))),
            ])
        })
        .collect();
    object_of(&[
        ("aliases", Value::from(side.aliases.clone()).to_string()),
        ("entity", text(&side.entity)),
        ("facts", format!("[{}]", facts.join(","))),
        ("name", text(&side.name)),
    ])
}

/// The prompt of one call: per pair in the batch's order, one `pair` line, then its sides as
/// an `a` and a `b` line.
#[must_use]
pub fn render(batch: &[&Pair]) -> String {
    let mut out = String::new();
    for pair in batch {
        for (key, body) in [
            (
                "pair",
                object_of(&[("id", text(&pair.id)), ("kind", text(&pair.kind))]),
            ),
            ("a", side_line(&pair.a)),
            ("b", side_line(&pair.b)),
        ] {
            out.push_str(&object_of(&[(key, body)]));
            out.push('\n');
        }
    }
    out
}

/// The calls of `pairs` in their order: at most `per_call` pairs and `budget` estimated prompt
/// tokens per call. A pair alone over the budget still gets its own call.
#[must_use]
pub fn batches(pairs: &[Pair], per_call: usize, budget: u64) -> Vec<Vec<&Pair>> {
    pack(pairs, per_call, budget, |pair| weight(&render(&[pair])))
}

/// The model's decision on one pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// One entity.
    Same,
    /// Two entities.
    Different,
    /// The facts do not tell.
    Unsure,
}

/// The decision on one pair of a batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    /// The pair's id.
    pub pair: String,
    /// The decision.
    pub decision: Decision,
    /// Why, cut at [`MAX_NOTE_CHARS`].
    pub reason: String,
}

/// What [`parse`] reads from an answer: the decided pairs and how many of the batch it left
/// undecided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeAnswer {
    /// The decided pairs, in the batch's order.
    pub verdicts: Vec<Verdict>,
    /// Pairs of the batch left undecided: named by no well-formed item, by a defective one, or
    /// twice.
    pub dropped: u64,
}

/// The decision and reason of one item: only the keys `pair`, `decision` and `reason`, a known
/// decision and a reason that is non-blank text; `None` otherwise.
fn decision_of(item: &serde_json::Map<String, Value>) -> Option<(Decision, String)> {
    only(item, &["pair", "decision", "reason"], "").ok()?;
    let decision = match item.get("decision").and_then(Value::as_str) {
        Some("same") => Decision::Same,
        Some("different") => Decision::Different,
        Some("unsure") => Decision::Unsure,
        _ => return None,
    };
    let reason = item.get("reason").and_then(Value::as_str)?.trim();
    if reason.is_empty() {
        return None;
    }
    Some((decision, cut(reason, MAX_NOTE_CHARS)))
}

/// The verdicts of an answer to `batch`. The answer is one JSON object `{"items": [...]}`,
/// alone, in a code fence or within prose; each item names one pair by `pair`. A pair named by
/// a defective item (see `decision_of`), named twice, or not named stays undecided; an item
/// naming no pair of the batch is ignored.
///
/// # Errors
///
/// [`Malformed`] when the answer holds no such object, or decides no pair of the batch.
pub fn parse(text: &str, batch: &[&Pair]) -> Result<MergeAnswer, Malformed> {
    let root = answer_object(text)?;
    only(&root, &["items"], "answer has keys other than items")?;
    let Some(Value::Array(items)) = root.get("items") else {
        return Err("answer lacks the items list");
    };
    let mut decided: Vec<Option<(Decision, String)>> = vec![None; batch.len()];
    let mut named = vec![false; batch.len()];
    let mut defective = vec![false; batch.len()];
    for value in items {
        let Value::Object(item) = value else { continue };
        let Some(Value::String(id)) = item.get("pair") else {
            continue;
        };
        let Some(at) = batch.iter().position(|p| &p.id == id) else {
            continue;
        };
        if std::mem::replace(&mut named[at], true) {
            defective[at] = true;
            continue;
        }
        match decision_of(item) {
            Some(read) => decided[at] = Some(read),
            None => defective[at] = true,
        }
    }
    let verdicts: Vec<Verdict> = batch
        .iter()
        .zip(decided)
        .zip(defective)
        .filter_map(|((pair, read), bad)| {
            let (decision, reason) = read.filter(|_| !bad)?;
            Some(Verdict {
                pair: pair.id.clone(),
                decision,
                reason,
            })
        })
        .collect();
    if verdicts.is_empty() {
        return Err("the answer decides no pair");
    }
    Ok(MergeAnswer {
        dropped: (batch.len() - verdicts.len()) as u64,
        verdicts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::night::spend::estimate_tokens;

    const DAY: f64 = 86_400.0;
    const START: f64 = 1_764_115_200.0;

    #[allow(clippy::cast_precision_loss)]
    fn side(entity: &str, facts: usize) -> Side {
        Side {
            entity: entity.into(),
            name: format!("{entity} name"),
            aliases: vec![format!("{entity} alias")],
            facts: (0..facts)
                .map(|n| SideFact {
                    text: format!("{entity} fact {n}"),
                    valid_from: START + n as f64 * DAY,
                })
                .collect(),
        }
    }

    fn pair(id: &str) -> Pair {
        Pair {
            id: id.into(),
            kind: "person".into(),
            a: side(&format!("{id}a"), 1),
            b: side(&format!("{id}b"), 2),
        }
    }

    #[test]
    fn the_prompt_names_each_pair_once_with_both_sides_in_a_fixed_key_order() {
        let p1 = pair("p1");
        let mut p2 = pair("p2");
        p2.b = side("p2b", 25);
        let prompt = render(&[&p1, &p2]);
        let lines: Vec<&str> = prompt.lines().collect();
        assert_eq!(
            lines[..3],
            [
                r#"{"pair":{"id":"p1","kind":"person"}}"#,
                r#"{"a":{"aliases":["p1a alias"],"entity":"p1a","facts":[{"text":"p1a fact 0","valid_from":"2025-11-26"}],"name":"p1a name"}}"#,
                r#"{"b":{"aliases":["p1b alias"],"entity":"p1b","facts":[{"text":"p1b fact 1","valid_from":"2025-11-27"},{"text":"p1b fact 0","valid_from":"2025-11-26"}],"name":"p1b name"}}"#,
            ]
        );
        let keys: Vec<String> = lines
            .iter()
            .map(|l| {
                let v: Value = serde_json::from_str(l).unwrap();
                v.as_object().unwrap().keys().next().unwrap().clone()
            })
            .collect();
        assert_eq!(keys, ["pair", "a", "b", "pair", "a", "b"]);
        let b: Value = serde_json::from_str(lines[5]).unwrap();
        let facts = b["b"]["facts"].as_array().unwrap();
        assert_eq!(facts.len(), MAX_FACTS_PER_SIDE);
        assert_eq!(facts[0]["text"], "p2b fact 24", "newest first");
        assert_eq!(facts[MAX_FACTS_PER_SIDE - 1]["text"], "p2b fact 5");
    }

    #[test]
    fn batches_respect_the_pair_count_and_the_budget() {
        let pairs: Vec<Pair> = (1..=5).map(|n| pair(&format!("p{n}"))).collect();
        let ids = |calls: Vec<Vec<&Pair>>| -> Vec<Vec<String>> {
            calls
                .iter()
                .map(|c| c.iter().map(|p| p.id.clone()).collect())
                .collect()
        };
        assert_eq!(
            ids(batches(&pairs, 25, 100_000)),
            [vec!["p1", "p2", "p3", "p4", "p5"]]
        );
        assert_eq!(
            ids(batches(&pairs, 2, 100_000)),
            [vec!["p1", "p2"], vec!["p3", "p4"], vec!["p5"]]
        );
        let two = estimate_tokens(&render(&[&pairs[0], &pairs[1]]));
        assert_eq!(
            ids(batches(&pairs, 25, two)),
            [vec!["p1", "p2"], vec!["p3", "p4"], vec!["p5"]]
        );
        assert_eq!(
            ids(batches(&pairs, 25, 1)),
            [vec!["p1"], vec!["p2"], vec!["p3"], vec!["p4"], vec!["p5"]],
            "a pair over the budget still gets its own call"
        );
    }

    #[test]
    fn a_well_formed_answer_yields_every_decision_with_its_reason_in_batch_order() {
        let (p1, p2, p3) = (pair("p1"), pair("p2"), pair("p3"));
        let batch = [&p1, &p2, &p3];
        let answer = r#"{"items":[
            {"pair":"p3","decision":"unsure","reason":"only the name matches"},
            {"pair":"p1","decision":"same","reason":" one sister in Riga "},
            {"pair":"p2","decision":"different","reason":"two employers in one year"}]}"#;
        let read = parse(answer, &batch).unwrap();
        assert_eq!(read.dropped, 0);
        assert_eq!(
            read.verdicts,
            [
                Verdict {
                    pair: "p1".into(),
                    decision: Decision::Same,
                    reason: "one sister in Riga".into(),
                },
                Verdict {
                    pair: "p2".into(),
                    decision: Decision::Different,
                    reason: "two employers in one year".into(),
                },
                Verdict {
                    pair: "p3".into(),
                    decision: Decision::Unsure,
                    reason: "only the name matches".into(),
                },
            ]
        );
    }

    #[test]
    fn a_long_reason_is_cut() {
        let p1 = pair("p1");
        let answer = format!(
            r#"{{"items":[{{"pair":"p1","decision":"same","reason":"{}"}}]}}"#,
            "x".repeat(600)
        );
        let read = parse(&answer, &[&p1]).unwrap();
        assert_eq!(read.verdicts[0].reason.chars().count(), MAX_NOTE_CHARS);
    }

    /// The pairs `parse` decides, by id, and how many it left.
    fn decided(answer: &str, batch: &[&Pair]) -> (Vec<String>, u64) {
        let read = parse(answer, batch).unwrap();
        let ids = read.verdicts.iter().map(|v| v.pair.clone()).collect();
        (ids, read.dropped)
    }

    #[test]
    fn a_defective_item_leaves_only_its_own_pair_undecided() {
        let (p1, p2) = (pair("p1"), pair("p2"));
        let batch = [&p1, &p2];
        let ok = r#"{"pair":"p1","decision":"same","reason":"one person"}"#;
        for (bad, why) in [
            (
                r#"{"pair":"p2","decision":"maybe","reason":"x"}"#,
                "an unknown decision",
            ),
            (r#"{"pair":"p2","reason":"x"}"#, "no decision"),
            (r#"{"pair":"p2","decision":"same"}"#, "no reason"),
            (
                r#"{"pair":"p2","decision":"same","reason":"  "}"#,
                "a blank reason",
            ),
            (
                r#"{"pair":"p2","decision":"same","reason":7}"#,
                "a reason that is no text",
            ),
            (
                r#"{"pair":"p2","decision":"same","reason":"x","note":"y"}"#,
                "another key",
            ),
        ] {
            let answer = format!(r#"{{"items":[{ok},{bad}]}}"#);
            assert_eq!(
                decided(&answer, &batch),
                (vec!["p1".to_owned()], 1),
                "{why}"
            );
            let answer = format!(r#"{{"items":[{bad},{ok}]}}"#);
            assert_eq!(decided(&answer, &batch).1, 1, "{why}, first");
        }
    }

    #[test]
    fn a_pair_left_out_or_named_twice_is_undecided_and_an_unknown_id_is_ignored() {
        let (p1, p2) = (pair("p1"), pair("p2"));
        let batch = [&p1, &p2];
        let ok = r#"{"pair":"p1","decision":"different","reason":"two ages"}"#;
        let p2_same = r#"{"pair":"p2","decision":"same","reason":"one person"}"#;
        assert_eq!(
            decided(&format!(r#"{{"items":[{ok}]}}"#), &batch),
            (vec!["p1".to_owned()], 1),
            "a pair left out"
        );
        assert_eq!(
            decided(
                &format!(
                    r#"{{"items":[{ok},{p2_same},{{"pair":"p2","decision":"unsure","reason":"x"}}]}}"#
                ),
                &batch
            ),
            (vec!["p1".to_owned()], 1),
            "a pair named twice"
        );
        assert_eq!(
            decided(
                &format!(
                    r#"{{"items":[{{"pair":"p9","decision":"same","reason":"x"}},{ok},"p2",{{"pair":2}},{p2_same}]}}"#
                ),
                &batch
            ),
            (vec!["p1".to_owned(), "p2".to_owned()], 0),
            "an unknown id or a stray value"
        );
    }

    #[test]
    fn the_object_is_found_in_a_fence_or_prose() {
        let p1 = pair("p1");
        let body = r#"{"items":[{"pair":"p1","decision":"unsure","reason":"few facts"}]}"#;
        for answer in [
            format!("```json\n{body}\n```"),
            format!("Here are the decisions:\n```json\n{body}\n```\nDone."),
            format!("Sure. {body} Hope this helps."),
        ] {
            assert_eq!(
                decided(&answer, &[&p1]),
                (vec!["p1".to_owned()], 0),
                "{answer}"
            );
        }
    }

    #[test]
    fn an_answer_that_decides_nothing_is_malformed() {
        let (p1, p2) = (pair("p1"), pair("p2"));
        let batch = [&p1, &p2];
        for (answer, why) in [
            ("not json", "not json"),
            ("I cannot tell.", "prose only"),
            (r#"{"items":[]}"#, "no item"),
            (r#"{"items":[],"extra":1}"#, "an unknown top key"),
            (
                r#"{"items":[{"pair":"p9","decision":"same","reason":"x"}]}"#,
                "only an unknown id",
            ),
            (
                r#"{"items":[{"pair":"p1","decision":"same"},{"pair":"p2","decision":"yes","reason":"x"}]}"#,
                "every item defective",
            ),
        ] {
            assert!(parse(answer, &batch).is_err(), "{why}");
        }
    }
}
