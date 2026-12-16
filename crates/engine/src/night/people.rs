//! The night's ledger of people (ADR-0186 section 8): stage c over the whole archive gives a
//! person a card in the garden only when a fact plainly shows the person matters to the owner or
//! when enough facts about the person gathered; until then their facts wait here, in
//! `people.json` of the state directory, without a card, and every run counts them again at its
//! end. A person's held facts are kept once by their words, so a retelling of the same fact
//! does not count twice.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use serde_json::{Map, Value, json};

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

/// Every person stage c met.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ledger {
    /// By [`key`] of the name.
    pub people: BTreeMap<String, Person>,
    /// Facts of this run that left their slot because their card already had one in it (not
    /// written).
    pub unslotted: u64,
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
    /// The texts of the facts proposed to the person's card: a new fact these state in nearly
    /// the same words is a repeat within the dossier, never proposed (ADR-0186 section 8).
    pub said: Vec<String>,
    /// The slots ([`SLOTS`]) of the facts proposed to the card: a later fact of one of them
    /// goes to the judge without its slot (ADR-0186 section 8).
    pub slots: Vec<String>,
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
    /// The person has a card whose facts already state it in nearly the same words.
    Restated,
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
                    said: strings(p, "said"),
                    slots: strings(p, "slots"),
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
                        "proposed": p.proposed, "held": held, "said": p.said, "slots": p.slots}),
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
            if restates(&person.said, &request.fact) {
                return Admitted::Restated;
            }
            let mut request = request;
            self.unslotted += u64::from(slot_once(person, &mut request));
            *person.proposed.entry(topic.to_owned()).or_default() += 1;
            person.said.push(request.fact.clone());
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
        let (requests, unslotted) = take(person);
        self.unslotted += unslotted;
        Admitted::Propose(requests)
    }

    /// Gives a card to every person without one who has `least` facts held, and takes their
    /// held facts to propose; the people and their facts.
    pub fn release(&mut self, least: usize) -> Vec<(String, Vec<ProposeRequest>)> {
        let mut out = Vec::new();
        for person in self.people.values_mut() {
            if !person.card && person.held.len() >= least.max(1) {
                person.card = true;
                person.why = Some("facts".to_owned());
                let (requests, unslotted) = take(person);
                self.unslotted += unslotted;
                out.push((person.name.clone(), requests));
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

/// The held facts of `person`, now counted as proposed and said to the card, and how many of
/// them left their slot ([`slot_once`]).
fn take(person: &mut Person) -> (Vec<ProposeRequest>, u64) {
    let held = std::mem::take(&mut person.held);
    let mut unslotted = 0;
    let requests = held
        .into_iter()
        .map(|h| {
            let mut request = h.request;
            unslotted += u64::from(slot_once(person, &mut request));
            *person.proposed.entry(h.topic).or_default() += 1;
            person.said.push(request.fact.clone());
            request
        })
        .collect();
    (requests, unslotted)
}

/// Keeps `request`'s slot when it is the first of that slot `person`'s card takes; a later one
/// leaves it, so the garden puts it in the judge's queue (a fact with an attribute never goes
/// there) and the judge tells a retelling of the same state (a duplicate) from a change (a
/// supersede). Without this, a retold state in other words closes the earlier one and both stay
/// in the dossier, one as history (ADR-0186 section 8). Whether the request left its slot.
fn slot_once(person: &mut Person, request: &mut ProposeRequest) -> bool {
    let Some(slot) = request
        .attribute
        .as_deref()
        .filter(|a| SLOTS.contains(a))
        .map(str::to_owned)
    else {
        return false;
    };
    if person.slots.contains(&slot) {
        request.attribute = None;
        return true;
    }
    person.slots.push(slot);
    false
}

/// The strings of the array `name` of a ledger entry.
fn strings(entry: &Value, name: &str) -> Vec<String> {
    entry
        .get(name)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// Whether one of `said` states `fact` in nearly the same words: the stem rule of the held facts
/// ([`SAME_STEMS`] of the stems, at least [`SAME_STEMS_LEAST`]).
#[must_use]
pub fn restates(said: &[String], fact: &str) -> bool {
    let new = stems(fact);
    said.iter()
        .any(|old| overlap(&stems(old), &new) >= SAME_STEMS)
}

/// Whether the garden's entity `id` is the person `name`: the id is the slug of the name, with
/// `-2`, `-3`, ... for a second entity of the same name.
#[must_use]
pub fn is_entity_of(id: &str, name: &str) -> bool {
    let id = match id.rsplit_once('-') {
        Some((base, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => base,
        _ => id,
    };
    words(id) == key(name)
}

/// The slots of a person's or the owner's state (ADR-0186 section 8): where they live, study and
/// work, and whom they are with. A fact of a slot is proposed as that single-valued attribute,
/// so the garden closes the older state of the same slot with the newer one (the older gets a
/// `valid_to` and goes to history) instead of keeping both current.
pub const SLOTS: [&str; 4] = ["residence", "study", "work", "relationship"];

/// The attributes the model writes for each slot, in the order of [`SLOTS`].
const SLOT_ATTRIBUTES: [&[&str]; 4] = [
    &[
        "residence",
        "home_city",
        "city",
        "home",
        "home_country",
        "country",
        "location",
        "lives_in",
        "living_in",
        "current_city",
        "city_of_residence",
        "place_of_residence",
        "country_of_residence",
        "living_place",
    ],
    &[
        "study",
        "studies",
        "studying",
        "school",
        "university",
        "education",
        "faculty",
        "program",
        "degree_program",
        "study_program",
        "studies_at",
    ],
    &[
        "work",
        "employer",
        "job",
        "workplace",
        "company",
        "position",
        "occupation",
        "job_title",
        "current_job",
        "employment",
        "works_at",
    ],
    &[
        "relationship",
        "relationship_status",
        "partner",
        "spouse",
        "marital_status",
        "girlfriend",
        "boyfriend",
        "husband",
        "wife",
        "dating",
    ],
];

/// The English words of a state's text that put it in a slot when the model gave no attribute,
/// lower case, in the order of [`SLOTS`]; the Russian ones are in `slots.ru.txt`, a slot and its
/// words a line. A move is an event, not a state: its words put nothing in a slot.
const SLOT_WORDS_EN: [&[&str]; 4] = [
    &["lives in", "living in"],
    &["studies at", "studying at", "is a student at"],
    &["works at", "works for", "started working at"],
    &["is dating", "married to", "broke up with"],
];
/// See [`SLOT_WORDS_EN`].
const SLOT_WORDS_RU: &str = include_str!("slots.ru.txt");

/// Whether `text`, as [`words`] with a space at either end, holds the words of `phrase`.
fn says(text: &str, phrase: &str) -> bool {
    let phrase = words(phrase);
    !phrase.is_empty() && text.contains(&format!(" {phrase} "))
}

/// Whether a fact of `topic` is an event of a life, a milestone or an event (a move, a wedding,
/// a new job): it happened on its day and stays true, so it takes no slot and closes no state
/// (ADR-0186 section 8).
fn is_event(topic: Option<&str>) -> bool {
    topic.is_some_and(|t| matches!(t, "milestone" | "event"))
}

/// The slot of a fact about the owner or a person: by its `attribute` when that names one, else,
/// for a state, work, place or relation without an attribute, by its words; `None` for a
/// milestone or an event ([`is_event`]) and for any other fact.
#[must_use]
pub fn slot(attribute: Option<&str>, topic: Option<&str>, fact: &str) -> Option<&'static str> {
    if is_event(topic) {
        return None;
    }
    if let Some(attribute) = attribute {
        let attribute = attribute.trim().to_lowercase();
        return SLOT_ATTRIBUTES
            .iter()
            .position(|names| names.contains(&attribute.as_str()))
            .map(|n| SLOTS[n]);
    }
    if !topic.is_some_and(|t| matches!(t, "state" | "work" | "place" | "relation")) {
        return None;
    }
    let text = format!(" {} ", words(fact));
    if let Some(n) = SLOT_WORDS_EN
        .iter()
        .position(|phrases| phrases.iter().any(|p| says(&text, p)))
    {
        return Some(SLOTS[n]);
    }
    SLOT_WORDS_RU.lines().find_map(|line| {
        let (slot, phrase) = line.split_once('\t')?;
        let slot = SLOTS.iter().find(|s| **s == slot.trim())?;
        says(&text, phrase).then_some(*slot)
    })
}

/// The attribute a fact about the owner or a person is proposed with: its [`slot`], else the
/// model's attribute; a milestone or an event ([`is_event`]) drops an attribute that names a
/// slot, so a move ("moved to Bishkek in March 2022") stays a milestone and closes no residence.
#[must_use]
pub fn attribute(attribute: Option<&str>, topic: Option<&str>, fact: &str) -> Option<String> {
    if let Some(slot) = slot(attribute, topic, fact) {
        return Some(slot.to_owned());
    }
    let attribute = attribute?;
    let names_slot = SLOT_ATTRIBUTES
        .iter()
        .any(|names| names.contains(&attribute.trim().to_lowercase().as_str()));
    (!(names_slot && is_event(topic))).then(|| attribute.to_owned())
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
    let years = ((now - from) / YEAR).max(0.0);
    let confidence = request.confidence.unwrap_or(1.0);
    let aged = confidence * 0.5_f64.powf(years / HALF_LIFE_YEARS);
    request.confidence = Some(aged.max(LEAST_CONFIDENCE).min(confidence));
    if request.valid_to.is_none() && years > STALE_YEARS {
        request.valid_to = Some(from + STALE_YEARS * YEAR);
        return true;
    }
    false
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
    fn states_of_a_slot_are_put_on_it_by_attribute_or_by_their_words() {
        assert_eq!(slot(Some("home_city"), None, "x"), Some("residence"));
        assert_eq!(slot(Some("Employer"), None, "x"), Some("work"));
        assert_eq!(slot(Some("university"), None, "x"), Some("study"));
        assert_eq!(slot(Some("partner"), None, "x"), Some("relationship"));
        assert_eq!(slot(Some("birthday"), None, "Ada lives in Turin."), None);
        assert_eq!(
            slot(None, Some("relation"), "Ada is dating Bo."),
            Some("relationship")
        );
        assert_eq!(slot(None, Some("work"), "Ada works at Acme."), Some("work"));
        assert_eq!(
            slot(None, Some("state"), "Ada now lives in Riga, Latvia."),
            Some("residence")
        );
        assert_eq!(
            slot(None, Some("state"), "Ada outlives in X."),
            None,
            "whole words only"
        );
        assert_eq!(
            slot(None, Some("preference"), "Ada lives in her garden."),
            None,
            "a preference is no state"
        );
        assert_eq!(slot(None, Some("event"), "Ada moved to Riga."), None);
        assert_eq!(slot(None, None, "Ada lives in Riga."), None);
    }

    /// A move is a milestone of its day: it takes no slot, by its words or by the attribute the
    /// model gave it, so it closes no residence and stays in search as it was told.
    #[test]
    fn a_move_is_a_milestone_without_a_slot() {
        let moved = "Ada moved to Bishkek in March 2022.";
        assert_eq!(slot(None, Some("milestone"), moved), None);
        assert_eq!(slot(None, Some("state"), moved), None, "a move is no state");
        assert_eq!(slot(Some("residence"), Some("milestone"), moved), None);
        assert_eq!(attribute(Some("residence"), Some("milestone"), moved), None);
        assert_eq!(attribute(Some("home_city"), Some("event"), moved), None);
        assert_eq!(
            attribute(
                Some("birthday"),
                Some("milestone"),
                "Ada was born on 1 May 1990."
            ),
            Some("birthday".to_owned()),
            "an attribute of no slot stays"
        );
        assert_eq!(
            attribute(Some("city"), Some("state"), "Ada lives in Bishkek."),
            Some("residence".to_owned())
        );
        assert_eq!(
            attribute(None, Some("state"), "Ada lives in Bishkek."),
            Some("residence".to_owned())
        );
    }

    #[test]
    fn a_later_fact_of_a_slot_the_card_has_goes_to_the_judge_without_its_slot() {
        let slotted = |fact: &str, slot: &str| {
            let mut r = request(fact);
            r.attribute = Some(slot.to_owned());
            r
        };
        let mut ledger = Ledger::default();
        // Held until the card: two facts of one slot and one of another.
        let turin = slotted("Cy Example moved to Turin in 2021.", "residence");
        let turin_again = slotted("Cy Example has lived in Turin since 2021.", "residence");
        let acme = slotted("Cy Example works at Acme.", "work");
        assert_eq!(
            ledger.admit("Cy Example", "state", false, turin.clone()),
            Admitted::Held
        );
        assert_eq!(
            ledger.admit("Cy Example", "state", false, turin_again.clone()),
            Admitted::Held
        );
        let Admitted::Propose(first) = ledger.admit("Cy Example", "work", true, acme.clone())
        else {
            panic!("a close person gets a card")
        };
        let mut unslotted_again = turin_again.clone();
        unslotted_again.attribute = None;
        assert_eq!(
            first,
            [turin, unslotted_again, acme],
            "the first fact of a slot keeps it, the next one leaves it"
        );
        // On the card: a move to another city leaves the slot too, for the judge to supersede.
        let milan = slotted("Cy Example moved to Milan in 2024.", "residence");
        let Admitted::Propose(next) = ledger.admit("Cy Example", "state", false, milan.clone())
        else {
            panic!("a card takes the fact")
        };
        assert_eq!(next[0].attribute, None);
        assert_eq!(ledger.unslotted, 2);
        // A slot of another person, and an attribute that is no slot, stay.
        let other = slotted("Di Example lives in Oslo.", "residence");
        let Admitted::Propose(own) = ledger.admit("Di Example", "state", true, other.clone())
        else {
            panic!("a close person gets a card")
        };
        assert_eq!(own, [other]);
        let back = {
            let dir = std::env::temp_dir().join(format!("people-slots-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            ledger.write(&dir).unwrap();
            let read = Ledger::read(&dir).unwrap();
            std::fs::remove_dir_all(&dir).unwrap();
            read
        };
        assert_eq!(back.people, ledger.people, "the slots persist");
        assert_eq!(back.people["cy example"].slots, ["residence", "work"]);
    }

    #[test]
    fn a_card_takes_a_fact_its_said_facts_already_state_once() {
        let mut ledger = Ledger::default();
        let sister = "Cy Example is the owner's sister and lives in Town 1.";
        assert_eq!(
            ledger.admit("Cy Example", "relation", true, request(sister)),
            Admitted::Propose(vec![request(sister)])
        );
        assert_eq!(
            ledger.admit(
                "Cy Example",
                "relation",
                false,
                request("Cy Example, the owner's sister, lives in Town 1.")
            ),
            Admitted::Restated
        );
        let job = "Cy Example works at Acme since 2020.";
        assert_eq!(
            ledger.admit("Cy Example", "work", false, request(job)),
            Admitted::Propose(vec![request(job)])
        );
        let person = &ledger.people["cy example"];
        assert_eq!(person.said, [sister, job]);
        assert_eq!(person.proposed["relation"], 1);
        let back = {
            let dir = std::env::temp_dir().join(format!("people-said-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            ledger.write(&dir).unwrap();
            let read = Ledger::read(&dir).unwrap();
            std::fs::remove_dir_all(&dir).unwrap();
            read
        };
        assert_eq!(back, ledger, "the said facts persist");
        assert!(is_entity_of("cy-example", "Cy Example"));
        assert!(is_entity_of("cy-example-2", "Cy Example"));
        assert!(!is_entity_of("cy-example", "Di Example"));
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
}
