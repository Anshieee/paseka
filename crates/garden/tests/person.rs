//! C7 `person` and `person_facts` (ADR-0199): the value each attribute has now, when it was last
//! stated, the label of an old one, the contradictions of a person, and the parts of their facts
//! within the bound of bytes. All people are fictional.

#![allow(missing_docs, clippy::unwrap_used, clippy::cast_precision_loss)]

mod support;

use paseka_garden::api::{ApiError, Garden};
use paseka_garden::model::{EntityKind, Fact, FactId, Provenance, Sensitivity, SourceKind};
use paseka_garden::people::{MAX_PAGE_BYTES, set_important};
use paseka_garden::store::{OWNER, Store};
use paseka_garden::wire::c7;
use paseka_lasting::STALE_SECONDS;
use support::{
    T0, accept, attributed, bulk_import, cand, done, entity, entity_id, fact, hint, lexical,
    lexical_garden, merge, observed, owner_garden, settle, verdict,
};

const DAY: i64 = 86_400;

/// The card of `id` at `now`, within its bound of bytes.
fn card(g: &Garden, id: &str, now: i64) -> c7::PersonResponse {
    let req = c7::PersonRequest { entity: id.into() };
    let answer = g.garden_person(&req, now).unwrap();
    assert!(serde_json::to_vec(&answer).unwrap().len() <= MAX_PAGE_BYTES);
    answer
}

/// At most `limit` facts of `id` in `part` after `offset` others at `now`, within the bound of
/// bytes.
fn page(
    g: &Garden,
    id: &str,
    part: c7::FactsPart,
    (limit, offset): (u64, u64),
    now: i64,
) -> c7::PersonFactsResponse {
    let req = c7::PersonFactsRequest {
        entity: id.into(),
        part,
        limit: Some(limit),
        offset: Some(offset),
    };
    let answer = g.garden_person_facts(&req, now).unwrap();
    assert!(serde_json::to_vec(&answer).unwrap().len() <= MAX_PAGE_BYTES);
    answer
}

/// The texts of the facts of `id` in `part` at `now`, in order, walked by pages of at most
/// `limit`; every page before the end holds a fact.
fn walk(g: &Garden, id: &str, part: c7::FactsPart, limit: u64, now: i64) -> Vec<String> {
    let mut texts = Vec::new();
    loop {
        let offset = u64::try_from(texts.len()).unwrap();
        let next = page(g, id, part, (limit, offset), now);
        assert!(!next.more || !next.facts.is_empty(), "stuck at {offset}");
        texts.extend(next.facts.into_iter().map(|f| f.fact));
        if !next.more {
            assert_eq!(u64::try_from(texts.len()).unwrap(), next.total);
            return texts;
        }
    }
}

/// The one attribute on the card of `id` at `now`.
fn only(g: &Garden, id: &str, now: i64) -> c7::PersonAttribute {
    let mut attributes = card(g, id, now).attributes;
    assert_eq!(attributes.len(), 1);
    attributes.remove(0)
}

/// The city of `e` in the fact `id`, valid from `from`, as a source of `kind` said it at `said`.
fn city(id: &str, e: &str, kind: SourceKind, said: i64, from: i64) -> Fact {
    let base = attributed("city", fact(id, e, &format!("The town of {id}."), from, T0));
    Fact {
        provenance: Provenance {
            kind,
            observed_at: said,
            ..base.provenance
        },
        ..base
    }
}

/// The value of the city, then the other candidates, by the texts of the facts, once Bob with
/// the public `bob` and Cy with the private `cy` are merged into Ada, Cy `lag` seconds after Bob.
fn chosen(bob: Fact, cy: Fact, lag: i64) -> (String, Vec<String>) {
    let private = Fact {
        sensitivity: Sensitivity::Private,
        ..cy
    };
    let people = [("p-ada", "Ada"), ("p-bob", "Bob"), ("p-cy", "Cy")];
    let mut g = lexical_garden(&people, &[bob, private]);
    merge(&mut g, "p-bob", "p-ada", T0 + 10);
    merge(&mut g, "p-cy", "p-ada", T0 + 10 + lag);
    let item = only(&g, "p-ada", T0 + 10 + lag);
    let text = |id: &String| {
        let found = g.store().fact(&FactId(id.clone())).unwrap();
        found.unwrap().text
    };
    assert!(!item.others_cut);
    (item.fact.fact, item.others.iter().map(text).collect())
}

/// Each step decides although every later one speaks for the other fact.
#[test]
fn the_value_is_chosen_by_trust_then_statement_rank_validity_recording_and_id() {
    let (raw, owner, agent) = (SourceKind::Raw, SourceKind::Owner, SourceKind::Agent);
    let bob = |kind, said, from| city("f-bob", "p-bob", kind, said, from);
    let cy = |kind, said, from| city("f-cy", "p-cy", kind, said, from);
    let (old, new, from) = (T0 - 9 * DAY, T0 - DAY, T0 - 90 * DAY);
    for (step, wins, bob, cy, lag) in [
        (
            "trust",
            "bob",
            bob(raw, old, from),
            cy(agent, new, from + 5),
            5,
        ),
        (
            "statement",
            "cy",
            bob(owner, old, from + 5),
            cy(raw, new, from),
            0,
        ),
        (
            "rank",
            "cy",
            bob(raw, new, from + 5),
            cy(owner, new, from),
            0,
        ),
        (
            "validity",
            "bob",
            bob(raw, new, from + 5),
            cy(raw, new, from),
            5,
        ),
        (
            "recording",
            "cy",
            bob(raw, new, from),
            cy(raw, new, from),
            5,
        ),
        ("id", "bob", bob(raw, new, from), cy(raw, new, from), 0),
    ] {
        let loses = if wins == "bob" { "cy" } else { "bob" };
        let told = |who: &str| format!("The town of f-{who}.");
        let want = (told(wins), vec![told(loses)]);
        assert_eq!(chosen(bob, cy, lag), want, "{step}");
    }
}

/// Ada's city as `source_ref` said it at `said`.
fn sampleton(source_ref: &str, said: i64) -> c7::ProposeRequest {
    c7::ProposeRequest {
        attribute: Some("city".into()),
        source_ref: source_ref.into(),
        ..observed(cand("Ada Example", "Ada lives in Sampleton."), said)
    }
}

/// Proposes `c` at `now`, which repeats a current fact.
fn repeat(g: &mut Garden, c: &c7::ProposeRequest, now: i64) {
    let outcome = &bulk_import(g, std::slice::from_ref(c), now)[0];
    assert_eq!(outcome.status, c7::ProposalStatus::Duplicate, "{outcome:?}");
}

#[test]
fn stated_at_is_the_newest_statement_a_repeat_of_the_edge_included_over_a_merge_and_its_undo() {
    let mut g = lexical_garden(&[("p-bob", "Bob")], &[]);
    let ada = accept(&mut g, &sampleton("msg:1", T0), T0);
    let ada = g.store().fact(&FactId(ada)).unwrap().unwrap().entity.0;
    let stated = |g: &Garden, id: &str, now: i64| only(g, id, now).stated_at;
    assert_eq!(stated(&g, &ada, T0 + 1), T0 as f64);

    repeat(&mut g, &sampleton("msg:2", T0 + 5 * DAY), T0 + 10 * DAY);
    repeat(&mut g, &sampleton("msg:3", T0 + 2 * DAY), T0 + 11 * DAY);
    let newest = (T0 + 5 * DAY) as f64;
    assert_eq!(stated(&g, &ada, T0 + 12 * DAY), newest);

    let id = merge(&mut g, &ada, "p-bob", T0 + 13 * DAY);
    assert_eq!(stated(&g, "p-bob", T0 + 13 * DAY), newest);
    g.store_mut().unmerge(id, "owner", T0 + 14 * DAY).unwrap();
    assert_eq!(stated(&g, &ada, T0 + 14 * DAY), newest);
}

#[test]
fn stated_at_counts_a_duplicate_of_the_judge_also_from_a_source_the_fact_has_and_over_a_merge() {
    let mut g = lexical_garden(&[("p-bob", "Bob")], &[]);
    let kept = accept(&mut g, &sampleton("msg:1", T0), T0);
    let again = observed(
        cand("Ada Example", "Ada is living in Sampleton now."),
        T0 + 6 * DAY,
    );
    let again = accept(&mut g, &again, T0 + 8 * DAY);
    assert_eq!(
        hint(&mut g, &again, T0 + 8 * DAY + 1),
        std::slice::from_ref(&kept)
    );
    let same = verdict(&kept, c7::ReconcileRelation::Duplicate, "same town");
    let items = done(&mut g, vec![(again, vec![same])], T0 + 9 * DAY);
    assert_eq!(items[0].outcomes[0].applied, c7::ReconcileApplied::Merged);
    let ada = g.store().fact(&FactId(kept)).unwrap().unwrap().entity.0;
    let newest = (T0 + 6 * DAY) as f64;
    assert_eq!(only(&g, &ada, T0 + 9 * DAY).stated_at, newest);
    merge(&mut g, &ada, "p-bob", T0 + 10 * DAY);
    assert_eq!(only(&g, "p-bob", T0 + 10 * DAY).stated_at, newest);
}

#[test]
fn a_waiting_candidate_the_owner_settles_as_a_repeat_was_stated_when_the_repeat_was_said() {
    let now = T0 + 8 * DAY;
    for (action, replacement, said) in [
        (c7::ResolveAction::Accept, None, T0 + 6 * DAY),
        (
            c7::ResolveAction::Replace,
            Some(sampleton("msg:4", T0 + 5 * DAY)),
            T0 + 5 * DAY,
        ),
    ] {
        let mut g = lexical_garden(&[], &[]);
        let fogtown = c7::ProposeRequest {
            fact: "Ada lives in Fogtown.".into(),
            ..sampleton("msg:1", T0)
        };
        accept(&mut g, &fogtown, T0);
        let guess = c7::ProposeRequest {
            source_kind: Some(c7::SourceKind::Agent),
            ..sampleton("msg:2", T0 + 6 * DAY)
        };
        let waiting = dispute(&mut g, &guess, T0 + 6 * DAY);
        let moved = accept(&mut g, &sampleton("msg:3", T0 + 4 * DAY), T0 + 7 * DAY);
        let ada = g.store().fact(&FactId(moved)).unwrap().unwrap().entity.0;
        assert_eq!(only(&g, &ada, now).stated_at, (T0 + 4 * DAY) as f64);
        let decision = c7::ResolveRequest {
            proposal_id: waiting,
            action,
            replacement,
            entity: None,
        };
        let outcome = g.garden_resolve(&decision, now).unwrap();
        assert_eq!(outcome.status, c7::ProposalStatus::Duplicate, "{outcome:?}");
        assert_eq!(only(&g, &ada, now).stated_at, said as f64);
    }
}

#[test]
fn only_a_value_stated_over_two_years_ago_of_an_attribute_that_may_change_is_unconfirmed() {
    let stated = T0;
    let ten_years = 10 * 365 * DAY;
    let said = |attribute: &str, at: i64| {
        let id = format!("f-{attribute}");
        attributed(
            attribute,
            fact(&id, "p-ada", &format!("Said in {id}."), at, at),
        )
    };
    let g = lexical_garden(
        &[("p-ada", "Ada")],
        &[
            said("birthday", stated - ten_years),
            said("city", stated),
            said("country_of_origin", stated - ten_years),
            said("employer_name", stated),
            said("partner", stated),
        ],
    );
    let labelled = |now: i64| -> Vec<String> {
        let attributes = card(&g, "p-ada", now).attributes;
        assert_eq!(attributes.len(), 5);
        attributes
            .into_iter()
            .filter(|a| a.unconfirmed)
            .map(|a| a.attribute)
            .collect()
    };
    let edge = stated + i64::from(STALE_SECONDS);
    assert_eq!(labelled(edge), Vec::<String>::new());
    assert_eq!(labelled(edge + 1), ["city", "employer_name", "partner"]);
}

/// Forgets the record `source` through the queue the night takes at `now`.
fn forget(g: &mut Garden, source: String, now: i64) {
    let asked = c7::ForgetRequest {
        refs: vec![source],
        reason: Some("Not true.".into()),
        provenance: "s1-t1".into(),
        undo: None,
    };
    g.garden_forget(&asked, now).unwrap();
    let take = c7::ForgetTakeRequest {
        limit: None,
        after: None,
    };
    let rows = g.garden_forget_take(&take).unwrap().rows;
    assert_eq!(rows.len(), 1);
    let ids = rows.iter().map(|r| r.id).collect();
    let closed = g
        .garden_forget_done(&c7::ForgetDoneRequest { ids }, now)
        .unwrap();
    assert!(closed.closed());
}

#[test]
fn each_part_holds_the_facts_the_owners_readers_may_see_in_its_order() {
    let said = |id: &str, from: i64| fact(id, "p-ada", &format!("Said in {id}."), from, T0);
    let ended = |id: &str, from: i64, to: i64| Fact {
        valid_to: Some(to),
        ..said(id, from)
    };
    let mut g = lexical_garden(
        &[("p-ada", "Ada Example")],
        &[
            said("f-older", T0 - 9),
            said("f-tie-b", T0 - 5),
            said("f-tie-a", T0 - 5),
            Fact {
                sensitivity: Sensitivity::Private,
                ..said("f-private", T0 - 1)
            },
            ended("f-past-old", T0 - 90, T0 - 80),
            ended("f-past-new", T0 - 70, T0),
            said("f-far", T0 + 900),
            said("f-soon", T0 + 500),
            said("f-retracted", T0 - 3),
            Fact {
                expires_at: Some(T0 + 1),
                ..said("f-expired", T0 - 4)
            },
            Fact {
                sensitivity: Sensitivity::Secret {
                    vault_ref: "vault:ada-passport".into(),
                },
                ..attributed("passport", said("f-secret", T0 - 2))
            },
        ],
    );
    g.store_mut()
        .supersede(&FactId("f-retracted".into()), T0 + 1)
        .unwrap();
    let bees = cand("Ada Example", "Ada keeps bees.");
    let seeded = g.garden_propose(&bees, T0 + 1).unwrap().proposal_id;
    let waiting = bulk_import(&mut g, &[bees], T0 + 1).remove(0);
    assert_eq!(waiting.status, c7::ProposalStatus::Accepted);

    let texts =
        |ids: &[&str]| -> Vec<String> { ids.iter().map(|id| format!("Said in {id}.")).collect() };
    let check = |g: &Garden, current: Vec<String>, now: i64| {
        let past = texts(&["f-past-new", "f-past-old"]);
        let upcoming = texts(&["f-soon", "f-far"]);
        let shown = card(g, "p-ada", now);
        let counted = [shown.current, shown.past, shown.upcoming];
        assert_eq!(counted, [current.len() as u64, 2, 2]);
        assert_eq!(shown.attributes, []);
        for (part, want) in [
            (c7::FactsPart::Current, current),
            (c7::FactsPart::Past, past),
            (c7::FactsPart::Upcoming, upcoming),
        ] {
            assert_eq!(walk(g, "p-ada", part, 1, now), want);
        }
    };
    let seen = texts(&["f-private", "f-tie-a", "f-tie-b", "f-older"]);
    check(&g, seen.clone(), T0 + 3);
    settle(&mut g.store_mut(), T0 + 4);
    let mut judged = vec!["Ada keeps bees.".to_owned()];
    judged.extend(seen.clone());
    check(&g, judged, T0 + 5);
    forget(&mut g, seeded, T0 + 6);
    check(&g, seen, T0 + 7);
}

#[test]
fn a_card_answers_the_survivor_the_owner_and_refuses_what_is_no_person() {
    let mut g = owner_garden();
    for (id, kind, name) in [
        ("p-bob", EntityKind::Person, "Bob Sample"),
        ("p-rob", EntityKind::Person, "Robert Sample"),
        ("i-boat", EntityKind::Item, "Boat"),
    ] {
        g.store_mut()
            .upsert_entity(&entity(id, kind, name, &[]))
            .unwrap();
    }
    set_important(&mut g.store_mut(), &entity_id("p-rob"), true, T0).unwrap();
    merge(&mut g, "p-rob", "p-bob", T0);
    let bob = card(&g, "p-rob", T0);
    assert_eq!(
        (
            bob.entity.as_str(),
            bob.name.as_str(),
            bob.aliases.as_slice()
        ),
        ("p-bob", "Bob Sample", &["Robert Sample".to_owned()][..])
    );
    assert_eq!((bob.owner, bob.important), (false, true));
    let owner = card(&g, OWNER, T0);
    assert_eq!((owner.owner, owner.important), (true, false));

    let ask = |id: &str| {
        let facts = c7::PersonFactsRequest {
            entity: id.into(),
            part: c7::FactsPart::Current,
            limit: None,
            offset: None,
        };
        let whole = c7::PersonRequest { entity: id.into() };
        [
            g.garden_person(&whole, T0).map(|_| ()),
            g.garden_person_facts(&facts, T0).map(|_| ()),
        ]
    };
    for answer in ask("p-nobody") {
        assert!(matches!(answer, Err(ApiError::Unknown(_))), "{answer:?}");
    }
    for answer in ask("i-boat") {
        assert!(matches!(answer, Err(ApiError::Invalid(_))), "{answer:?}");
    }
    for answer in ask("p-rob") {
        answer.unwrap();
    }
}

/// `who`'s `attribute` in the words `text`, as `kind` said it.
fn says(who: &str, attribute: &str, text: &str, kind: c7::SourceKind) -> c7::ProposeRequest {
    c7::ProposeRequest {
        attribute: Some(attribute.into()),
        source_kind: Some(kind),
        ..cand(who, text)
    }
}

/// Queues `c` as a contradiction at `now`; its proposal.
fn dispute(g: &mut Garden, c: &c7::ProposeRequest, now: i64) -> String {
    let outcome = bulk_import(g, std::slice::from_ref(c), now).remove(0);
    assert_eq!(outcome.status, c7::ProposalStatus::Queued, "{outcome:?}");
    assert_eq!(outcome.reason, Some(c7::ProposalReason::Contradiction));
    outcome.proposal_id
}

#[test]
fn a_card_lists_the_open_contradictions_of_its_person_written_or_waiting_and_no_secret_one() {
    let (owner, agent) = (c7::SourceKind::Owner, c7::SourceKind::Agent);
    let mut g = lexical_garden(&[("p-ada", "Ada"), ("p-bob", "Bob"), ("p-cy", "Cy")], &[]);
    let tea = accept(&mut g, &cand("Ada", "Ada drinks only tea."), T0);
    let coffee = accept(&mut g, &cand("Ada", "Ada now drinks coffee."), T0 + 1);
    assert_eq!(hint(&mut g, &coffee, T0 + 2), std::slice::from_ref(&tea));
    let clash = verdict(&tea, c7::ReconcileRelation::Contradiction, "tea or coffee");
    done(&mut g, vec![(coffee, vec![clash])], T0 + 3);

    accept(
        &mut g,
        &says("Ada", "city", "Ada lives in Sampleton.", owner),
        T0 + 4,
    );
    dispute(
        &mut g,
        &says("Ada", "city", "Ada lives in Fogtown.", agent),
        T0 + 5,
    );
    let pointer = |c: c7::ProposeRequest| c7::ProposeRequest {
        secret_ref: Some("vault:cy-papers".into()),
        ..c
    };
    let drawer = says("Cy", "passport", "Cy's passport is in the drawer.", owner);
    accept(&mut g, &drawer, T0 + 6);
    let vault = says("Cy", "passport", "Cy's passport is in the vault.", agent);
    dispute(&mut g, &pointer(vault), T0 + 7);
    let vault = says("Cy", "door_code", "Cy's door code is in the vault.", owner);
    accept(&mut g, &pointer(vault), T0 + 8);
    let drawer = says("Cy", "door_code", "Cy's door code is in the drawer.", agent);
    dispute(&mut g, &drawer, T0 + 9);

    let digest = g
        .garden_digest(&c7::DigestRequest { limit: None })
        .unwrap()
        .items;
    assert_eq!(digest.len(), 4);
    let ours = &digest[..2];
    let now = T0 + 20;
    assert_eq!(card(&g, "p-ada", now).contradictions, ours);
    assert_eq!(card(&g, "p-bob", now).contradictions, []);
    let cy = card(&g, "p-cy", now);
    assert_eq!(cy.contradictions, []);
    assert_eq!((cy.contradictions_cut, cy.current), (false, 1));
    assert!(!serde_json::to_string(&cy).unwrap().contains("vault"));

    let id = merge(&mut g, "p-ada", "p-bob", now);
    assert_eq!(card(&g, "p-bob", now).contradictions, ours);
    g.store_mut().unmerge(id, "owner", now + 1).unwrap();
    assert_eq!(card(&g, "p-ada", now + 1).contradictions, ours);
    assert_eq!(card(&g, "p-bob", now + 1).contradictions, []);
}

#[test]
fn an_alias_and_a_contradiction_that_do_not_fit_are_left_out_and_the_others_stay() {
    let mut store = Store::open_in_memory().unwrap();
    let huge = "a".repeat(140 * 1024);
    store
        .upsert_entity(&entity(
            "p-ada",
            EntityKind::Person,
            "Ada",
            &[&huge, "Addy"],
        ))
        .unwrap();
    let mut g = lexical(store);
    let (owner, agent) = (c7::SourceKind::Owner, c7::SourceKind::Agent);
    accept(
        &mut g,
        &says("Ada", "city", "Ada lives in Sampleton.", owner),
        T0,
    );
    let far = format!("Ada lives far {}.", "-".repeat(200 * 1024));
    for (text, at) in [(far.as_str(), T0 + 1), ("Ada lives in Fogtown.", T0 + 3)] {
        dispute(&mut g, &says("Ada", "city", text, agent), at);
    }
    let shown = card(&g, "p-ada", T0 + 9);
    assert_eq!(
        (shown.aliases.as_slice(), shown.aliases_cut),
        (&["Addy".to_owned()][..], true)
    );
    assert_eq!(shown.contradictions.len(), 1);
    assert_eq!(
        shown.contradictions[0].candidate.fact,
        "Ada lives in Fogtown."
    );
    assert!(shown.contradictions_cut && !shown.attributes_cut);
    assert_eq!(shown.attributes[0].fact.fact, "Ada lives in Sampleton.");
}

#[test]
fn a_person_with_thousands_of_long_facts_is_cut_on_the_card_and_walked_whole() {
    let mut store = Store::open_in_memory().unwrap();
    store
        .upsert_entity(&entity("p-ada", EntityKind::Person, "Ada", &[]))
        .unwrap();
    // Dashes, since the index transliterates every letter, slowly in an unoptimised build.
    let long = "-".repeat(3_000);
    let mut facts: Vec<Fact> = (0..3_000)
        .map(|i| {
            let filler = if i % 3 == 0 { long.as_str() } else { "short" };
            let text = format!("Remark {i:04} {filler}.");
            fact(&format!("f-{i:04}"), "p-ada", &text, T0 - 9_000 + i, T0)
        })
        .collect();
    facts.push(fact(
        "f-huge",
        "p-ada",
        &"-".repeat(600 * 1024),
        T0 - 7_500,
        T0,
    ));
    facts.extend((0..400).map(|i| {
        let text = format!("Trait {i:03} {long}.");
        attributed(
            &format!("trait_{i:03}"),
            fact(&format!("g-{i:03}"), "p-ada", &text, T0 - 5_000 + i, T0),
        )
    }));
    store.insert_facts(&facts).unwrap();
    let g = lexical(store);

    let shown = card(&g, "p-ada", T0);
    assert_eq!((shown.current, shown.past, shown.upcoming), (3_401, 0, 0));
    assert!(shown.attributes_cut && !shown.aliases_cut && !shown.contradictions_cut);
    let named: Vec<&str> = shown
        .attributes
        .iter()
        .map(|a| a.attribute.as_str())
        .collect();
    let all: Vec<String> = (0..400).map(|i| format!("trait_{i:03}")).collect();
    assert!((100..400).contains(&named.len()), "{}", named.len());
    assert_eq!(named, all[..named.len()]);

    facts.sort_by_key(|f| std::cmp::Reverse(f.valid_from));
    let first = page(&g, "p-ada", c7::FactsPart::Current, (200, 0), T0);
    assert!(
        first.more && first.facts.len() < 200,
        "the bytes end the page"
    );
    let walked = walk(&g, "p-ada", c7::FactsPart::Current, 200, T0);
    assert_eq!(walked.len(), facts.len());
    for (text, f) in walked.iter().zip(&facts) {
        if f.id.0 == "f-huge" {
            assert_eq!(text.chars().count(), 240);
        } else {
            assert_eq!(text, &f.text);
        }
    }
}
