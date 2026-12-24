//! The night's ledger of people (ADR-0186 section 8): stage c gives a
//! person a card in the garden only when a fact plainly shows the person matters to the owner or
//! when enough facts about the person gathered; until then their facts wait here, in
//! `people.json` of the state directory, without a card, and every run counts them again at its
//! end. A person's held facts are kept once by their words, so a retelling of the same fact
//! does not count twice. An old statement of a changing state is dated into the past here: a
//! person's by [`age`], the owner's by [`age_owner`].

use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::night::extract::{About, Candidate};
use crate::wire::c7::ProposeRequest;

/// The ledger's file in the state directory.
pub const FILE: &str = "people.json";

/// Years after which a person's preference or state, stated then and with no end given, is
/// dated as having ended: what someone liked in 2012 says nothing of what they like now.
pub const STALE_YEARS: f64 = 2.0;
/// Years in which the confidence of a person's preference or state halves with its age, down to
/// the garden's least accepted confidence, [`LEAST_CONFIDENCE`].
pub const HALF_LIFE_YEARS: f64 = 3.0;
/// The garden edge's default `min_confidence`: an aged fact keeps at least this much, so it is
/// weighed down but not sent to the owner's digest.
pub const LEAST_CONFIDENCE: f64 = 0.6;
/// The least share of word stems two held facts of a person share (of the stems of either), and
/// the least count of them, to be held once: a retelling in other documents of the same fact.
pub const SAME_STEMS: f64 = 0.6;
/// See [`SAME_STEMS`].
pub const SAME_STEMS_LEAST: usize = 4;
/// Characters of a word's stem.
const STEM_CHARS: usize = 5;
/// Seconds of a year.
const YEAR: f64 = 365.25 * 86_400.0;
/// Whole words of an `attribute` that make a fact of the owner lasting whatever its type, looked
/// up before [`CHANGING`]: `birth_city` is lasting.
const LASTING: [&str; 13] = [
    "birth",
    "birthday",
    "birthdate",
    "birthplace",
    "born",
    "name",
    "surname",
    "education",
    "degree",
    "diploma",
    "citizenship",
    "nationality",
    "native",
];
/// Whole words of an `attribute` that make a fact of the owner a changing state whatever its
/// type. With no word of either list the type `preference` or `state` is a changing state, and
/// any other type or none is not.
const CHANGING: [&str; 20] = [
    "city",
    "town",
    "country",
    "address",
    "residence",
    "location",
    "employer",
    "company",
    "workplace",
    "job",
    "position",
    "role",
    "title",
    "occupation",
    "profession",
    "salary",
    "income",
    "status",
    "level",
    "age",
];

/// Every person stage c met.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ledger {
    /// By [`key`] of the name.
    pub people: BTreeMap<String, Person>,
}

/// One person of the ledger.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Person {
    /// The name as the first fact gave it.
    pub name: String,
    /// Whether the person has a card in the garden: their facts go straight to it.
    pub card: bool,
    /// Why the person got a card: `close` or `facts`.
    pub why: Option<String>,
    /// Facts proposed to the garden, by type.
    pub proposed: BTreeMap<String, u64>,
    /// Facts waiting for the card.
    pub held: Vec<Held>,
}

/// A fact waiting for its person's card.
#[derive(Debug, Clone, PartialEq)]
pub struct Held {
    /// What the fact is (a type of [`crate::night::extract::TYPES`]).
    pub topic: String,
    /// Its proposal.
    pub request: ProposeRequest,
}

/// What became of a fact about a person.
#[derive(Debug, Clone, PartialEq)]
pub enum Admitted {
    /// Propose these now: the fact, after the held facts of a person who just got a card.
    Propose(Vec<ProposeRequest>),
    /// Held until the person gets a card.
    Held,
    /// The person's held facts already state it in nearly the same words.
    Repeated,
}

/// The ledger's key of a person's name: lower case, letters and digits, one space between words.
#[must_use]
pub fn key(name: &str) -> String {
    words(name)
}

/// `text` in lower case with every run of other characters than letters and digits one space.
fn words(text: &str) -> String {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

/// The stems of the words of `text`: their first [`STEM_CHARS`] characters, so a word's
/// inflections meet.
fn stems(text: &str) -> std::collections::BTreeSet<String> {
    words(text)
        .split(' ')
        .filter(|w| w.chars().count() > 1)
        .map(|w| w.chars().take(STEM_CHARS).collect())
        .collect()
}

/// The share of the stems of `a` and `b` both hold, of those either holds.
#[allow(clippy::cast_precision_loss, reason = "counts of words")]
fn overlap(a: &std::collections::BTreeSet<String>, b: &std::collections::BTreeSet<String>) -> f64 {
    let both = a.intersection(b).count();
    let either = a.union(b).count();
    if both < SAME_STEMS_LEAST {
        0.0
    } else {
        both as f64 / either as f64
    }
}

impl Ledger {
    /// The ledger of `dir`, empty when it has none.
    ///
    /// # Errors
    /// The file cannot be read or is not a ledger.
    pub fn read(dir: &Path) -> io::Result<Self> {
        let bytes = match std::fs::read(dir.join(FILE)) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e),
        };
        let bad = |why: &str| io::Error::new(io::ErrorKind::InvalidData, why.to_owned());
        let value: Value = serde_json::from_slice(&bytes).map_err(|e| bad(&e.to_string()))?;
        let mut ledger = Self::default();
        let people = value
            .get("people")
            .and_then(Value::as_object)
            .ok_or_else(|| bad("people is not an object"))?;
        for (key, p) in people {
            let text = |k: &str| p.get(k).and_then(Value::as_str).map(str::to_owned);
            let proposed = p
                .get("proposed")
                .and_then(Value::as_object)
                .map(|m| {
                    m.iter()
                        .map(|(k, n)| (k.clone(), n.as_u64().unwrap_or(0)))
                        .collect()
                })
                .unwrap_or_default();
            let mut held = Vec::new();
            for h in p
                .get("held")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let request = h
                    .get("request")
                    .cloned()
                    .and_then(|r| serde_json::from_value(r).ok())
                    .ok_or_else(|| bad("a held fact is no proposal"))?;
                held.push(Held {
                    topic: h
                        .get("topic")
                        .and_then(Value::as_str)
                        .unwrap_or("other")
                        .to_owned(),
                    request,
                });
            }
            ledger.people.insert(
                key.clone(),
                Person {
                    name: text("name").unwrap_or_else(|| key.clone()),
                    card: p.get("card").and_then(Value::as_bool).unwrap_or(false),
                    why: text("why"),
                    proposed,
                    held,
                },
            );
        }
        Ok(ledger)
    }

    /// The ledger as JSON.
    #[must_use]
    pub fn json(&self) -> Value {
        let people: Map<String, Value> = self
            .people
            .iter()
            .map(|(key, p)| {
                let held: Vec<Value> = p
                    .held
                    .iter()
                    .map(|h| {
                        json!({"topic": h.topic,
                            "request": serde_json::to_value(&h.request).unwrap_or(Value::Null)})
                    })
                    .collect();
                (
                    key.clone(),
                    json!({"name": p.name, "card": p.card, "why": p.why,
                        "proposed": p.proposed, "held": held}),
                )
            })
            .collect();
        json!({"version": 1, "people": people})
    }

    /// Writes the ledger to `dir` through a file of its own renamed over the old one.
    ///
    /// # Errors
    /// The file cannot be written.
    pub fn write(&self, dir: &Path) -> io::Result<()> {
        let bytes = serde_json::to_vec_pretty(&self.json()).map_err(io::Error::other)?;
        let tmp = dir.join(format!("{FILE}.tmp"));
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(tmp, dir.join(FILE))
    }

    /// Admits `request`, a fact of type `topic` about the person `name`; `close` when the unit
    /// shows the person matters to the owner. A person with a card takes it at once; a close one
    /// gets a card now and takes their held facts with it; any other waits until
    /// [`Ledger::release`] finds `least` facts held.
    pub fn admit(
        &mut self,
        name: &str,
        topic: &str,
        close: bool,
        request: ProposeRequest,
    ) -> Admitted {
        let person = self.people.entry(key(name)).or_insert_with(|| Person {
            name: name.to_owned(),
            ..Person::default()
        });
        if person.card {
            *person.proposed.entry(topic.to_owned()).or_default() += 1;
            return Admitted::Propose(vec![request]);
        }
        let said = stems(&request.fact);
        if person
            .held
            .iter()
            .any(|h| overlap(&stems(&h.request.fact), &said) >= SAME_STEMS)
        {
            return Admitted::Repeated;
        }
        person.held.push(Held {
            topic: topic.to_owned(),
            request,
        });
        if !close {
            return Admitted::Held;
        }
        person.card = true;
        person.why = Some("close".to_owned());
        Admitted::Propose(take(person))
    }

    /// Gives a card to every person without one who has `least` facts held, and takes their
    /// held facts to propose; the people and their facts.
    pub fn release(&mut self, least: usize) -> Vec<(String, Vec<ProposeRequest>)> {
        let mut out = Vec::new();
        for person in self.people.values_mut() {
            if !person.card && person.held.len() >= least.max(1) {
                person.card = true;
                person.why = Some("facts".to_owned());
                out.push((person.name.clone(), take(person)));
            }
        }
        out
    }

    /// People with a card, and those without one with their held facts.
    #[must_use]
    pub fn counts(&self) -> (u64, u64, u64) {
        let cards = self.people.values().filter(|p| p.card).count() as u64;
        let waiting = self.people.values().filter(|p| !p.card).count() as u64;
        let held = self.people.values().map(|p| p.held.len() as u64).sum();
        (cards, waiting, held)
    }
}

/// The held facts of `person`, now counted as proposed.
fn take(person: &mut Person) -> Vec<ProposeRequest> {
    let held = std::mem::take(&mut person.held);
    held.into_iter()
        .map(|h| {
            *person.proposed.entry(h.topic).or_default() += 1;
            h.request
        })
        .collect()
}

/// The years from `from` to `now`, 0 for a later `from`.
fn years(from: f64, now: f64) -> f64 {
    ((now - from) / YEAR).max(0.0)
}

/// Halves the confidence of `request` every [`HALF_LIFE_YEARS`] of `age` in years, not below
/// [`LEAST_CONFIDENCE`].
fn weigh_down(request: &mut ProposeRequest, age: f64) {
    let confidence = request.confidence.unwrap_or(1.0);
    let aged = confidence * 0.5_f64.powf(age / HALF_LIFE_YEARS);
    request.confidence = Some(aged.max(LEAST_CONFIDENCE).min(confidence));
}

/// Ages `request`, a person's preference or state stated at `stated` (its `valid_from`, else the
/// time of its line), at `now`: it starts when it was stated; one older than [`STALE_YEARS`] with
/// no end given ends [`STALE_YEARS`] after it, so the garden keeps it as history; and its
/// confidence halves every [`HALF_LIFE_YEARS`] of age, not below [`LEAST_CONFIDENCE`]. Whether it
/// was dated into the past.
pub fn age(request: &mut ProposeRequest, stated: Option<f64>, now: f64) -> bool {
    let Some(from) = request.valid_from.or(stated) else {
        return false;
    };
    request.valid_from = Some(from);
    let age = years(from, now);
    weigh_down(request, age);
    if request.valid_to.is_none() && age > STALE_YEARS {
        request.valid_to = Some(from + STALE_YEARS * YEAR);
        return true;
    }
    false
}

/// Whether a fact of the owner with `attribute` and type `topic` is a changing state, by the
/// rule of [`LASTING`] and [`CHANGING`].
fn changes(attribute: Option<&str>, topic: Option<&str>) -> bool {
    let attribute = attribute.map(words).unwrap_or_default();
    let has = |list: &[&str]| attribute.split(' ').any(|word| list.contains(&word));
    !has(&LASTING) && (has(&CHANGING) || matches!(topic, Some("preference" | "state")))
}

/// Ages `request`, the proposal of `candidate`, at `now` when it is a changing state of the owner
/// stated at `stated`, the date of the statement and not of the fact's start. One stated over
/// [`STALE_YEARS`] ago with no end given ends [`STALE_YEARS`] after the statement, or after its
/// start when that is later; its confidence falls as in [`age`]. Any other request stays as it
/// is. Whether it was given an end.
pub fn age_owner(
    candidate: &Candidate,
    request: &mut ProposeRequest,
    stated: Option<f64>,
    now: f64,
) -> bool {
    let changing =
        candidate.about == About::Owner && changes(candidate.attribute.as_deref(), candidate.topic);
    let Some(stated) = stated.filter(|_| changing) else {
        return false;
    };
    let age = years(stated, now);
    weigh_down(request, age);
    if request.valid_to.is_some() || age <= STALE_YEARS {
        return false;
    }
    let from = request.valid_from.unwrap_or(stated);
    request.valid_from = Some(from);
    request.valid_to = Some(from.max(stated) + STALE_YEARS * YEAR);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(fact: &str) -> ProposeRequest {
        serde_json::from_value(serde_json::json!({"fact": fact, "source_ref": "archive:1"}))
            .unwrap()
    }

    #[test]
    fn a_person_gets_a_card_when_close_or_when_enough_facts_gathered() {
        let mut ledger = Ledger::default();
        assert_eq!(
            ledger.admit("Ada Example", "work", false, request("Ada works at Acme.")),
            Admitted::Held
        );
        assert_eq!(
            ledger.admit("ada  example", "work", false, request("Ada works at ACME!")),
            Admitted::Repeated,
            "the same words are held once"
        );
        assert_eq!(
            ledger.admit(
                "Ada Example",
                "work",
                false,
                request("Ada works at Acme, says Bob.")
            ),
            Admitted::Repeated,
            "a retelling in nearly the same words is held once"
        );
        assert_eq!(
            ledger.admit(
                "Eve Example",
                "relation",
                false,
                request("Eve is Bob's sister.")
            ),
            Admitted::Held
        );
        assert_eq!(
            ledger.admit(
                "Eve Example",
                "relation",
                false,
                request("Eve is Cyd's sister.")
            ),
            Admitted::Held,
            "a short fact of another person is no repeat"
        );
        assert_eq!(ledger.release(3), Vec::new());
        ledger.admit(
            "Ada Example",
            "relation",
            false,
            request("Ada is Bo's sister."),
        );
        let released = ledger.release(3);
        assert_eq!(released.len(), 0, "two facts each");
        let released = ledger.release(2);
        assert_eq!(released.len(), 2);
        let released: Vec<_> = released
            .into_iter()
            .filter(|(name, _)| name == "Ada Example")
            .collect();
        assert_eq!(released[0].1.len(), 2);
        assert!(ledger.people["ada example"].card);
        assert_eq!(
            ledger.admit("Ada Example", "work", false, request("Ada left Acme.")),
            Admitted::Propose(vec![request("Ada left Acme.")])
        );
        let Admitted::Propose(both) = ledger.admit(
            "Bo Example",
            "relation",
            true,
            request("Bo is the owner's brother."),
        ) else {
            panic!("a close person gets a card at once");
        };
        assert_eq!(both.len(), 1);
        assert_eq!(ledger.counts(), (3, 0, 0));
        assert_eq!(ledger.people["ada example"].proposed["work"], 2);
    }

    #[test]
    fn the_ledger_reads_back_what_it_wrote() {
        let dir = std::env::temp_dir().join(format!("people-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(Ledger::read(&dir).unwrap(), Ledger::default());
        let mut ledger = Ledger::default();
        ledger.admit("Ada Example", "work", false, request("Ada works at Acme."));
        ledger.admit(
            "Bo Example",
            "relation",
            true,
            request("Bo is the owner's brother."),
        );
        ledger.write(&dir).unwrap();
        assert_eq!(Ledger::read(&dir).unwrap(), ledger);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_old_preference_is_dated_into_the_past_and_weighed_down() {
        let now = 1_800_000_000.0;
        let mut old = request("Ada loves eclairs.");
        old.confidence = Some(0.9);
        let stated = now - 14.0 * YEAR;
        assert!(age(&mut old, Some(stated), now));
        assert_eq!(old.valid_from, Some(stated));
        assert_eq!(old.valid_to, Some(stated + STALE_YEARS * YEAR));
        assert_eq!(old.confidence, Some(LEAST_CONFIDENCE));
        let mut fresh = request("Ada loves tea.");
        fresh.confidence = Some(0.9);
        assert!(!age(&mut fresh, Some(now - 0.5 * YEAR), now));
        assert_eq!(fresh.valid_to, None);
        let c = fresh.confidence.unwrap();
        assert!(c < 0.9 && c > 0.8, "{c}");
    }

    #[test]
    fn the_words_of_an_attribute_then_the_type_tell_a_changing_state_of_the_owner() {
        for (attribute, topic, changing) in [
            (Some("birthday"), Some("state"), false),
            (Some("birth_city"), Some("place"), false),
            (Some("full_name"), Some("preference"), false),
            (Some("education_level"), None, false),
            (Some("citizenship"), Some("state"), false),
            (Some("home_city"), Some("place"), true),
            (Some("employer"), Some("work"), true),
            (Some("Job-Role"), None, true),
            (Some("english_level"), Some("other"), true),
            (Some("capacity"), Some("other"), false),
            (Some("favourite_tea"), Some("preference"), true),
            (Some("partner"), Some("relation"), false),
            (None, Some("state"), true),
            (None, Some("milestone"), false),
            (None, None, false),
        ] {
            assert_eq!(
                changes(attribute, topic),
                changing,
                "{attribute:?} {topic:?}"
            );
        }
    }

    /// The first candidate of a stage c answer about `about` with `attribute`.
    fn candidate(about: &str, attribute: &str) -> Candidate {
        let answer = json!({"summary": "Work.", "candidates": [{"entity": "Ada Example",
            "kind": "person", "fact": "Works at Acme.", "message": 1, "attribute": attribute,
            "about": about}]});
        crate::night::extract::parse_history(&answer.to_string(), 1)
            .unwrap()
            .candidates
            .remove(0)
    }

    /// `[valid_from, valid_to]` that [`age_owner`] leaves an employer of the owner with, given
    /// `span` and stated at `stated`, and whether it gave the end; all in years from now.
    fn employed(span: [Option<f64>; 2], stated: f64) -> ([Option<f64>; 2], bool) {
        let now = 1_800_000_000.0;
        let mut work = request("The owner works at Acme.");
        [work.valid_from, work.valid_to] = span.map(|at| at.map(|years| now + years * YEAR));
        let aged = age_owner(
            &candidate("owner", "employer"),
            &mut work,
            Some(now + stated * YEAR),
            now,
        );
        let years = |at: Option<f64>| at.map(|at| ((at - now) / YEAR * 100.0).round() / 100.0);
        ([years(work.valid_from), years(work.valid_to)], aged)
    }

    #[test]
    fn a_changing_state_of_the_owner_ends_two_years_after_its_statement() {
        for (span, stated, left, aged) in [
            ([Some(-7.0), None], -0.1, [Some(-7.0), None], false),
            ([Some(-7.0), None], -4.0, [Some(-7.0), Some(-2.0)], true),
            ([None, None], -4.0, [Some(-4.0), Some(-2.0)], true),
            ([None, None], -1.0, [None, None], false),
            ([Some(-1.0), None], -4.0, [Some(-1.0), Some(1.0)], true),
            ([None, Some(-3.5)], -4.0, [None, Some(-3.5)], false),
            (
                [Some(-7.0), Some(3.0)],
                -4.0,
                [Some(-7.0), Some(3.0)],
                false,
            ),
        ] {
            assert_eq!(
                employed(span, stated),
                (left, aged),
                "{span:?} stated at {stated}"
            );
        }
    }

    #[test]
    fn only_a_changing_state_of_the_owner_with_a_known_statement_is_weighed_down() {
        let now = 1_800_000_000.0;
        let old = Some(now - 14.0 * YEAR);
        for (about, attribute, stated, confidence) in [
            ("owner", "employer", old, LEAST_CONFIDENCE),
            ("owner", "employer", None, 0.9),
            ("owner", "birthday", old, 0.9),
            ("person", "employer", old, 0.9),
        ] {
            let mut fact = request("Works at Acme.");
            fact.confidence = Some(0.9);
            let aged = age_owner(&candidate(about, attribute), &mut fact, stated, now);
            assert_eq!(aged, fact.valid_to.is_some());
            assert_eq!(
                fact.confidence,
                Some(confidence),
                "{about} {attribute} {stated:?}"
            );
        }
    }
}
