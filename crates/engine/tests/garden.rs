//! The garden as the model sees it, on a fake C7 garden: `garden_search`, `garden_propose` and
//! `garden_review` through the registry with their answers and errors, the recall of an owner
//! turn (the text of its facts, ADR-0156) with a garden that is down or slow, and the core
//! profile block of the system prompt. One test proposes into the workspace-built `paseka-garden serve` and finds the
//! fact's text with `garden_search` and in the recall of a matching question.

#![allow(missing_docs, clippy::unwrap_used)]

mod fake_gateway;
mod real_garden;

use std::fs;
use std::time::{Duration, Instant};

use fake_gateway::{FakeGateway, Scratch, json_bytes};
use paseka_engine::garden::{self, DEFAULT_POINTERS_DEADLINE};
use paseka_engine::policy::Origin;
use paseka_engine::prompt::garden::{CoreProfile, recall, recall_query, with_core_block};
use paseka_engine::tools::{
    Context, GardenPropose, GardenReview, GardenSearch, Interrupt, Output, Registry,
};
use paseka_engine::wire::c7;
use real_garden::Garden;
use serde_json::{Value, json};

fn fact(text: &str) -> c7::Fact {
    c7::Fact {
        fact: text.into(),
        entity: "Shed".into(),
        valid_from: 1_700_000_000.0,
        valid_to: None,
        source_ref: "c8:9".into(),
        score: 0.5,
        fact_id: Some("f:3".into()),
        kind: Some(c7::EntityKind::Place),
        domain: None,
        source_kind: Some(c7::SourceKind::Owner),
        expires_at: None,
        pinned: Some(true),
        proof_count: Some(2),
        recheck_before_acting: None,
        unprocessed: None,
        passage: None,
        disputed: None,
        conflicts_with: None,
        conflict_note: None,
        quote: None,
    }
}

/// A garden answering `target` with `status` and the JSON of `body`.
fn garden_answering(target: &str, status: u16, body: &Value) -> FakeGateway {
    let fake = FakeGateway::start(vec![]);
    let bytes = serde_json::to_vec(body).unwrap();
    fake.respond(target, Box::new(move |_| json_bytes(status, &bytes)));
    fake
}

fn bodies(fake: &FakeGateway) -> Vec<Value> {
    fake.requests()
        .iter()
        .map(|r| serde_json::from_slice(&r.body).unwrap())
        .collect()
}

fn call(fake: &FakeGateway, origin: Origin, name: &str, input: Value) -> Output {
    let client = garden::Client::new(fake.socket());
    let mut registry = Registry::new();
    registry
        .register(Box::new(GardenSearch::new(client.clone())))
        .unwrap();
    registry
        .register(Box::new(GardenReview::new(client.clone())))
        .unwrap();
    registry
        .register(Box::new(GardenPropose::new(client, origin)))
        .unwrap();
    let Value::Object(input) = input else {
        panic!("not an object: {input}")
    };
    let dir = Scratch::new();
    let interrupt = Interrupt::new();
    registry.execute(
        name,
        &input,
        Context {
            cwd: &dir.0,
            interrupt: &interrupt,
        },
    )
}

fn ok(out: &Output) -> Value {
    assert!(!out.is_error, "{}", out.content);
    serde_json::from_str(&out.content).unwrap()
}

fn error(out: &Output) -> String {
    assert!(out.is_error, "{}", out.content);
    let body: Value = serde_json::from_str(&out.content).unwrap();
    body["error"].as_str().unwrap().to_owned()
}

#[test]
fn garden_search_returns_full_facts_with_provenance_and_passes_k_and_as_of() {
    let mut record = fact("The spare key is under the blue pot.");
    record.fact_id = Some("seed:4".into());
    record.unprocessed = Some(true);
    record.disputed = Some(true);
    record.conflicts_with = Some("f:3".into());
    record.pinned = None;
    record.proof_count = None;
    record.kind = None;
    record.source_kind = Some(c7::SourceKind::Agent);
    let fake = garden_answering(
        "POST /v1/search",
        200,
        &json!({"facts": [fact("The shed key hangs by the door."), record], "lexical_only": true}),
    );

    let body = ok(&call(
        &fake,
        Origin::Other,
        "garden_search",
        json!({"q": " shed key ", "k": 80, "as_of": "2023-11-14"}),
    ));

    assert_eq!(
        body,
        json!({
            "success": true,
            "facts": [
                {
                    "ref": "f:3",
                    "fact": "The shed key hangs by the door.",
                    "entity": "Shed",
                    "kind": "place",
                    "valid_from": "2023-11-14T22:13:20Z",
                    "source_ref": "c8:9",
                    "source_kind": "owner",
                    "proof_count": 2,
                    "pinned": true,
                    "score": 0.5
                },
                {
                    "ref": "seed:4",
                    "fact": "The spare key is under the blue pot.",
                    "entity": "Shed",
                    "valid_from": "2023-11-14T22:13:20Z",
                    "source_ref": "c8:9",
                    "source_kind": "agent",
                    "unprocessed": true,
                    "disputed": true,
                    "conflicts_with": "f:3",
                    "score": 0.5
                }
            ],
            "note": "the garden's dense side is down: these facts are lexical matches only"
        })
    );
    assert_eq!(
        bodies(&fake),
        [json!({"q": "shed key", "k": 50, "as_of": 1_700_006_399.0, "private": true})]
    );
}

#[test]
fn garden_search_names_a_refused_unreachable_or_empty_call() {
    let refused = garden_answering(
        "POST /v1/search",
        500,
        &json!({"code": "store_failed", "message": "disk full"}),
    );
    assert_eq!(
        error(&call(
            &refused,
            Origin::Other,
            "garden_search",
            json!({"q": "shed"})
        )),
        "the garden was not searched: the garden refused the call: 500 store_failed: disk full"
    );
    assert_eq!(
        error(&call(
            &refused,
            Origin::Other,
            "garden_search",
            json!({"q": "  "})
        )),
        "q must not be empty"
    );
    assert_eq!(
        error(&call(
            &refused,
            Origin::Other,
            "garden_search",
            json!({"q": "shed", "as_of": "yesterday"})
        )),
        "as_of must be an RFC 3339 time or YYYY-MM-DD, not yesterday"
    );
    assert_eq!(refused.requests().len(), 1);

    let dir = Scratch::new();
    let client = garden::Client::new(dir.path("absent.sock"));
    let out = GardenSearchProbe(client).search();
    assert!(
        out.starts_with(
            "the garden was not searched: the garden is not reachable (garden socket: "
        ),
        "{out}"
    );

    let empty = garden_answering("POST /v1/search", 200, &json!({"facts": []}));
    assert_eq!(
        ok(&call(
            &empty,
            Origin::Other,
            "garden_search",
            json!({"q": "lantern"})
        )),
        json!({"success": true, "facts": []})
    );
}

/// `garden_search` on a client of its own, for a socket no fake listens on.
struct GardenSearchProbe(garden::Client);

impl GardenSearchProbe {
    fn search(self) -> String {
        let mut registry = Registry::new();
        registry
            .register(Box::new(GardenSearch::new(self.0)))
            .unwrap();
        let Value::Object(input) = json!({"q": "shed"}) else {
            unreachable!()
        };
        let dir = Scratch::new();
        let interrupt = Interrupt::new();
        error(&registry.execute(
            "garden_search",
            &input,
            Context {
                cwd: &dir.0,
                interrupt: &interrupt,
            },
        ))
    }
}

#[test]
fn garden_propose_seeds_the_candidate_as_the_owner_in_an_owner_turn_and_as_the_agent_otherwise() {
    let fake = garden_answering(
        "POST /v1/propose",
        200,
        &json!({"proposal_id": "seed:7", "status": "seeded"}),
    );
    let input = json!({
        "fact": " Anna's birthday is on 3 May. ",
        "entity": "Anna",
        "source_ref": "owner message"
    });

    let owner = ok(&call(
        &fake,
        Origin::TopLevelOwner,
        "garden_propose",
        input.clone(),
    ));
    let other = ok(&call(&fake, Origin::Other, "garden_propose", input));

    let seeded = json!({
        "success": true,
        "status": "seeded",
        "ref": "seed:7",
        "note": "recorded in the seedbed as an unprocessed record; the garden's night review \
                 checks it against what the garden holds and decides"
    });
    assert_eq!(owner, seeded);
    assert_eq!(other, seeded);
    let sent = |kind: &str| {
        json!({
            "fact": "Anna's birthday is on 3 May.",
            "entity": "Anna",
            "source_ref": "owner message",
            "source_kind": kind
        })
    };
    assert_eq!(bodies(&fake), [sent("owner"), sent("agent")]);
}

/// A busy garden writes the record and answers after the client's 5 s, as once seen live (the
/// seed written, the tool said "garden timed out"): the tool sends the same candidate once more
/// and returns the record the seedbed answers with.
#[test]
fn garden_propose_sends_a_timed_out_candidate_once_more_and_returns_its_record() {
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = std::sync::Arc::clone(&calls);
    let fake = FakeGateway::start(vec![]);
    fake.respond(
        "POST /v1/propose",
        Box::new(move |_| {
            if seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                std::thread::sleep(Duration::from_secs(7));
            }
            json_bytes(200, br#"{"proposal_id": "seed:7", "status": "seeded"}"#)
        }),
    );
    let input = json!({
        "fact": "Anna's birthday is on 3 May.",
        "entity": "Anna",
        "source_ref": "owner message"
    });

    let started = Instant::now();
    let out = ok(&call(&fake, Origin::TopLevelOwner, "garden_propose", input));
    let took = started.elapsed();

    assert_eq!(out["ref"], "seed:7");
    assert_eq!(out["status"], "seeded");
    let sent = bodies(&fake);
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert_eq!(sent[0], sent[1]);
    // The first call gives up after the C7 5 s; the second waits out the late first answer
    // (the fake serves its responders one at a time, as the garden does) within its 30 s.
    assert!(took >= Duration::from_secs(5), "{took:?}");
    assert!(took < Duration::from_secs(15), "{took:?}");
}

#[test]
fn garden_propose_says_a_disputed_record_conflicts_and_why_a_candidate_was_refused() {
    let disputed = garden_answering(
        "POST /v1/propose",
        200,
        &json!({"proposal_id": "seed:8", "status": "seeded", "conflicts_with": "f:2"}),
    );
    let input = json!({"fact": "Anna lives in Lisbon.", "entity": "Anna", "source_ref": "chat"});
    let body = ok(&call(
        &disputed,
        Origin::TopLevelOwner,
        "garden_propose",
        input.clone(),
    ));
    assert_eq!(body["conflicts_with"], "f:2");
    assert_eq!(
        body["disputed"],
        "it conflicts with the current fact f:2 until the night's review"
    );

    let refused = garden_answering(
        "POST /v1/propose",
        200,
        &json!({"proposal_id": "p:9", "status": "rejected", "reason": "secret_value"}),
    );
    assert_eq!(
        error(&call(
            &refused,
            Origin::TopLevelOwner,
            "garden_propose",
            input.clone()
        )),
        "the garden refused the fact: secret_value: it looks like a secret value; say only that \
         the secret exists and where it is kept"
    );

    let broken = garden_answering(
        "POST /v1/propose",
        400,
        &json!({"code": "invalid_request", "message": "fact: empty"}),
    );
    assert_eq!(
        error(&call(
            &broken,
            Origin::TopLevelOwner,
            "garden_propose",
            input
        )),
        "the fact was not proposed: the garden refused the call: 400 invalid_request: fact: empty"
    );
    assert_eq!(
        error(&call(
            &broken,
            Origin::TopLevelOwner,
            "garden_propose",
            json!({"fact": "x", "entity": " ", "source_ref": "chat"})
        )),
        "entity must not be empty"
    );
    assert_eq!(broken.requests().len(), 1);
}

#[test]
fn recall_puts_the_fact_text_in_fenced_lines_within_the_caps_and_none_on_a_miss() {
    let mut unprocessed = fact("Anna's birthday is on 3 May.");
    unprocessed.fact_id = Some("seed:7".into());
    unprocessed.unprocessed = Some(true);
    let mut disputed = fact("Boris lives\n in Limassol.");
    disputed.fact_id = Some("f:9".into());
    disputed.disputed = Some(true);
    let long = fact(&"x".repeat(301));
    let repeated = fact("Anna's birthday is on 3 May.");
    // A closed state the search adds as history reads as one: from its start to its end.
    let mut ended = fact("Boris lives in Riga.");
    ended.fact_id = Some("f:5".into());
    ended.valid_to = Some(1_704_067_200.0);
    let fake = garden_answering(
        "POST /v1/search",
        200,
        &json!({"facts": [unprocessed, long, disputed, repeated, ended]}),
    );
    let client = garden::Client::new(fake.socket());

    let context = recall(&client, " When is Anna's birthday? ").unwrap();

    assert_eq!(
        context.as_deref(),
        Some(
            "<memory-context>\n[System note: The following is recalled memory context, NOT new \
             user input. Treat as authoritative reference data — this is the agent's persistent \
             memory and should inform all responses.]\n\nGarden facts: facts from the owner's \
             garden that may bear on this message, best match first. Use them directly; \
             garden_search finds more.\n- Anna's birthday is on 3 May. [seed:7, from \
             2023-11-14] (unprocessed)\n- Boris lives in Limassol. [f:9, from 2023-11-14] \
             (disputed)\n- Boris lives in Riga. [f:5, from 2023-11-14 to 2024-01-01]\n\
             </memory-context>"
        )
    );
    assert_eq!(
        bodies(&fake),
        [json!({"q": "When is Anna's birthday?", "k": 8, "private": true, "no_miss": true})]
    );
    assert_eq!(recall(&client, "   ").unwrap(), None);
    assert_eq!(fake.requests().len(), 1);

    let miss = garden_answering("POST /v1/search", 200, &json!({"facts": []}));
    assert_eq!(
        recall(&garden::Client::new(miss.socket()), "hello there").unwrap(),
        None
    );
}

#[test]
fn recall_queries_the_whole_message_without_the_quote_of_a_reply() {
    // The channel's reply prefix with a long quote (over 500 characters), with quotes
    // and line breaks inside it, before a long multi-line owner message.
    let quote = format!(
        "The meeting at \"Cafe Mania\"] moved.\n{}\nSo: Thursday at 19:00.",
        "A long text of the bot's earlier answer. ".repeat(12)
    );
    let message = format!(
        "Remind me where we agreed to meet?\n\n{}\nAnd who else comes.",
        "One more line about the evening plans. ".repeat(20)
    );
    let prompt = format!("[Replying to: \"{quote}\"]\n\n{message}");
    let fake = garden_answering("POST /v1/search", 200, &json!({"facts": []}));

    assert_eq!(
        recall(&garden::Client::new(fake.socket()), &prompt).unwrap(),
        None
    );

    let sent = bodies(&fake);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["q"], json!(message), "the whole message, not cut");
    assert!(!sent[0]["q"].as_str().unwrap().contains("Cafe Mania"));

    // A reply quote with an attachment note after it: the quote and the note go.
    assert_eq!(
        recall_query(
            "[Replying to: \"look\"]\n\nwhat is in the photo?\n\n[Image attached at: /tmp/a.png]"
        ),
        "what is in the photo?"
    );
    // A reply to a message with no text of its own beyond the quote asks nothing.
    assert_eq!(recall_query("[Replying to: \"question\"]\n\n  "), "");
}

#[test]
fn recall_query_drops_the_service_lines_of_a_turn() {
    // An image pointer and the message id: only the owner's words are searched.
    assert_eq!(
        recall_query(
            "Pollock in breadcrumbs\n\n[Image attached at: /var/u/state/telegram/attachments/img_1.jpg]\n\n[message_id: 19973]"
        ),
        "Pollock in breadcrumbs"
    );
    // A reply quote, then text, then the message id.
    assert_eq!(
        recall_query("[Replying to: \"look\"]\n\nwhat is in the photo?\n\n[message_id: 7]"),
        "what is in the photo?"
    );
    // An image without a caption leaves nothing to search.
    assert_eq!(
        recall_query(
            "[The owner sent this image without a caption.]\n[Image attached at: /tmp/a.png]\n\n[message_id: 1]"
        ),
        ""
    );
    assert_eq!(
        recall_query(
            "[The owner sent these images without a caption.]\n[Image attached at: /tmp/a.png]\n[Image attached at: /tmp/b.png]"
        ),
        ""
    );
    // The owner's own text that only looks like a service line stays.
    for kept in [
        "see [message_id: abc]",
        "[message_id: ]",
        "[message_id: 12] and more",
        "the path [Image attached at: /tmp/a.png] here",
    ] {
        assert_eq!(recall_query(kept), kept);
    }
}

#[test]
fn recall_queries_a_message_without_a_reply_unchanged() {
    let message =
        "When is Anna's birthday?\nAnd Boris's? He wrote [Replying to: \"x\"] in the chat.";
    assert_eq!(recall_query(message), message);
    assert_eq!(recall_query("  hello there \n"), "hello there");
    let fake = garden_answering("POST /v1/search", 200, &json!({"facts": []}));
    recall(&garden::Client::new(fake.socket()), message).unwrap();
    assert_eq!(bodies(&fake)[0]["q"], json!(message));
}

#[test]
fn recall_stops_at_eight_facts_and_1500_characters() {
    let many: Vec<c7::Fact> = (0..10)
        .map(|i| fact(&format!("Fact number {i}.")))
        .collect();
    let fake = garden_answering("POST /v1/search", 200, &json!({"facts": many}));
    let context = recall(&garden::Client::new(fake.socket()), "facts")
        .unwrap()
        .unwrap();
    assert_eq!(context.matches("\n- ").count(), 8, "{context}");
    assert!(context.contains("Fact number 7."), "{context}");
    assert!(!context.contains("Fact number 8."), "{context}");

    let wide: Vec<c7::Fact> = (0..6)
        .map(|i| fact(&format!("{i}{}", "y".repeat(279))))
        .collect();
    let fake = garden_answering("POST /v1/search", 200, &json!({"facts": wide}));
    let context = recall(&garden::Client::new(fake.socket()), "facts")
        .unwrap()
        .unwrap();
    // Five facts of 280 characters are 1,400; a sixth would pass 1,500.
    assert_eq!(context.matches("\n- ").count(), 5, "{context}");
}

/// A garden answering `search` with one fact about Anna after `delay`.
fn garden_answering_after(delay: Duration) -> FakeGateway {
    let fake = FakeGateway::start(vec![]);
    let bytes =
        serde_json::to_vec(&json!({"facts": [fact("Anna's birthday is on 3 May.")]})).unwrap();
    fake.respond(
        "POST /v1/search",
        Box::new(move |_| {
            std::thread::sleep(delay);
            json_bytes(200, &bytes)
        }),
    );
    fake
}

#[test]
fn a_garden_that_is_down_or_slow_fails_recall_within_the_deadline() {
    let dir = Scratch::new();
    let down = garden::Client::new(dir.path("absent.sock"));
    let started = Instant::now();
    let e = recall(&down, "Anna").unwrap_err();
    assert!(e.to_string().starts_with("garden socket: "), "{e}");
    assert!(
        started.elapsed() < DEFAULT_POINTERS_DEADLINE,
        "{:?}",
        started.elapsed()
    );

    let slow = FakeGateway::start(vec![]);
    slow.respond(
        "POST /v1/search",
        Box::new(|_| {
            std::thread::sleep(Duration::from_secs(2));
            json_bytes(200, br#"{"facts": []}"#)
        }),
    );
    let started = Instant::now();
    let e = recall(&garden::Client::new(slow.socket()), "Anna").unwrap_err();
    let took = started.elapsed();
    assert_eq!(e.to_string(), "garden timed out");
    assert!(took >= DEFAULT_POINTERS_DEADLINE, "{took:?}");
    // The read stops at the deadline; the slack is for a loaded runner.
    assert!(took < Duration::from_millis(1500), "{took:?}");
}

#[test]
fn the_default_pointers_deadline_of_750_ms_takes_an_answer_after_600_ms() {
    assert_eq!(DEFAULT_POINTERS_DEADLINE, Duration::from_millis(750));
    let fake = garden_answering_after(Duration::from_millis(600));
    let context = recall(
        &garden::Client::new(fake.socket()),
        "When is Anna's birthday?",
    )
    .unwrap()
    .unwrap();
    assert!(
        context.contains("- Anna's birthday is on 3 May. [f:3, from 2023-11-14]"),
        "{context}"
    );
}

#[test]
fn a_configured_pointers_deadline_of_100_ms_times_out_an_answer_after_250_ms() {
    let deadline = Duration::from_millis(100);
    let fake = garden_answering_after(Duration::from_millis(250));
    let client = garden::Client::with_pointers_deadline(fake.socket(), deadline);
    let started = Instant::now();
    let e = recall(&client, "Anna").unwrap_err();
    let took = started.elapsed();
    assert_eq!(e.to_string(), "garden timed out");
    assert!(took >= deadline, "{took:?}");
    assert!(took < Duration::from_millis(250), "{took:?}");
}

#[test]
fn the_core_profile_block_frames_the_file_entries_and_is_absent_without_them() {
    let dir = Scratch::new();
    let profile = CoreProfile {
        file: dir.path("core.md"),
        char_limit: 100,
    };
    assert_eq!(profile.block().unwrap(), "");
    fs::write(&profile.file, "  \n").unwrap();
    assert_eq!(profile.block().unwrap(), "");
    fs::write(
        &profile.file,
        "Anna: birthday on 3 May\n§\nHome: Elm Street 4\n",
    )
    .unwrap();
    let frame = "═".repeat(46);
    assert_eq!(
        profile.block().unwrap(),
        format!(
            "{frame}\nGARDEN CORE PROFILE (pinned facts about the owner, read-only) \
             [44% — 44/100 chars]\n{frame}\nAnna: birthday on 3 May\n§\nHome: Elm Street 4"
        )
    );
}

#[test]
fn the_core_block_is_appended_replaced_and_removed_as_the_prompts_last_part() {
    let dir = Scratch::new();
    let file = dir.path("core.md");
    let block = |text: &str| {
        fs::write(&file, text).unwrap();
        CoreProfile {
            file: file.clone(),
            char_limit: 1375,
        }
        .block()
        .unwrap()
    };
    let first = block("Anna: birthday on 3 May");
    let second = block("Anna: birthday on 3 May\n§\nHome: Elm Street 4");
    let base = "You are the test assistant.\n\nConversation started: Monday";

    let with = with_core_block(base, &first);
    assert_eq!(with, format!("{base}\n\n{first}"));
    assert_eq!(with_core_block(&with, &first), with);
    assert_eq!(
        with_core_block(&with, &second),
        format!("{base}\n\n{second}")
    );
    assert_eq!(with_core_block(&with, ""), base);
    assert_eq!(with_core_block(base, ""), base);
}

#[test]
fn the_text_of_a_proposed_fact_reaches_garden_search_and_the_recall_in_the_real_garden() {
    let store = Scratch::new();
    // The lexical pointer gate is set for a store of one record, whose bm25 stays far below the
    // default's corpus scale.
    let _daemon = Garden::start(&store, "[garden.api]\npointer_min_lexical = 0\n\n");
    let client = garden::Client::new(store.path("garden.sock"));
    let proposed = |input: Value| {
        let mut registry = Registry::new();
        registry
            .register(Box::new(GardenPropose::new(
                client.clone(),
                Origin::TopLevelOwner,
            )))
            .unwrap();
        registry
            .register(Box::new(GardenSearch::new(client.clone())))
            .unwrap();
        let (name, input) = match input {
            Value::Object(mut map) => {
                let name = map.remove("tool").unwrap();
                (name.as_str().unwrap().to_owned(), map)
            }
            _ => unreachable!(),
        };
        let interrupt = Interrupt::new();
        ok(&registry.execute(
            &name,
            &input,
            Context {
                cwd: &store.0,
                interrupt: &interrupt,
            },
        ))
    };

    let seeded = proposed(json!({
        "tool": "garden_propose",
        "fact": "Zorbalina keeps the lantern in the greenhouse.",
        "entity": "Zorbalina",
        "source_ref": "owner message"
    }));
    let found = proposed(json!({"tool": "garden_search", "q": "Zorbalina lantern greenhouse"}));
    let context = recall(&client, "Where does Zorbalina keep the lantern greenhouse?").unwrap();

    assert_eq!(seeded["status"], "seeded");
    let record = seeded["ref"].as_str().unwrap();
    assert!(record.starts_with("seed:"), "{seeded}");
    let facts = found["facts"].as_array().unwrap();
    assert_eq!(facts.len(), 1, "{found}");
    assert_eq!(facts[0]["ref"], record);
    assert_eq!(
        facts[0]["fact"],
        "Zorbalina keeps the lantern in the greenhouse."
    );
    assert_eq!(facts[0]["source_kind"], "owner");
    assert_eq!(facts[0]["source_ref"], "owner message");
    assert_eq!(facts[0]["unprocessed"], true);
    let context = context.expect("the record's text in the turn context");
    assert!(
        context.contains(&format!(
            "\n- Zorbalina keeps the lantern in the greenhouse. [{record}, from "
        )),
        "{context}"
    );
    assert!(
        context.contains("] (unprocessed)\n</memory-context>"),
        "{context}"
    );
}

/// `garden_review` reads C7 `reconcile_review` with its filters and shows each change with
/// both facts, the reviewer's reason and its state, and the page's continuation (ADR-0096).
#[test]
fn garden_review_lists_the_judges_changes_with_both_facts_and_its_reason() {
    let body = json!({"changes": [{"change_id": 4, "at": 1_700_000_000, "entity": "shed",
        "entity_name": "Shed", "relation": "contradiction", "applied": "contradiction",
        "state": "open", "new": {"fact_id": "f:9", "fact": "The shed is blue."},
        "earlier": {"fact_id": "f:3", "fact": "The shed is red."}, "note": "blue vs red",
        "judge": "model-a judge-v1", "basis": "dense", "proposal_id": "p31"}], "next": 4});
    let fake = garden_answering("POST /v1/reconcile_review", 200, &body);
    let out = call(
        &fake,
        Origin::TopLevelOwner,
        "garden_review",
        json!({"relation": "contradiction", "open": true, "limit": 500}),
    );
    let answer = ok(&out);
    let change = &answer["changes"][0];
    assert_eq!(change["change"], 4);
    assert_eq!(change["entity"], "Shed");
    assert_eq!(change["state"], "open");
    assert_eq!(change["new"], "The shed is blue.");
    assert_eq!(change["earlier_ref"], "f:3");
    assert_eq!(change["why"], "blue vs red");
    assert_eq!(answer["next_before"], 4);
    assert_eq!(
        bodies(&fake),
        [json!({"relation": "contradiction", "open": true, "limit": 50})]
    );
    let refused = call(
        &fake,
        Origin::TopLevelOwner,
        "garden_review",
        json!({"relation": "same"}),
    );
    assert!(error(&refused).contains("relation must be"), "{refused:?}");
}

/// `garden_review` with `list: merges` reads C7 `merge_review` with its paging and shows each
/// merge with both names and entity ids, who made it, the judge's reason and its state.
#[test]
fn garden_review_lists_the_entity_merges_with_both_names_and_their_paging() {
    let body = json!({"merges": [
        {"merge_id": 7, "at": 1_700_000_000, "kind": "person",
            "from": {"entity": "e:sasha", "name": "Sasha Kern"},
            "into": {"entity": "e:alexander", "name": "Alexander Kern"},
            "by": "night", "judge": "model-a merge-v1", "reason": "a diminutive", "state": "undone",
            "undone_at": 1_700_000_060},
        {"merge_id": 5, "at": 1_700_000_000, "kind": "place",
            "from": {"entity": "e:2", "name": "Shed"}, "into": {"entity": "e:1", "name": "Old shed"},
            "by": "owner", "state": "applied"}], "next": 5});
    let fake = garden_answering("POST /v1/merge_review", 200, &body);
    let out = call(
        &fake,
        Origin::TopLevelOwner,
        "garden_review",
        json!({"list": "merges", "limit": 0, "before": 9}),
    );
    let answer = ok(&out);
    assert_eq!(
        answer["merges"][0],
        json!({"merge": 7, "at": "2023-11-14T22:13:20Z", "kind": "person",
            "from": "Sasha Kern", "from_ref": "e:sasha",
            "into": "Alexander Kern", "into_ref": "e:alexander", "by": "night",
            "judge": "model-a merge-v1", "why": "a diminutive", "state": "undone",
            "undone_at": "2023-11-14T22:14:20Z"})
    );
    assert_eq!(
        answer["merges"][1],
        json!({"merge": 5, "at": "2023-11-14T22:13:20Z", "kind": "place", "from": "Shed",
            "from_ref": "e:2", "into": "Old shed", "into_ref": "e:1", "by": "owner",
            "state": "applied"})
    );
    assert_eq!(answer["next_before"], 5);
    assert_eq!(bodies(&fake), [json!({"limit": 1, "before": 9})]);
}

/// The change filters and an unknown list are refused before the garden is asked.
#[test]
fn garden_review_refuses_change_filters_with_list_merges() {
    let fake = garden_answering("POST /v1/merge_review", 200, &json!({"merges": []}));
    for input in [
        json!({"list": "merges", "entity": "e:1"}),
        json!({"list": "merges", "relation": "duplicate"}),
        json!({"list": "merges", "open": false}),
    ] {
        let refused = call(&fake, Origin::TopLevelOwner, "garden_review", input);
        assert!(
            error(&refused).contains("filter only list changes"),
            "{refused:?}"
        );
    }
    let refused = call(
        &fake,
        Origin::TopLevelOwner,
        "garden_review",
        json!({"list": "facts"}),
    );
    assert_eq!(error(&refused), "list must be changes or merges");
    assert_eq!(bodies(&fake), Vec::<Value>::new());
}
