//! The night gardener (ADR-0078) through `night::run` on a scripted gateway, a fake C7 garden
//! that keeps a seedbed and a forget queue in memory, and a fake C10 archive of synthetic
//! history: the seedbed into `seedbed_done`, a malformed answer asked again with its parse error
//! and then leaving its batch, a candidate that breaks its schema dropped alone, the screen
//! dropping candidates about the assistant or an outsider in stages a and c, a batch whose
//! answer hits `max_tokens` split in halves down to one record, the forget
//! queue cleared, three sessions into candidates and forest records with a rerun sending nothing,
//! a failed session not stopping the night and tried again on every later one, the
//! spend limit stopping a run that the next run resumes, a dry run sending and writing
//! nothing, and the judge of stage d (ADR-0096): hinted facts in calls of whole entities into
//! `reconcile_done` with its counts, a malformed answer leaving its facts, and its own budget;
//! and the merge judge of stage e (ADR-0178): pairs of entities from `merge_take` in calls of
//! `MERGE_BATCH` into `merge_done`, the garden's outcomes counted, a malformed answer leaving its
//! pairs, a budget of its own, its own model label and timeouts, and its dry run; and the merge
//! pass over stage e's walk with its report of every pair, judging only or applying; and a call
//! answered `busy` or whose connection was lost sent again with a bounded backoff where a repeat
//! applies nothing twice; and the archive's pull before stage c, its dialogue read by the stage and
//! a failed pull named in the summary while the stage goes on; and stage c's counts per source in
//! the summary line and the `total` line, an empty source and one a session limit left unfinished;
//! and stage d's bounded wait for the hints of the facts the run proposed; and stage c over a list
//! of sources, a source left out of it untouched and its done lines kept, or over the whole
//! archive, with parallel calls on groups of their own under one budget, packs of a
//! group's small units, two parallel callers stating one fact in different words leaving
//! one fact once the judge merged them, and caller threads the OS refuses, and a unit an earlier
//! night did sending only the entries it gained since, also from a two-field done line, with what
//! the walk's `cursor.json` covers left out, its reads and counts, and its dry run; and a
//! garden answer over the client's body limit ending its stage alone; and the facts a night
//! defers, counted as it ends and judged by the next one before it extracts, on the extraction's
//! money once the judge's own is spent; and the budget of stages a and c without `max_usd`, a share
//! of the weekly limit of synthetic subscriptions, with its source in the summary and the report;
//! and what the owner said years ago, in the workspace-built `paseka-garden serve`: a changing state
//! history with an end, a lasting fact current; and the summaries of people of stage g, from
//! `summary_take` into `summary_done`: a bad answer or a refusal costing only its people, nobody
//! asked twice in a run, its share of the run's budget, and its dry run.

#![allow(missing_docs, clippy::unwrap_used)]

mod fake_archive;
mod fake_gateway;
mod fake_limits;
mod real_garden;

use std::collections::VecDeque;
use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fake_archive::{entry, of_kind};
use fake_gateway::{
    Answer, FakeGateway, Request, STREAM_HEAD, Scratch, chunk, json_bytes, line, route, stop, text,
    usage_of,
};
use fake_limits::{DAY, Route, Subscriptions, login, store_estimate, weekly};
use paseka_engine::config::Config;
use paseka_engine::garden;
use paseka_engine::gateway::Client;
use paseka_engine::journal::unix_now;
use paseka_engine::night::budget::Source;
use paseka_engine::night::extract::{self, About, Gateway};
use paseka_engine::night::spend::{Prices, estimate_tokens};
use paseka_engine::night::{self, Options, Pass, PassTotals, Settings, Stage, Stop};
use paseka_engine::weekly_limit::FILE as WEEKLY_LIMITS;
use paseka_engine::wire::c4g::StopReason;
use paseka_engine::wire::{c7, c10};
use real_garden::Garden;
use serde_json::{Value, json};

/// One seedbed record of the fake garden.
#[derive(Clone)]
struct Seed {
    seq: u64,
    candidate: c7::ProposeRequest,
    done: Option<Vec<c7::ProposeRequest>>,
}

/// The fake garden's dense side.
#[derive(Clone, Copy, Default)]
enum Hinting {
    /// `off`: the take hints every fact the edge accepts.
    #[default]
    Off,
    /// `ready`: the facts the edge accepts wait for their hints through this many more polls of
    /// `health`.
    After(u32),
    /// `ready`, never hinting the facts the edge accepts.
    Never,
    /// `off`, and the garden keeps the facts the edge accepts: one of an entity that already
    /// has facts waits for the judge with them as its hints, and a `duplicate` verdict merges it
    /// away, as the garden's own dense hints and `reconcile_done` do.
    Entity,
}

#[derive(Default)]
struct GardenState {
    seeds: Vec<Seed>,
    /// Forget rows: id, fact id, taken.
    queue: Vec<(u64, String, bool)>,
    /// Facts the forget queue closed.
    closed: Vec<String>,
    /// Every `propose` request.
    proposed: Vec<c7::ProposeRequest>,
    /// The facts waiting with their hints for the judge.
    hinted: Vec<c7::ReconcileItem>,
    /// Every `reconcile_done` request.
    judged: Vec<c7::ReconcileDoneRequest>,
    /// The pairs of entities `merge_take` offers until judged.
    pairs: Vec<c7::MergeItem>,
    /// The outcomes `merge_done` gives its items in turn; past them, `merged` for `same` and
    /// `recorded` otherwise.
    merge_outcomes: VecDeque<&'static str>,
    /// Every `merge_done` request.
    merges: Vec<c7::MergeDoneRequest>,
    /// How the facts the edge accepts get their hints.
    hinting: Hinting,
    /// Facts of earlier runs that wait for hints and never get them in a run.
    earlier_waiting: u64,
    /// What the facts the next `seedbed_done` accepts become for the judge once hinted.
    incoming: Vec<c7::ReconcileItem>,
    /// The facts the edge accepted that wait for their hints.
    unhinted: Vec<c7::ReconcileItem>,
    /// Under `Hinting::Entity`, the live facts: id, entity and text.
    live: Vec<(String, String, String)>,
    /// Under `Hinting::Entity`, the facts the edge accepted.
    facts: u64,
    /// The people `summary_take` offers until their summary is stored.
    due: Vec<c7::SummaryPerson>,
    /// The people whose summary `summary_done` refuses.
    refuses: Vec<&'static str>,
    /// Every `summary_done` request.
    summaries: Vec<c7::SummaryDoneRequest>,
    /// The methods among `reconcile_take` and `merge_take` that answer a body over the night
    /// client's limit.
    over_limit: Vec<&'static str>,
}

/// A `200` answer of one byte over the night client's body limit of 1 MiB.
fn over_limit() -> Vec<u8> {
    json_bytes(200, &vec![b' '; 1024 * 1024 + 1])
}

fn candidate(fact: &str, source_ref: &str) -> c7::ProposeRequest {
    serde_json::from_value(json!({"fact": fact, "source_ref": source_ref, "source_kind": "owner"}))
        .unwrap()
}

/// A garden whose edge accepts a candidate of confidence 0.6 or more and queues the others.
#[allow(
    clippy::too_many_lines,
    reason = "one responder per C7 method of the fake"
)]
fn fake_garden(state: &Arc<Mutex<GardenState>>) -> FakeGateway {
    let fake = FakeGateway::start(vec![]);
    let edge = |c: &c7::ProposeRequest, n: usize| {
        let accepted = c.confidence.unwrap_or(1.0) >= 0.6;
        json!({"proposal_id": format!("p-{n}"),
            "status": if accepted { "accepted" } else { "queued" },
            "reason": if accepted { Value::Null } else { "low_confidence".into() }})
    };
    let s = Arc::clone(state);
    fake.respond(
        "POST /v1/seedbed_take",
        Box::new(move |request| {
            let take: c7::SeedbedTakeRequest = serde_json::from_slice(&request.body).unwrap();
            let after = take
                .after
                .map_or(0, |r| r["seed:".len()..].parse::<u64>().unwrap());
            let state = s.lock().unwrap();
            let records: Vec<Value> = state
                .seeds
                .iter()
                .filter(|r| r.done.is_none() && r.seq > after)
                .take(usize::try_from(take.limit.unwrap_or(50)).unwrap())
                .map(|r| {
                    json!({"ref": format!("seed:{}", r.seq), "candidate": r.candidate,
                        "written_at": 1_700_000_000})
                })
                .collect();
            json_bytes(
                200,
                &serde_json::to_vec(&json!({"records": records})).unwrap(),
            )
        }),
    );
    let s = Arc::clone(state);
    fake.respond(
        "POST /v1/seedbed_done",
        Box::new(move |request| {
            let done: c7::SeedbedDoneRequest = serde_json::from_slice(&request.body).unwrap();
            let mut state = s.lock().unwrap();
            let mut items = Vec::new();
            for item in done.items {
                let seq: u64 = item.r#ref["seed:".len()..].parse().unwrap();
                let seed = state.seeds.iter_mut().find(|r| r.seq == seq).unwrap();
                let candidates = item
                    .candidates
                    .clone()
                    .unwrap_or_else(|| vec![seed.candidate.clone()]);
                let outcomes: Vec<Value> = candidates
                    .iter()
                    .enumerate()
                    .map(|(n, c)| edge(c, n))
                    .collect();
                seed.done.get_or_insert(candidates.clone());
                if matches!(state.hinting, Hinting::Entity) {
                    for (c, o) in candidates.iter().zip(&outcomes) {
                        if o["status"] != "accepted" {
                            continue;
                        }
                        state.facts += 1;
                        let id = format!("f-{}", state.facts);
                        let entity = c.entity.clone().unwrap_or_default();
                        let hints: Vec<c7::Fact> = state
                            .live
                            .iter()
                            .filter(|f| f.1 == entity)
                            .map(|f| garden_fact(&f.0, &f.2))
                            .collect();
                        if !hints.is_empty() {
                            let seq = state.hinted.len() as u64 + 1;
                            state.hinted.push(c7::ReconcileItem {
                                seq,
                                entity: "ada-example".to_owned(),
                                entity_name: entity.clone(),
                                fact: garden_fact(&id, &c.fact),
                                hints,
                                basis: c7::HintBasis::Dense,
                                embedder: Some("e5".to_owned()),
                            });
                        }
                        state.live.push((id, entity, c.fact.clone()));
                    }
                }
                if outcomes.iter().any(|o| o["status"] == "accepted") {
                    let arrived = std::mem::take(&mut state.incoming);
                    let hinting = state.hinting;
                    match hinting {
                        Hinting::Off | Hinting::Entity => state.hinted.extend(arrived),
                        Hinting::After(_) | Hinting::Never => state.unhinted.extend(arrived),
                    }
                }
                items.push(json!({"ref": item.r#ref, "outcomes": outcomes}));
            }
            json_bytes(200, &serde_json::to_vec(&json!({"items": items})).unwrap())
        }),
    );
    let s = Arc::clone(state);
    fake.respond(
        "POST /v1/propose",
        Box::new(move |request| {
            let propose: c7::ProposeRequest = serde_json::from_slice(&request.body).unwrap();
            let mut state = s.lock().unwrap();
            state.proposed.push(propose.clone());
            let existing = state
                .seeds
                .iter()
                .find(|r| r.candidate == propose)
                .map(|r| r.seq);
            let seq = existing.unwrap_or_else(|| {
                let seq = state.seeds.len() as u64 + 1;
                state.seeds.push(Seed {
                    seq,
                    candidate: propose,
                    done: None,
                });
                seq
            });
            let answer = json!({"proposal_id": format!("seed:{seq}"), "status": "seeded"});
            json_bytes(200, &serde_json::to_vec(&answer).unwrap())
        }),
    );
    let s = Arc::clone(state);
    fake.respond(
        "POST /v1/reconcile_take",
        Box::new(move |request| {
            let take: c7::ReconcileTakeRequest = serde_json::from_slice(&request.body).unwrap();
            let state = s.lock().unwrap();
            if state.over_limit.contains(&"reconcile_take") {
                return over_limit();
            }
            let items: Vec<&c7::ReconcileItem> = state
                .hinted
                .iter()
                .filter(|i| i.seq > take.after.unwrap_or(0))
                .take(usize::try_from(take.limit.unwrap_or(50)).unwrap())
                .collect();
            json_bytes(200, &serde_json::to_vec(&json!({"items": items})).unwrap())
        }),
    );
    let s = Arc::clone(state);
    fake.respond(
        "POST /v1/reconcile_done",
        Box::new(move |request| {
            let done: c7::ReconcileDoneRequest = serde_json::from_slice(&request.body).unwrap();
            let mut state = s.lock().unwrap();
            let mut items = Vec::new();
            for item in &done.items {
                state
                    .hinted
                    .retain(|h| h.fact.fact_id.as_deref() != Some(item.fact_id.as_str()));
                if item
                    .verdicts
                    .iter()
                    .any(|v| v.relation == c7::ReconcileRelation::Duplicate)
                {
                    state.live.retain(|f| f.0 != item.fact_id);
                }
                let outcomes: Vec<Value> = item
                    .verdicts
                    .iter()
                    .map(|v| {
                        let applied = match v.relation {
                            c7::ReconcileRelation::Duplicate => "merged",
                            c7::ReconcileRelation::Supersedes => "superseded",
                            c7::ReconcileRelation::Contradiction => "contradiction",
                        };
                        json!({"hint": v.hint, "relation": v.relation, "applied": applied,
                            "change_id": 1})
                    })
                    .collect();
                items.push(json!({"fact_id": item.fact_id, "outcomes": outcomes}));
            }
            state.judged.push(done);
            json_bytes(200, &serde_json::to_vec(&json!({"items": items})).unwrap())
        }),
    );
    merge_responders(&fake, state);
    summary_responders(&fake, state);
    health_responder(&fake, state);
    let s = Arc::clone(state);
    fake.respond(
        "POST /v1/forget_take",
        Box::new(move |request| {
            let take: c7::ForgetTakeRequest = serde_json::from_slice(&request.body).unwrap();
            let state = s.lock().unwrap();
            let rows: Vec<Value> = state
                .queue
                .iter()
                .filter(|(id, _, taken)| !taken && *id > take.after.unwrap_or(0))
                .map(|(id, fact, _)| {
                    json!({"id": id, "fact_id": fact, "ref": "seed:1", "marked_at": 1,
                        "reason": "wrong", "queued_at": 1})
                })
                .collect();
            json_bytes(200, &serde_json::to_vec(&json!({"rows": rows})).unwrap())
        }),
    );
    let s = Arc::clone(state);
    fake.respond(
        "POST /v1/forget_done",
        Box::new(move |request| {
            let done: c7::ForgetDoneRequest = serde_json::from_slice(&request.body).unwrap();
            let mut state = s.lock().unwrap();
            let mut items = Vec::new();
            for id in done.ids {
                let row = state.queue.iter_mut().find(|r| r.0 == id).unwrap();
                let closed = !row.2;
                row.2 = true;
                let fact = row.1.clone();
                if closed {
                    state.closed.push(fact.clone());
                }
                items.push(json!({"id": id, "fact_id": fact, "closed": closed}));
            }
            json_bytes(200, &serde_json::to_vec(&json!({"items": items})).unwrap())
        }),
    );
    fake
}

/// `merge_take` offering the pairs not yet judged, and `merge_done` recording its request and
/// answering each item from the script of outcomes.
fn merge_responders(fake: &FakeGateway, state: &Arc<Mutex<GardenState>>) {
    let s = Arc::clone(state);
    fake.respond(
        "POST /v1/merge_take",
        Box::new(move |request| {
            let take: c7::MergeTakeRequest = serde_json::from_slice(&request.body).unwrap();
            let state = s.lock().unwrap();
            if state.over_limit.contains(&"merge_take") {
                return over_limit();
            }
            let limit = usize::try_from(take.limit.unwrap_or(20)).unwrap();
            let items: Vec<&c7::MergeItem> = state.pairs.iter().take(limit).collect();
            json_bytes(200, &serde_json::to_vec(&json!({"items": items})).unwrap())
        }),
    );
    let s = Arc::clone(state);
    fake.respond(
        "POST /v1/merge_done",
        Box::new(move |request| {
            let done: c7::MergeDoneRequest = serde_json::from_slice(&request.body).unwrap();
            let mut state = s.lock().unwrap();
            let mut items = Vec::new();
            for item in &done.items {
                state
                    .pairs
                    .retain(|p| p.a.entity != item.a || p.b.entity != item.b);
                let outcome = state.merge_outcomes.pop_front().unwrap_or(
                    if item.decision == c7::MergeDecision::Same {
                        "merged"
                    } else {
                        "recorded"
                    },
                );
                let mut answer = json!({"a": item.a, "b": item.b, "outcome": outcome,
                    "superseded": []});
                match outcome {
                    "merged" => {
                        answer["merge_id"] = 1.into();
                        answer["into"] = item.a.clone().into();
                        answer["superseded"] = json!(["f-old"]);
                    }
                    "refused" => answer["why"] = "two birthdays".into(),
                    _ => {}
                }
                items.push(answer);
            }
            state.merges.push(done);
            json_bytes(200, &serde_json::to_vec(&json!({"items": items})).unwrap())
        }),
    );
}

/// Most people of one `summary_take` page of the fake garden, as the size of a page bounds the
/// real one's.
const DUE_PAGE: usize = 3;

/// `summary_take` offering the people due but those of `skip`, [`DUE_PAGE`] at a time, and
/// `summary_done` recording its request and storing what `refuses` does not name.
fn summary_responders(fake: &FakeGateway, state: &Arc<Mutex<GardenState>>) {
    let s = Arc::clone(state);
    fake.respond(
        "POST /v1/summary_take",
        Box::new(move |request| {
            let take: c7::SummaryTakeRequest = serde_json::from_slice(&request.body).unwrap();
            let skip = take.skip.unwrap_or_default();
            let state = s.lock().unwrap();
            let due: Vec<&c7::SummaryPerson> = state
                .due
                .iter()
                .filter(|p| !skip.contains(&p.entity))
                .collect();
            let answer = json!({"people": due.iter().take(DUE_PAGE).collect::<Vec<_>>(),
                "more": due.len() > DUE_PAGE});
            json_bytes(200, &serde_json::to_vec(&answer).unwrap())
        }),
    );
    let s = Arc::clone(state);
    fake.respond(
        "POST /v1/summary_done",
        Box::new(move |request| {
            let done: c7::SummaryDoneRequest = serde_json::from_slice(&request.body).unwrap();
            let mut state = s.lock().unwrap();
            let mut items = Vec::new();
            for item in &done.items {
                if state.refuses.contains(&item.entity.as_str()) {
                    items.push(json!({"entity": item.entity, "outcome": "refused",
                        "reason": "unknown_fact"}));
                } else {
                    state.due.retain(|p| p.entity != item.entity);
                    items.push(json!({"entity": item.entity, "outcome": "stored"}));
                }
            }
            state.summaries.push(done);
            json_bytes(200, &serde_json::to_vec(&json!({"items": items})).unwrap())
        }),
    );
}

/// `health` with the facts waiting for hints, hinting those of `Hinting::After` once its polls
/// are spent.
fn health_responder(fake: &FakeGateway, state: &Arc<Mutex<GardenState>>) {
    let s = Arc::clone(state);
    fake.respond(
        "POST /v1/health",
        Box::new(move |_| {
            let mut state = s.lock().unwrap();
            let hinting = state.hinting;
            if let Hinting::After(polls) = hinting
                && !state.unhinted.is_empty()
            {
                if polls == 0 {
                    let ready = std::mem::take(&mut state.unhinted);
                    state.hinted.extend(ready);
                } else {
                    state.hinting = Hinting::After(polls - 1);
                }
            }
            let dense = match state.hinting {
                Hinting::Off | Hinting::Entity => "off",
                Hinting::After(_) | Hinting::Never => "ready",
            };
            let none = json!({"duplicate": 0, "supersedes": 0, "contradiction": 0});
            let reconcile = json!({"waiting": state.earlier_waiting + state.unhinted.len() as u64,
                "hinted": state.hinted.len(), "hinted_dense": 0, "hinted_lexical": 0,
                "without_hints": 0, "hints_offered": 0, "judged": 0, "judged_lexical": 0,
                "verdicts": none, "compatible": 0, "applied": none, "stale": 0,
                "not_applied": 0, "undone": none, "judge_calls": 0, "judge_failures": 0,
                "judge_timeouts": 0, "judge_tokens_in": 0, "judge_tokens_out": 0,
                "latency": []});
            let answer = json!({"version": "paseka-garden 0.0.0", "dense": dense,
                "failed_proposes": 0, "unpublished_misses": 0, "reconcile": reconcile});
            json_bytes(200, &serde_json::to_vec(&answer).unwrap())
        }),
    );
}

/// An archive serving `listed` of the source `old-runtime` by `seq` and `pending` of the source
/// `dialogue` once a `sync` pulled them, whose forest keeps every `forest_put` and replaces a
/// current record of the same session sharing a link, as the archive does.
fn fake_archive(listed: Vec<c10::Listed>, pending: Vec<c10::Listed>) -> FakeGateway {
    archive_over(&fake_archive::entries("old-runtime", listed), pending)
}

/// [`fake_archive`] serving `entries`, which a test may add to between runs.
fn archive_over(entries: &fake_archive::Entries, pending: Vec<c10::Listed>) -> FakeGateway {
    let fake = FakeGateway::start(vec![]);
    let pending = Mutex::new(pending);
    let pulled = Arc::clone(entries);
    fake.respond(
        "POST /v1/sync",
        Box::new(move |_| {
            let put = std::mem::take(&mut *pending.lock().unwrap());
            let answer = c10::SyncResponse {
                put: put.len() as u64,
                synced: true,
            };
            pulled
                .lock()
                .unwrap()
                .extend(put.into_iter().map(|e| ("dialogue".to_owned(), e)));
            json_bytes(200, &serde_json::to_vec(&answer).unwrap())
        }),
    );
    let forest: Mutex<Vec<(c10::ForestPutRequest, bool)>> = Mutex::default();
    fake.respond(
        "POST /v1/forest_put",
        Box::new(move |request| {
            let put: c10::ForestPutRequest = serde_json::from_slice(&request.body).unwrap();
            let mut forest = forest.lock().unwrap();
            let mut replaced = Vec::new();
            for (n, (old, current)) in forest.iter_mut().enumerate() {
                let shares = old.links.iter().any(|l| put.links.contains(l));
                if *current && old.session == put.session && shares {
                    *current = false;
                    replaced.push(n as u64 + 1);
                }
            }
            forest.push((put, true));
            let answer = c10::ForestPutResponse {
                id: forest.len() as u64,
                status: c10::PutStatus::Stored,
                replaced: (!replaced.is_empty()).then_some(replaced),
            };
            json_bytes(200, &serde_json::to_vec(&answer).unwrap())
        }),
    );
    fake_archive::serve(&fake, entries);
    fake
}

/// Three sessions of two kept messages each, a session row and a tool message.
fn history() -> Vec<c10::Listed> {
    let mut entries = Vec::new();
    let mut seq = 0;
    for s in 1..=3 {
        seq += 1;
        entries.push(entry(seq, &format!("s-{s}"), "system", 0.0, "session row"));
        for (m, who) in [(1, "user"), (2, "tool"), (3, "assistant")] {
            seq += 1;
            let at = f64::from(1_700_000_000 + s * 1_000 + m);
            let text = format!("session {s} message {m}: Ada Example lives in Town {s}.");
            entries.push(entry(seq, &format!("s-{s}/m-{m}"), who, at, &text));
        }
    }
    entries
}

/// A turn answering `answer` with `input` and `output` tokens.
fn turn(answer: &str, input: u64, output: u64) -> Answer {
    Answer::Events(vec![
        route(),
        text(answer),
        usage_of(input, output),
        stop(StopReason::End),
    ])
}

fn history_answer(n: u32) -> String {
    json!({"summary": format!("Session {n}: Ada's town."),
        "candidates": [{"entity": "Ada Example", "kind": "person",
            "fact": format!("Ada Example lives in Town {n}."), "message": 1,
            "attribute": "home_city", "confidence": 0.9, "about": "person"}]})
    .to_string()
}

struct Rig {
    gateway: FakeGateway,
    garden: FakeGateway,
    archive: FakeGateway,
    state: Arc<Mutex<GardenState>>,
    dir: Scratch,
}

impl Rig {
    fn new(script: Vec<Answer>, entries: Vec<c10::Listed>) -> Self {
        Self::with_archive(script, fake_archive(entries, Vec::new()))
    }

    fn with_archive(script: Vec<Answer>, archive: FakeGateway) -> Self {
        let state = Arc::new(Mutex::new(GardenState::default()));
        Self {
            gateway: FakeGateway::start(script),
            garden: fake_garden(&state),
            archive,
            state,
            dir: Scratch::new(),
        }
    }

    fn settings(&self) -> Settings {
        Settings {
            gateway: Some(self.gateway.socket().to_owned()),
            qbd: self.dir.path("no-qbd"),
            qbd_bearer_file: None,
            garden: Some(self.garden.socket().to_owned()),
            archive: Some(self.archive.socket().to_owned()),
            state: Some(self.dir.path("night")),
            route: "small".to_owned(),
            max_usd: Some(1.0),
            weekly_share: night::DEFAULT_WEEKLY_SHARE,
            prices: Prices::DEFAULT,
            max_prompt_tokens: 60_000,
            max_tokens: 8_192,
            timeout: Duration::from_secs(10),
            seed_batch: 50,
            judge_max_usd: 1.0,
            judge_batch: 25,
            sources: vec!["old-runtime".to_owned()],
            message_chars: 3_000,
            retry_base: Duration::from_millis(1),
            hint_wait: Duration::from_secs(10),
            concurrency: 1,
            caller: night::caller_thread,
            pack_tokens: 0,
            judge_reserve_tokens: 0,
            judge_min_cosine: 0.0,
            judge_backlog_first: false,
            person_min_facts: 1,
            summary_min_facts: 1,
            min_matters: (0, 0),
        }
    }

    fn run(
        &self,
        settings: &Settings,
        stages: &[Stage],
        limit: Option<u64>,
    ) -> (Stop, night::Totals, Option<PathBuf>) {
        let options = Options {
            dry_run: false,
            stages: stages.to_vec(),
            limit_sessions: limit,
        };
        let mut model = self.model(settings);
        let mut out = Vec::new();
        night::run(settings, &options, Some(&mut model), &mut out)
    }

    fn model(&self, settings: &Settings) -> Gateway {
        Gateway::new(
            Client::new(
                self.gateway.socket(),
                Duration::from_secs(5),
                Duration::from_secs(10),
            ),
            settings.route.clone(),
            settings.max_tokens,
            settings.timeout,
            "test".to_owned(),
        )
    }

    /// A merge pass writing its report to `out`, with what it printed.
    fn pass(
        &self,
        settings: &Settings,
        out: &Path,
        apply: bool,
    ) -> (Result<(Stop, PassTotals), String>, String) {
        let pass = Pass {
            out: out.to_owned(),
            apply,
        };
        let mut model = self.model(settings);
        let mut printed = Vec::new();
        let result = night::merge_pass(settings, &pass, Some(&mut model), &mut printed);
        (result, String::from_utf8(printed).unwrap())
    }

    fn turns(&self) -> usize {
        self.gateway
            .requests()
            .iter()
            .filter(|r| r.target() == "POST /v1/model/turn")
            .count()
    }
}

/// The `forest_put` requests a fake archive received, in order.
fn forest_puts(archive: &FakeGateway) -> Vec<c10::ForestPutRequest> {
    archive
        .requests()
        .iter()
        .filter(|r| r.target() == "POST /v1/forest_put")
        .map(|r| serde_json::from_slice(&r.body).unwrap())
        .collect()
}

fn report(path: &PathBuf) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn seed(state: &Arc<Mutex<GardenState>>, text: &str, source_ref: &str) {
    let mut state = state.lock().unwrap();
    let seq = state.seeds.len() as u64 + 1;
    state.seeds.push(Seed {
        seq,
        candidate: candidate(text, source_ref),
        done: None,
    });
}

#[test]
fn seedbed_records_go_through_the_model_to_seedbed_done_with_their_evidence() {
    let answer = json!({"records": [
        {"ref": "seed:1", "candidates": [{"entity": "Ada Example", "kind": "person",
            "fact": "Ada Example lives at 9 Sample Road.", "attribute": "address",
            "confidence": 0.9, "about": "person"}]},
        {"ref": "seed:2", "candidates": [{"entity": "Cafe Moss", "kind": "place",
            "fact": "Cafe Moss closes at 18:00.", "confidence": 0.3, "about": "world"}]},
        {"ref": "seed:3", "candidates": []}]})
    .to_string();
    let rig = Rig::new(vec![turn(&answer, 2_000, 300)], Vec::new());
    seed(&rig.state, "Ada lives at 9 Sample Road now.", "c8:11");
    seed(&rig.state, "Cafe Moss closes early.", "c8:12");
    seed(&rig.state, "hello", "c8:13");
    {
        let mut state = rig.state.lock().unwrap();
        let mut secret = candidate("The router password is in the vault.", "c8:14");
        secret.secret_ref = Some("vault:home/router".to_owned());
        secret.entity = Some("Router".to_owned());
        state.seeds.push(Seed {
            seq: 4,
            candidate: secret,
            done: None,
        });
    }
    let (stop, totals, path) = rig.run(&rig.settings(), &[Stage::Seedbed], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(rig.turns(), 1);
    let turn: Value = serde_json::from_slice(&rig.gateway.requests()[0].body).unwrap();
    let prompt = turn["messages"][0]["content"][0]["text"].as_str().unwrap();
    assert!(prompt.contains("seed:1") && prompt.contains("seed:3"));
    assert!(
        !prompt.contains("vault"),
        "a secret pointer never reaches the model"
    );
    assert!(
        turn["system"]
            .as_str()
            .unwrap()
            .contains("other contacts are ordinary facts")
    );
    let state = rig.state.lock().unwrap();
    let first = &state.seeds[0].done.as_ref().unwrap()[0];
    assert_eq!(first.source_ref, "c8:11");
    assert_eq!(first.source_kind, Some(c7::SourceKind::Owner));
    assert_eq!(first.entity.as_deref(), Some("Ada Example"));
    assert_eq!(first.attribute.as_deref(), Some("address"));
    assert_eq!(state.seeds[2].done.as_ref().unwrap().len(), 0);
    assert_eq!(
        state.seeds[3].done.as_ref().unwrap()[0]
            .secret_ref
            .as_deref(),
        Some("vault:home/router")
    );
    assert_eq!(
        (
            totals.taken,
            totals.proposed,
            totals.accepted,
            totals.digest
        ),
        (4, 3, 2, 1)
    );
    assert_eq!((totals.tokens_in, totals.tokens_out), (2_000, 300));
    assert!((totals.usd - (2_000.0 * 1.0 + 300.0 * 5.0) / 1e6).abs() < 1e-12);
    let lines = report(path.as_ref().unwrap());
    assert_eq!(lines.last().unwrap()["type"], "total");
    assert_eq!(lines.last().unwrap()["stop"], "done");
}

/// The regression of seed 9436 of the owner's garden (issue 08445638bb5e8030e296): a line of a
/// 2026-10-19 log section about a contractor vacancy, imported with its file's date 2026-11-22,
/// became an `employer` fact about the owner dated 2026-11-22. The model now sees the record's
/// `source_ref` and its section date and not the file's date, and a fact it leaves undated starts
/// on the section's date.
#[test]
fn a_record_of_a_dated_log_section_keeps_its_section_date_and_the_subject_rule() {
    let section = 1_792_368_000.0; // 2026-10-19
    let file_date = 1_795_305_600.0; // 2026-11-22
    let fixture: c7::ProposeRequest =
        serde_json::from_str(include_str!("fixtures/night/seed-9436.json")).unwrap();
    assert_eq!(fixture.valid_from, Some(file_date));
    let answer = json!({"records": [
        {"ref": "seed:1", "candidates": [{"entity": "Bellingcat", "kind": "event",
            "fact": "Bellingcat offers an AI Engineer contract of 20 or 40 h/week.",
            "confidence": 0.7, "about": "world"}]}]})
    .to_string();
    let rig = Rig::new(vec![turn(&answer, 500, 100)], Vec::new());
    rig.state.lock().unwrap().seeds.push(Seed {
        seq: 1,
        candidate: fixture.clone(),
        done: None,
    });
    let (stop, _, _) = rig.run(&rig.settings(), &[Stage::Seedbed], None);
    assert_eq!(stop, Stop::Done);
    let turn: Value = serde_json::from_slice(&rig.gateway.requests()[0].body).unwrap();
    let prompt = turn["messages"][0]["content"][0]["text"].as_str().unwrap();
    let line: Value = serde_json::from_str(prompt.lines().next().unwrap()).unwrap();
    assert_eq!(
        line["source_ref"].as_str(),
        Some(fixture.source_ref.as_str())
    );
    assert_eq!(line["section_date"], "2026-10-19");
    assert!(
        line.get("valid_from").is_none(),
        "the file's date never reaches the model as the fact's start: {prompt}"
    );
    let system = turn["system"].as_str().unwrap();
    assert!(system.contains("Keep the subject of the clause each fact comes from"));
    assert!(system.contains("never a current-state fact or an attribute such as employer"));
    let state = rig.state.lock().unwrap();
    let done = &state.seeds[0].done.as_ref().unwrap()[0];
    assert_eq!(done.entity.as_deref(), Some("Bellingcat"));
    assert_eq!(done.source_ref, fixture.source_ref);
    assert_eq!(done.valid_from, Some(section));
    assert_eq!(done.observed_at, Some(section));
}

/// Stage a on one record whose first two answers are `first` and `second`, both malformed: the
/// batch is asked once more, then waits, and the next night's valid answer takes it.
fn a_malformed_pair_leaves_its_batch_for_the_next_night(first: &str, second: &str) {
    let rig = Rig::new(
        vec![
            turn(first, 100, 10),
            turn(second, 100, 10),
            turn(
                &json!({"records": [{"ref": "seed:1", "candidates": []}]}).to_string(),
                100,
                10,
            ),
        ],
        Vec::new(),
    );
    seed(&rig.state, "Ada likes tea.", "c8:1");
    let (stop, totals, _) = rig.run(&rig.settings(), &[Stage::Seedbed], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(rig.turns(), 2);
    assert_eq!((totals.malformed, totals.left, totals.taken), (1, 1, 0));
    assert!(rig.state.lock().unwrap().seeds[0].done.is_none());
    let (stop, totals, _) = rig.run(&rig.settings(), &[Stage::Seedbed], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(rig.turns(), 3);
    assert_eq!((totals.malformed, totals.taken), (0, 1));
    assert!(rig.state.lock().unwrap().seeds[0].done.is_some());
}

#[test]
fn a_malformed_answer_is_asked_once_more_then_its_batch_waits_for_the_next_night() {
    a_malformed_pair_leaves_its_batch_for_the_next_night("not json", "{\"records\": []}");
}

/// A candidate of Ada Example with `fact` and `about` `person`, in stage c from `message`.
fn ada(fact: &str, message: Option<u32>) -> Value {
    let mut candidate = json!({"entity": "Ada Example", "kind": "person", "fact": fact,
        "confidence": 0.9, "about": "person"});
    if let Some(message) = message {
        candidate["message"] = message.into();
    }
    candidate
}

#[test]
fn a_candidate_without_about_or_with_an_unknown_about_is_dropped_and_its_batch_taken() {
    let mut no_about = ada("Ada Example likes coffee.", None);
    no_about.as_object_mut().unwrap().remove("about");
    let mut colleague = ada("Ada Example likes cocoa.", None);
    colleague["about"] = "colleague".into();
    let answer = json!({"records": [{"ref": "seed:1",
        "candidates": [no_about, ada("Ada Example likes tea.", None), colleague]}]})
    .to_string();
    let rig = Rig::new(vec![turn(&answer, 100, 10)], Vec::new());
    seed(&rig.state, "Ada likes tea.", "c8:1");
    let (stop, totals, path) = rig.run(&rig.settings(), &[Stage::Seedbed], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(
        (
            totals.malformed,
            totals.taken,
            totals.proposed,
            totals.dropped
        ),
        (0, 1, 1, 2)
    );
    let done = rig.state.lock().unwrap().seeds[0].done.clone().unwrap();
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].fact, "Ada Example likes tea.");
    let batch = report(path.as_ref().unwrap())
        .into_iter()
        .find(|l| l["type"] == "seedbed")
        .unwrap();
    assert_eq!(
        batch["dropped"],
        json!([{"why": "candidate lacks about", "key": "about", "value": null},
            {"why": "candidate about is unknown", "key": "about", "value": "colleague"}])
    );
}

#[test]
fn stage_c_proposes_the_valid_candidates_and_drops_and_counts_the_others() {
    let entries = vec![
        entry(1, "s-1", "system", 0.0, "session row"),
        entry(
            2,
            "s-1/m-1",
            "user",
            1_700_000_001.0,
            "Ada lives in Sample Town and works at Cafe Moss.",
        ),
    ];
    let mut robot = ada("Ada Example is a robot.", Some(1));
    robot["kind"] = "robot".into();
    let answer = json!({"summary": "The owner spoke of Ada.", "candidates": [
        ada("Ada Example lives in Sample Town.", Some(1)),
        robot,
        ada("Ada Example works at Cafe Moss.", Some(99)),
        ada("Ada Example works at Cafe Moss.", Some(1)),
    ]})
    .to_string();
    let rig = Rig::new(vec![turn(&answer, 500, 100)], entries);
    let (stop, totals, path) = rig.run(&rig.settings(), &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(rig.turns(), 1);
    let proposed: Vec<String> = rig
        .state
        .lock()
        .unwrap()
        .proposed
        .iter()
        .map(|p| p.fact.clone())
        .collect();
    assert_eq!(
        proposed,
        [
            "Ada Example lives in Sample Town.",
            "Ada Example works at Cafe Moss."
        ]
    );
    assert_eq!(
        (totals.sessions, totals.malformed, totals.dropped),
        (1, 0, 2)
    );
    assert!(totals.line(&stop, 1.0).contains(" malformed 0 dropped 2 "));
    let lines = report(path.as_ref().unwrap());
    assert_eq!(lines.last().unwrap()["dropped"], 2);
    let session = lines.iter().find(|l| l["type"] == "session").unwrap();
    assert_eq!(session["outcome"], "done");
    assert_eq!(session["candidates"], 2);
    assert_eq!(
        session["dropped"],
        json!([{"why": "candidate kind is unknown", "key": "kind", "value": "robot"},
            {"why": "candidate names a message not in the transcript", "key": "message",
                "value": 99}])
    );
    assert!(!session.to_string().contains("Ada Example"));
}

#[test]
fn an_unknown_ttl_kind_is_proposed_without_a_ttl_kind() {
    let mut bogus = ada("Ada Example's phone is on the card.", None);
    bogus["ttl_kind"] = "bogus".into();
    let answer = json!({"records": [{"ref": "seed:1", "candidates": [bogus]}]}).to_string();
    let rig = Rig::new(vec![turn(&answer, 100, 10)], Vec::new());
    seed(&rig.state, "Ada's new phone is on the card.", "c8:1");
    let (stop, totals, _) = rig.run(&rig.settings(), &[Stage::Seedbed], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!((totals.proposed, totals.dropped), (1, 0));
    let done = rig.state.lock().unwrap().seeds[0].done.clone().unwrap();
    assert_eq!(done[0].fact, "Ada Example's phone is on the card.");
    assert_eq!(done[0].ttl_kind, None);
}

/// 1931-05-14 as Unix time.
const BIRTH: f64 = -1_219_276_800.0;

#[test]
fn a_birth_date_before_the_epoch_and_a_yearless_anniversary_both_reach_the_garden() {
    let entries = vec![
        entry(1, "s-1", "system", 0.0, "session row"),
        entry(
            2,
            "s-1/m-1",
            "user",
            1_700_000_001.0,
            "Grandma Ada was born on 14 May 1931; her wedding anniversary is on 2 June.",
        ),
    ];
    let mut birth = ada("Ada Example was born on 14 May 1931.", Some(1));
    birth["attribute"] = "birthday".into();
    birth["valid_from"] = "1931-05-14".into();
    let mut anniversary = ada("Ada Example's wedding anniversary is on 2 June.", Some(1));
    anniversary["valid_from"] = "06-02".into();
    let answer = json!({"summary": "The owner spoke of Ada's dates.",
        "candidates": [birth, anniversary]})
    .to_string();
    let rig = Rig::new(vec![turn(&answer, 500, 100)], entries);
    let (stop, totals, _) = rig.run(&rig.settings(), &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(totals.dropped, 0);
    let proposed: Vec<(String, Option<f64>)> = rig
        .state
        .lock()
        .unwrap()
        .proposed
        .iter()
        .map(|p| (p.fact.clone(), p.valid_from))
        .collect();
    assert_eq!(
        proposed,
        [
            (
                "Ada Example was born on 14 May 1931.".to_owned(),
                Some(BIRTH)
            ),
            (
                "Ada Example's wedding anniversary is on 2 June.".to_owned(),
                None
            ),
        ]
    );
}

#[test]
fn a_record_of_a_section_before_the_epoch_starts_and_is_observed_on_that_day() {
    let answer = json!({"records": [{"ref": "seed:1",
        "candidates": [ada("Ada Example was born in Sample Town.", None)]}]})
    .to_string();
    let rig = Rig::new(vec![turn(&answer, 100, 10)], Vec::new());
    seed(
        &rig.state,
        "Ada was born in Sample Town.",
        "family/tree.md#1931-05-14 birth",
    );
    let (stop, _, _) = rig.run(&rig.settings(), &[Stage::Seedbed], None);
    assert_eq!(stop, Stop::Done);
    let turn: Value = serde_json::from_slice(&rig.gateway.requests()[0].body).unwrap();
    let prompt = turn["messages"][0]["content"][0]["text"].as_str().unwrap();
    let line: Value = serde_json::from_str(prompt.lines().next().unwrap()).unwrap();
    assert_eq!(line["section_date"], "1931-05-14");
    let done = rig.state.lock().unwrap().seeds[0].done.clone().unwrap();
    assert_eq!(done[0].valid_from, Some(BIRTH));
    assert_eq!(done[0].observed_at, Some(BIRTH));
}

#[test]
fn a_malformed_answer_is_asked_again_with_its_parse_error_in_the_prompt() {
    let answer = json!({"records": [{"ref": "seed:1",
        "candidates": [ada("Ada Example likes tea.", None)]}]})
    .to_string();
    let rig = Rig::new(
        vec![turn("not json", 100, 10), turn(&answer, 100, 10)],
        Vec::new(),
    );
    seed(&rig.state, "Ada likes tea.", "c8:1");
    let (stop, totals, _) = rig.run(&rig.settings(), &[Stage::Seedbed], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!((totals.malformed, totals.proposed), (0, 1));
    let turns: Vec<Value> = rig
        .gateway
        .requests()
        .iter()
        .filter(|r| r.target() == "POST /v1/model/turn")
        .map(|r| serde_json::from_slice(&r.body).unwrap())
        .collect();
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[0]["system"], turns[1]["system"]);
    let prompt = |t: &Value| {
        t["messages"][0]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let (first, second) = (prompt(&turns[0]), prompt(&turns[1]));
    let added = second.strip_prefix(first.as_str()).unwrap();
    assert_eq!(added.lines().count(), 1, "{added}");
    assert!(added.contains("answer is not JSON"), "{added}");
    assert!(added.contains("JSON object in the schema"), "{added}");
}

/// The rows of `stage` (`seedbed` or `history`) of the synthetic screen fixture: the text a
/// candidate comes from and the candidate the model gives for it, with `about` `owner`, `person`,
/// `world`, `assistant` and `outsider` in this order.
fn about_screen(stage: &str) -> Vec<(String, Value)> {
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/night/about-screen.json")).unwrap();
    fixture[stage]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["text"].as_str().unwrap().to_owned(),
                row["candidate"].clone(),
            )
        })
        .collect()
}

/// The example answer of the system prompt of the first turn `gateway` received, the text after
/// its last `using no other keys:` line, once the prompt is checked to define `about` and to hold
/// each of `rules`.
fn about_example(gateway: &FakeGateway, rules: &[&str]) -> String {
    let turn: Value = serde_json::from_slice(&gateway.requests()[0].body).unwrap();
    let system = turn["system"].as_str().unwrap();
    assert!(system.contains("about: one of owner, person, world, assistant, outsider"));
    for rule in rules {
        assert!(system.contains(rule), "{rule}");
    }
    system
        .rsplit_once("using no other keys:\n")
        .unwrap()
        .1
        .to_owned()
}

/// The screen's two counts in `totals` and in the report's `total` line at `path`.
fn assert_screened(totals: &night::Totals, path: Option<&PathBuf>) {
    assert_eq!(
        (totals.screened_assistant, totals.screened_outsider),
        (1, 1)
    );
    let lines = report(path.unwrap());
    let total = lines.last().unwrap();
    assert_eq!(total["type"], "total");
    assert_eq!(total["screened_assistant"], 1);
    assert_eq!(total["screened_outsider"], 1);
}

#[test]
fn stage_a_drops_candidates_about_the_assistant_or_an_outsider_before_the_garden() {
    let rows = about_screen("seedbed");
    let records: Vec<Value> = rows
        .iter()
        .zip(1u32..)
        .map(|((_, c), n)| json!({"ref": format!("seed:{n}"), "candidates": [c]}))
        .collect();
    let answer = json!({ "records": records }).to_string();
    let rig = Rig::new(vec![turn(&answer, 500, 100)], Vec::new());
    for ((text, _), n) in rows.iter().zip(1u32..) {
        seed(&rig.state, text, &format!("c8:{n}"));
    }
    let (stop, totals, path) = rig.run(&rig.settings(), &[Stage::Seedbed], None);
    assert_eq!(stop, Stop::Done);
    let example = about_example(
        &rig.gateway,
        &[
            "outsider for a person or family the owner only discussed",
            "relatives, age or plans is written on that person's entity",
            "never on the owner's entity",
        ],
    );
    let example = extract::parse_seed(&example, &["seed:1".to_owned()]).unwrap();
    assert_eq!(example.records[0][0].about, About::Person);
    let state = rig.state.lock().unwrap();
    let done: Vec<Vec<&str>> = state
        .seeds
        .iter()
        .map(|s| {
            s.done
                .as_ref()
                .unwrap()
                .iter()
                .map(|c| c.fact.as_str())
                .collect()
        })
        .collect();
    assert_eq!(
        done,
        vec![
            vec!["The owner runs every Sunday morning."],
            vec!["Ada Example lives in Sample Town."],
            vec!["Cafe Moss serves oat milk."],
            vec![],
            vec![],
        ]
    );
    assert_eq!((totals.taken, totals.proposed), (5, 3));
    assert_screened(&totals, path.as_ref());
}

#[test]
fn stage_c_drops_candidates_about_the_assistant_or_an_outsider_before_propose() {
    let rows = about_screen("history");
    let mut entries = vec![entry(1, "s-1", "system", 0.0, "session row")];
    let mut candidates = Vec::new();
    for ((text, candidate), m) in rows.iter().zip(1u32..) {
        let at = f64::from(1_700_000_000 + m);
        entries.push(entry(
            u64::from(m) + 1,
            &format!("s-1/m-{m}"),
            "user",
            at,
            text,
        ));
        let mut candidate = candidate.clone();
        candidate["message"] = m.into();
        candidates.push(candidate);
    }
    let answer = json!({"summary": "The owner spoke of trains, a colleague's dog and a library.",
        "candidates": candidates})
    .to_string();
    let rig = Rig::new(vec![turn(&answer, 500, 100)], entries);
    let (stop, totals, path) = rig.run(&rig.settings(), &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    let example = about_example(
        &rig.gateway,
        &[
            "outsider for a person the owner only discussed",
            "relatives, age or plans goes on that person's entity",
        ],
    );
    let example = extract::parse_history(&example, 3).unwrap();
    assert_eq!(example.candidates[0].about, About::Person);
    let state = rig.state.lock().unwrap();
    let proposed: Vec<&str> = state.proposed.iter().map(|p| p.fact.as_str()).collect();
    assert_eq!(
        proposed,
        [
            "The owner prefers window seats on trains.",
            "Tobin Marsh has a dog called Biscuit.",
            "The Linden Town library opens at 9:00.",
        ]
    );
    assert_eq!((totals.sessions, totals.proposed), (1, 3));
    assert_screened(&totals, path.as_ref());
}

/// Names a model gives the owner's entity: the name, an alias, letter cases, a transliteration
/// with a typo, and names alike none of them.
const OWNER_FORMS: [&str; 8] = [
    "Ada Example",
    "ADA",
    "A. Example",
    "\u{c0}da Exampel",
    "Owner",
    "the user",
    "me",
    "Mira Stone",
];

/// Kinds a model gives facts about the owner.
const OWNER_KINDS: [&str; 4] = ["preference", "event", "person", "visit"];

/// `n` candidates about the owner under every form of [`OWNER_FORMS`] and kind of
/// [`OWNER_KINDS`], then one about another person who shares the owner's first name.
fn owner_candidates(n: usize) -> Vec<Value> {
    let mut out: Vec<Value> = (0..n)
        .map(|i| {
            json!({"entity": OWNER_FORMS[i % OWNER_FORMS.len()],
                "kind": OWNER_KINDS[i % OWNER_KINDS.len()],
                "fact": format!("The owner noted detail number {i}."),
                "confidence": 0.9, "about": "owner"})
        })
        .collect();
    out.push(json!({"entity": "Ada Quill", "kind": "person",
        "fact": "Ada Quill plays the cello.", "confidence": 0.9, "about": "person"}));
    out
}

/// The entity and kind of each proposal in `sent`.
fn named_as(sent: &[c7::ProposeRequest]) -> Vec<(String, c7::EntityKind)> {
    sent.iter()
        .map(|p| (p.entity.clone().unwrap(), p.kind.unwrap()))
        .collect()
}

/// What [`owner_candidates`] of `n` must reach the garden as: every owner fact on entity `owner`
/// as a person, the other person under the model's name and kind.
fn owner_named(n: usize) -> Vec<(String, c7::EntityKind)> {
    let mut want = vec![("owner".to_owned(), c7::EntityKind::Person); n];
    want.push(("Ada Quill".to_owned(), c7::EntityKind::Person));
    want
}

#[test]
fn stage_c_proposes_every_fact_about_the_owner_on_the_owner_entity_whatever_its_name() {
    const N: usize = 24;
    let mut candidates = owner_candidates(N);
    for c in &mut candidates {
        c["message"] = 1.into();
    }
    let entries = vec![
        entry(1, "s-1", "system", 0.0, "session row"),
        entry(2, "s-1/m-1", "user", 1_700_000_001.0, "I said a lot."),
    ];
    let answer =
        json!({"summary": "The owner spoke of themself.", "candidates": candidates}).to_string();
    let rig = Rig::new(vec![turn(&answer, 500, 100)], entries);
    let (stop, totals, _) = rig.run(&rig.settings(), &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(totals.proposed, u64::try_from(N + 1).unwrap());
    let state = rig.state.lock().unwrap();
    assert_eq!(named_as(&state.proposed), owner_named(N));
}

#[test]
fn stage_a_hands_every_fact_about_the_owner_to_the_owner_entity_whatever_its_name() {
    const N: usize = 20;
    let answer = json!({"records": [{"ref": "seed:1", "candidates": owner_candidates(N)}]});
    let rig = Rig::new(vec![turn(&answer.to_string(), 500, 100)], Vec::new());
    seed(&rig.state, "I said a lot.", "c8:1");
    let (stop, _, _) = rig.run(&rig.settings(), &[Stage::Seedbed], None);
    assert_eq!(stop, Stop::Done);
    let state = rig.state.lock().unwrap();
    assert_eq!(
        named_as(state.seeds[0].done.as_ref().unwrap()),
        owner_named(N)
    );
}

/// The seedbed refs of a turn request's prompt, in order.
fn prompt_refs(request: &Request) -> Vec<String> {
    let turn: Value = serde_json::from_slice(&request.body).unwrap();
    let prompt = turn["messages"][0]["content"][0]["text"].as_str().unwrap();
    prompt
        .split("\"ref\":\"")
        .skip(1)
        .map(|rest| rest.split('"').next().unwrap().to_owned())
        .collect()
}

/// Answers every turn as a model whose answer fits `max_tokens` only when `fits` holds for the
/// refs of its prompt: a `max_tokens` stop with a cut answer otherwise, else one candidate per
/// record. Each call reports `input` input tokens and 10 output tokens.
fn overflow_model(gateway: &FakeGateway, input: u64, fits: fn(&[String]) -> bool) {
    gateway.respond(
        "POST /v1/model/turn",
        Box::new(move |request| {
            let refs = prompt_refs(request);
            let events = if fits(&refs) {
                let records: Vec<Value> = refs
                    .iter()
                    .map(|r| {
                        json!({"ref": r, "candidates": [{"entity": "Ada Example",
                            "kind": "person", "fact": format!("Ada Example noted {r}."),
                            "confidence": 0.9, "about": "person"}]})
                    })
                    .collect();
                vec![
                    route(),
                    text(&json!({ "records": records }).to_string()),
                    usage_of(input, 10),
                    stop(StopReason::End),
                ]
            } else {
                vec![
                    route(),
                    text("{\"records\": [{\"ref\": "),
                    usage_of(input, 10),
                    stop(StopReason::MaxTokens),
                ]
            };
            let mut bytes = STREAM_HEAD.to_vec();
            for event in &events {
                bytes.extend(chunk(&line(event)));
            }
            bytes.extend_from_slice(b"0\r\n\r\n");
            bytes
        }),
    );
}

fn seed_n(rig: &Rig, n: u64) {
    for i in 1..=n {
        seed(
            &rig.state,
            &format!("Note {i} about Ada."),
            &format!("c8:{i}"),
        );
    }
}

/// The `records` of each turn the gateway received, in order.
fn turn_sizes(gateway: &FakeGateway) -> Vec<usize> {
    gateway
        .requests()
        .iter()
        .filter(|r| r.target() == "POST /v1/model/turn")
        .map(|r| prompt_refs(r).len())
        .collect()
}

#[test]
fn a_batch_whose_answer_hits_max_tokens_is_split_in_halves_until_each_fits() {
    let rig = Rig::new(Vec::new(), Vec::new());
    overflow_model(&rig.gateway, 100, |refs| refs.len() <= 2);
    seed_n(&rig, 7);
    let (stop, totals, path) = rig.run(&rig.settings(), &[Stage::Seedbed], None);
    assert_eq!(stop, Stop::Done);
    // 7 overflows, then 3 (overflows: 1, 2) and 4 (overflows: 2, 2); never the same prompt twice.
    assert_eq!(turn_sizes(&rig.gateway), vec![7, 3, 1, 2, 4, 2, 2]);
    assert_eq!(
        (totals.taken, totals.left, totals.split, totals.malformed),
        (7, 0, 3, 0)
    );
    assert_eq!((totals.proposed, totals.accepted), (7, 7));
    let state = rig.state.lock().unwrap();
    for seed in &state.seeds {
        let done = seed.done.as_ref().unwrap();
        assert_eq!(done.len(), 1);
        assert_eq!(
            done[0].fact,
            format!("Ada Example noted seed:{}.", seed.seq)
        );
    }
    let lines = report(path.as_ref().unwrap());
    let outcomes: Vec<(&str, u64)> = lines
        .iter()
        .filter(|l| l["type"] == "seedbed")
        .map(|l| {
            (
                l["outcome"].as_str().unwrap(),
                l["records"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        outcomes,
        vec![
            ("split", 7),
            ("split", 3),
            ("done", 1),
            ("done", 2),
            ("split", 4),
            ("done", 2),
            ("done", 2)
        ]
    );
    assert_eq!(lines[0]["why"], "the answer hit max_tokens");
    assert_eq!(lines[0]["attempts"], 1);
    assert_eq!(lines.last().unwrap()["split"], 3);
}

#[test]
fn a_single_record_whose_answer_always_hits_max_tokens_is_left() {
    let rig = Rig::new(Vec::new(), Vec::new());
    overflow_model(&rig.gateway, 100, |refs| {
        refs.len() <= 2 && !refs.iter().any(|r| r == "seed:2")
    });
    seed_n(&rig, 3);
    let (stop, totals, path) = rig.run(&rig.settings(), &[Stage::Seedbed], None);
    assert_eq!(stop, Stop::Done);
    // 3 overflows, then 1 and 2 (with seed:2: overflows, then seed:2 alone once and seed:3).
    assert_eq!(turn_sizes(&rig.gateway), vec![3, 1, 2, 1, 1]);
    assert_eq!(
        (totals.taken, totals.left, totals.split, totals.malformed),
        (2, 1, 2, 1)
    );
    let state = rig.state.lock().unwrap();
    assert!(state.seeds[0].done.is_some());
    assert!(state.seeds[1].done.is_none());
    assert!(state.seeds[2].done.is_some());
    let left: Vec<Value> = report(path.as_ref().unwrap())
        .into_iter()
        .filter(|l| l["outcome"] == "left")
        .collect();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0]["first"], "seed:2");
    assert_eq!(left[0]["why"], "the answer hit max_tokens");
    assert_eq!(left[0]["attempts"], 1);
    drop(state);
    // The next night sends the left record again, alone.
    let (stop, totals, _) = rig.run(&rig.settings(), &[Stage::Seedbed], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!((totals.taken, totals.left), (0, 1));
    assert_eq!(turn_sizes(&rig.gateway).last(), Some(&1));
}

#[test]
fn the_spend_limit_stops_a_split_between_its_halves_and_the_next_run_resumes() {
    let rig = Rig::new(Vec::new(), Vec::new());
    // Each call costs 0.1 USD of input: the whole batch and its first half fit under 0.15, the
    // second half does not start.
    overflow_model(&rig.gateway, 100_000, |refs| refs.len() <= 2);
    seed_n(&rig, 4);
    let mut settings = rig.settings();
    settings.max_usd = Some(0.15);
    let (stop, totals, path) = rig.run(&settings, &[Stage::Seedbed], None);
    assert_eq!(stop, Stop::SpendLimit);
    assert_eq!(turn_sizes(&rig.gateway), vec![4, 2]);
    assert_eq!((totals.taken, totals.left, totals.split), (2, 0, 1));
    {
        let state = rig.state.lock().unwrap();
        let done: Vec<bool> = state.seeds.iter().map(|s| s.done.is_some()).collect();
        assert_eq!(done, vec![true, true, false, false]);
    }
    assert_eq!(
        report(path.as_ref().unwrap()).last().unwrap()["stop"],
        "spend_limit"
    );
    let (stop, totals, _) = rig.run(&rig.settings(), &[Stage::Seedbed], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(turn_sizes(&rig.gateway), vec![4, 2, 2]);
    assert_eq!((totals.taken, totals.left), (2, 0));
    assert!(
        rig.state
            .lock()
            .unwrap()
            .seeds
            .iter()
            .all(|s| s.done.is_some())
    );
}

#[test]
fn the_forget_queue_is_cleared_without_a_model() {
    let rig = Rig::new(Vec::new(), Vec::new());
    rig.state.lock().unwrap().queue = vec![
        (1, "f-1".to_owned(), false),
        (2, "f-2".to_owned(), false),
        (3, "f-3".to_owned(), true),
    ];
    let (stop, totals, _) = rig.run(&rig.settings(), &[Stage::Forget], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!((totals.forget_rows, totals.cleared), (2, 2));
    assert_eq!(rig.state.lock().unwrap().closed, ["f-1", "f-2"]);
    assert_eq!(rig.turns(), 0);
}

#[test]
fn three_sessions_become_candidates_and_summaries_and_a_rerun_sends_nothing() {
    let rig = Rig::new(
        (1..=3).map(|n| turn(&history_answer(n), 500, 80)).collect(),
        history(),
    );
    let (stop, totals, path) = rig.run(&rig.settings(), &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(rig.turns(), 3);
    assert_eq!((totals.sessions, totals.messages), (3, 6));
    let requests = rig.gateway.requests();
    let first: Value = serde_json::from_slice(&requests[0].body).unwrap();
    let transcript = first["messages"][0]["content"][0]["text"].as_str().unwrap();
    assert!(transcript.contains("[1] 2023-11-14 22:30 user: session 1 message 1"));
    assert!(transcript.contains("[2] 2023-11-14 22:30 assistant: session 1 message 3"));
    assert!(!transcript.contains("message 2"), "tool output is left out");
    let state = rig.state.lock().unwrap();
    assert_eq!(state.proposed.len(), 3);
    assert_eq!(state.proposed[0].source_ref, format!("archive:{:064x}", 2));
    assert_eq!(state.proposed[0].source_kind, Some(c7::SourceKind::Raw));
    assert_eq!(state.proposed[0].observed_at, Some(1_700_001_001.0));
    assert!(
        state.seeds.iter().all(|s| s.done.is_some()),
        "the edge decided them"
    );
    drop(state);
    assert_eq!(totals.accepted, 3);
    let sessions: Vec<Value> = report(path.as_ref().unwrap())
        .into_iter()
        .filter(|l| l["type"] == "session")
        .collect();
    assert_eq!(sessions.len(), 3);
    assert_eq!(sessions[0]["forest"], 1);
    assert_eq!(sessions[0]["from"], "2023-11-14T22:30:01Z");
    let puts = forest_puts(&rig.archive);
    assert_eq!(puts.len(), 3);
    let run = path
        .as_ref()
        .unwrap()
        .file_stem()
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        puts[0],
        c10::ForestPutRequest {
            source: "old-runtime".to_owned(),
            session: "s-1".to_owned(),
            text: "Session 1: Ada's town.".to_owned(),
            from: Some(1_700_001_001.0),
            to: Some(1_700_001_003.0),
            links: [2, 4]
                .iter()
                .map(|&seq| c10::ForestLink {
                    seq,
                    id: format!("{seq:064x}"),
                })
                .collect(),
            producer: c10::Producer {
                run,
                route: "small".to_owned(),
            },
        }
    );
    let (stop, totals, _) = rig.run(&rig.settings(), &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(rig.turns(), 3, "a rerun sends nothing new");
    assert_eq!(totals.sessions, 0);
}

#[test]
fn every_source_takes_stock_screens_service_rows_and_keeps_its_queue() {
    let rig = Rig::new(
        (1..=3).map(|n| turn(&history_answer(n), 500, 80)).collect(),
        history(),
    );
    let mut settings = rig.settings();
    settings.sources = vec!["*".to_owned()];
    assert!(settings.every_source());
    let (stop, totals, path) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(
        rig.turns(),
        3,
        "three sessions, no label call for a group this small"
    );
    assert_eq!((totals.sessions, totals.messages), (3, 6));
    assert_eq!((totals.stock_entries, totals.stock_groups), (12, 1));
    let requests = rig.gateway.requests();
    let first: Value = serde_json::from_slice(&requests[0].body).unwrap();
    let transcript = first["messages"][0]["content"][0]["text"].as_str().unwrap();
    assert!(transcript.contains("Group: chat:old-runtime"));
    assert!(transcript.contains("user: session 1 message 1"));
    assert!(!transcript.contains("message 2"), "tool output is screened");
    assert_eq!(rig.state.lock().unwrap().proposed.len(), 3);
    let dir = rig.dir.path("night");
    let entries = std::fs::read_to_string(dir.join("entries.tsv")).unwrap();
    assert_eq!(entries.matches("\tservice\t").count(), 6, "{entries}");
    assert_eq!(entries.matches("\tsent\t").count(), 6, "{entries}");
    let queue: Value =
        serde_json::from_slice(&std::fs::read(dir.join("queue.json")).unwrap()).unwrap();
    assert_eq!(queue["groups"][0]["group"], "chat:old-runtime");
    assert_eq!(queue["units_done"], 3);
    let lines = report(path.as_ref().unwrap());
    assert!(
        lines
            .iter()
            .any(|l| l["type"] == "stock" && l["entries"] == 12)
    );
    let (stop, totals, _) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(
        (rig.turns(), totals.sessions),
        (3, 0),
        "a rerun sends nothing"
    );
}

/// `conversations` conversations of `sessions` sessions of one owner's message each, the id of
/// each `c-<c>/s-<s>/m-1`: a group per conversation, a small unit per session.
fn conversations(conversations: u32, sessions: u32) -> Vec<c10::Listed> {
    let mut entries = Vec::new();
    for c in 1..=conversations {
        for s in 1..=sessions {
            let seq = entries.len() as u64 + 1;
            let at = f64::from(1_700_000_000 + c * 100_000 + s * 1_000);
            let text = format!("conversation {c} session {s}: Ada Example lives in Town {c}.");
            entries.push(entry(seq, &format!("c-{c}/s-{s}/m-1"), "user", at, &text));
        }
    }
    entries
}

/// The text of a model turn's system prompt and first message.
fn turn_texts(request: &Request) -> (String, String) {
    let turn: Value = serde_json::from_slice(&request.body).unwrap();
    let system = turn["system"].as_str().unwrap_or_default().to_owned();
    let prompt = turn["messages"][0]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    (system, prompt)
}

/// The bytes of a streamed turn answering `answer` with `input` and 50 output tokens.
fn streamed(answer: &str, input: u64) -> Vec<u8> {
    streamed_of(answer, input, 50)
}

/// The bytes of a streamed turn answering `answer` with `input` and `output` tokens.
fn streamed_of(answer: &str, input: u64, output: u64) -> Vec<u8> {
    let events = [
        route(),
        text(answer),
        usage_of(input, output),
        stop(StopReason::End),
    ];
    let mut bytes = STREAM_HEAD.to_vec();
    for event in &events {
        bytes.extend(chunk(&line(event)));
    }
    bytes.extend_from_slice(b"0\r\n\r\n");
    bytes
}

/// Calls of stage c in flight now and at most, counted by the fake model.
#[derive(Default)]
struct InFlight {
    now: u32,
    most: u32,
}

/// Counts a call of the fake model in, waits up to two seconds until `wait_for` calls were in
/// flight at once, and counts it out.
fn meet(flight: &(Mutex<InFlight>, std::sync::Condvar), wait_for: u32) {
    let (lock, wake) = flight;
    let mut count = lock.lock().unwrap();
    count.now += 1;
    count.most = count.most.max(count.now);
    wake.notify_all();
    let (mut count, _) = wake
        .wait_timeout_while(count, Duration::from_secs(2), |c| c.most < wait_for)
        .unwrap();
    count.now -= 1;
}

/// An answer of stage d calling every new fact of `prompt` a duplicate of its first hint.
fn duplicates(prompt: &str) -> String {
    let items: Vec<Value> = prompt
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter_map(|l| l.get("new").cloned())
        .map(|new| {
            json!({"ref": new["ref"], "verdicts": [
                {"hint": new["hints"][0], "relation": "duplicate"}]})
        })
        .collect();
    json!({ "items": items }).to_string()
}

/// An answer of stage c with the one fact `fact` on line 1.
fn one_fact(fact: &str) -> String {
    json!({"summary": "A conversation.", "candidates": [
        {"entity": "Ada Example", "kind": "person", "fact": fact,
         "message": 1, "confidence": 0.9, "about": "person"}]})
    .to_string()
}

/// A model answering stage c with `fact(prompt)` on line 1, its first calls waiting up to two
/// seconds until `wait_for` calls were in flight at once, and the judge of stage d with `duplicate` for
/// every new fact and its first hint; each turn reports `input` input tokens.
fn parallel_model(
    gateway: &FakeGateway,
    input: u64,
    wait_for: u32,
    fact: fn(&str) -> String,
) -> Arc<(Mutex<InFlight>, std::sync::Condvar)> {
    let flight = Arc::new((Mutex::new(InFlight::default()), std::sync::Condvar::new()));
    let seen = Arc::clone(&flight);
    gateway.respond(
        "POST /v1/model/turn",
        Box::new(move |request| {
            let (system, prompt) = turn_texts(request);
            if system.starts_with("You check new facts") {
                return streamed(&duplicates(&prompt), input);
            }
            meet(&seen, wait_for);
            streamed(&one_fact(&fact(&prompt)), input)
        }),
    );
    flight
}

fn town_of(prompt: &str) -> String {
    let town = prompt
        .split("Town ")
        .nth(1)
        .and_then(|rest| rest.split('.').next())
        .unwrap_or("0");
    format!("Ada Example lives in Town {town}.")
}

/// Stage c keeps `night.concurrency` calls in flight, each on a group
/// of its own, and one budget stops them all: no call starts once the spend and the calls in
/// flight reach it, every call that started is charged and stored, and the next run sends the
/// rest.
#[test]
fn every_source_sends_groups_in_parallel_and_one_budget_stops_them_all() {
    let rig = Rig::new(Vec::new(), conversations(4, 3));
    let flight = parallel_model(&rig.gateway, 100_000, 4, town_of);
    let mut settings = rig.settings();
    settings.sources = vec!["*".to_owned()];
    settings.concurrency = 4;
    // One call charges 0.1 USD of input and 0.00025 of output: past 0.35 no call starts.
    settings.max_usd = Some(0.35);
    let (stop, totals, path) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::SpendLimit);
    assert_eq!(flight.0.lock().unwrap().most, 4, "four groups at once");
    let turns = rig.turns();
    assert!((4..12).contains(&turns), "{turns} calls");
    assert_eq!(
        totals.calls, turns as u64,
        "every call that started is charged"
    );
    assert_eq!(totals.tokens_in, turns as u64 * 100_000);
    assert_eq!(totals.sessions, turns as u64, "and stored");
    assert_eq!(forest_puts(&rig.archive).len(), turns);
    let lines = report(path.as_ref().unwrap());
    let groups: std::collections::HashSet<&str> = lines
        .iter()
        .filter(|l| l["type"] == "session")
        .map(|l| l["group"].as_str().unwrap())
        .collect();
    assert_eq!(groups.len(), 4, "{groups:?}");
    settings.max_usd = Some(10.0);
    let (stop, totals, _) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(rig.turns(), 12, "the next run sends the rest");
    assert_eq!(totals.sessions, 12 - turns as u64);
}

/// A group's small units go in one call as a pack, each opened by its own line, and each is
/// done with a forest record of its own.
#[test]
fn every_source_packs_a_groups_small_units_into_one_call() {
    let rig = Rig::new(Vec::new(), conversations(1, 5));
    parallel_model(&rig.gateway, 2_000, 1, town_of);
    let mut settings = rig.settings();
    settings.sources = vec!["*".to_owned()];
    settings.pack_tokens = night::DEFAULT_PACK_TOKENS;
    settings.max_tokens = 5 * night::PACK_ANSWER_TOKENS;
    let (stop, totals, path) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(rig.turns(), 1, "five small units, one call");
    let (_, prompt) = turn_texts(&rig.gateway.requests()[0]);
    assert!(prompt.contains("Units: 5 short units"), "{prompt}");
    assert_eq!(prompt.matches("\nUnit: c-1/s-").count(), 5, "{prompt}");
    for n in 1..=5 {
        assert!(prompt.contains(&format!("[{n}] ")), "{prompt}");
    }
    assert_eq!((totals.sessions, totals.messages), (5, 5));
    let sessions: Vec<String> = forest_puts(&rig.archive)
        .into_iter()
        .map(|p| p.session)
        .collect();
    assert_eq!(sessions.len(), 5, "{sessions:?}");
    let line = report(path.as_ref().unwrap())
        .into_iter()
        .find(|l| l["type"] == "session")
        .unwrap();
    assert_eq!(line["units"], 5);
    let queue: Value =
        serde_json::from_slice(&std::fs::read(rig.dir.path("night").join("queue.json")).unwrap())
            .unwrap();
    assert_eq!(queue["units_done"], 5);
}

/// A pack holds no more units than their answers fit `max_tokens`, at
/// [`night::PACK_ANSWER_TOKENS`] each: with the default 8,192 two (#1097).
#[test]
fn a_pack_holds_only_the_units_whose_answers_fit_max_tokens() {
    let rig = Rig::new(Vec::new(), conversations(1, 5));
    parallel_model(&rig.gateway, 2_000, 1, town_of);
    let mut settings = rig.settings();
    settings.sources = vec!["*".to_owned()];
    settings.pack_tokens = night::DEFAULT_PACK_TOKENS;
    assert_eq!(settings.max_tokens, night::DEFAULT_MAX_TOKENS);
    let (stop, totals, _) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    let units: Vec<usize> = rig
        .gateway
        .requests()
        .iter()
        .filter(|r| r.target() == "POST /v1/model/turn")
        .map(|r| turn_texts(r).1.matches("\nUnit: c-1/s-").count())
        .collect();
    assert_eq!(units, vec![2, 2, 1]);
    assert_eq!(totals.sessions, 5);
}

/// The answer to a pack hits `max_tokens`: the pack is not sent again as it was, its units go
/// one call each in the same run, and every one is done (#1097).
#[test]
fn a_pack_whose_answer_hits_max_tokens_is_split_into_its_units() {
    let rig = Rig::new(Vec::new(), conversations(1, 4));
    rig.gateway.respond(
        "POST /v1/model/turn",
        Box::new(|request| {
            let (_, prompt) = turn_texts(request);
            if prompt.contains("short units of the group") {
                let mut bytes = STREAM_HEAD.to_vec();
                for event in [
                    route(),
                    text("{\"summary\": \"Four"),
                    usage_of(2_000, 8_192),
                    stop(StopReason::MaxTokens),
                ] {
                    bytes.extend(chunk(&line(&event)));
                }
                bytes.extend_from_slice(b"0\r\n\r\n");
                return bytes;
            }
            let answer = json!({"summary": "A conversation.", "candidates": [
                {"entity": "Ada Example", "kind": "person", "fact": town_of(&prompt),
                 "message": 1, "confidence": 0.9, "about": "person"}]});
            streamed(&answer.to_string(), 500)
        }),
    );
    let mut settings = rig.settings();
    settings.sources = vec!["*".to_owned()];
    settings.pack_tokens = night::DEFAULT_PACK_TOKENS;
    settings.max_tokens = 4 * night::PACK_ANSWER_TOKENS;
    let (stop, totals, path) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    let units: Vec<usize> = rig
        .gateway
        .requests()
        .iter()
        .filter(|r| r.target() == "POST /v1/model/turn")
        .map(|r| turn_texts(r).1.matches("\nUnit: c-1/s-").count())
        .collect();
    assert_eq!(
        units,
        vec![4, 1, 1, 1, 1],
        "the pack once, then each unit alone"
    );
    assert_eq!((totals.sessions, totals.split, totals.malformed), (4, 1, 0));
    assert_eq!(forest_puts(&rig.archive).len(), 4);
    let lines: Vec<Value> = report(path.as_ref().unwrap())
        .into_iter()
        .filter(|l| l["type"] == "session")
        .collect();
    assert_eq!(lines[0]["outcome"], "split");
    assert_eq!(lines[0]["units"], 4);
    assert_eq!(lines[0]["why"], "the answer hit max_tokens");
    assert_eq!(lines.iter().filter(|l| l["outcome"] == "done").count(), 4);
}

/// Two parallel callers propose the same fact in different words: the callers only call the
/// model, both proposals reach the garden through the night's one thread, and the judge of
/// stage d finds the second a duplicate of the first, so the garden keeps one.
#[test]
fn two_parallel_callers_stating_one_fact_in_different_words_leave_one_fact() {
    let rig = Rig::new(Vec::new(), conversations(2, 1));
    rig.state.lock().unwrap().hinting = Hinting::Entity;
    let flight = parallel_model(&rig.gateway, 1_000, 2, |prompt| {
        if prompt.contains("conversation 1") {
            "Ada Example lives in Town 1.".to_owned()
        } else {
            "Ada Example's home is in Town 1.".to_owned()
        }
    });
    let mut settings = rig.settings();
    settings.sources = vec!["*".to_owned()];
    settings.concurrency = 2;
    let (stop, totals, _) = rig.run(&settings, &[Stage::History, Stage::Judge], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(flight.0.lock().unwrap().most, 2, "both callers at once");
    let state = rig.state.lock().unwrap();
    assert_eq!(state.proposed.len(), 2, "both proposals reached the garden");
    assert_eq!(state.facts, 2);
    assert_eq!(state.judged.len(), 1, "one reconcile_done");
    assert_eq!(totals.judged, 1);
    assert_eq!(totals.merged, 1);
    assert_eq!(state.live.len(), 1, "{:?}", state.live);
    let counts = state.judged[0].stats.as_ref().unwrap();
    assert_eq!(counts.calls, Some(1), "the judge's calls reach the garden");
}

/// A stack no address space holds: the OS refuses the thread as it refuses one past the unit's
/// task limit.
const NO_STACK: usize = 1 << 60;

fn two_callers(n: usize) -> std::thread::Builder {
    let builder = night::caller_thread(n);
    if n > 2 {
        builder.stack_size(NO_STACK)
    } else {
        builder
    }
}

fn no_caller(n: usize) -> std::thread::Builder {
    night::caller_thread(n).stack_size(NO_STACK)
}

/// Stage c over four groups with four callers built by `caller`, `running` of which start.
fn refused_callers(caller: fn(usize) -> std::thread::Builder, running: u32) {
    let rig = Rig::new(Vec::new(), conversations(4, 1));
    let flight = parallel_model(&rig.gateway, 1_000, running.max(1), town_of);
    let mut settings = rig.settings();
    settings.sources = vec!["*".to_owned()];
    settings.concurrency = 4;
    settings.caller = caller;
    let (stop, totals, path) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done, "{running} callers");
    assert_eq!((rig.turns(), totals.sessions), (4, 4), "{running} callers");
    assert_eq!(flight.0.lock().unwrap().most, running.max(1));
    let lines = report(path.as_ref().unwrap());
    let refused: Vec<&Value> = lines.iter().filter(|l| l["type"] == "callers").collect();
    assert_eq!(refused.len(), 1, "{lines:?}");
    assert_eq!(refused[0]["asked"], 4);
    assert_eq!(refused[0]["running"], running);
    let why = refused[0]["why"].as_str().unwrap();
    assert!(why.starts_with("failed to spawn thread: "), "{why}");
}

/// A caller thread the OS refuses ends no night: stage c goes on with the callers already
/// running, or on its own thread when none runs, sends every unit and writes one `callers` line.
#[test]
fn a_caller_thread_the_os_refuses_leaves_stage_c_on_the_callers_running() {
    refused_callers(two_callers, 2);
    refused_callers(no_caller, 0);
}

/// A failure of stage c (the gateway out of quota) still lets stage d judge what the run
/// proposed before it, and the run reports the failure.
#[test]
fn a_failed_extraction_still_runs_the_judge_and_reports_the_failure() {
    let quota = fake_gateway::error_event(fake_gateway::gateway_error(
        paseka_engine::wire::c4g::ErrorClass::QuotaExhausted,
    ));
    let rig = Rig::new(
        vec![
            turn(&history_answer(1), 100, 10),
            Answer::Events(vec![route(), quota]),
            turn(&judge_answer(), 1_200, 90),
        ],
        history(),
    );
    three_hinted(&rig);
    let (stop, totals, _) = rig.run(&rig.settings(), &[Stage::History, Stage::Judge], None);
    let Stop::Failed(why) = stop else {
        panic!("{stop:?}")
    };
    assert!(why.contains("quota_exhausted"), "{why}");
    assert_eq!(totals.sessions, 1);
    assert_eq!(rig.turns(), 3, "the judge called after the failure");
    assert_eq!(totals.judged, 3);
    let state = rig.state.lock().unwrap();
    assert_eq!(state.judged.len(), 1);
    assert_eq!(state.judged[0].stats.as_ref().unwrap().calls, Some(1));
}

#[test]
fn every_source_drops_passing_states_and_marks_retold_facts() {
    let answer = json!({"summary": "A day.", "candidates": [
        {"entity": "Ada Example", "kind": "person", "fact": "Ada Example did 40 push-ups today.",
         "message": 1, "confidence": 0.9, "about": "moment"},
        {"entity": "Ada Example", "kind": "person", "fact": "Ada Example lives in Town 1.",
         "message": 1, "confidence": 0.9, "about": "person", "retold": true}]})
    .to_string();
    let entries: Vec<c10::Listed> = history().into_iter().take(4).collect();
    let rig = Rig::new(vec![turn(&answer, 500, 80)], entries);
    let mut settings = rig.settings();
    settings.sources = vec!["*".to_owned()];
    let (stop, totals, _) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!((totals.screened_moment, totals.retold), (1, 1));
    let state = rig.state.lock().unwrap();
    assert_eq!(state.proposed.len(), 1);
    assert_eq!(state.proposed[0].source_kind, Some(c7::SourceKind::Agent));
}

/// A model answering the judge of stage d with `duplicate` of each new fact's first hint, the
/// label calls with a label for every group of the call, and stage c with `history(prompt)`;
/// each turn reports `input` input tokens and 50 output tokens.
fn answering(gateway: &FakeGateway, input: u64, history: fn(&str) -> String) {
    gateway.respond(
        "POST /v1/model/turn",
        Box::new(move |request| {
            let (system, prompt) = turn_texts(request);
            if system.starts_with("You check new facts") {
                let items: Vec<Value> = prompt
                    .lines()
                    .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                    .filter_map(|l| l.get("new").cloned())
                    .map(|new| {
                        json!({"ref": new["ref"], "verdicts": [
                            {"hint": new["hints"][0], "relation": "duplicate"}]})
                    })
                    .collect();
                return streamed(&json!({ "items": items }).to_string(), input);
            }
            if system.starts_with("You take stock") {
                let groups: Vec<Value> = prompt
                    .lines()
                    .filter_map(|l| l.strip_prefix('#'))
                    .filter_map(|l| l.split(' ').next()?.parse::<u64>().ok())
                    .map(|g| {
                        json!({"g": g, "what": "a chat", "kind": "chat", "personal": 3,
                            "primary": 3, "owner": 2, "lasting": 3})
                    })
                    .collect();
                return streamed(&json!({ "groups": groups }).to_string(), input);
            }
            streamed(&history(&prompt), input)
        }),
    );
}

/// A fact the garden hinted with `score`, the cosine of a dense hint.
fn scored(id: &str, text: &str, score: f64) -> c7::Fact {
    let mut fact = garden_fact(id, text);
    fact.score = score;
    fact
}

/// The judge of stage d asks the model only about the dense hints at `judge_min_cosine` or
/// closer; a new fact none of whose hints is that close is compatible without a call.
#[test]
fn the_judge_asks_only_about_close_hints_and_passes_far_facts_without_a_call() {
    let rig = Rig::new(Vec::new(), Vec::new());
    answering(&rig.gateway, 1_000, |_| String::new());
    {
        let mut state = rig.state.lock().unwrap();
        for (seq, new, hints) in [
            (
                1,
                ("f9", "Ada keeps a dog named Biscuit."),
                vec![
                    scored("f1", "Ada has a dog called Biscuit.", 0.96),
                    scored("f2", "Ada drinks coffee.", 0.85),
                ],
            ),
            (
                2,
                ("f10", "Ada plays chess."),
                vec![scored("f2", "Ada drinks coffee.", 0.84)],
            ),
        ] {
            state.hinted.push(c7::ReconcileItem {
                seq,
                entity: "ada".to_owned(),
                entity_name: "Ada".to_owned(),
                fact: garden_fact(new.0, new.1),
                hints,
                basis: c7::HintBasis::Dense,
                embedder: Some("e5".to_owned()),
            });
        }
    }
    let mut settings = rig.settings();
    settings.judge_min_cosine = 0.9;
    let (stop, totals, _) = rig.run(&settings, &[Stage::Judge], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(rig.turns(), 1, "one call, for the close pair only");
    let (_, prompt) = turn_texts(&rig.gateway.requests()[0]);
    assert!(
        prompt.contains("\"f9\"") && prompt.contains("\"f1\""),
        "{prompt}"
    );
    assert!(
        !prompt.contains("\"f2\"") && !prompt.contains("\"f10\""),
        "{prompt}"
    );
    assert_eq!(
        (totals.judge_screened, totals.judged, totals.merged),
        (1, 1, 1)
    );
    let state = rig.state.lock().unwrap();
    assert_eq!(state.judged.len(), 2);
    assert_eq!(state.judged[0].judge, "cosine<0.90 e5");
    assert_eq!(state.judged[0].items.len(), 1);
    assert_eq!(state.judged[0].items[0].fact_id, "f10");
    assert_eq!(
        state.judged[0].items[0].verdicts,
        Vec::<c7::ReconcileVerdict>::new()
    );
    assert_eq!(
        state.hinted,
        Vec::<c7::ReconcileItem>::new(),
        "nothing left for the next night"
    );
}

/// Every fact the garden accepts moves a judge's reserve from the extraction's budget to the
/// judge's: the extraction stops sooner, and the judge works on the reserve even with no budget
/// of its own.
#[test]
fn accepted_facts_reserve_the_judge_from_the_extraction_budget() {
    let rig = Rig::new(Vec::new(), conversations(6, 1));
    rig.state.lock().unwrap().hinting = Hinting::Entity;
    parallel_model(&rig.gateway, 1_000, 1, town_of);
    let mut settings = rig.settings();
    settings.sources = vec!["*".to_owned()];
    settings.max_usd = Some(0.012);
    settings.judge_max_usd = 0.0;
    let (stop, totals, _) = rig.run(&settings, &[Stage::History, Stage::Judge], None);
    assert_eq!(stop, Stop::SpendLimit, "the judge has no budget of its own");
    assert_eq!(totals.sessions, 6, "without a reserve every unit fits");
    assert_eq!(totals.judged, 0);

    let rig = Rig::new(Vec::new(), conversations(6, 1));
    rig.state.lock().unwrap().hinting = Hinting::Entity;
    parallel_model(&rig.gateway, 1_000, 1, town_of);
    settings.archive = Some(rig.archive.socket().to_owned());
    settings.garden = Some(rig.garden.socket().to_owned());
    settings.gateway = Some(rig.gateway.socket().to_owned());
    settings.state = Some(rig.dir.path("night"));
    settings.judge_reserve_tokens = 2_000;
    let (stop, totals, _) = rig.run(&settings, &[Stage::History, Stage::Judge], None);
    assert_eq!(stop, Stop::SpendLimit);
    assert!(
        (1..6).contains(&totals.sessions),
        "the reserve stops the extraction sooner: {}",
        totals.sessions
    );
    assert!(totals.judge_reserved > 0.0);
    assert!(totals.judged >= 1, "the judge works on the reserve");
    assert!(
        totals.usd <= 0.012 + 1e-9,
        "one budget in all: {}",
        totals.usd
    );

    let rig = Rig::new(Vec::new(), conversations(6, 1));
    rig.state.lock().unwrap().hinting = Hinting::Entity;
    parallel_model(&rig.gateway, 1_000, 1, town_of);
    settings.archive = Some(rig.archive.socket().to_owned());
    settings.garden = Some(rig.garden.socket().to_owned());
    settings.gateway = Some(rig.gateway.socket().to_owned());
    settings.state = Some(rig.dir.path("night"));
    settings.judge_max_usd = 1.0;
    let (stop, totals, _) = rig.run(&settings, &[Stage::History, Stage::Judge], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(totals.sessions, 6);
    assert!(
        totals.judge_reserved.abs() < f64::EPSILON,
        "a judge's budget that covers the load takes nothing from the extraction"
    );
}

/// The facts an earlier night left hinted are judged first, before any extraction call.
#[test]
fn the_tail_an_earlier_night_left_is_judged_first() {
    let rig = Rig::new(Vec::new(), history());
    parallel_model(&rig.gateway, 1_000, 1, town_of);
    three_hinted(&rig);
    let mut settings = rig.settings();
    settings.sources = vec!["*".to_owned()];
    settings.judge_backlog_first = true;
    let (stop, totals, path) = rig.run(&settings, &[Stage::History, Stage::Judge], None);
    assert_eq!(stop, Stop::Done);
    let (system, _) = turn_texts(&rig.gateway.requests()[0]);
    assert!(system.starts_with("You check new facts"), "{system}");
    assert_eq!(totals.judge_backlog, 3);
    assert_eq!(totals.sessions, 3);
    let lines = report(path.as_ref().unwrap());
    let backlog = lines
        .iter()
        .position(|l| l["type"] == "judge_backlog")
        .unwrap();
    let first = lines.iter().position(|l| l["type"] == "session").unwrap();
    assert!(backlog < first);
}

/// USD of one call of a model reporting 100,000 input tokens and 50 output tokens.
const CALL_USD: f64 = 0.100_25;

/// Settings of a night over the whole archive that judges the backlog first, a fact a call,
/// under `max_usd` and `judge_max_usd`.
fn backlog_settings(rig: &Rig, max_usd: f64, judge_max_usd: f64) -> Settings {
    Settings {
        sources: vec!["*".to_owned()],
        judge_backlog_first: true,
        judge_batch: 1,
        max_usd: Some(max_usd),
        judge_max_usd,
        ..rig.settings()
    }
}

/// Queues `n` facts an earlier night left for the judge.
fn leave_hinted(rig: &Rig, n: u32) {
    for f in 1..=n {
        let new = (format!("f{f}"), format!("Ada owns {f} boats."));
        hinted(
            &rig.state,
            "ada",
            (&new.0, &new.1),
            &[("f0", "Ada owns a boat.")],
        );
    }
}

/// The model turns after the first `skip`: whether each is a judge call, and its prompt.
fn turns_after(rig: &Rig, skip: usize) -> Vec<(bool, String)> {
    rig.gateway.requests()[skip..]
        .iter()
        .map(turn_texts)
        .map(|(system, prompt)| (system.starts_with("You check new facts"), prompt))
        .collect()
}

/// A judge's budget that ends in the middle of the first night's facts leaves the rest in the
/// garden's queue and names their number; the second night judges every one of them before it
/// extracts the new history, and leaves none.
#[test]
fn facts_one_night_defers_are_judged_by_the_next_before_it_extracts() {
    let entries = fake_archive::entries("chats", conversations(5, 1));
    let rig = Rig::with_archive(Vec::new(), archive_over(&entries, Vec::new()));
    rig.state.lock().unwrap().hinting = Hinting::Entity;
    answering(&rig.gateway, 100_000, |prompt| {
        let ada = town_of(prompt);
        let (entity, fact) = if ada.contains("Town 6") {
            ("Cat Example", ada.replace("Ada", "Cat"))
        } else {
            ("Ada Example", ada)
        };
        json!({"summary": "A conversation.", "candidates": [
            {"entity": entity, "kind": "person", "fact": fact, "message": 1,
             "confidence": 0.9, "about": "person"}]})
        .to_string()
    });
    let settings = backlog_settings(&rig, 1.0, 0.15);
    let stages = [Stage::History, Stage::Judge];

    let (stop, totals, path) = rig.run(&settings, &stages, None);
    assert_eq!(stop, Stop::SpendLimit);
    assert_eq!((totals.sessions, totals.judged), (5, 2));
    let left: Vec<String> = rig
        .state
        .lock()
        .unwrap()
        .hinted
        .iter()
        .filter_map(|item| item.fact.fact_id.clone())
        .collect();
    assert_eq!(left.len(), 2, "four facts waited for the judge");
    assert_eq!(totals.deferred, Some(2));
    assert_eq!(report(&path.unwrap()).pop().unwrap()["deferred"], 2);
    let line = totals.line(&stop, 1.0);
    assert!(
        line.contains("; 2 facts deferred to the next night"),
        "{line}"
    );

    let before = rig.turns();
    grow(&entries, "chats", conversations(6, 1).split_off(5));
    let (stop, totals, path) = rig.run(&settings, &stages, None);
    let turns = turns_after(&rig, before);
    let judges: Vec<bool> = turns.iter().map(|t| t.0).collect();
    assert_eq!(judges, [true, true, false], "the judge first");
    for (fact, (_, prompt)) in left.iter().zip(&turns) {
        assert!(prompt.contains(&format!("\"{fact}\"")), "{fact}: {prompt}");
    }
    assert_eq!((totals.judge_backlog, totals.sessions), (2, 1));
    assert_eq!(rig.state.lock().unwrap().hinted, []);
    assert_eq!(totals.deferred, Some(0));
    assert_eq!(report(&path.unwrap()).pop().unwrap()["deferred"], 0);
    let line = totals.line(&stop, 1.0);
    assert!(!line.contains("deferred"), "{line}");
}

/// A backlog larger than the judge's budget is judged whole on money of the extraction's, only
/// what its calls cost over the judge's own, and the extraction runs on the rest.
#[test]
fn a_backlog_over_the_judges_budget_borrows_and_the_extraction_runs_on_the_rest() {
    let rig = Rig::new(Vec::new(), conversations(6, 1));
    parallel_model(&rig.gateway, 100_000, 1, town_of);
    leave_hinted(&rig, 3);
    let settings = backlog_settings(&rig, 0.452, 0.15);
    let (stop, totals, _) = rig.run(&settings, &[Stage::History, Stage::Judge], None);
    assert_eq!(stop, Stop::SpendLimit);
    let judges: Vec<bool> = turns_after(&rig, 0).iter().map(|t| t.0).collect();
    assert_eq!(judges, [true, true, true, false, false, false]);
    assert_eq!((totals.judge_backlog, totals.sessions), (3, 3));
    assert!(
        (totals.judge_reserved - (3.0 * CALL_USD - 0.15)).abs() < 1e-9,
        "{}",
        totals.judge_reserved
    );
    assert!(totals.usd <= 0.452 + 0.15, "{}", totals.usd);
    assert_eq!(totals.deferred, Some(0));
}

/// A backlog larger than both budgets ends the run's money: no extraction call is sent, though
/// one would fit what is left, the forget queue is still cleared, and the facts not judged are
/// reported as deferred.
#[test]
fn a_backlog_over_both_budgets_sends_no_extraction_call_and_defers_the_rest() {
    let rig = Rig::new(Vec::new(), conversations(6, 1));
    parallel_model(&rig.gateway, 100_000, 1, town_of);
    leave_hinted(&rig, 4);
    // Its call costs about 0.03 USD of input, over the 0.019 the four before it leave.
    let long = "Ada owns a boat. ".repeat(6_000);
    hinted(
        &rig.state,
        "ada",
        ("f5", &long),
        &[("f0", "Ada owns a boat.")],
    );
    seed(&rig.state, "Ada likes tea.", "c8:1");
    rig.state.lock().unwrap().queue = vec![(1, "f-1".to_owned(), false)];
    let settings = backlog_settings(&rig, 0.27, 0.15);
    let stages = [Stage::Forget, Stage::Seedbed, Stage::History, Stage::Judge];
    let (stop, totals, _) = rig.run(&settings, &stages, None);
    assert_eq!(stop, Stop::SpendLimit);
    let judges: Vec<bool> = turns_after(&rig, 0).iter().map(|t| t.0).collect();
    assert_eq!(judges, [true; 4]);
    assert_eq!(
        (totals.judge_backlog, totals.sessions, totals.taken),
        (4, 0, 0)
    );
    assert!(totals.usd <= 0.27 + 0.15, "{}", totals.usd);
    assert_eq!(totals.cleared, 1);
    assert_eq!(totals.deferred, Some(1));
    let line = totals.line(&stop, 1.0);
    assert!(
        line.contains("; 1 facts deferred to the next night"),
        "{line}"
    );
}

/// The reserve of new facts is taken from what the backlog left of the judge's budget: only the
/// excess over that moves from the extraction's.
#[test]
fn after_a_backlog_the_reserve_counts_what_is_left_of_the_judges_budget() {
    let rig = Rig::new(Vec::new(), history());
    parallel_model(&rig.gateway, 100_000, 1, town_of);
    leave_hinted(&rig, 2);
    let mut settings = backlog_settings(&rig, 1.0, 0.25);
    settings.judge_reserve_tokens = 20_000;
    let (_, totals, _) = rig.run(&settings, &[Stage::History, Stage::Judge], None);
    assert_eq!((totals.judge_backlog, totals.accepted), (2, 3));
    let each = Prices::DEFAULT.cost(&paseka_engine::wire::c4g::Usage {
        input: 20_000,
        output: 2_500,
        cache_read: 0,
        cache_write: 0,
    });
    let left = 0.25 - 2.0 * CALL_USD;
    assert!(
        (totals.judge_reserved - (3.0 * each - left)).abs() < 1e-9,
        "{}",
        totals.judge_reserved
    );
}

/// The count of deferred facts holds those waiting for hints too, in a garden without an
/// embedder, and is read after a failed extraction, whose failure the run still reports.
#[test]
fn deferred_counts_the_whole_queue_after_a_failed_extraction() {
    let quota = fake_gateway::error_event(fake_gateway::gateway_error(
        paseka_engine::wire::c4g::ErrorClass::QuotaExhausted,
    ));
    let rig = Rig::new(vec![Answer::Events(vec![route(), quota])], history());
    three_hinted(&rig);
    rig.state.lock().unwrap().earlier_waiting = 4;
    let settings = Settings {
        judge_max_usd: 0.0,
        ..rig.settings()
    };
    let (stop, totals, path) = rig.run(&settings, &[Stage::History, Stage::Judge], None);
    assert!(matches!(&stop, Stop::Failed(why) if why.contains("quota_exhausted")));
    assert_eq!(report(&path.unwrap()).pop().unwrap()["deferred"], 7);
    let line = totals.line(&stop, 1.0);
    assert!(
        line.contains("quota_exhausted") && line.contains("; 7 facts deferred to the next night"),
        "{line}"
    );
}

/// A `health` that fails after the last stage leaves the count unknown, not the run failed.
#[test]
fn a_failed_count_of_deferred_facts_is_named_and_the_run_keeps_its_stop() {
    let rig = Rig::new(vec![turn(&judge_answer(), 1_200, 90)], Vec::new());
    three_hinted(&rig);
    rig.garden.answer_once(
        "POST /v1/health",
        json_bytes(
            500,
            br#"{"code":"store_failed","message":"disk I/O error"}"#,
        ),
    );
    let (stop, totals, path) = rig.run(&rig.settings(), &[Stage::Judge], None);
    assert_eq!((&stop, totals.judged), (&Stop::Done, 3));
    let total = report(&path.unwrap()).pop().unwrap();
    assert_eq!(total.get("deferred"), Some(&Value::Null));
    assert_eq!(total["stop"], "done");
    let line = totals.line(&stop, 1.0);
    assert!(
        line.contains(
            "; the count of deferred facts could not be read: garden refused the call: 500 \
             store_failed: disk I/O error"
        ),
        "{line}"
    );
}

/// The fact-level screen of the extraction call: facts that concern neither the owner nor a
/// close person, that will not matter in a year (a stricter bar for a retold one) and descriptions of code never reach the garden;
/// the prompt asks for the owner's preferences, decisions and ties to people, and names what an old
/// chat is full of: choices made once, errands and plans long past.
#[test]
fn foreign_minor_retold_and_code_facts_never_reach_the_garden() {
    let answer = json!({"summary": "A day.", "candidates": [
        {"entity": "Owner", "kind": "person", "fact": "The owner avoids flying.",
         "message": 1, "type": "preference", "mine": true, "matters": 3, "about": "owner"},
        {"entity": "Lecture", "kind": "event", "fact": "A lecture on Bayes is on Friday.",
         "message": 1, "type": "event", "mine": false, "matters": 2, "about": "world"},
        {"entity": "Owner", "kind": "person", "fact": "The owner must print the visa.",
         "message": 1, "type": "event", "mine": true, "matters": 0, "about": "owner"},
        {"entity": "Owner", "kind": "person", "fact": "The owner switched to tea.",
         "message": 1, "type": "preference", "mine": true, "matters": 1, "about": "owner",
         "retold": true},
        {"entity": "Owner", "kind": "person", "fact": "The owner moved to Town 2.",
         "message": 1, "type": "milestone", "mine": true, "matters": 2, "about": "owner",
         "retold": true},
        {"entity": "sync.py", "kind": "item", "fact": "sync.py copies the backups nightly.",
         "message": 1, "type": "other", "mine": true, "matters": 2, "about": "code"}]})
    .to_string();
    let entries: Vec<c10::Listed> = history().into_iter().take(4).collect();
    let rig = Rig::new(vec![turn(&answer, 500, 80)], entries);
    let mut settings = rig.settings();
    settings.sources = vec!["*".to_owned()];
    settings.min_matters = (
        night::DEFAULT_MIN_MATTERS,
        night::DEFAULT_MIN_MATTERS_RETOLD,
    );
    let (stop, totals, _) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(
        (
            totals.screened_foreign,
            totals.screened_minor,
            totals.screened_code
        ),
        (1, 2, 1)
    );
    let state = rig.state.lock().unwrap();
    let facts: Vec<&str> = state.proposed.iter().map(|p| p.fact.as_str()).collect();
    assert_eq!(
        facts,
        ["The owner avoids flying.", "The owner moved to Town 2."]
    );
    let (system, _) = turn_texts(&rig.gateway.requests()[0]);
    for asked in [
        "their preferences and",
        "their decisions and why",
        "how they relate to people",
        "will still matter a year after their line",
        "often said in passing",
        "A choice made once is no taste",
    ] {
        assert!(system.contains(asked), "{asked}");
    }
}

/// A person gets a card in the garden at once when a fact marks them close to the owner, else
/// only once `person_min_facts` facts about them gathered, counted again at the end of the
/// night; until then their facts wait in the ledger, a repeat in the same words once. An old
/// preference is dated into the past and weighed down.
#[test]
fn a_person_gets_a_card_when_close_or_when_enough_facts_gathered() {
    let person = |entity: &str, fact: &str, close: bool| {
        json!({"entity": entity, "kind": "person", "fact": fact, "message": 1,
            "type": "relation", "mine": true, "matters": 3, "close": close,
            "confidence": 0.9, "about": "person"})
    };
    let mut eclairs = person("Di Example", "Di Example loved eclairs.", false);
    eclairs["type"] = "preference".into();
    eclairs["valid_from"] = "2012-05-01".into();
    let mut retold = person("Ed Example", "Ed Example is the owner's cousin.", true);
    retold["retold"] = true.into();
    let answer = json!({"summary": "People.", "candidates": [
        retold,
        person("Bo Example", "Bo Example is a neighbour of the owner.", false),
        person("Cy Example", "Cy Example is the owner's sister.", true),
        person("Di Example", "Di Example works at Acme.", false),
        person("di example", "Di Example works at ACME!", false),
        person("Di Example", "Di Example studied in Town 1.", false),
        eclairs]})
    .to_string();
    let entries: Vec<c10::Listed> = history().into_iter().take(4).collect();
    let rig = Rig::new(vec![turn(&answer, 500, 80)], entries);
    let mut settings = rig.settings();
    settings.sources = vec!["*".to_owned()];
    settings.person_min_facts = 3;
    let (stop, totals, _) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(
        (
            totals.people_cards,
            totals.people_held,
            totals.people_released,
            totals.people_aged
        ),
        (2, 6, 3, 1)
    );
    let state = rig.state.lock().unwrap();
    let named: Vec<&str> = state
        .proposed
        .iter()
        .map(|p| p.entity.as_deref().unwrap())
        .collect();
    assert_eq!(
        named,
        ["Cy Example", "Di Example", "Di Example", "Di Example"],
        "Bo waits without a card"
    );
    let eclairs = state
        .proposed
        .iter()
        .find(|p| p.fact.contains("eclairs"))
        .unwrap();
    let from = eclairs.valid_from.unwrap();
    let to = eclairs.valid_to.unwrap();
    assert!(
        (to - from - 2.0 * 365.25 * 86_400.0).abs() < 1.0,
        "ended two years on"
    );
    assert_eq!(eclairs.confidence, Some(0.6));
    let ledger: Value =
        serde_json::from_slice(&std::fs::read(rig.dir.path("night").join("people.json")).unwrap())
            .unwrap();
    let people = &ledger["people"];
    assert_eq!(people["bo example"]["card"], false);
    assert_eq!(
        people["ed example"]["card"], false,
        "a retold fact gives no card at once"
    );
    assert_eq!(people["bo example"]["held"].as_array().unwrap().len(), 1);
    assert_eq!(people["cy example"]["why"], "close");
    assert_eq!(people["di example"]["why"], "facts");
    assert_eq!(people["di example"]["proposed"]["relation"], 2);
    assert_eq!(people["di example"]["proposed"]["preference"], 1);
}

/// Seconds from an old statement of a changing state to the end the night gives it.
const STALE: u32 = 63_115_200;

/// A candidate about the owner that sets `attribute`, without a stage's own keys.
fn of_owner(attribute: &str, fact: &str) -> Value {
    json!({"entity": "Owner", "kind": "person", "fact": fact, "attribute": attribute,
        "confidence": 0.9, "about": "owner"})
}

#[test]
fn stage_a_ends_an_old_changing_state_of_the_owner_two_years_after_the_record() {
    let (written, said) = (1_700_000_000_u32, 1_500_000_000_u32);
    let answer = json!({"records": [
        {"ref": "seed:1", "candidates": [of_owner("employer", "The owner works at Initech."),
            of_owner("birthday", "The owner's birthday is 2 June.")]},
        {"ref": "seed:2", "candidates": [of_owner("home_city", "The owner lives in Town 1.")]}]});
    let rig = Rig::new(vec![turn(&answer.to_string(), 500, 100)], Vec::new());
    seed(&rig.state, "I work at Initech; born on 2 June.", "c8:1");
    seed(&rig.state, "I live in Town 1.", "c8:2");
    rig.state.lock().unwrap().seeds[1].candidate.observed_at = Some(f64::from(said));
    let (stop, totals, path) = rig.run(&rig.settings(), &[Stage::Seedbed], None);
    assert_eq!(stop, Stop::Done);
    let state = rig.state.lock().unwrap();
    let ends: Vec<Option<f64>> = state
        .seeds
        .iter()
        .flat_map(|s| s.done.as_ref().unwrap())
        .map(|c| c.valid_to)
        .collect();
    assert_eq!(
        ends,
        [
            Some(f64::from(written + STALE)),
            None,
            Some(f64::from(said + STALE))
        ]
    );
    assert_eq!((totals.owner_aged, totals.people_aged), (2, 0));
    assert_eq!(
        report(path.as_ref().unwrap()).last().unwrap()["owner_aged"],
        2
    );
}

/// The Unix time `days` before now.
fn ago(days: u32) -> u32 {
    u32::try_from(unix_now()).unwrap() - days * 86_400
}

/// A rig of stage c over `entries` whose garden is the daemon of this build.
fn real_garden_rig(
    script: Vec<Answer>,
    entries: &fake_archive::Entries,
) -> (Rig, Settings, Garden) {
    let rig = Rig::with_archive(script, archive_over(entries, Vec::new()));
    let daemon = Garden::start(&rig.dir, "");
    let mut settings = rig.settings();
    settings.garden = Some(rig.dir.path("garden.sock"));
    (rig, settings, daemon)
}

/// A stage c answer stating `facts` of the owner, attribute and text, in message 1.
fn owner_said(facts: &[(&str, &str)]) -> Answer {
    let candidates: Vec<Value> = facts
        .iter()
        .map(|(attribute, fact)| {
            let mut candidate = of_owner(attribute, fact);
            candidate["message"] = 1.into();
            candidate
        })
        .collect();
    let answer = json!({"summary": "The owner spoke of themself.", "candidates": candidates});
    turn(&answer.to_string(), 500, 100)
}

/// The facts the real garden of `rig` finds for `q` now.
fn found_now(rig: &Rig, q: &str) -> Vec<String> {
    garden::Client::new(rig.dir.path("garden.sock"))
        .search(&c7::SearchRequest {
            q: q.to_owned(),
            k: Some(10),
            as_of: None,
            private: Some(true),
            no_miss: Some(true),
            view: None,
        })
        .unwrap()
        .facts
        .into_iter()
        .map(|f| f.fact)
        .collect()
}

/// The versions the real garden of `rig` believes, with their start and end, by start: C7 answers
/// a past time only with what the garden knew then, so they are read from its store.
fn believed(rig: &Rig) -> Vec<(String, u32, Option<u32>)> {
    let store = rusqlite::Connection::open(rig.dir.path("garden.sqlite3")).unwrap();
    let mut rows = store
        .prepare(
            "SELECT text, valid_from, valid_to FROM facts WHERE superseded_at IS NULL
             ORDER BY valid_from, text",
        )
        .unwrap();
    rows.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn what_the_owner_said_years_ago_is_history_when_it_changes_and_current_when_it_lasts() {
    let (work, birthday) = (
        "The owner works at Initech.",
        "The owner's birthday is 2 June.",
    );
    let at = ago(5 * 365);
    let text = "I work at Initech and was born on 2 June.";
    let entries = fake_archive::entries(
        "old-runtime",
        vec![entry(1, "s-1/m-1", "user", f64::from(at), text)],
    );
    let script = vec![owner_said(&[("employer", work), ("birthday", birthday)])];
    let (rig, settings, _daemon) = real_garden_rig(script, &entries);
    let (stop, totals, _) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(
        (totals.accepted, totals.digest, totals.owner_aged),
        (2, 0, 1)
    );
    assert_eq!(found_now(&rig, "Initech birthday"), [birthday]);
    assert_eq!(
        believed(&rig),
        [
            (work.to_owned(), at, Some(at + STALE)),
            (birthday.to_owned(), at, None)
        ]
    );
}

#[test]
fn of_two_values_the_owner_stated_within_two_years_the_newer_is_current_in_either_order() {
    let old = (ago(900), "The owner works at Initech.");
    let new = (ago(600), "The owner works at Globex.");
    for read in [[old, new], [new, old]] {
        let mut nights = (1u64..).zip(read).map(|(n, (at, fact))| {
            let text = format!("Night {n}. {fact}");
            entry(n, &format!("s-{n}/m-1"), "user", f64::from(at), &text)
        });
        let entries = fake_archive::entries("old-runtime", nights.by_ref().take(1).collect());
        let script = read.map(|(_, fact)| owner_said(&[("employer", fact)]));
        let (rig, settings, _daemon) = real_garden_rig(script.into(), &entries);
        for _ in read {
            let (stop, totals, _) = rig.run(&settings, &[Stage::History], None);
            assert_eq!(stop, Stop::Done);
            assert_eq!((totals.accepted, totals.digest), (1, 0), "{read:?}");
            grow(&entries, "old-runtime", nights.by_ref().collect());
        }
        assert_eq!(found_now(&rig, "Initech Globex"), [new.1], "{read:?}");
        assert_eq!(
            believed(&rig),
            [
                (old.1.to_owned(), old.0, Some(new.0)),
                (new.1.to_owned(), new.0, None)
            ],
            "{read:?}"
        );
    }
}

/// When the archive does not fit the budget every group with kept text gets a label: a full
/// card for a group with enough text, a short card of one sample for the others.
#[test]
fn every_group_with_text_gets_a_label_when_the_archive_does_not_fit() {
    let mut entries = Vec::new();
    for c in 1..=4u32 {
        let sessions = if c == 1 { 30 } else { 1 };
        for s in 1..=sessions {
            let seq = entries.len() as u64 + 1;
            let at = f64::from(1_700_000_000 + c * 100_000 + s * 1_000);
            let text = format!(
                "conversation {c} session {s}: {}",
                "Ada Example lives in Town. ".repeat(8)
            );
            entries.push(entry(seq, &format!("c-{c}/s-{s}/m-1"), "user", at, &text));
        }
    }
    let rig = Rig::new(Vec::new(), entries);
    answering(&rig.gateway, 100, |_| {
        json!({"summary": "A conversation.", "candidates": []}).to_string()
    });
    let mut settings = rig.settings();
    settings.sources = vec!["*".to_owned()];
    settings.max_usd = Some(0.002);
    settings.prices = Prices {
        output: 0.0,
        ..Prices::DEFAULT
    };
    let (stop, totals, _) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::SpendLimit);
    assert_eq!((totals.labelled_groups, totals.labelled_short), (1, 3));
    let queue: Value =
        serde_json::from_slice(&std::fs::read(rig.dir.path("night").join("queue.json")).unwrap())
            .unwrap();
    let froms: Vec<&str> = queue["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["label"]["from"].as_str().unwrap_or("none"))
        .collect();
    assert_eq!(
        froms.iter().filter(|f| **f == "card").count(),
        1,
        "{froms:?}"
    );
    assert_eq!(
        froms.iter().filter(|f| **f == "short").count(),
        3,
        "{froms:?}"
    );
}

#[test]
fn the_spend_limit_stops_a_run_mid_way_and_the_next_run_resumes() {
    let rig = Rig::new(
        (1..=3)
            .map(|n| turn(&history_answer(n), 100_000, 10_000))
            .collect(),
        history(),
    );
    let mut settings = rig.settings();
    // One call costs 0.1 + 0.05 USD: the second call's estimated input still fits under 0.2,
    // the third does not start once 0.3 is spent.
    settings.max_usd = Some(0.2);
    let (stop, totals, path) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::SpendLimit);
    assert_eq!(rig.turns(), 2);
    assert_eq!(totals.sessions, 2);
    assert!(totals.usd >= 0.2);
    assert_eq!(
        report(path.as_ref().unwrap()).last().unwrap()["stop"],
        "spend_limit"
    );
    let (stop, totals, _) = rig.run(&rig.settings(), &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(rig.turns(), 3);
    assert_eq!(totals.sessions, 1);
    let last: Value = serde_json::from_slice(&rig.gateway.requests()[2].body).unwrap();
    assert!(
        last["messages"][0]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Unit: s-2\n"),
        "the night sends the first and the last session before the middle one"
    );
}

#[test]
fn limit_sessions_ends_the_history_after_n_sessions() {
    let rig = Rig::new(
        (1..=3).map(|n| turn(&history_answer(n), 100, 10)).collect(),
        history(),
    );
    let (stop, totals, _) = rig.run(&rig.settings(), &[Stage::History], Some(1));
    assert_eq!(stop, Stop::SessionLimit);
    assert_eq!(totals.sessions, 1);
    assert_eq!(rig.turns(), 1);
}

/// A `sources` item of the `total` line: `source`, `state`, `taken`, and the reasons `role`,
/// `earlier` and `not_reached`.
fn source_counts(source: &str, state: &str, taken: u64, skipped: [u64; 3]) -> Value {
    let [role, earlier, not_reached] = skipped;
    json!({"source": source, "state": state, "taken": taken,
        "skipped": role + earlier + not_reached,
        "reasons": {"role": role, "earlier": earlier, "not_reached": not_reached}})
}

#[test]
fn stage_c_counts_per_source_what_it_took_and_skipped_and_names_an_empty_source() {
    let rig = Rig::new(three_answers(), history());
    let mut settings = rig.settings();
    settings.sources = vec!["old-runtime".to_owned(), "nowhere".to_owned()];
    let (stop, totals, path) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    let line = totals.line(&stop, 1.0);
    assert!(
        line.ends_with(" in 1 s; old-runtime taken 6 skipped 6 (role 6); nowhere empty"),
        "{line}"
    );
    let total = report(path.as_ref().unwrap()).pop().unwrap();
    assert_eq!(
        total["sources"],
        json!([
            source_counts("old-runtime", "walked", 6, [6, 0, 0]),
            source_counts("nowhere", "empty", 0, [0, 0, 0]),
        ])
    );
}

#[test]
fn a_session_limit_leaves_the_rest_of_its_source_not_reached_and_names_an_empty_source() {
    let rig = Rig::new(vec![turn(&history_answer(1), 100, 10)], history());
    let mut settings = rig.settings();
    settings.sources = vec!["old-runtime".to_owned(), "nowhere".to_owned()];
    let (stop, totals, path) = rig.run(&settings, &[Stage::History], Some(1));
    assert_eq!(stop, Stop::SessionLimit);
    let line = totals.line(&stop, 1.0);
    assert!(
        line.ends_with(
            " in 1 s; old-runtime taken 2 skipped 10 (role 6, not_reached 4) stopped; nowhere empty"
        ),
        "{line}"
    );
    let total = report(path.as_ref().unwrap()).pop().unwrap();
    assert_eq!(
        total["sources"],
        json!([
            source_counts("old-runtime", "stopped", 2, [6, 0, 4]),
            source_counts("nowhere", "empty", 0, [0, 0, 0]),
        ])
    );
}

#[test]
fn a_dry_run_sends_nothing_and_writes_nothing() {
    let rig = Rig::new(Vec::new(), history());
    seed(&rig.state, "Ada likes tea.", "c8:1");
    rig.state.lock().unwrap().queue = vec![(1, "f-1".to_owned(), false)];
    let settings = rig.settings();
    let options = Options {
        dry_run: true,
        stages: vec![Stage::Seedbed, Stage::Forget, Stage::History],
        limit_sessions: None,
    };
    let mut out = Vec::new();
    let (stop, totals, path) = night::run(&settings, &options, None, &mut out);
    assert_eq!(stop, Stop::Done);
    assert_eq!(path, None);
    let line = totals.line(&stop, 1.0);
    assert!(
        line.ends_with(" in 1 s; old-runtime taken 6 skipped 6 (role 6)"),
        "{line}"
    );
    assert_eq!(
        night::Totals {
            sources: Vec::new(),
            ..totals
        },
        night::Totals::default()
    );
    assert!(!settings.state.as_ref().unwrap().exists());
    let lines: Vec<Value> = String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(
        (lines[0]["stage"].as_str(), lines[0]["items"].as_u64()),
        (Some("b"), Some(1))
    );
    assert_eq!(
        (lines[1]["stage"].as_str(), lines[1]["calls"].as_u64()),
        (Some("a"), Some(1))
    );
    assert_eq!(lines[2]["stage"], "c");
    assert_eq!(lines[2]["sessions"], 3);
    assert_eq!(lines[2]["messages"], 6);
    assert_eq!(lines[2]["calls"], 3);
    assert!(lines[2]["tokens_in"].as_u64().unwrap() > 0);
    assert!(lines[2]["usd"].as_f64().unwrap() > 0.0);
    let state = rig.state.lock().unwrap();
    assert!(state.seeds[0].done.is_none() && !state.queue[0].2 && state.proposed.is_empty());
    drop(state);
    assert_eq!(rig.gateway.requests().len(), 0);
    assert_eq!(
        sent(&rig.archive, "POST /v1/sync"),
        0,
        "a dry run asks for no pull"
    );
}

/// Five sessions of one kept message pair each.
fn five_sessions() -> Vec<c10::Listed> {
    let mut entries = Vec::new();
    let mut seq = 0;
    for s in 1..=5u32 {
        for (m, who) in [(1, "user"), (2, "assistant")] {
            seq += 1;
            let at = f64::from(1_700_000_000 + s * 1_000 + m);
            let text = format!("session {s} message {m}: Ada Example lives in Town {s}.");
            entries.push(entry(seq, &format!("s-{s}/m-{m}"), who, at, &text));
        }
    }
    entries
}

/// The session sent second is malformed on three nights and answered on the fourth.
#[test]
fn a_failed_session_does_not_stop_the_night_and_is_tried_again_on_every_later_one() {
    const FAILED_NIGHTS: usize = 3;
    let malformed = || turn("not json", 100, 10);
    let mut script = vec![turn(&history_answer(1), 100, 10), malformed(), malformed()];
    script.extend((2..=4).map(|n| turn(&history_answer(n), 100, 10)));
    for _ in 1..FAILED_NIGHTS {
        script.extend([malformed(), malformed()]);
    }
    script.push(turn(&history_answer(5), 100, 10));
    let rig = Rig::new(script, five_sessions());
    let (stop, totals, path) = rig.run(&rig.settings(), &[Stage::History], None);
    assert_eq!(stop, Stop::DoneWithFailures);
    assert_eq!(rig.turns(), 6);
    assert_eq!(
        (totals.sessions, totals.malformed, totals.waiting),
        (4, 1, 1)
    );
    let done: Vec<String> = sessions(&rig).into_iter().map(|(name, _)| name).collect();
    assert_eq!(done, ["s-1", "s-2", "s-3", "s-4"]);
    let total = report(path.as_ref().unwrap()).pop().unwrap();
    assert_eq!(
        (&total["stop"], &total["waiting"]),
        (&json!("done_with_failures"), &json!(1))
    );
    let line = totals.line(&stop, 1.0);
    assert!(line.starts_with("paseka-engine night: done_with_failures "));
    assert!(line.contains(" malformed 1 ") && line.contains(" waiting 1 "));
    assert!(
        line.ends_with("; old-runtime taken 8 skipped 2 (not_reached 2) stopped"),
        "{line}"
    );

    let (_, dry) = dry_queue(&rig.settings(), None);
    assert_eq!(dry["sessions"], 1);

    for night in 2..=FAILED_NIGHTS {
        let (stop, totals, path) = rig.run(&rig.settings(), &[Stage::History], None);
        assert_eq!(stop, Stop::DoneWithFailures);
        assert_eq!(rig.turns(), 6 + 2 * (night - 1));
        assert_eq!(
            (totals.sessions, totals.malformed, totals.waiting),
            (0, 1, 1)
        );
        let session = report(path.as_ref().unwrap())
            .into_iter()
            .find(|l| l["type"] == "session")
            .unwrap();
        assert_eq!(
            (&session["session"], &session["outcome"]),
            (&json!("s-5"), &json!("left"))
        );
    }
    let (stop, totals, _) = rig.run(&rig.settings(), &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!((totals.sessions, totals.waiting), (1, 0));
    assert_eq!(forest_puts(&rig.archive).len(), 5);
}

/// A garden fact as `reconcile_take` gives it.
fn garden_fact(id: &str, text: &str) -> c7::Fact {
    serde_json::from_value(json!({"fact": text, "entity": "ada-example",
        "valid_from": 1_764_115_200, "source_ref": "msg:1", "score": 0, "fact_id": id,
        "source_kind": "owner"}))
    .unwrap()
}

/// Queues `new` with its `hints` (id and text each) for the judge.
fn hinted(
    state: &Arc<Mutex<GardenState>>,
    entity: &str,
    new: (&str, &str),
    hints: &[(&str, &str)],
) {
    let mut state = state.lock().unwrap();
    let seq = state.hinted.len() as u64 + 1;
    state.hinted.push(c7::ReconcileItem {
        seq,
        entity: entity.to_owned(),
        entity_name: format!("{entity} name"),
        fact: garden_fact(new.0, new.1),
        hints: hints.iter().map(|(i, t)| garden_fact(i, t)).collect(),
        basis: c7::HintBasis::Dense,
        embedder: Some("e5".to_owned()),
    });
}

fn three_hinted(rig: &Rig) {
    hinted(
        &rig.state,
        "ada",
        ("f9", "Ada keeps a dog named Biscuit."),
        &[
            ("f1", "Ada has a dog called Biscuit."),
            ("f2", "Ada drinks coffee."),
        ],
    );
    hinted(
        &rig.state,
        "bob",
        ("f10", "Bob drinks only tea."),
        &[("f3", "Bob drinks coffee every morning.")],
    );
    hinted(
        &rig.state,
        "ada",
        ("f11", "Ada plays chess."),
        &[("f2", "Ada drinks coffee.")],
    );
}

fn judge_answer() -> String {
    json!({"items": [
        {"ref": "f9", "verdicts": [{"hint": "f1", "relation": "duplicate"}]},
        {"ref": "f11", "verdicts": [{"hint": "f2", "relation": "compatible"}]},
        {"ref": "f10", "verdicts": [{"hint": "f3", "relation": "contradiction",
            "note": "tea only vs coffee every morning"}]}]})
    .to_string()
}

#[test]
fn the_judge_sends_hinted_facts_by_entity_and_hands_the_verdicts_and_its_counts_back() {
    let rig = Rig::new(vec![turn(&judge_answer(), 1_200, 90)], Vec::new());
    three_hinted(&rig);
    let (stop, totals, path) = rig.run(&rig.settings(), &[Stage::Judge], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(rig.turns(), 1, "one call for the three facts");
    let turn: Value = serde_json::from_slice(&rig.gateway.requests()[0].body).unwrap();
    assert!(
        turn["system"]
            .as_str()
            .unwrap()
            .starts_with("You check new facts")
    );
    let prompt = turn["messages"][0]["content"][0]["text"].as_str().unwrap();
    let firsts: Vec<String> = prompt
        .lines()
        .map(|l| {
            let v: Value = serde_json::from_str(l).unwrap();
            v.as_object().unwrap().keys().next().unwrap().clone()
        })
        .collect();
    assert_eq!(
        firsts,
        [
            "entity", "earlier", "earlier", "new", "new", "entity", "earlier", "new"
        ],
        "ada's facts together, each earlier fact once"
    );
    let state = rig.state.lock().unwrap();
    assert_eq!(state.judged.len(), 1);
    let done = &state.judged[0];
    assert_eq!(done.judge, "model-a judge-v4");
    let verdicts: Vec<(&str, usize)> = done
        .items
        .iter()
        .map(|i| (i.fact_id.as_str(), i.verdicts.len()))
        .collect();
    assert_eq!(verdicts, [("f9", 1), ("f11", 0), ("f10", 1)], "by entity");
    assert_eq!(
        done.items[2].verdicts[0].note.as_deref(),
        Some("tea only vs coffee every morning")
    );
    let counts = done.stats.as_ref().unwrap();
    assert_eq!(
        (counts.calls, counts.tokens_in, counts.tokens_out),
        (Some(1), Some(1_200), Some(90))
    );
    assert_eq!(state.hinted.len(), 0);
    assert_eq!(
        (totals.judged, totals.merged, totals.contradictions),
        (3, 1, 1)
    );
    assert!(totals.judge_usd > 0.0);
    assert!((totals.judge_usd - totals.usd).abs() < 1e-12);
    let lines = report(path.as_ref().unwrap());
    let judge = lines.iter().find(|l| l["type"] == "judge").unwrap();
    assert_eq!(judge["outcome"], "done");
    assert_eq!(judge["facts"], 3);
    assert!(
        !lines.iter().any(|l| l.to_string().contains("Biscuit")),
        "the report holds counts, no fact text"
    );
}

#[test]
fn a_malformed_judge_answer_leaves_its_facts_and_counts_the_failure() {
    let rig = Rig::new(
        vec![turn("no json", 100, 10), turn("{\"items\": []}", 100, 10)],
        Vec::new(),
    );
    three_hinted(&rig);
    let (stop, totals, _) = rig.run(&rig.settings(), &[Stage::Judge], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(rig.turns(), 2);
    assert_eq!((totals.judged, totals.judge_failures), (0, 1));
    let state = rig.state.lock().unwrap();
    assert_eq!(state.hinted.len(), 3, "the facts wait for the next night");
    assert_eq!(state.judged.len(), 1, "only the counts were sent");
    assert_eq!(state.judged[0].items, []);
    let counts = state.judged[0].stats.as_ref().unwrap();
    assert_eq!((counts.calls, counts.failures), (Some(2), Some(1)));
}

/// One verdict naming a hint that is not its fact's own (here another entity's, shown in the
/// same call) leaves only that fact waiting, with none of its verdicts sent; the answer is not
/// asked again and the other facts are judged. The object is read out of the prose around it.
#[test]
fn a_stray_verdict_leaves_only_its_fact_waiting_and_is_counted() {
    let answer = json!({"items": [
        {"ref": "f9", "verdicts": [{"hint": "f1", "relation": "duplicate"}]},
        {"ref": "f11", "verdicts": [{"hint": "f2", "relation": "compatible"},
            {"hint": "f3", "relation": "supersedes"}]},
        {"ref": "f10", "verdicts": [{"hint": "f3", "relation": "contradiction",
            "note": "tea only vs coffee every morning"}]}]});
    let text = format!("Here is the result:\n```json\n{answer}\n```");
    let rig = Rig::new(vec![turn(&text, 1_200, 90)], Vec::new());
    three_hinted(&rig);
    let (stop, totals, path) = rig.run(&rig.settings(), &[Stage::Judge], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(rig.turns(), 1, "a partly decided answer is not asked again");
    assert_eq!(
        (totals.judged, totals.judge_dropped, totals.judge_failures),
        (2, 1, 0)
    );
    let state = rig.state.lock().unwrap();
    let sent: Vec<&str> = state.judged[0]
        .items
        .iter()
        .map(|i| i.fact_id.as_str())
        .collect();
    assert_eq!(sent, ["f9", "f10"], "nothing of f11 is applied");
    let waiting: Vec<_> = state
        .hinted
        .iter()
        .map(|h| h.fact.fact_id.clone())
        .collect();
    assert_eq!(
        waiting,
        [Some("f11".to_owned())],
        "f11 waits for the next night"
    );
    let lines = report(path.as_ref().unwrap());
    let judge = lines.iter().find(|l| l["type"] == "judge").unwrap();
    assert_eq!(
        (judge["outcome"].as_str(), judge["dropped"].as_u64()),
        (Some("done"), Some(1))
    );
    let total = lines.iter().find(|l| l["type"] == "total").unwrap();
    assert_eq!(total["judge_dropped"], 1);
}

/// The judge spends from its own budget: an extraction budget of 0 does not stop it, and a
/// judge budget of 0 leaves every hinted fact for the next night without a call.
#[test]
fn the_judge_has_a_budget_of_its_own() {
    let rig = Rig::new(vec![turn(&judge_answer(), 1_200, 90)], Vec::new());
    three_hinted(&rig);
    seed(&rig.state, "Ada likes tea.", "c8:1");
    let starved = Settings {
        max_usd: Some(0.0),
        ..rig.settings()
    };
    let (stop, totals, _) = rig.run(&starved, &[Stage::Seedbed, Stage::Judge], None);
    assert_eq!(stop, Stop::SpendLimit, "stage a met its limit");
    assert_eq!(totals.taken, 0);
    assert_eq!(totals.judged, 3, "the judge ran on its own budget");

    let rig = Rig::new(vec![], Vec::new());
    three_hinted(&rig);
    let none = Settings {
        judge_max_usd: 0.0,
        ..rig.settings()
    };
    let (stop, totals, _) = rig.run(&none, &[Stage::Judge], None);
    assert_eq!(stop, Stop::SpendLimit);
    assert_eq!((rig.turns(), totals.judged), (0, 0));
    assert_eq!(rig.state.lock().unwrap().hinted.len(), 3);
}

/// The prompt of every model turn, in order.
fn prompts(rig: &Rig) -> Vec<String> {
    rig.gateway
        .requests()
        .iter()
        .filter(|r| r.target() == "POST /v1/model/turn")
        .map(|r| {
            let turn: Value = serde_json::from_slice(&r.body).unwrap();
            turn["messages"][0]["content"][0]["text"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

/// Stages a and d under `hint_wait` on a garden hinting as `hinting` says, where four facts of
/// earlier runs wait for hints and the one seedbed record gives an accepted fact; once hinted,
/// the facts of `three_hinted` wait for the judge.
fn hinting_run(hinting: Hinting, hint_wait: Duration) -> (Rig, night::Totals, Vec<Value>) {
    let seeded = json!({"records": [{"ref": "seed:1", "candidates": [{"entity": "Ada Example",
        "kind": "person", "fact": "Ada Example keeps a dog named Biscuit.", "confidence": 0.9,
        "about": "person"}]}]})
    .to_string();
    let rig = Rig::new(
        vec![turn(&seeded, 500, 50), turn(&judge_answer(), 1_200, 90)],
        Vec::new(),
    );
    seed(&rig.state, "Ada has a dog called Biscuit.", "c8:1");
    three_hinted(&rig);
    {
        let mut state = rig.state.lock().unwrap();
        state.incoming = std::mem::take(&mut state.hinted);
        state.hinting = hinting;
        state.earlier_waiting = 4;
    }
    let settings = Settings {
        hint_wait,
        ..rig.settings()
    };
    let (stop, totals, path) = rig.run(&settings, &[Stage::Seedbed, Stage::Judge], None);
    assert_eq!(stop, Stop::Done);
    (rig, totals, report(path.as_ref().unwrap()))
}

/// Stage d waits until the facts the run proposed have their hints, so a garden that hints them
/// after two polls gives the same model turns as one that hints them at once; the facts of
/// earlier runs still waiting do not hold the wait, and a garden whose dense side is `off` is
/// not polled. Without the wait the judge takes nothing.
#[test]
fn stage_d_waits_for_the_hints_of_the_facts_the_run_proposed() {
    let (at_once, totals, _) = hinting_run(Hinting::After(0), Duration::from_secs(10));
    assert_eq!(
        prompts(&at_once).len(),
        2,
        "one extraction and one judge call"
    );
    assert_eq!(totals.judged, 3);
    assert_eq!(sent(&at_once.garden, "POST /v1/health"), 3);

    let (slow, totals, lines) = hinting_run(Hinting::After(2), Duration::from_secs(10));
    assert_eq!(prompts(&slow), prompts(&at_once));
    assert_eq!(
        sent(&slow.garden, "POST /v1/health"),
        5,
        "the baseline, two polls with the run's fact waiting, one without, the last count"
    );
    assert_eq!((totals.judged, totals.hint_timeout), (3, None));
    assert!(totals.hint_wait >= 2.0, "two poll intervals");
    assert!(!totals.line(&Stop::Done, 1.0).contains("hint"));
    let total = lines.last().unwrap();
    assert_eq!(
        (&total["hint_wait_timed_out"], &total["hint_waiting"]),
        (&json!(false), &json!(0))
    );
    assert!(total["hint_wait"].as_f64().unwrap() >= 2.0);

    let (off, totals, _) = hinting_run(Hinting::Off, Duration::from_secs(10));
    assert_eq!(prompts(&off), prompts(&at_once));
    assert_eq!(totals.judged, 3);
    assert_eq!(
        sent(&off.garden, "POST /v1/health"),
        2,
        "the baseline and the last count, no poll"
    );

    let (unwaited, totals, _) = hinting_run(Hinting::After(2), Duration::ZERO);
    assert_eq!(prompts(&unwaited).len(), 1, "no judge call");
    assert_eq!((totals.judged, totals.hint_timeout), (0, Some(3)));
}

/// A garden that never hints the run's fact holds stage d up to `hint_wait`; the judge then
/// takes what the garden hinted, and the summary line and the total name the timed-out wait and
/// the facts still waiting.
#[test]
fn a_garden_that_never_hints_holds_stage_d_up_to_the_bound_and_the_timeout_is_named() {
    let seeded = json!({"records": [{"ref": "seed:1", "candidates": [{"entity": "Cat Example",
        "kind": "person", "fact": "Cat Example plays the cello.", "confidence": 0.9,
        "about": "person"}]}]})
    .to_string();
    let rig = Rig::new(
        vec![turn(&seeded, 500, 50), turn(&judge_answer(), 1_200, 90)],
        Vec::new(),
    );
    seed(&rig.state, "Cat plays the cello.", "c8:1");
    three_hinted(&rig);
    hinted(
        &rig.state,
        "cat",
        ("f12", "Cat plays the cello."),
        &[("f4", "Cat plays the violin.")],
    );
    {
        let mut state = rig.state.lock().unwrap();
        let new = state.hinted.pop().unwrap();
        state.incoming = vec![new];
        state.hinting = Hinting::Never;
        state.earlier_waiting = 4;
    }
    let settings = Settings {
        hint_wait: Duration::from_millis(300),
        ..rig.settings()
    };
    let (stop, totals, path) = rig.run(&settings, &[Stage::Seedbed, Stage::Judge], None);
    assert_eq!(stop, Stop::Done);
    assert!(totals.hint_wait >= 0.3, "waited up to the bound");
    assert_eq!(totals.hint_timeout, Some(1));
    assert_eq!(
        sent(&rig.garden, "POST /v1/health"),
        4,
        "the baseline, a poll at the start, one when the bound runs out and the last count"
    );
    assert_eq!(rig.turns(), 2);
    assert_eq!(totals.judged, 3, "the facts the garden hinted are judged");
    let line = totals.line(&stop, 1.0);
    assert!(
        line.contains("; hint wait timed out after ") && line.ends_with(" s with 1 waiting"),
        "{line}"
    );
    let lines = report(path.as_ref().unwrap());
    let total = lines.last().unwrap();
    assert_eq!(
        (&total["hint_wait_timed_out"], &total["hint_waiting"]),
        (&json!(true), &json!(1))
    );
}

#[test]
fn a_dry_run_estimates_the_judge_and_sends_nothing() {
    let rig = Rig::new(vec![], Vec::new());
    three_hinted(&rig);
    let options = Options {
        dry_run: true,
        stages: vec![Stage::Judge],
        limit_sessions: None,
    };
    let mut out = Vec::new();
    let (stop, _, path) = night::run(&rig.settings(), &options, None, &mut out);
    assert_eq!(stop, Stop::Done);
    assert_eq!(path, None);
    let line: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(line["stage"], "d");
    assert_eq!(
        (line["items"].as_u64(), line["calls"].as_u64()),
        (Some(3), Some(1))
    );
    assert_eq!(rig.turns(), 0);
    assert_eq!(rig.state.lock().unwrap().judged.len(), 0);
}

/// The judge's prompt lines are the ones `ci/judge_eval.py` renders for the judge eval: both
/// sides are checked against the same golden file, so the eval scores the prompt the night
/// sends (ADR-0096).
#[test]
fn the_judge_prompt_matches_the_eval_runners_golden_file() {
    let at = |date: &str| match date {
        "earlier" => 1_740_787_200.0,
        _ => 1_795_132_800.0,
    };
    let fact = |id: &str, text: &str, side: &str, entity: &str| -> c7::Fact {
        serde_json::from_value(
            json!({"fact": text, "entity": entity, "valid_from": at(side),
            "source_ref": "msg:1", "score": 0, "fact_id": id,
            "source_kind": if side == "earlier" { "owner" } else { "raw" }}),
        )
        .unwrap()
    };
    let item = |seq: u64, entity: &str, name: &str, new: (&str, &str), hints: &[(&str, &str)]| {
        c7::ReconcileItem {
            seq,
            entity: entity.to_owned(),
            entity_name: name.to_owned(),
            fact: fact(new.0, new.1, "new", entity),
            hints: hints
                .iter()
                .map(|(i, t)| fact(i, t, "earlier", entity))
                .collect(),
            basis: c7::HintBasis::Dense,
            embedder: None,
        }
    };
    let mut items = [
        item(
            1,
            "ada",
            "Ada Example",
            ("f9", "Ada keeps a dog named Biscuit."),
            &[
                ("f1", "Ada has a dog called Biscuit."),
                ("f2", "Ада пьёт кофе."),
            ],
        ),
        item(
            2,
            "bob",
            "Bob Example",
            ("f10", "Bob drinks only tea."),
            &[("f3", "Bob drinks coffee every morning.")],
        ),
        item(
            3,
            "ada",
            "Ada Example",
            ("f11", "Ada plays chess."),
            &[("f2", "Ада пьёт кофе.")],
        ),
    ];
    let namesake = &mut items[0].hints[0];
    namesake.entity = "a-example".to_owned();
    namesake.source_ref = "chat:7".to_owned();
    namesake.quote = Some("Ada: my dog Biscuit hates the rain.".to_owned());
    let golden = std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/judge-prompt.txt"),
    )
    .unwrap();
    let batch: Vec<&c7::ReconcileItem> = items.iter().collect();
    assert_eq!(night::judge::render(&batch), golden);
}

/// One side of a pair: a synthetic person with one fact.
fn merge_side(entity: &str, name: &str, fact: &str) -> Value {
    json!({"entity": entity, "name": name, "aliases": [],
        "facts": [{"fact": fact, "entity": entity, "valid_from": 1_764_115_200,
            "source_ref": "msg:1", "score": 0}]})
}

/// Queues `n` pairs of synthetic people for `merge_take`.
fn pairs(state: &Arc<Mutex<GardenState>>, n: usize) {
    let mut state = state.lock().unwrap();
    for k in 0..n {
        let item = json!({"kind": "person", "signals": ["same_name"],
            "a": merge_side(&format!("pa{k}"), "Ada Example", "Ada Example keeps a dog."),
            "b": merge_side(&format!("pb{k}"), "Ada Exampel", "Ada Exampel walks a dog.")});
        state.pairs.push(serde_json::from_value(item).unwrap());
    }
}

/// An answer deciding the pairs `ids` of a call as `decision`.
fn merge_answer(ids: std::ops::Range<usize>, decision: &str) -> String {
    let items: Vec<Value> = ids
        .map(|id| json!({"pair": id.to_string(), "decision": decision, "reason": "one dog"}))
        .collect();
    json!({"items": items}).to_string()
}

/// The `pair` lines of each model call's prompt.
fn pairs_per_call(gateway: &FakeGateway) -> Vec<usize> {
    gateway
        .requests()
        .iter()
        .filter(|r| r.target() == "POST /v1/model/turn")
        .map(|r| {
            let turn: Value = serde_json::from_slice(&r.body).unwrap();
            let prompt = turn["messages"][0]["content"][0]["text"].as_str().unwrap();
            prompt
                .lines()
                .filter(|l| l.starts_with(r#"{"pair""#))
                .count()
        })
        .collect()
}

#[test]
fn stage_e_sends_pairs_in_calls_of_the_batch_and_hands_every_verdict_to_merge_done() {
    let batch = night::merge_judge::MERGE_BATCH;
    let rig = Rig::new(
        vec![
            turn(&merge_answer(0..batch, "same"), 1_200, 90),
            turn(&merge_answer(batch..batch + 2, "different"), 300, 40),
        ],
        Vec::new(),
    );
    pairs(&rig.state, batch + 2);
    let (stop, totals, path) = rig.run(&rig.settings(), &[Stage::Merge], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(pairs_per_call(&rig.gateway), [batch, 2]);
    let turn: Value = serde_json::from_slice(&rig.gateway.requests()[0].body).unwrap();
    assert_eq!(turn["system"], night::merge_judge::MERGE_SYSTEM);
    let targets: Vec<String> = rig.garden.requests().iter().map(Request::target).collect();
    assert!(
        targets
            .iter()
            .all(|t| t == "POST /v1/merge_take" || t == "POST /v1/merge_done"),
        "stage e alone runs no other stage: {targets:?}"
    );
    let state = rig.state.lock().unwrap();
    assert_eq!(state.pairs.len(), 0);
    let sent: Vec<(usize, &str)> = state
        .merges
        .iter()
        .map(|m| (m.items.len(), m.judge.as_str()))
        .collect();
    assert_eq!(sent, [(batch, "model-a merge-v1"), (2, "model-a merge-v1")]);
    let first = &state.merges[0].items[0];
    assert_eq!(
        (first.a.as_str(), first.b.as_str(), first.decision),
        ("pa0", "pb0", c7::MergeDecision::Same)
    );
    assert_eq!(first.reason, "one dog");
    assert_eq!(
        state.merges[1].items[1].decision,
        c7::MergeDecision::Different
    );
    assert_eq!(
        (
            totals.merge_judged,
            totals.merged_entities,
            totals.merge_refused
        ),
        (12, 10, 0)
    );
    assert!(totals.merge_usd > 0.0);
    assert!((totals.merge_usd - totals.usd).abs() < 1e-12);
    assert!(totals.judge_usd.abs() < 1e-12);
    let lines = report(path.as_ref().unwrap());
    let merges: Vec<&Value> = lines.iter().filter(|l| l["type"] == "merge").collect();
    let counts: Vec<(u64, u64, u64)> = merges
        .iter()
        .map(|l| {
            (
                l["pairs"].as_u64().unwrap(),
                l["merged"].as_u64().unwrap(),
                l["recorded"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(counts, [(10, 10, 0), (2, 0, 2)]);
    assert_eq!(merges[0]["tokens_in"], 1_200);
    let total = lines.iter().find(|l| l["type"] == "total").unwrap();
    assert_eq!(
        (
            total["merge_judged"].as_u64(),
            total["merged_entities"].as_u64()
        ),
        (Some(12), Some(10))
    );
    assert!(
        !lines
            .iter()
            .any(|l| l.to_string().contains("Ada") || l.to_string().contains("pa0")),
        "the report holds counts, no names or ids"
    );
}

#[test]
fn stage_e_counts_each_outcome_of_the_garden() {
    let rig = Rig::new(vec![turn(&merge_answer(0..4, "same"), 500, 50)], Vec::new());
    pairs(&rig.state, 4);
    rig.state
        .lock()
        .unwrap()
        .merge_outcomes
        .extend(["merged", "refused", "recorded", "stale"]);
    let (stop, totals, path) = rig.run(&rig.settings(), &[Stage::Merge], None);
    assert_eq!(stop, Stop::Done);
    let lines = report(path.as_ref().unwrap());
    let merge = lines.iter().find(|l| l["type"] == "merge").unwrap();
    let field = |key: &str| merge[key].as_u64().unwrap();
    assert_eq!(
        [
            field("merged"),
            field("refused"),
            field("recorded"),
            field("stale"),
            field("superseded"),
            field("dropped"),
        ],
        [1, 1, 1, 1, 1, 0]
    );
    assert_eq!(
        (
            totals.merge_judged,
            totals.merged_entities,
            totals.merge_refused
        ),
        (4, 1, 1)
    );
}

#[test]
fn a_malformed_merge_answer_twice_leaves_its_pairs_and_the_stage_ends() {
    let rig = Rig::new(
        vec![turn("no json", 100, 10), turn(r#"{"items": []}"#, 100, 10)],
        Vec::new(),
    );
    pairs(&rig.state, 2);
    let (stop, totals, path) = rig.run(&rig.settings(), &[Stage::Merge], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(rig.turns(), 2, "asked once more, then left");
    assert_eq!((totals.merge_judged, totals.merge_failures), (0, 1));
    let state = rig.state.lock().unwrap();
    assert_eq!(state.merges.len(), 0, "no merge_done for undecided pairs");
    assert_eq!(state.pairs.len(), 2, "the pairs wait for the next night");
    let lines = report(path.as_ref().unwrap());
    let merge = lines.iter().find(|l| l["type"] == "merge").unwrap();
    assert_eq!(merge["outcome"], "left");
    let total = lines.iter().find(|l| l["type"] == "total").unwrap();
    assert_eq!(total["merge_failures"], 1);
}

/// Stages d and e each spend from a budget of `night.judge_max_usd`: stage d spending all of
/// its own leaves stage e running, and stage e spending all of its own stops it with
/// `spend_limit` while stage d's spend stays its own.
#[test]
fn stage_e_has_a_budget_apart_from_stage_d() {
    const LIMIT: f64 = 0.01;
    let rig = Rig::new(
        vec![
            turn(&judge_answer(), 20_000, 90),
            turn(&merge_answer(0..2, "same"), 500, 50),
        ],
        Vec::new(),
    );
    three_hinted(&rig);
    pairs(&rig.state, 2);
    let settings = Settings {
        judge_max_usd: LIMIT,
        ..rig.settings()
    };
    let (stop, totals, _) = rig.run(&settings, &[Stage::Judge, Stage::Merge], None);
    assert_eq!(stop, Stop::SpendLimit, "stage d spent its budget");
    assert!(totals.judge_usd >= LIMIT);
    assert_eq!((totals.judged, totals.merge_judged), (3, 2));

    let batch = night::merge_judge::MERGE_BATCH;
    let rig = Rig::new(
        vec![
            turn(&judge_answer(), 1_200, 90),
            turn(&merge_answer(0..batch, "same"), 20_000, 90),
        ],
        Vec::new(),
    );
    three_hinted(&rig);
    pairs(&rig.state, batch + 2);
    let settings = Settings {
        judge_max_usd: LIMIT,
        ..rig.settings()
    };
    let (stop, totals, _) = rig.run(&settings, &[Stage::Judge, Stage::Merge], None);
    assert_eq!(stop, Stop::SpendLimit, "stage e spent its budget");
    assert_eq!(rig.turns(), 2, "the second merge call waits");
    assert_eq!((totals.judged, totals.merge_judged), (3, batch as u64));
    let judge_turn = Prices::DEFAULT.cost(&paseka_engine::wire::c4g::Usage {
        input: 1_200,
        output: 90,
        cache_read: 0,
        cache_write: 0,
    });
    assert!(
        (totals.judge_usd - judge_turn).abs() < 1e-12,
        "stage d's spend is its own"
    );
    assert!(totals.merge_usd >= LIMIT);
    assert_eq!(rig.state.lock().unwrap().pairs.len(), 2);
}

#[test]
fn a_merge_take_answer_over_the_body_limit_ends_stage_e_with_a_line_and_not_the_night() {
    let rig = Rig::new(vec![turn(&judge_answer(), 1_200, 90)], Vec::new());
    three_hinted(&rig);
    pairs(&rig.state, 2);
    rig.state.lock().unwrap().over_limit.push("merge_take");
    let (stop, totals, path) = rig.run(&rig.settings(), &[Stage::Judge, Stage::Merge], None);
    assert_eq!(stop, Stop::DoneWithFailures);
    assert_eq!((totals.judged, totals.merge_judged), (3, 0));
    let why = "garden: merge_take: body over the limit";
    assert_eq!(totals.over_limit, [format!("e: {why}")]);
    let lines = report(path.as_ref().unwrap());
    let ended: Vec<&Value> = lines.iter().filter(|l| l["type"] == "over_limit").collect();
    assert_eq!(
        ended,
        [&json!({"type": "over_limit", "stage": "e", "method": "merge_take", "error": why})]
    );
    let total = lines.iter().find(|l| l["type"] == "total").unwrap();
    assert_eq!(
        (&total["stop"], &total["error"]),
        (&json!("done_with_failures"), &Value::Null)
    );
    let summary = totals.line(&stop, 1.0);
    assert!(
        summary.starts_with("paseka-engine night: done_with_failures ")
            && summary.contains(&format!("; stage e: {why}")),
        "{summary}"
    );
}

#[test]
fn a_reconcile_take_answer_over_the_body_limit_ends_stage_d_and_stage_e_runs() {
    let rig = Rig::new(vec![turn(&merge_answer(0..2, "same"), 500, 50)], Vec::new());
    three_hinted(&rig);
    pairs(&rig.state, 2);
    rig.state.lock().unwrap().over_limit.push("reconcile_take");
    let (stop, totals, _) = rig.run(&rig.settings(), &[Stage::Judge, Stage::Merge], None);
    assert_eq!(stop, Stop::DoneWithFailures);
    assert_eq!((totals.judged, totals.merge_judged), (0, 2));
    assert_eq!(
        totals.over_limit,
        ["d: garden: reconcile_take: body over the limit"]
    );
}

#[test]
fn a_dry_run_of_stage_e_estimates_one_take_and_sends_nothing() {
    let rig = Rig::new(vec![], Vec::new());
    pairs(&rig.state, night::merge_judge::MERGE_BATCH + 2);
    let options = Options {
        dry_run: true,
        stages: vec![Stage::Merge],
        limit_sessions: None,
    };
    let mut out = Vec::new();
    let (stop, _, path) = night::run(&rig.settings(), &options, None, &mut out);
    assert_eq!(stop, Stop::Done);
    assert_eq!(path, None);
    let line: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(line["stage"], "e");
    assert_eq!(
        (line["items"].as_u64(), line["calls"].as_u64()),
        (Some(12), Some(2))
    );
    assert!(line["usd"].as_f64().unwrap() > 0.0);
    assert_eq!(rig.turns(), 0);
    let targets: Vec<String> = rig.garden.requests().iter().map(Request::target).collect();
    assert_eq!(targets, ["POST /v1/merge_take"]);
    assert_eq!(rig.state.lock().unwrap().merges.len(), 0);
}

/// A turn answering `answer` whose events name no model.
fn unrouted_turn(answer: &str) -> Answer {
    Answer::Events(vec![text(answer), usage_of(500, 50), stop(StopReason::End)])
}

#[test]
fn stage_e_labels_its_verdicts_with_the_route_when_its_replies_name_no_model() {
    let rig = Rig::new(
        vec![
            turn(&judge_answer(), 1_200, 90),
            unrouted_turn(&merge_answer(0..2, "same")),
        ],
        Vec::new(),
    );
    three_hinted(&rig);
    pairs(&rig.state, 2);
    let (stop, _, _) = rig.run(&rig.settings(), &[Stage::Judge, Stage::Merge], None);
    assert_eq!(stop, Stop::Done);
    let state = rig.state.lock().unwrap();
    assert!(state.judged[0].judge.starts_with("model-a "));
    let labels: Vec<&str> = state.merges.iter().map(|m| m.judge.as_str()).collect();
    assert_eq!(
        labels,
        ["small merge-v1"],
        "stage d's model is not stage e's"
    );
}

#[test]
fn a_stage_e_timeout_counts_in_merge_timeouts() {
    let rig = Rig::new(vec![Answer::Hang(vec![route()])], Vec::new());
    pairs(&rig.state, 2);
    let settings = Settings {
        timeout: Duration::from_millis(200),
        ..rig.settings()
    };
    let (stop, totals, path) = rig.run(&settings, &[Stage::Merge], None);
    assert!(matches!(stop, Stop::Failed(_)), "{stop:?}");
    assert_eq!((totals.merge_timeouts, totals.judge_timeouts), (1, 0));
    let lines = report(path.as_ref().unwrap());
    let total = lines.iter().find(|l| l["type"] == "total").unwrap();
    assert_eq!(total["merge_timeouts"], 1);
    assert_eq!(rig.state.lock().unwrap().merges.len(), 0);
}

/// The pair lines and the totals line of a merge pass's report.
fn pass_report(path: &Path) -> (Vec<Value>, Value) {
    let mut lines = report(&path.to_owned());
    let total = lines.pop().unwrap();
    assert_eq!(total["type"], "total");
    (lines, total)
}

#[test]
fn a_merge_pass_dry_run_judges_every_pair_and_sends_no_merge_done() {
    let batch = night::merge_judge::MERGE_BATCH;
    let rig = Rig::new(
        vec![
            turn(&merge_answer(0..batch, "same"), 1_200, 90),
            turn(&merge_answer(batch..batch + 1, "different"), 300, 40),
        ],
        Vec::new(),
    );
    pairs(&rig.state, batch + 2);
    let out = rig.dir.path("pass.jsonl");
    let (result, printed) = rig.pass(&rig.settings(), &out, false);
    let (stop, totals) = result.unwrap();
    assert_eq!(stop, Stop::Done);
    assert_eq!(pairs_per_call(&rig.gateway), [batch, 2]);
    let targets: Vec<String> = rig.garden.requests().iter().map(Request::target).collect();
    assert!(
        targets.iter().all(|t| t == "POST /v1/merge_take"),
        "a dry run only takes: {targets:?}"
    );
    assert_eq!(rig.state.lock().unwrap().pairs.len(), batch + 2);
    let mode = std::fs::metadata(&out).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let (lines, total) = pass_report(&out);
    assert_eq!(lines.len(), batch + 2);
    let first = &lines[0];
    assert_eq!(
        (&first["a"]["entity"], &first["a"]["name"]),
        (&json!("pa0"), &json!("Ada Example"))
    );
    assert_eq!(
        (&first["b"]["entity"], &first["b"]["name"]),
        (&json!("pb0"), &json!("Ada Exampel"))
    );
    assert_eq!(
        (&first["kind"], &first["signals"]),
        (&json!("person"), &json!(["same_name"]))
    );
    assert_eq!(
        (&first["decision"], &first["reason"]),
        (&json!("same"), &json!("one dog"))
    );
    assert_eq!(
        first.get("outcome"),
        None,
        "no garden outcome without --apply"
    );
    assert_eq!(lines[batch]["decision"], "different");
    assert_eq!(lines[batch + 1]["decision"], "left");
    let field = |key: &str| total[key].as_u64().unwrap();
    assert_eq!(
        [
            field("pairs"),
            field("same"),
            field("different"),
            field("unsure"),
            field("left"),
            field("merged"),
        ],
        [12, 10, 1, 0, 1, 0]
    );
    assert_eq!(total["stop"], "done");
    assert!(total["usd"].as_f64().unwrap() > 0.0);
    assert_eq!((totals.pairs, totals.left), (12, 1));
    assert!(printed.starts_with("paseka-engine merge-pass: done pairs 12 same 10"));
    assert_eq!(printed.lines().count(), 1);
}

#[test]
fn a_merge_pass_with_apply_hands_the_verdicts_to_merge_done_and_reports_the_outcomes() {
    let rig = Rig::new(vec![turn(&merge_answer(0..4, "same"), 500, 50)], Vec::new());
    pairs(&rig.state, 4);
    rig.state
        .lock()
        .unwrap()
        .merge_outcomes
        .extend(["merged", "refused", "recorded", "stale"]);
    let out = rig.dir.path("pass.jsonl");
    let (result, _) = rig.pass(&rig.settings(), &out, true);
    assert_eq!(result.unwrap().0, Stop::Done);
    let state = rig.state.lock().unwrap();
    let sent: Vec<usize> = state.merges.iter().map(|m| m.items.len()).collect();
    assert_eq!(sent, [4]);
    assert_eq!(state.merges[0].judge, "model-a merge-v1");
    let (lines, total) = pass_report(&out);
    let outcomes: Vec<&str> = lines
        .iter()
        .map(|l| l["outcome"].as_str().unwrap())
        .collect();
    assert_eq!(outcomes, ["merged", "refused", "recorded", "stale"]);
    assert_eq!(
        (
            &lines[0]["into"],
            &lines[0]["merge_id"],
            &lines[0]["superseded"]
        ),
        (&json!("pa0"), &json!(1), &json!(["f-old"]))
    );
    assert_eq!(lines[1]["why"], "two birthdays");
    let field = |key: &str| total[key].as_u64().unwrap();
    assert_eq!(
        [
            field("pairs"),
            field("same"),
            field("merged"),
            field("refused"),
            field("recorded"),
            field("stale"),
        ],
        [4, 4, 1, 1, 1, 1]
    );
}

#[test]
fn a_merge_pass_refuses_an_existing_report_and_sends_nothing() {
    let rig = Rig::new(vec![turn(&merge_answer(0..2, "same"), 500, 50)], Vec::new());
    pairs(&rig.state, 2);
    let out = rig.dir.path("pass.jsonl");
    std::fs::write(&out, "kept\n").unwrap();
    let (result, printed) = rig.pass(&rig.settings(), &out, true);
    assert!(result.is_err());
    assert_eq!(printed, "");
    assert_eq!(rig.turns(), 0);
    assert_eq!(rig.garden.requests().len(), 0);
    assert_eq!(std::fs::read_to_string(&out).unwrap(), "kept\n");
}

#[test]
fn a_merge_pass_ends_with_spend_limit_when_its_budget_is_spent() {
    let batch = night::merge_judge::MERGE_BATCH;
    let rig = Rig::new(
        vec![turn(&merge_answer(0..batch, "same"), 20_000, 90)],
        Vec::new(),
    );
    pairs(&rig.state, batch + 2);
    let settings = Settings {
        judge_max_usd: 0.01,
        ..rig.settings()
    };
    let out = rig.dir.path("pass.jsonl");
    let (result, printed) = rig.pass(&settings, &out, false);
    assert_eq!(result.unwrap().0, Stop::SpendLimit);
    assert_eq!(rig.turns(), 1, "the second call waits");
    let (lines, total) = pass_report(&out);
    assert_eq!(lines.len(), batch);
    assert_eq!(total["stop"], "spend_limit");
    assert!(printed.starts_with("paseka-engine merge-pass: spend_limit"));
}

/// The C7 answer of a busy or locked store.
fn busy() -> Vec<u8> {
    json_bytes(503, br#"{"code":"busy","message":"database is locked"}"#)
}

/// How many requests of `target` `fake` received.
fn sent(fake: &FakeGateway, target: &str) -> usize {
    fake.requests()
        .iter()
        .filter(|r| r.target() == target)
        .count()
}

#[test]
fn a_propose_answered_busy_twice_is_sent_again_and_each_fact_is_proposed_once() {
    let rig = Rig::new(
        (1..=3).map(|n| turn(&history_answer(n), 500, 80)).collect(),
        history(),
    );
    rig.garden.answer_once("POST /v1/propose", busy());
    rig.garden.answer_once("POST /v1/propose", busy());
    let (stop, totals, path) = rig.run(&rig.settings(), &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    let facts: Vec<String> = rig
        .state
        .lock()
        .unwrap()
        .proposed
        .iter()
        .map(|p| p.fact.clone())
        .collect();
    assert_eq!(
        facts,
        [
            "Ada Example lives in Town 1.",
            "Ada Example lives in Town 2.",
            "Ada Example lives in Town 3."
        ]
    );
    assert_eq!(sent(&rig.garden, "POST /v1/propose"), 5);
    assert_eq!(
        (totals.sessions, totals.accepted, totals.repeated),
        (3, 3, 2)
    );
    assert!(totals.line(&stop, 1.0).contains(" repeated 2 in 1 s"));
    let lines = report(path.as_ref().unwrap());
    assert_eq!(lines.last().unwrap()["repeated"], 2);
}

#[test]
fn a_garden_always_busy_fails_the_run_after_the_last_try_with_its_error() {
    let rig = Rig::new(Vec::new(), Vec::new());
    rig.state.lock().unwrap().queue = vec![(1, "f-1".to_owned(), false)];
    for _ in 0..=night::TRIES {
        rig.garden.answer_once("POST /v1/forget_take", busy());
    }
    let (stop, totals, path) = rig.run(&rig.settings(), &[Stage::Forget], None);
    let why = format!(
        "garden refused the call: 503 busy: database is locked after {} tries",
        night::TRIES
    );
    assert_eq!(stop, Stop::Failed(why.clone()));
    assert_eq!(
        sent(&rig.garden, "POST /v1/forget_take"),
        usize::try_from(night::TRIES).unwrap()
    );
    assert_eq!(totals.repeated, u64::from(night::TRIES - 1));
    assert_eq!(rig.state.lock().unwrap().closed, Vec::<String>::new());
    assert!(
        totals
            .line(&stop, 1.0)
            .ends_with(&format!(" repeated {} in 1 s: {why}", night::TRIES - 1))
    );
    let total = report(path.as_ref().unwrap()).pop().unwrap();
    assert_eq!(
        (&total["stop"], &total["error"]),
        (&json!("failed"), &json!(why))
    );
}

#[test]
fn a_gateway_connection_reset_before_the_answer_is_sent_again_and_charged_once() {
    let rig = Rig::new(
        (1..=3).map(|n| turn(&history_answer(n), 500, 80)).collect(),
        history(),
    );
    rig.gateway.answer_after_head(Vec::new());
    let (stop, totals, _) = rig.run(&rig.settings(), &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(rig.turns(), 4);
    assert_eq!((totals.sessions, totals.calls, totals.repeated), (3, 3, 1));
    assert_eq!((totals.tokens_in, totals.tokens_out), (1_500, 240));
    assert_eq!(rig.state.lock().unwrap().proposed.len(), 3);
}

#[test]
fn a_reconcile_done_sent_again_carries_no_judge_counts() {
    let rig = Rig::new(vec![turn(&judge_answer(), 1_200, 90)], Vec::new());
    three_hinted(&rig);
    rig.garden.answer_once("POST /v1/reconcile_done", busy());
    let (stop, totals, _) = rig.run(&rig.settings(), &[Stage::Judge], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!((totals.judged, totals.repeated), (3, 1));
    let stats: Vec<bool> = rig
        .garden
        .requests()
        .iter()
        .filter(|r| r.target() == "POST /v1/reconcile_done")
        .map(|r| {
            let done: c7::ReconcileDoneRequest = serde_json::from_slice(&r.body).unwrap();
            done.stats.is_some()
        })
        .collect();
    assert_eq!(stats, [true, false]);
}

#[test]
fn a_rejection_other_than_busy_and_a_busy_merge_done_end_the_run_at_once() {
    let rig = Rig::new(Vec::new(), Vec::new());
    rig.garden.answer_once(
        "POST /v1/forget_take",
        json_bytes(
            500,
            br#"{"code":"store_failed","message":"disk I/O error"}"#,
        ),
    );
    let (stop, totals, _) = rig.run(&rig.settings(), &[Stage::Forget], None);
    assert_eq!(
        stop,
        Stop::Failed("garden refused the call: 500 store_failed: disk I/O error".to_owned())
    );
    assert_eq!(
        (sent(&rig.garden, "POST /v1/forget_take"), totals.repeated),
        (1, 0)
    );

    let rig = Rig::new(vec![turn(&merge_answer(0..2, "same"), 500, 50)], Vec::new());
    pairs(&rig.state, 2);
    rig.garden.answer_once("POST /v1/merge_done", busy());
    let (stop, totals, _) = rig.run(&rig.settings(), &[Stage::Merge], None);
    assert!(matches!(stop, Stop::Failed(_)), "{stop:?}");
    assert_eq!(
        (sent(&rig.garden, "POST /v1/merge_done"), totals.repeated),
        (1, 0)
    );
    assert_eq!(rig.state.lock().unwrap().pairs.len(), 2);
}

/// Three history answers for the three sessions of [`history`].
fn three_answers() -> Vec<Answer> {
    (1..=3).map(|n| turn(&history_answer(n), 500, 80)).collect()
}

/// An archive's `health` answer naming `sync_error`.
fn health(sync_error: Option<&'static str>) -> fake_gateway::Responder {
    Box::new(move |_| {
        let health = c10::Health {
            version: "paseka-memory 0.0.0".to_owned(),
            items: 12,
            forest: None,
            last_sync_at: None,
            sync_error: sync_error.map(str::to_owned),
            skipped: None,
        };
        json_bytes(200, &serde_json::to_vec(&health).unwrap())
    })
}

#[test]
fn stage_c_reads_the_dialogue_the_archive_pulls_before_its_stock() {
    let rig = Rig::with_archive(three_answers(), fake_archive(Vec::new(), history()));
    let mut settings = rig.settings();
    settings.sources = vec!["dialogue".to_owned()];
    let (stop, totals, path) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    let targets: Vec<String> = rig.archive.requests().iter().map(Request::target).collect();
    assert_eq!(targets[..2], ["POST /v1/sync", "POST /v1/list"]);
    assert_eq!(sent(&rig.archive, "POST /v1/sync"), 1);
    let sessions: Vec<(String, String)> = forest_puts(&rig.archive)
        .into_iter()
        .map(|p| (p.source, p.session))
        .collect();
    assert_eq!(
        sessions,
        ["s-1", "s-3", "s-2"].map(|s| ("dialogue".to_owned(), s.to_owned()))
    );
    assert_eq!((totals.sessions, totals.pulled), (3, 12));
    assert_eq!(totals.pull_error, None);
    let line = totals.line(&stop, 1.0);
    assert!(
        line.ends_with(" in 1 s; dialogue taken 6 skipped 6 (role 6)"),
        "{line}"
    );
    let total = report(path.as_ref().unwrap()).pop().unwrap();
    assert_eq!(
        (&total["pulled"], &total["pull_error"]),
        (&json!(12), &Value::Null)
    );
}

#[test]
fn a_pull_the_engine_did_not_finish_is_named_and_the_history_reads_the_archive_as_it_is() {
    let rig = Rig::new(three_answers(), history());
    let unsynced = c10::SyncResponse {
        put: 2,
        synced: false,
    };
    rig.archive.answer_once(
        "POST /v1/sync",
        json_bytes(200, &serde_json::to_vec(&unsynced).unwrap()),
    );
    rig.archive.respond(
        "POST /v1/health",
        health(Some("engine: connection refused")),
    );
    let (stop, totals, path) = rig.run(&rig.settings(), &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(totals.sessions, 3);
    let why = "sync_error: engine: connection refused";
    assert_eq!(
        (totals.pulled, totals.pull_error.as_deref()),
        (2, Some(why))
    );
    let line = totals.line(&stop, 1.0);
    assert!(
        line.ends_with(&format!(
            " in 1 s; archive pull failed: {why}; old-runtime taken 6 skipped 6 (role 6)"
        )),
        "{line}"
    );
    let total = report(path.as_ref().unwrap()).pop().unwrap();
    assert_eq!(
        (&total["stop"], &total["pull_error"]),
        (&json!("done"), &json!(why))
    );
}

#[test]
fn a_pull_busy_on_every_try_is_named_with_its_tries_and_the_history_goes_on() {
    let rig = Rig::new(three_answers(), history());
    for _ in 0..night::TRIES {
        rig.archive.answer_once("POST /v1/sync", busy());
    }
    rig.archive.respond("POST /v1/health", health(None));
    let (stop, totals, _) = rig.run(&rig.settings(), &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(
        sent(&rig.archive, "POST /v1/sync"),
        usize::try_from(night::TRIES).unwrap()
    );
    assert_eq!(totals.sessions, 3);
    assert_eq!(
        totals.pull_error,
        Some(format!(
            "archive refused the call: 503 busy: database is locked after {} tries",
            night::TRIES
        ))
    );
}

/// A rig of stage c over every source of `entries`, its model stating one fact a call.
fn queue_rig(entries: &fake_archive::Entries) -> (Rig, Settings) {
    let rig = Rig::with_archive(Vec::new(), archive_over(entries, Vec::new()));
    parallel_model(&rig.gateway, 1_000, 1, town_of);
    let mut settings = rig.settings();
    settings.sources = vec!["*".to_owned()];
    (rig, settings)
}

/// The owner's entry `seq` of `id` saying `text`, stored at `put_at`.
fn said(seq: u64, id: &str, put_at: f64, text: &str) -> c10::Listed {
    fake_archive::stored(seq, id, "user", put_at, text)
}

/// Adds `listed` of `source` to `entries`.
fn grow(entries: &fake_archive::Entries, source: &str, listed: Vec<c10::Listed>) {
    let mut entries = entries.lock().unwrap();
    entries.extend(listed.into_iter().map(|e| (source.to_owned(), e)));
}

#[test]
fn a_done_session_that_gains_messages_sends_only_them_and_a_session_without_new_ones_nothing() {
    let entries = fake_archive::of_sources(
        [
            (1, "family/1", "family 1: Ada Example lives in Town 1."),
            (2, "family/2", "family 2: Ada Example likes tea."),
            (3, "family/3", "family 3: Ada Example has a cat."),
            (4, "work/1", "work 1: Ada Example works in Town 2."),
            (5, "work/2", "work 2: Ada Example starts at nine."),
        ]
        .into_iter()
        .map(|(seq, id, text)| ("chats", said(seq, id, 1_700_000_000.0, text)))
        .collect(),
    );
    let (rig, settings) = queue_rig(&entries);
    let (stop, totals, _) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!((prompts(&rig).len(), totals.sessions), (2, 2));
    grow(
        &entries,
        "chats",
        vec![
            said(
                6,
                "family/4",
                1_700_100_000.0,
                "family 4: Ada Example moved to Town 3.",
            ),
            said(
                7,
                "family/5",
                1_700_100_001.0,
                "family 5: Ada Example bought a bike.",
            ),
        ],
    );
    let (stop, totals, path) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    let prompts = prompts(&rig);
    assert_eq!(
        prompts.len(),
        3,
        "one call, and none for the session without new messages"
    );
    let prompt = &prompts[2];
    assert!(prompt.contains("Unit: family#2"), "{prompt}");
    assert!(
        prompt.contains("[1] ") && prompt.contains("family 4:"),
        "{prompt}"
    );
    assert!(
        prompt.contains("[2] ") && prompt.contains("family 5:"),
        "{prompt}"
    );
    assert!(!prompt.contains("[3] "), "{prompt}");
    for old in ["family 1:", "family 2:", "family 3:", "work "] {
        assert!(!prompt.contains(old), "{old} sent again: {prompt}");
    }
    assert_eq!((totals.sessions, totals.messages), (1, 2));
    let put = forest_puts(&rig.archive).pop().unwrap();
    let seqs: Vec<u64> = put.links.iter().map(|l| l.seq).collect();
    assert_eq!((put.session.as_str(), seqs), ("family#2", vec![6, 7]));
    let stock = report(path.as_ref().unwrap())
        .into_iter()
        .find(|l| l["type"] == "stock")
        .unwrap();
    assert_eq!(stock["done_before"], 2);
    let (stop, totals, _) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(
        (rig.turns(), totals.sessions),
        (3, 0),
        "the new part is done too"
    );
}

#[test]
fn a_done_source_of_ids_without_a_separator_sends_only_its_new_entry() {
    let entries = fake_archive::entries(
        "mail",
        vec![
            said(
                1,
                "msg-a1",
                1_700_000_000.0,
                "mail 1: Ada Example booked a flight.",
            ),
            said(
                2,
                "msg-b2",
                1_700_000_001.0,
                "mail 2: Ada Example renewed a passport.",
            ),
        ],
    );
    let (rig, settings) = queue_rig(&entries);
    let (stop, _, _) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(rig.turns(), 1, "the source's mail is one unit");
    grow(
        &entries,
        "mail",
        vec![said(
            3,
            "msg-c3",
            1_700_100_000.0,
            "mail 3: Ada Example joined a club.",
        )],
    );
    let (stop, totals, _) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    let prompts = prompts(&rig);
    assert_eq!(prompts.len(), 2);
    let prompt = &prompts[1];
    assert!(prompt.contains("Unit: mail#2"), "{prompt}");
    assert!(
        prompt.contains("[1] ") && prompt.contains("mail 3:"),
        "{prompt}"
    );
    assert!(
        !prompt.contains("mail 1:") && !prompt.contains("mail 2:"),
        "{prompt}"
    );
    assert_eq!((totals.sessions, totals.messages), (1, 1));
}

/// Writes `lines` to the `queue-done.txt` of `rig` as a night at `written` left it; its path.
fn done_file(rig: &Rig, lines: &str, written: f64) -> PathBuf {
    let dir = rig.dir.path("night");
    std::fs::create_dir_all(&dir).unwrap();
    let done = dir.join("queue-done.txt");
    std::fs::write(&done, lines).unwrap();
    let at = std::time::UNIX_EPOCH + Duration::from_secs_f64(written);
    std::fs::File::options()
        .write(true)
        .open(&done)
        .unwrap()
        .set_modified(at)
        .unwrap();
    done
}

/// A two-field line of `queue-done.txt` covers its unit's entries stored by the time the file
/// was last written; the night after rewrites it with each unit's last `seq`, so a later entry is
/// sent whenever it was stored.
#[test]
fn a_two_field_done_line_covers_what_was_stored_before_the_file_was_written() {
    let written = 1_700_000_100.0;
    let entries = fake_archive::entries(
        "chats",
        vec![
            said(
                1,
                "family/1",
                written - 50.0,
                "family 1: Ada Example lives in Town 1.",
            ),
            said(
                2,
                "family/2",
                written - 40.0,
                "family 2: Ada Example likes tea.",
            ),
            said(
                3,
                "family/3",
                written + 10.0,
                "family 3: Ada Example moved to Town 3.",
            ),
            said(
                4,
                "family/4",
                written + 20.0,
                "family 4: Ada Example bought a bike.",
            ),
        ],
    );
    let (rig, settings) = queue_rig(&entries);
    let done = done_file(&rig, "chats\tfamily\n", written);
    let (stop, totals, _) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    let prompts_now = prompts(&rig);
    assert_eq!(prompts_now.len(), 1);
    let prompt = &prompts_now[0];
    assert!(prompt.contains("Unit: family#2"), "{prompt}");
    assert!(
        prompt.contains("family 3:") && prompt.contains("family 4:"),
        "{prompt}"
    );
    assert!(
        !prompt.contains("family 1:") && !prompt.contains("family 2:"),
        "{prompt}"
    );
    assert_eq!((totals.sessions, totals.messages), (1, 2));
    let lines = std::fs::read_to_string(&done).unwrap();
    assert_eq!(lines, "chats\tfamily\t2\nchats\tfamily#2\t4\n");
    grow(
        &entries,
        "chats",
        vec![said(
            5,
            "family/5",
            written + 30.0,
            "family 5: Ada Example joined a club.",
        )],
    );
    let (stop, totals, _) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    let prompts = prompts(&rig);
    assert_eq!(
        prompts.len(),
        2,
        "stored before the file's new time, and still sent"
    );
    assert!(prompts[1].contains("family 5:"), "{}", prompts[1]);
    assert!(!prompts[1].contains("family 4:"), "{}", prompts[1]);
    assert_eq!(totals.messages, 1);
}

/// Two nights over a list write `queue-done.txt` anew without reading the source of its two-field
/// line; the line then still covers what was stored by its own time and nothing stored since.
#[test]
fn a_two_field_done_line_of_a_source_the_list_leaves_out_covers_the_same_entries_after_it() {
    let written = 1_700_000_100.0;
    let before = written - 50.0;
    let after = written + 50.0;
    let entries = fake_archive::of_sources(vec![
        ("chats", said(1, "family/1", before, "I live in Town 1.")),
        ("chats", said(2, "family/2", before, "I like tea.")),
        ("chats", said(3, "family/3", after, "I moved to Town 3.")),
        ("notes", said(4, "diary/1", before, "I bought a bike.")),
    ]);
    let (rig, whole) = queue_rig(&entries);
    done_file(&rig, "chats\tfamily\n", written);
    let listed = Settings {
        sources: vec!["notes".to_owned()],
        ..whole.clone()
    };
    let diary = ("diary".to_owned(), vec![4]);
    for _ in 0..2 {
        let (stop, _, _) = rig.run(&listed, &[Stage::History], None);
        assert_eq!(stop, Stop::Done);
        assert_eq!(sessions(&rig), std::slice::from_ref(&diary));
    }
    let family = ("family#2".to_owned(), vec![3]);
    for _ in 0..2 {
        let (stop, _, _) = rig.run(&whole, &[Stage::History], None);
        assert_eq!(stop, Stop::Done);
        assert_eq!(sessions(&rig), [diary.clone(), family.clone()]);
    }
}

/// The `seq`s of each forest record by its session, in the order of the sessions.
fn sessions(rig: &Rig) -> Vec<(String, Vec<u64>)> {
    let mut sessions: Vec<(String, Vec<u64>)> = forest_puts(&rig.archive)
        .into_iter()
        .map(|p| (p.session, p.links.iter().map(|l| l.seq).collect()))
        .collect();
    sessions.sort_unstable();
    sessions
}

#[test]
fn a_file_without_an_author_is_a_session_of_its_whole_text() {
    let long = |town: u32| {
        (1..=60).fold(String::new(), |text, n| {
            format!("{text}Line {n} of the diary of Town {town}.\n")
        })
    };
    let (first, second) = (long(1), long(2));
    let file = |seq, id, text: &str| of_kind("text/markdown", seq, id, None, 1_700_000_000.0, text);
    let entries = fake_archive::entries(
        "notes",
        vec![
            file(1, "diary/one.md", &first),
            file(2, "diary/two.md", &second),
        ],
    );
    let (rig, settings) = queue_rig(&entries);
    let (stop, totals, _) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(totals.sessions, 2);
    assert_eq!(
        sessions(&rig),
        [
            ("diary/one.md".to_owned(), vec![1]),
            ("diary/two.md".to_owned(), vec![2])
        ]
    );
    let prompts = prompts(&rig);
    assert_eq!(prompts.len(), 2);
    for (text, town) in [(&first, "Town 1."), (&second, "Town 2.")] {
        let prompt = prompts.iter().find(|p| p.contains(town)).unwrap();
        for line in text.lines() {
            assert!(prompt.contains(line), "{line} is missing: {prompt}");
        }
    }
}

#[test]
fn a_mail_thread_is_a_session_and_a_later_reply_opens_its_new_part() {
    let (bo, cy) = ("Bo Example <bo@example.invalid>", "cy@example.invalid");
    let mail = |seq, id, who, at, text| of_kind("message/rfc822", seq, id, Some(who), at, text);
    let entries = fake_archive::entries(
        "post",
        vec![
            mail(
                1,
                "18c1",
                bo,
                1_700_000_000.0,
                "The house\n\nThe keys are in Town 1.",
            ),
            mail(
                2,
                "18c2",
                bo,
                1_700_000_100.0,
                "The boat\n\nIt is moored in Town 2.",
            ),
            mail(
                3,
                "18c3",
                cy,
                1_700_000_200.0,
                "Re: The house\n\nI took the keys.",
            ),
        ],
    );
    let (rig, settings) = queue_rig(&entries);
    let (stop, totals, _) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!((totals.stock_groups, totals.sessions), (1, 2));
    let (boat, house) = ("thread:\"the boat\"", "thread:\"the house\"");
    let sent = [(boat.to_owned(), vec![2]), (house.to_owned(), vec![1, 3])];
    assert_eq!(sessions(&rig), sent);
    let thread = prompts(&rig)
        .into_iter()
        .find(|p| p.contains("The house"))
        .unwrap();
    let asked = thread.find(&format!("[1] 2023-11-14 22:13 {bo}: The house"));
    let replied = thread.find(&format!("[2] 2023-11-14 22:16 {cy}: Re: The house"));
    assert!(asked.is_some() && asked < replied, "{thread}");
    assert!(!thread.contains("The boat"), "{thread}");
    grow(
        &entries,
        "post",
        vec![mail(
            4,
            "18c4",
            bo,
            1_700_100_000.0,
            "RE: The house\n\nThank you.",
        )],
    );
    let (stop, totals, _) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!((totals.sessions, totals.messages), (1, 1));
    let [first, second] = sent;
    assert_eq!(
        sessions(&rig),
        [first, second, (format!("{house}#2"), vec![4])]
    );
}

#[test]
fn a_calendar_event_is_in_the_session_of_the_day_it_happens() {
    let event = |seq, id, who, at, text| of_kind("application/json", seq, id, who, at, text);
    let (early, on_the_24th) = (1_797_000_000.0, 1_798_074_000.0);
    let entries = fake_archive::entries(
        "plans",
        vec![
            event(
                1,
                "ev1",
                Some("bo@example.invalid"),
                early,
                "Dinner\n2026-12-24T19:00:00+01:00 to 2026-12-24T22:00:00+01:00\nTown 1.",
            ),
            event(
                2,
                "ev2",
                Some("bo@example.invalid"),
                on_the_24th,
                "Skating\n2026-12-26T10:00:00+01:00 to 2026-12-26T11:00:00+01:00\nTown 2.",
            ),
            event(3, "ev3", None, early, "Holiday\n2026-12-24 to 2026-12-25"),
        ],
    );
    let (rig, settings) = queue_rig(&entries);
    let (stop, totals, _) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!((totals.sessions, totals.messages), (2, 3));
    assert_eq!(
        sessions(&rig),
        [
            ("day:2026-12-24".to_owned(), vec![1, 3]),
            ("day:2026-12-26".to_owned(), vec![2])
        ]
    );
}

#[test]
fn a_fact_a_named_counterpart_states_of_a_person_cites_their_message() {
    let answer = json!({"summary": "Bo wrote of the move.", "candidates": [
        ada("Ada Example lives in Town 3.", Some(2))]})
    .to_string();
    let chat = vec![
        entry(1, "bo/1", "user", 1_700_000_000.0, "Any news from Ada?"),
        entry(
            2,
            "bo/2",
            "Bo Example",
            1_700_000_060.0,
            "Ada Example moved to Town 3.",
        ),
    ];
    let rig = Rig::new(vec![turn(&answer, 500, 80)], chat);
    let mut settings = rig.settings();
    settings.sources = vec!["*".to_owned()];
    let (stop, _, _) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    let prompts = prompts(&rig);
    assert_eq!(prompts.len(), 1);
    assert!(
        prompts[0].contains("Bo Example: Ada Example moved to Town 3."),
        "{}",
        prompts[0]
    );
    let state = rig.state.lock().unwrap();
    let proposed: Vec<(&str, &str)> = state
        .proposed
        .iter()
        .map(|p| (p.fact.as_str(), p.source_ref.as_str()))
        .collect();
    let evidence = format!("archive:{:064x}", 2);
    assert_eq!(
        proposed,
        [("Ada Example lives in Town 3.", evidence.as_str())]
    );
}

#[test]
fn a_list_of_sources_sends_their_files_mail_and_counterparts_and_no_other_source() {
    let at = 1_700_000_000.0;
    let bo = "Bo Example <bo@example.invalid>";
    let house = "The house\n\nThe keys are in Town 2.";
    let entries = fake_archive::of_sources(vec![
        (
            "notes",
            of_kind("text/markdown", 1, "diary/one.md", None, at, "Town 1."),
        ),
        (
            "post",
            of_kind("message/rfc822", 2, "18c1", Some(bo), at, house),
        ),
        ("chats", entry(3, "bo/1", "user", at, "Any news?")),
        (
            "chats",
            entry(4, "bo/2", "Bo Example", at, "I moved to Town 3."),
        ),
        ("other", entry(5, "cy/1", "user", at, "I live in Town 4.")),
    ]);
    let rig = Rig::with_archive(Vec::new(), archive_over(&entries, Vec::new()));
    parallel_model(&rig.gateway, 1_000, 1, town_of);
    let path = rig.dir.path("paseka.toml");
    std::fs::write(
        &path,
        format!(
            "[qb]\nsocket = \"{}\"\n[garden]\nsocket = \"{}\"\n[memory]\nsocket = \"{}\"\n\
             [night]\nstate = \"{}\"\nsources = \"post,notes,chats\"\n",
            rig.gateway.socket().display(),
            rig.garden.socket().display(),
            rig.archive.socket().display(),
            rig.dir.path("night").display(),
        ),
    )
    .unwrap();
    let config = Config::read(Some(&path), &|_| None).unwrap();
    let settings = Settings::read(&config, &|_| None).unwrap();
    let (stop, totals, path) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(
        sessions(&rig),
        [
            ("bo".to_owned(), vec![3, 4]),
            ("diary/one.md".to_owned(), vec![1]),
            ("thread:\"the house\"".to_owned(), vec![2]),
        ]
    );
    let prompts = prompts(&rig);
    assert_eq!(prompts.len(), 3);
    for (unit, text) in [
        ("Unit: diary/one.md\n", "Town 1."),
        ("Unit: thread:\"the house\"\n", "Town 2."),
        ("Unit: bo\n", "Bo Example: I moved to Town 3."),
    ] {
        assert!(
            prompts.iter().any(|p| p.contains(unit) && p.contains(text)),
            "{unit}: {prompts:?}"
        );
    }
    let mut read: Vec<String> = rig
        .archive
        .requests()
        .iter()
        .filter(|r| r.target() == "POST /v1/list")
        .map(|r| serde_json::from_slice::<c10::ListRequest>(&r.body).unwrap())
        .map(|list| list.source)
        .collect();
    read.sort_unstable();
    read.dedup();
    assert_eq!(read, ["chats", "notes", "post"]);
    let line = totals.line(&stop, 1.0);
    assert!(
        line.ends_with(" in 1 s; post taken 1; notes taken 1; chats taken 2"),
        "{line}"
    );
    let total = report(path.as_ref().unwrap()).pop().unwrap();
    let named: Vec<&Value> = total["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| &s["source"])
        .collect();
    assert_eq!(named, ["post", "notes", "chats"]);
}

/// Writes the walk's `cursor.json` into the state directory of `rig` and returns its path; each of
/// `sources` with its `after` and its `retry` windows.
fn walked(rig: &Rig, sources: &[(&str, u64, Value)]) -> PathBuf {
    let sources: serde_json::Map<String, Value> = sources
        .iter()
        .map(|(source, after, retry)| {
            let cursor = json!({"after": after, "window_end": null, "done": [], "failed": [],
                "retry": retry});
            ((*source).to_owned(), cursor)
        })
        .collect();
    let dir = rig.dir.path("night");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("cursor.json");
    let cursor = json!({"version": 1, "sources": sources});
    std::fs::write(&path, cursor.to_string()).unwrap();
    path
}

#[test]
fn what_the_walk_sent_is_not_sent_again_and_what_it_left_out_is() {
    let at = 1_700_000_000.0;
    let bo = "Bo Example <bo@example.invalid>";
    let entries = fake_archive::of_sources(vec![
        ("chats", entry(1, "ada/1", "user", at, "I live in Town 1.")),
        (
            "chats",
            entry(2, "ada/2", "assistant", at, "Noted, Town 1."),
        ),
        ("chats", entry(3, "bo/1", "user", at, "Any news?")),
        (
            "chats",
            entry(4, "bo/2", "Bo Example", at, "I moved to Town 2."),
        ),
        ("chats", entry(5, "bo/3", "user", at, "Congratulations.")),
        (
            "notes",
            of_kind(
                "text/markdown",
                6,
                "diary/one.md",
                None,
                at,
                "A day in Town 3.",
            ),
        ),
        ("old", entry(7, "m-7", "user", at, "I like Town 4.")),
        (
            "post",
            of_kind(
                "message/rfc822",
                8,
                "18c1",
                Some(bo),
                at,
                "The house\n\nThe keys are in Town 5.",
            ),
        ),
    ]);
    let (rig, settings) = queue_rig(&entries);
    let cursor = walked(
        &rig,
        &["chats", "notes", "old", "post"].map(|source| (source, 8_u64, json!([]))),
    );
    let before = std::fs::read(&cursor).unwrap();
    let (stop, _, _) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(
        sessions(&rig),
        [
            ("bo".to_owned(), vec![4, 5]),
            ("diary/one.md".to_owned(), vec![6]),
            ("old".to_owned(), vec![7]),
            ("thread:\"the house\"".to_owned(), vec![8]),
        ]
    );
    let (stop, totals, _) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!((rig.turns(), totals.sessions), (4, 0));
    assert_eq!(std::fs::read(&cursor).unwrap(), before);
}

#[test]
fn a_session_that_failed_in_a_closed_window_of_the_walk_is_sent_from_that_window() {
    for failed in ["family", "family#1"] {
        let entries = fake_archive::entries(
            "chats",
            [
                (1, "family/1"),
                (2, "family/2"),
                (3, "work/1"),
                (4, "family/3"),
                (5, "work/2"),
            ]
            .into_iter()
            .map(|(seq, id)| said(seq, id, 1_700_000_000.0, "Ada Example lives in Town 1."))
            .collect(),
        );
        let (rig, settings) = queue_rig(&entries);
        let retry = json!([{"after": 1, "end": 5, "failed": [[failed, 1]]}]);
        walked(&rig, &[("chats", 5, retry)]);
        let (stop, _, _) = rig.run(&settings, &[Stage::History], None);
        assert_eq!(stop, Stop::Done);
        assert_eq!(
            sessions(&rig),
            [("family".to_owned(), vec![2, 4])],
            "{failed}"
        );
    }
}

/// Four messages of 8,000 characters fill a part, so the session `bo` has three, and the night
/// sends the first and the last before the middle one.
#[test]
fn a_part_left_pending_is_sent_from_what_the_walk_left_whatever_parts_are_done() {
    let message = |n: u32| {
        let who = if n == 6 { "Bo Example" } else { "user" };
        let text = format!("Town {n}. {}", "x".repeat(8_000));
        let at = f64::from(1_700_000_000 + n);
        entry(u64::from(n), &format!("bo/{n}"), who, at, &text)
    };
    let entries = fake_archive::entries("chats", (1..=12).map(message).collect());
    let (rig, mut settings) = queue_rig(&entries);
    settings.message_chars = 9_000;
    let (stop, _, _) = rig.run(&settings, &[Stage::History], Some(2));
    assert_eq!(stop, Stop::SessionLimit);
    let head = ("bo".to_owned(), vec![1, 2, 3, 4]);
    let tail = ("bo#3".to_owned(), vec![9, 10, 11, 12]);
    assert_eq!(sessions(&rig), [head.clone(), tail.clone()]);
    let tokens = || {
        let units = std::fs::read_to_string(rig.dir.path("night").join("queue-units.tsv")).unwrap();
        let middle = units.lines().find(|l| l.contains("\tbo#2\t")).unwrap();
        middle.rsplit('\t').next().unwrap().parse::<u64>().unwrap()
    };
    let whole = tokens();
    walked(&rig, &[("chats", 7, json!([]))]);
    let (stop, _, _) = rig.run(&settings, &[Stage::History], Some(0));
    assert_eq!(stop, Stop::SessionLimit);
    assert_eq!(tokens() * 4, whole * 3, "one message of four is left out");
    let (stop, totals, _) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    let middle = ("bo#2".to_owned(), vec![6, 7, 8]);
    assert_eq!(sessions(&rig), [head, middle, tail]);
    let line = totals.line(&stop, 1.0);
    assert!(
        line.ends_with(" in 1 s; chats taken 3 skipped 9 (earlier 9)"),
        "{line}"
    );
    let (stop, totals, _) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!((rig.turns(), totals.sessions), (3, 0));
}

#[test]
fn a_session_the_walk_sent_whole_sends_only_the_messages_it_gains() {
    let at = 1_700_000_000.0;
    let entries = fake_archive::entries(
        "chats",
        vec![
            said(1, "family/1", at, "I live in Town 1."),
            said(2, "family/2", at, "I like tea."),
        ],
    );
    let (rig, settings) = queue_rig(&entries);
    walked(&rig, &[("chats", 2, json!([]))]);
    let night = || {
        let (stop, _, _) = rig.run(&settings, &[Stage::History], None);
        assert_eq!(stop, Stop::Done);
        sessions(&rig)
    };
    assert_eq!(night(), []);
    let gain = |seq, id, text| grow(&entries, "chats", vec![said(seq, id, at, text)]);
    gain(3, "family/3", "I moved to Town 3.");
    let gained = ("family".to_owned(), vec![3]);
    assert_eq!(night(), std::slice::from_ref(&gained));
    gain(4, "family/4", "I bought a bike.");
    assert_eq!(night(), [gained, ("family#2".to_owned(), vec![4])]);
}

#[test]
fn a_cursor_that_is_not_the_walks_fails_the_queue_with_its_name() {
    let (rig, settings) = queue_rig(&fake_archive::entries("chats", conversations(1, 1)));
    let cursor = walked(&rig, &[]);
    std::fs::write(&cursor, "{}").unwrap();
    let (stop, _, _) = rig.run(&settings, &[Stage::History], None);
    let Stop::Failed(why) = stop else {
        panic!("{stop:?}");
    };
    assert!(why.contains("cursor.json"), "{why}");
    assert_eq!(rig.turns(), 0);
}

/// A dry run of stage c: its summary line's source segments and the line it printed.
fn dry_queue(settings: &Settings, limit: Option<u64>) -> (String, Value) {
    let options = Options {
        dry_run: true,
        stages: vec![Stage::History],
        limit_sessions: limit,
    };
    let mut out = Vec::new();
    let (stop, totals, path) = night::run(settings, &options, None, &mut out);
    assert_eq!((&stop, path), (&Stop::Done, None));
    let line = totals.line(&stop, 1.0);
    let segments = line.split_once(" in 1 s").unwrap().1.to_owned();
    (segments, serde_json::from_slice(&out).unwrap())
}

#[test]
fn a_dry_run_of_the_queue_counts_what_the_run_then_sends_and_writes_nothing() {
    let entries = fake_archive::entries("chats", conversations(2, 3));
    let (rig, mut settings) = queue_rig(&entries);
    settings.pack_tokens = 8_000;
    settings.max_tokens = 3 * night::PACK_ANSWER_TOKENS;
    let counts = |line: &Value| {
        ["items", "sessions", "messages", "calls"].map(|key| line[key].as_u64().unwrap())
    };
    let (segments, whole) = dry_queue(&settings, None);
    assert_eq!(whole["stage"], "c");
    assert_eq!(counts(&whole), [6, 6, 6, 2]);
    assert!(whole["tokens_in"].as_u64().unwrap() > 0, "{whole}");
    assert!(whole["tokens_out"].as_u64().unwrap() > 0, "{whole}");
    assert!(whole["usd"].as_f64().unwrap() > 0.0, "{whole}");
    assert_eq!(segments, "; chats taken 6");
    let (segments, first) = dry_queue(&settings, Some(1));
    assert_eq!(counts(&first), [6, 3, 3, 1]);
    assert_eq!(
        segments,
        "; chats taken 3 skipped 3 (not_reached 3) stopped"
    );
    let stateless = Settings {
        state: None,
        ..settings.clone()
    };
    assert_eq!(dry_queue(&stateless, None).1, whole);
    assert!(!settings.state.as_ref().unwrap().exists());
    assert_eq!(rig.gateway.requests().len(), 0);
    assert_eq!(rig.garden.requests().len(), 0);
    assert_eq!(sent(&rig.archive, "POST /v1/sync"), 0);
    assert_eq!(sent(&rig.archive, "POST /v1/forest_put"), 0);
    let (stop, totals, _) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!((totals.sessions, totals.messages, totals.calls), (6, 6, 2));
    assert_eq!(counts(&dry_queue(&settings, None).1), [6, 0, 0, 0]);
}

#[test]
fn a_thread_of_two_mails_far_apart_is_read_without_the_pages_between_them() {
    let mail = |seq: u64, who, text| {
        let id = format!("18c{seq}");
        let at = 1_700_000_000.0;
        of_kind("message/rfc822", seq, &id, Some(who), at, text)
    };
    let mut listed = vec![mail(1, "bo@example.invalid", "The house\n\nTown 1.")];
    listed.extend((2..=602).map(|seq| mail(seq, "noreply@example.invalid", "News\n\nA sale.")));
    listed.push(mail(603, "cy@example.invalid", "Re: The house\n\nThanks."));
    let (rig, settings) = queue_rig(&fake_archive::entries("post", listed));
    let (stop, _, _) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(
        sessions(&rig),
        [("thread:\"the house\"".to_owned(), vec![1, 603])]
    );
    // Only the stock asks for the lengths of the texts.
    let pages: Vec<(Option<u64>, Option<u64>)> = rig
        .archive
        .requests()
        .iter()
        .filter(|r| r.target() == "POST /v1/list")
        .map(|r| serde_json::from_slice::<c10::ListRequest>(&r.body).unwrap())
        .filter(|list| list.lengths.is_none())
        .map(|list| (list.after, list.limit))
        .collect();
    assert_eq!(pages, [(Some(0), Some(1)), (Some(602), Some(1))]);
}

#[test]
fn a_later_night_counts_as_taken_only_what_it_sent_and_the_rest_as_earlier() {
    let at = 1_700_000_000.0;
    let entries = fake_archive::of_sources(vec![
        ("chats", said(1, "family/1", at, "I live in Town 1.")),
        ("chats", said(2, "family/2", at, "I like tea.")),
        ("chats", said(3, "work/1", at, "I work in Town 2.")),
        ("quiet", said(4, "club/1", at, "I joined a club.")),
    ]);
    let (rig, settings) = queue_rig(&entries);
    let (stop, totals, _) = rig.run(&settings, &[Stage::History], None);
    let line = totals.line(&stop, 1.0);
    assert!(
        line.ends_with(" in 1 s; chats taken 3; quiet taken 1"),
        "{line}"
    );
    grow(
        &entries,
        "chats",
        vec![said(5, "family/3", at, "I moved to Town 3.")],
    );
    let (stop, totals, path) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    let line = totals.line(&stop, 1.0);
    assert!(
        line.ends_with(
            " in 1 s; chats taken 1 skipped 3 (earlier 3); quiet taken 0 skipped 1 (earlier 1)"
        ),
        "{line}"
    );
    let total = report(path.as_ref().unwrap()).pop().unwrap();
    let counted: Vec<(&Value, &Value)> = total["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (&s["taken"], &s["reasons"]["earlier"]))
        .collect();
    assert_eq!(counted, [(&json!(1), &json!(3)), (&json!(0), &json!(1))]);
}

/// Now, in the whole seconds a run is started at.
fn now() -> u64 {
    unix_now().cast_unsigned()
}

/// Subscriptions at `at` with one login that spent `cost` USD in its weekly window, the share
/// `used` of it, and with `more` logins of the same vendor that name no weekly window.
fn subscriptions(at: u64, used: f64, cost: u32, more: &[&str]) -> Subscriptions {
    let mut logins = vec![login("login-1", "vendor-a", &[weekly(used, at + 3 * DAY)])];
    logins.extend(more.iter().map(|name| login(name, "vendor-a", &[])));
    let lines = vec![
        fake_limits::line(at - 5 * DAY, "login-1", 1),
        fake_limits::line(at - DAY, "login-1", cost),
    ];
    Subscriptions::start(&Route::Ladder(&["vendor-a"]), &logins, Some(lines))
}

/// The settings of `rig` without `max_usd`, asking `subs` for the weekly limit and sending one
/// seedbed record a call.
fn weekly_settings(rig: &Rig, subs: &Subscriptions) -> Settings {
    Settings {
        gateway: Some(subs.gateway.socket().to_owned()),
        qbd: subs.qbd.socket().to_owned(),
        qbd_bearer_file: Some(subs.bearer_file()),
        route: fake_limits::ROUTE.to_owned(),
        max_usd: None,
        prices: fake_limits::PRICES,
        seed_batch: 1,
        ..rig.settings()
    }
}

/// A rig with `records` seedbed records, each a call of 0.1 USD of input.
fn seedbed_rig(records: u64) -> Rig {
    let rig = Rig::new(Vec::new(), Vec::new());
    overflow_model(&rig.gateway, 100_000, |_| true);
    seed_n(&rig, records);
    rig
}

/// The `budget` of the report's `total` line and the summary line of a run of stage a under
/// `settings`, which must end `done` and name neither a login nor the bearer.
fn done_with_budget(rig: &Rig, settings: &Settings) -> (Value, String) {
    let (stop, totals, path) = rig.run(settings, &[Stage::Seedbed], None);
    assert_eq!(stop, Stop::Done);
    let total = report(&path.unwrap()).pop().unwrap();
    let line = totals.line(&stop, 1.0);
    for text in [total.to_string(), line.clone()] {
        assert!(!text.contains("login-"), "{text}");
        assert!(!text.contains(fake_limits::BEARER), "{text}");
    }
    (total["budget"].clone(), line)
}

#[test]
fn a_nights_budget_is_a_share_of_its_subscriptions_weekly_limit() {
    // The used share of the week and its cost, the night's share, its budget and its calls.
    let cases = [
        (0.5, 2, 0.05, 0.2, 2),
        (0.25, 2, 0.05, 0.4, 4),
        (0.25, 20, 0.05, 4.0, 6),
        (0.5, 2, 0.1, 0.4, 4),
    ];
    for (used, cost, share, budget, calls) in cases {
        let rig = seedbed_rig(6);
        let subs = subscriptions(now(), used, cost, &[]);
        let settings = Settings {
            weekly_share: share,
            ..weekly_settings(&rig, &subs)
        };
        let (stop, totals, path) = rig.run(&settings, &[Stage::Seedbed], None);
        assert_eq!(rig.turns(), calls, "{budget}");
        let ends = if calls < 6 {
            Stop::SpendLimit
        } else {
            Stop::Done
        };
        assert_eq!(stop, ends, "{budget}");
        let named = totals.budget.as_ref().unwrap();
        assert!((named.usd - budget).abs() < 1e-9, "{named}");
        let total = report(&path.unwrap()).pop().unwrap();
        assert_eq!(
            total["budget"],
            json!({"source": "estimate", "used": used, "usd": named.usd})
        );
        let line = totals.line(&stop, 1.0);
        let want = format!(
            " budget {budget:.4} (estimate, {:.0}% of the week used) in 1 s",
            used * 100.0
        );
        assert!(line.contains(&want), "{line}");
    }
}

#[test]
fn an_explicit_max_usd_wins_and_asks_for_no_limit() {
    let subs = subscriptions(now(), 0.5, 10, &[]);
    for (max_usd, calls, ends) in [(0.0, 0, Stop::SpendLimit), (5.0, 3, Stop::Done)] {
        let rig = seedbed_rig(3);
        let settings = Settings {
            max_usd: Some(max_usd),
            ..weekly_settings(&rig, &subs)
        };
        let (stop, totals, path) = rig.run(&settings, &[Stage::Seedbed], None);
        assert_eq!((stop.clone(), rig.turns()), (ends, calls));
        let total = report(&path.unwrap()).pop().unwrap();
        assert_eq!(
            total["budget"],
            json!({"source": "max_usd", "usd": max_usd})
        );
        let line = totals.line(&stop, 1.0);
        let want = format!(" budget {max_usd:.4} (max_usd) in 1 s");
        assert!(line.contains(&want), "{line}");
    }
    assert_eq!(subs.qbd.requests(), []);
    assert_eq!(subs.gateway.requests(), []);
}

#[test]
fn a_night_without_a_known_limit_runs_on_the_default_and_names_the_reason() {
    let known = subscriptions(now(), 0.5, 10, &[]);
    let unused = subscriptions(now(), 0.04, 10, &[]);
    let logins = [login(
        "login-1",
        "vendor-a",
        &[weekly(0.5, now() + 3 * DAY)],
    )];
    let no_ledger = Subscriptions::start(&Route::Ladder(&["vendor-a"]), &logins, None);
    let rig = seedbed_rig(1);
    let no_key = Settings {
        qbd_bearer_file: None,
        ..weekly_settings(&rig, &known)
    };
    let no_qbd = Settings {
        qbd: rig.dir.path("no-qbd"),
        ..weekly_settings(&rig, &known)
    };
    let cases = [
        ("api.qbd_bearer_file is not set", no_key),
        ("qbd cannot be reached", no_qbd),
        ("404", weekly_settings(&rig, &no_ledger)),
        ("is 0.04, under 0.05", weekly_settings(&rig, &unused)),
    ];
    for (want, settings) in cases {
        let (budget, line) = done_with_budget(&rig, &settings);
        assert_eq!(budget["source"], "default", "{want}");
        assert_eq!(budget["usd"], json!(1.0), "{want}");
        let reason = budget["reason"].as_str().unwrap();
        assert!(reason.contains(want), "{want}: {reason}");
        let named = format!(" budget 1.0000 (default: {reason}) in 1 s");
        assert!(line.contains(&named), "{line}");
    }
    assert_eq!(known.qbd.requests(), [], "no bearer, no question");
}

#[test]
fn a_stored_estimate_stands_in_for_fourteen_days() {
    let rig = seedbed_rig(1);
    let subs = subscriptions(now(), 0.04, 10, &[]);
    let settings = Settings {
        weekly_share: 0.1,
        ..weekly_settings(&rig, &subs)
    };
    let made = now() - 2 * DAY;
    let state = settings.state.as_ref().unwrap();
    store_estimate(state, made, "login-1", "vendor-a");
    let (budget, line) = done_with_budget(&rig, &settings);
    let day = paseka_engine::zone::rfc3339(made.cast_signed())[..10].to_owned();
    assert_eq!(
        budget,
        json!({"source": "last estimate", "date": day, "usd": 2.0})
    );
    let want = format!(" budget 2.0000 (last estimate of {day}) in 1 s");
    assert!(line.contains(&want), "{line}");

    store_estimate(state, now() - 15 * DAY, "login-1", "vendor-a");
    let (budget, _) = done_with_budget(&rig, &settings);
    assert_eq!(budget["source"], "default");
    let reason = budget["reason"].as_str().unwrap();
    assert!(reason.contains("over 14 days old"), "{reason}");
}

#[test]
fn a_budget_from_an_estimate_names_how_many_logins_it_leaves_out() {
    let rig = seedbed_rig(1);
    let without = ["login-2", "login-3"];
    let current = subscriptions(now(), 0.5, 10, &without);
    let (budget, line) = done_with_budget(&rig, &weekly_settings(&rig, &current));
    assert_eq!(
        (&budget["source"], &budget["left_out"]),
        (&json!("estimate"), &json!(2))
    );
    assert!(line.contains(", logins left out: 2) in 1 s"), "{line}");

    let stored = subscriptions(now(), 0.04, 10, &without[..1]);
    let (budget, line) = done_with_budget(&rig, &weekly_settings(&rig, &stored));
    assert_eq!(
        (&budget["source"], &budget["left_out"]),
        (&json!("last estimate"), &json!(1))
    );
    assert!(line.contains(", logins left out: 1) in 1 s"), "{line}");
}

/// The reserve of the accepted facts leaves an estimated budget as it leaves `max_usd`: the
/// extraction stops sooner and the judge works without a budget of its own.
#[test]
fn the_judges_reserve_comes_out_of_an_estimated_budget() {
    let subs = subscriptions(now(), 0.5, 1, &[]);
    let run_with = |judge_reserve_tokens: u64| {
        let rig = Rig::new(Vec::new(), conversations(6, 1));
        rig.state.lock().unwrap().hinting = Hinting::Entity;
        parallel_model(&rig.gateway, 1_000, 1, town_of);
        let settings = Settings {
            sources: vec!["*".to_owned()],
            weekly_share: 0.006,
            judge_max_usd: 0.0,
            judge_reserve_tokens,
            ..weekly_settings(&rig, &subs)
        };
        rig.run(&settings, &[Stage::History, Stage::Judge], None).1
    };
    let unreserved = run_with(0);
    assert_eq!((unreserved.sessions, unreserved.judged), (6, 0));
    let reserved = run_with(2_000);
    assert!((1..6).contains(&reserved.sessions), "{}", reserved.sessions);
    assert!(reserved.judge_reserved > 0.0);
    assert!(reserved.judged >= 1);
    assert!(reserved.usd <= 0.012 + 1e-9, "{}", reserved.usd);
    let budget = reserved.budget.unwrap();
    assert!((budget.usd - 0.012).abs() < 1e-9, "{budget}");
    assert!(matches!(budget.source, Source::Estimate { .. }), "{budget}");
}

#[test]
fn a_dry_run_and_a_run_without_extraction_ask_for_no_limit() {
    let subs = subscriptions(now(), 0.5, 10, &[]);
    let rig = seedbed_rig(1);
    let settings = weekly_settings(&rig, &subs);
    let options = Options {
        dry_run: true,
        stages: vec![Stage::Seedbed, Stage::History],
        limit_sessions: None,
    };
    let (stop, totals, path) = night::run(&settings, &options, None, &mut Vec::new());
    assert_eq!((stop, path), (Stop::Done, None));
    assert_eq!(totals.budget, None);
    let state = settings.state.as_ref().unwrap();
    assert!(!state.exists());

    let (stop, _, path) = rig.run(&settings, &[Stage::Forget, Stage::Judge], None);
    assert_eq!(stop, Stop::Done);
    let total = report(&path.unwrap()).pop().unwrap();
    assert_eq!(total["budget"], Value::Null);
    assert!(!state.join(WEEKLY_LIMITS).exists());
    assert_eq!(subs.qbd.requests(), []);
    assert_eq!(subs.gateway.requests(), []);
}

/// The settings of a `paseka.toml` with `night` as its `[night]` section, under the variable
/// `env`.
fn read_night(night: &str, env: Option<(&str, &str)>) -> Result<Settings, String> {
    let dir = Scratch::new();
    let path = dir.path("paseka.toml");
    std::fs::write(&path, format!("[night]\n{night}\n")).unwrap();
    let env = |name: &str| {
        env.filter(|(key, _)| *key == name)
            .map(|(_, value)| OsString::from(value))
    };
    let config = Config::read(Some(&path), &env).map_err(|e| e.to_string())?;
    Settings::read(&config, &env).map_err(|e| e.to_string())
}

#[test]
fn the_budget_keys_are_read_and_a_share_outside_its_range_is_refused() {
    let keys = |night: &str, env| {
        let settings = read_night(night, env).unwrap();
        (settings.max_usd, settings.weekly_share)
    };
    assert_eq!(keys("", None), (None, 0.05));
    assert_eq!(
        keys("max_usd = \"0\"\nweekly_share = \"0.2\"", None),
        (Some(0.0), 0.2)
    );
    assert_eq!(keys("weekly_share = 1", None), (None, 1.0));
    assert_eq!(
        keys("max_usd = \"2.5\"", Some(("PASEKA_NIGHT_MAX_USD", "0"))),
        (Some(0.0), 0.05)
    );
    assert_eq!(
        keys(
            "weekly_share = \"0.2\"",
            Some(("PASEKA_NIGHT_WEEKLY_SHARE", "0.1"))
        ),
        (None, 0.1)
    );
    for share in ["0", "-0.1", "1.01", "half"] {
        let why = read_night(&format!("weekly_share = \"{share}\""), None).unwrap_err();
        assert!(why.contains("night.weekly_share"), "{share}: {why}");
    }
}

/// Makes the people `names` due a summary in the fake garden, each with one fact.
fn due(state: &Arc<Mutex<GardenState>>, names: &[&str]) {
    let people = names.iter().map(|name| {
        let fact = garden_fact(&format!("f-{name}"), &format!("{name} keeps bees."));
        c7::SummaryPerson {
            entity: format!("id-{name}"),
            name: (*name).to_owned(),
            aliases: Vec::new(),
            aliases_cut: false,
            owner: false,
            facts: vec![fact],
            facts_cut: false,
            basis: format!("basis-{name}"),
        }
    });
    state.lock().unwrap().due.extend(people);
}

/// The people of a stage g prompt: the id the call gives each, the name and the first fact's id.
fn people_of(prompt: &str) -> Vec<(String, String, String)> {
    let lines: Vec<Value> = prompt
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let field = |value: &Value| value.as_str().unwrap().to_owned();
    lines
        .windows(2)
        .filter(|pair| pair[0]["person"].is_object())
        .map(|pair| {
            let (person, fact) = (&pair[0]["person"], &pair[1]["fact"]);
            (
                field(&person["id"]),
                field(&person["name"]),
                field(&fact["id"]),
            )
        })
        .collect()
}

/// A stage g answer with one statement a person of `prompt`, resting on their first fact.
fn summaries_of(prompt: &str) -> String {
    let people: Vec<Value> = people_of(prompt)
        .into_iter()
        .map(|(id, name, fact)| {
            json!({"person": id, "statements": [
                {"text": format!("About {name}."), "facts": [fact]}]})
        })
        .collect();
    json!({ "people": people }).to_string()
}

/// A model answering every call of stage g by [`summaries_of`], but a call that names `bad` with
/// text that is no JSON; each turn reports 1,000 input tokens.
fn summary_model(gateway: &FakeGateway, bad: &'static str) {
    gateway.respond(
        "POST /v1/model/turn",
        Box::new(move |request| {
            let (system, prompt) = turn_texts(request);
            assert_eq!(system, night::person_summary::SUMMARY_SYSTEM);
            let malformed = people_of(&prompt).iter().any(|(_, name, _)| name == bad);
            if malformed {
                return streamed("I cannot tell.", 1_000);
            }
            streamed(&summaries_of(&prompt), 1_000)
        }),
    );
}

/// The names of the people of each call of stage g, in order.
fn asked(rig: &Rig) -> Vec<Vec<String>> {
    asked_after(rig, 0)
}

/// [`asked`] after the first `skip` calls, which another stage made.
fn asked_after(rig: &Rig, skip: usize) -> Vec<Vec<String>> {
    prompts(rig)[skip..]
        .iter()
        .map(|prompt| people_of(prompt).into_iter().map(|p| p.1).collect())
        .collect()
}

/// [`asked`] of a run whose other stages called the model too.
fn asked_of_stage_g(rig: &Rig) -> Vec<Vec<String>> {
    let calls = rig.gateway.requests();
    calls
        .iter()
        .map(turn_texts)
        .filter(|(system, _)| system == night::person_summary::SUMMARY_SYSTEM)
        .map(|(_, prompt)| people_of(&prompt).into_iter().map(|p| p.1).collect())
        .collect()
}

/// The people of the fake garden still due a summary.
fn still_due(rig: &Rig) -> Vec<String> {
    let state = rig.state.lock().unwrap();
    state.due.iter().map(|p| p.name.clone()).collect()
}

#[test]
fn stage_g_hands_the_summaries_of_every_take_to_summary_done() {
    let rig = Rig::new(Vec::new(), Vec::new());
    due(&rig.state, &["Ada", "Bruno", "Celia", "Dmitri"]);
    summary_model(&rig.gateway, "");
    let settings = Settings {
        summary_min_facts: 7,
        ..rig.settings()
    };
    let (stop, totals, path) = rig.run(&settings, &[Stage::PersonSummaries], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(
        asked(&rig),
        [vec!["Ada", "Bruno"], vec!["Celia"], vec!["Dmitri"]]
    );
    assert_eq!(still_due(&rig).len(), 0);

    let state = rig.state.lock().unwrap();
    let mut stored = Vec::new();
    for done in &state.summaries {
        assert_eq!(
            (done.model.as_str(), done.prompt_version.as_str()),
            ("model-a", night::person_summary::SUMMARY_PROMPT_VERSION)
        );
        for item in &done.items {
            let statement = &item.statements[0];
            stored.push([
                item.entity.as_str(),
                item.basis.as_str(),
                statement.text.as_str(),
                statement.facts[0].as_str(),
            ]);
        }
    }
    assert_eq!(
        stored,
        [
            ["id-Ada", "basis-Ada", "About Ada.", "f-Ada"],
            ["id-Bruno", "basis-Bruno", "About Bruno.", "f-Bruno"],
            ["id-Celia", "basis-Celia", "About Celia.", "f-Celia"],
            ["id-Dmitri", "basis-Dmitri", "About Dmitri.", "f-Dmitri"],
        ]
    );
    let mut takes = Vec::new();
    for request in rig.garden.requests() {
        if request.target() == "POST /v1/summary_take" {
            let take: c7::SummaryTakeRequest = serde_json::from_slice(&request.body).unwrap();
            takes.push(take.min_facts);
        } else {
            assert_eq!(
                request.target(),
                "POST /v1/summary_done",
                "the stage writes nothing else"
            );
        }
    }
    assert_eq!(takes, [7, 7]);

    let counts = totals.summaries.as_ref().unwrap();
    assert_eq!((counts.written, counts.refused, counts.left), (4, 0, 0));
    assert_eq!((counts.calls, totals.calls), (3, 3));
    assert!(counts.usd > 0.0 && (counts.usd - totals.usd).abs() < 1e-12);
    let line = totals.line(&stop, 1.0);
    let segment = format!(
        "; summaries written 4 refused 0 left 0 calls 3 usd {:.4}",
        counts.usd
    );
    assert!(line.contains(&segment), "{line}");
    let lines = report(path.as_ref().unwrap());
    assert_eq!(lines.last().unwrap()["summaries"]["written"], 4);
    assert!(
        !lines.iter().any(|l| l.to_string().contains("Ada")),
        "the report holds counts, no names or ids"
    );
}

/// A malformed answer costs the people of its call and a refusal the one refused; the run goes
/// on, asks nobody twice, and the next run asks exactly those left again.
#[test]
fn a_bad_answer_or_a_refusal_leaves_only_its_people_until_the_next_run() {
    let rig = Rig::new(Vec::new(), Vec::new());
    due(&rig.state, &["Ada", "Bruno", "Celia", "Dmitri"]);
    rig.state.lock().unwrap().refuses = vec!["id-Celia"];
    summary_model(&rig.gateway, "Bruno");
    let (stop, totals, path) = rig.run(&rig.settings(), &[Stage::PersonSummaries], None);
    assert_eq!(stop, Stop::Done);
    let first = [vec!["Ada", "Bruno"], vec!["Celia"], vec!["Dmitri"]];
    assert_eq!(asked(&rig), first, "each person once");
    let counts = totals.summaries.as_ref().unwrap();
    assert_eq!((counts.written, counts.refused, counts.left), (1, 1, 2));
    assert_eq!(counts.calls, 3);
    assert_eq!(still_due(&rig), ["Ada", "Bruno", "Celia"]);
    let lines = report(path.as_ref().unwrap());
    let outcomes: Vec<(&Value, &Value)> = lines
        .iter()
        .filter(|l| l["type"] == "summary")
        .map(|l| (&l["outcome"], &l["reasons"]))
        .collect();
    assert_eq!(
        outcomes,
        [
            (&json!("left"), &Value::Null),
            (&json!("done"), &json!(["unknown_fact"])),
            (&json!("done"), &json!([])),
        ]
    );

    let (_, totals, _) = rig.run(&rig.settings(), &[Stage::PersonSummaries], None);
    assert_eq!(asked(&rig)[3..], first[..2]);
    let counts = totals.summaries.as_ref().unwrap();
    assert_eq!((counts.written, counts.refused, counts.left), (0, 1, 2));
}

/// A stage g answer for the one person under `id`.
fn one_summary(id: &str, input: u64) -> Answer {
    let answer = json!({"people": [{"person": id, "statements": [
        {"text": "Keeps bees.", "facts": ["f"]}]}]});
    turn(&answer.to_string(), input, 200)
}

#[test]
fn stage_g_runs_on_its_share_after_a_spent_extraction_and_ends_with_it() {
    // Stage c has 0.315 of the 0.35 USD and spends 0.31505 in one call. Each call of stage g costs
    // 0.011: after two the rest covers no third.
    let rig = Rig::new(
        vec![
            turn(&history_answer(1), 315_000, 10),
            one_summary("p0", 10_000),
            one_summary("p1", 10_000),
        ],
        history(),
    );
    due(&rig.state, &["Ada", "Bruno", "Celia"]);
    let settings = Settings {
        max_usd: Some(0.35),
        ..rig.settings()
    };
    let stages = [Stage::History, Stage::PersonSummaries];
    let (stop, totals, _) = rig.run(&settings, &stages, None);
    assert_eq!(stop, Stop::SpendLimit);
    assert_eq!(totals.sessions, 1);
    assert_eq!(asked_after(&rig, 1), [["Ada"], ["Bruno"]]);
    assert_eq!(totals.summaries.as_ref().unwrap().written, 2);
    assert_eq!(still_due(&rig), ["Celia"]);
    assert!(totals.usd <= 0.35, "{}", totals.usd);
}

/// A night over a history it cannot finish on 1 USD, at the default concurrency and pack size,
/// where every unit's answer takes 2,500 output tokens. The owner has more facts than one prompt
/// holds, and two people are due behind them.
fn exhausted_night(settings: impl FnOnce(&mut Settings), stages: &[Stage]) -> (Rig, night::Totals) {
    let rig = Rig::new(Vec::new(), conversations(8, 12));
    due(&rig.state, &["Olga", "Ada", "Bruno"]);
    {
        let mut state = rig.state.lock().unwrap();
        state.hinting = Hinting::Entity;
        let owner = &mut state.due[0];
        owner.owner = true;
        owner.facts = (0..600)
            .map(|n| garden_fact(&format!("f-{n}"), &format!("Olga keeps bees in hive {n}.")))
            .collect();
    }
    let flight = Arc::new((Mutex::new(InFlight::default()), std::sync::Condvar::new()));
    let seen = Arc::clone(&flight);
    rig.gateway.respond(
        "POST /v1/model/turn",
        Box::new(move |request| {
            let (system, prompt) = turn_texts(request);
            let input = estimate_tokens(&system) + estimate_tokens(&prompt);
            if system.starts_with("You check new facts") {
                return streamed(&duplicates(&prompt), input);
            }
            if system == night::person_summary::SUMMARY_SYSTEM {
                return streamed_of(&summaries_of(&prompt), input, 500);
            }
            meet(&seen, 4);
            let units = prompt.lines().filter(|l| l.starts_with("Unit: ")).count() as u64;
            streamed_of(&one_fact(&town_of(&prompt)), input, 2_500 * units)
        }),
    );
    let mut wanted = Settings {
        sources: vec!["*".to_owned()],
        concurrency: night::DEFAULT_CONCURRENCY,
        pack_tokens: night::DEFAULT_PACK_TOKENS,
        max_usd: Some(1.0),
        ..rig.settings()
    };
    settings(&mut wanted);
    let (stop, totals, _) = rig.run(&wanted, stages, None);
    assert_eq!(stop, Stop::SpendLimit);
    assert!(totals.sessions < 96, "{}", totals.sessions);
    assert_eq!(flight.0.lock().unwrap().most, 4, "four calls at once");
    (rig, totals)
}

/// The answers of the calls in flight when the history meets its limit are covered by its own
/// part, so the owner and the people behind them get their summaries within the run's budget.
#[test]
fn an_exhausted_history_leaves_stage_g_the_owner_and_the_people_behind_them() {
    let (rig, totals) = exhausted_night(|_| {}, &[Stage::History, Stage::PersonSummaries]);
    assert_eq!(asked_of_stage_g(&rig), [vec!["Olga"], vec!["Ada", "Bruno"]]);
    let summaries = totals.summaries.unwrap();
    assert_eq!((summaries.written, summaries.left), (3, 0));
    assert!(totals.usd - summaries.usd > 0.7, "{}", totals.usd);
    assert!(totals.usd <= 1.0, "{}", totals.usd);
}

/// The reserve of the accepted facts goes to the judge without the money of the calls in flight.
#[test]
fn the_judges_reserve_leaves_stage_g_its_share() {
    let reserve = |settings: &mut Settings| {
        settings.judge_max_usd = 0.0;
        settings.judge_reserve_tokens = 20_000;
    };
    let stages = [Stage::History, Stage::Judge, Stage::PersonSummaries];
    let (_, totals) = exhausted_night(reserve, &stages);
    assert!(totals.judge_reserved > 0.0 && totals.judged > 0);
    assert_eq!(totals.summaries.unwrap().written, 3);
    assert!(totals.usd <= 1.0, "{}", totals.usd);
}

#[test]
fn what_the_extraction_spent_over_its_part_comes_out_of_the_share() {
    // Stage c has 0.315 of the 0.35 USD and spends 0.345: the 0.005 left cover no call.
    let rig = Rig::new(vec![turn(&history_answer(1), 340_000, 1_000)], history());
    due(&rig.state, &["Ada"]);
    let settings = Settings {
        max_usd: Some(0.35),
        ..rig.settings()
    };
    let stages = [Stage::History, Stage::PersonSummaries];
    let (stop, totals, _) = rig.run(&settings, &stages, None);
    assert_eq!((stop, rig.turns()), (Stop::SpendLimit, 1));
    assert!(totals.usd <= 0.35, "{}", totals.usd);
}

#[test]
fn stage_g_alone_has_the_whole_budget_and_beside_the_extraction_its_share() {
    let rig = Rig::new(Vec::new(), Vec::new());
    due(&rig.state, &["Ada", "Bruno"]);
    summary_model(&rig.gateway, "");
    let settings = Settings {
        max_usd: Some(0.05),
        ..rig.settings()
    };
    let stages = [Stage::Seedbed, Stage::PersonSummaries];
    let (stop, totals, _) = rig.run(&settings, &stages, None);
    assert_eq!((stop, rig.turns()), (Stop::SpendLimit, 0));
    assert_eq!(totals.budget.unwrap().source, Source::MaxUsd);
    let (stop, totals, _) = rig.run(&settings, &[Stage::PersonSummaries], None);
    assert_eq!(stop, Stop::Done);
    assert_eq!(asked(&rig), [["Ada", "Bruno"]]);
    assert!((totals.budget.unwrap().usd - 0.05).abs() < 1e-12);
}

#[test]
fn a_failed_extraction_still_runs_stage_g_and_reports_the_failure() {
    let quota = fake_gateway::error_event(fake_gateway::gateway_error(
        paseka_engine::wire::c4g::ErrorClass::QuotaExhausted,
    ));
    let rig = Rig::new(
        vec![
            Answer::Events(vec![route(), quota]),
            one_summary("p0", 1_000),
        ],
        history(),
    );
    due(&rig.state, &["Ada"]);
    let stages = [Stage::History, Stage::PersonSummaries];
    let (stop, totals, _) = rig.run(&rig.settings(), &stages, None);
    assert!(matches!(stop, Stop::Failed(_)), "{stop:?}");
    assert_eq!(totals.summaries.unwrap().written, 1);
}

#[test]
fn nobody_due_makes_no_model_call_and_reaches_no_limit() {
    let rig = Rig::new(Vec::new(), Vec::new());
    let settings = Settings {
        max_usd: Some(0.0),
        ..rig.settings()
    };
    let (stop, totals, _) = rig.run(&settings, &[Stage::PersonSummaries], None);
    assert_eq!((stop, rig.turns()), (Stop::Done, 0));
    assert_eq!(totals.summaries, Some(night::stages::Summaries::default()));
    assert_eq!(sent(&rig.garden, "POST /v1/summary_done"), 0);
}

#[test]
fn a_dry_run_of_stage_g_estimates_everyone_due_and_sends_nothing() {
    let rig = Rig::new(Vec::new(), Vec::new());
    due(&rig.state, &["Ada", "Bruno", "Celia", "Dmitri"]);
    let options = Options {
        dry_run: true,
        stages: vec![Stage::PersonSummaries],
        limit_sessions: None,
    };
    let mut out = Vec::new();
    let (stop, totals, path) = night::run(&rig.settings(), &options, None, &mut out);
    assert_eq!((stop, path), (Stop::Done, None));
    assert_eq!(totals.summaries, None);
    let line: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(
        (&line["stage"], &line["items"], &line["calls"]),
        (&json!("g"), &json!(4), &json!(3))
    );
    assert!(line["usd"].as_f64().unwrap() > 0.0);
    assert_eq!(rig.turns(), 0);
    let targets: Vec<String> = rig.garden.requests().iter().map(Request::target).collect();
    assert_eq!(targets, ["POST /v1/summary_take"; 2]);
}

/// The daemon of this build stores what stage g wrote for the facts it offered, so the person is
/// not due again.
#[test]
fn the_real_garden_stores_a_summary_and_the_next_run_asks_for_none() {
    let text = "I was born on 2 June.";
    let entries = fake_archive::entries(
        "old-runtime",
        vec![entry(1, "s-1/m-1", "user", f64::from(ago(30)), text)],
    );
    let script = vec![owner_said(&[(
        "birthday",
        "The owner's birthday is 2 June.",
    )])];
    let (rig, settings, _daemon) = real_garden_rig(script, &entries);
    let (stop, _, _) = rig.run(&settings, &[Stage::History], None);
    assert_eq!(stop, Stop::Done);
    summary_model(&rig.gateway, "");
    for written in [1, 0] {
        let (stop, totals, _) = rig.run(&settings, &[Stage::PersonSummaries], None);
        assert_eq!(stop, Stop::Done);
        let counts = totals.summaries.unwrap();
        assert_eq!((counts.written, counts.refused), (written, 0));
        assert_eq!(counts.calls, written);
    }
}

#[test]
fn the_least_facts_of_a_summary_are_read_within_their_bounds() {
    let facts = |night: &str, env| read_night(night, env).map(|s| s.summary_min_facts);
    let variable = Some(("PASEKA_NIGHT_SUMMARY_MIN_FACTS", "8"));
    assert_eq!(facts("", None), Ok(5));
    assert_eq!(facts("summary_min_facts = 100", None), Ok(100));
    assert_eq!(facts("summary_min_facts = 12", variable), Ok(8));
    for bad in ["0", "101"] {
        let why = facts(&format!("summary_min_facts = {bad}"), None).unwrap_err();
        assert!(why.contains("night.summary_min_facts"), "{bad}: {why}");
    }
}
