//! Helpers the garden's integration tests share: a clock the test sets, a scratch directory, a
//! lexical garden, the daemon's settings, one C7 request and answer over a socket, the synthetic garden of the
//! visibility rule with its space, source, viewer and membership builders, the garden of the
//! read leak test over it and the garden of the merge rule with its judge's queue, the entity,
//! fact and candidate builders and the seedbed record
//! writer, the night's merge of two entities, the synthetic garden of the decision journal with
//! its decisions, the garden that keeps an owner with its bulk import through the night's path, the scripted judge and the
//! one without verdicts that lets every waiting fact in, what C7 `search` and `pointers` answer
//! the owner or a person, the pages of C7 `people`, `person` and `person_facts`, the summaries
//! of people due, handed over and shown, the owner's forget and its clearing, every row of a store
//! as text, and the gardens fed the same records that a rebuild from the archive compares,
//! with the old one's decisions and their apply.
//! A test file adds its own methods to [`Scratch`] in an `impl Scratch` block of its own.

// Each test crate compiles this module and uses only a subset of it.
#![allow(dead_code)]

use std::cell::Cell;
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

use paseka_garden::api::{ApiConfig, Garden, Hybrid, MAX_SEEDBED_BATCH};
use paseka_garden::dated::parse_day;
use paseka_garden::edge::{Edge, EdgeConfig, Hinted};
use paseka_garden::embed::HashEmbedder;
use paseka_garden::judge;
use paseka_garden::miss::ProducerKey;
use paseka_garden::model::{
    Attrs, Entity, EntityId, EntityKind, Fact, FactId, GrantTarget, Hardness, Polarity, Posted,
    PreferenceAttrs, Provenance, Sensitivity, Source, SourceKind, Space, TtlKind, TtlTable, Viewer,
    VisitAttrs,
};
use paseka_garden::people::MAX_PAGE_BYTES;
use paseka_garden::places::{Bed, Observation, PlaceRef, PlaceWrite, Status, VerdictWrite};
use paseka_garden::rerank::{self, NoReranker};
use paseka_garden::search::{PointerGate, index_missing};
use paseka_garden::second::Provider;
use paseka_garden::serve::{Server, Settings};
use paseka_garden::store::{
    ForgetRef, Link, LinkReason, MergeOrigin, Merged, Store, starting_domains,
};
use paseka_garden::wire::c7;
use paseka_garden::worker::{Clock, Schedule};

/// A clock the test sets, shared by every clone (the request path and the worker).
#[derive(Clone, Default)]
pub(crate) struct Fake(pub(crate) Rc<Cell<i64>>);

impl Fake {
    pub(crate) fn at(t: i64) -> Self {
        Self(Rc::new(Cell::new(t)))
    }
}

impl Clock for Fake {
    fn now(&self) -> i64 {
        self.0.get()
    }
}

/// A fresh 0700 directory short enough for a socket path, removed on drop.
pub(crate) struct Scratch(pub(crate) PathBuf);

impl Scratch {
    pub(crate) fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let temp = std::env::temp_dir();
        let base = if temp.as_os_str().len() <= 48 {
            temp
        } else {
            PathBuf::from("/tmp")
        };
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = base.join(format!("paseka-garden-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        Self(dir)
    }

    pub(crate) fn store(&self) -> PathBuf {
        self.0.join("garden.sqlite3")
    }

    /// A synthetic producer key, 32 bytes `0x5a`, written owner-only on first use.
    pub(crate) fn producer_key(&self) -> ProducerKey {
        let path = self.0.join("producer.key");
        if !path.exists() {
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
                .unwrap()
                .write_all(&[0x5a; 32])
                .unwrap();
        }
        ProducerKey::read(&path, rustix::process::geteuid().as_raw()).unwrap()
    }

    /// The daemon's settings of this directory's store, its sockets `garden.sock` and
    /// `inbox.sock` beside it, with [`Scratch::producer_key`].
    pub(crate) fn settings(&self) -> Settings {
        settings(
            self.store(),
            self.0.join("garden.sock"),
            self.producer_key(),
            self.0.join("inbox.sock"),
        )
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The daemon's settings with every optional key of `paseka.toml` unset.
pub(crate) fn settings(
    store: PathBuf,
    socket: PathBuf,
    producer_key: ProducerKey,
    inbox_socket: PathBuf,
) -> Settings {
    Settings {
        store,
        socket,
        producer_key,
        inbox_socket,
        domains: starting_domains().unwrap(),
        ttl: TtlTable::default(),
        api: ApiConfig::default(),
        schedule: Schedule::default(),
        second_level: Provider::None,
        reranker: rerank::Choice::None,
        embedder: None,
        core: None,
        owner: None,
    }
}

/// The C7 garden of the people `(id, name)` and `facts`, without an embedder or reranker, so
/// retrieval and hints are lexical.
pub(crate) fn lexical_garden(people: &[(&str, &str)], facts: &[Fact]) -> Garden {
    let mut store = people_store(people);
    store.insert_facts(facts).unwrap();
    lexical(store)
}

/// [`lexical_garden`] with each person written under its own id, even when another bears its
/// name.
pub(crate) fn unresolved_garden(people: &[(&str, &str)], facts: &[Fact]) -> Garden {
    let mut store = Store::open_in_memory().unwrap();
    for (id, name) in people {
        store
            .upsert_entity_unresolved(&entity(id, EntityKind::Person, name, &[]))
            .unwrap();
    }
    store.insert_facts(facts).unwrap();
    lexical(store)
}

/// The C7 garden over `store`, without an embedder or reranker.
pub(crate) fn lexical(store: Store) -> Garden {
    lexical_with(store, ApiConfig::default())
}

/// Settings under which every lexical candidate becomes a pointer: in a store of a few facts bm25
/// stays near zero, far below the default gate, which is set on a larger corpus.
pub(crate) fn open_gate() -> ApiConfig {
    ApiConfig {
        pointers: PointerGate {
            min_cosine: 0.0,
            min_lexical: 0.0,
            ..PointerGate::default()
        },
        ..ApiConfig::default()
    }
}

/// [`lexical`] under the settings `config`.
pub(crate) fn lexical_with(store: Store, config: ApiConfig) -> Garden {
    Garden::new(
        store,
        Hybrid::new(None, Box::new(NoReranker)),
        config,
        ProducerKey::from_bytes(&[0x5a; 32]).unwrap(),
    )
}

/// Reads to the end of the connection; a reset after the answer also ends it. The error names
/// the read that failed, a timeout as no answer within the stream's timeout.
pub(crate) fn read_all(stream: &mut UnixStream) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => return Ok(out),
            Ok(n) => out.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == ErrorKind::ConnectionReset && !out.is_empty() => return Ok(out),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                return Err(format!("read: no answer within the stream's timeout: {e}"));
            }
            Err(e) => return Err(format!("read: {e}")),
        }
    }
}

/// The status and body of one answer; the error quotes an answer that is not one.
pub(crate) fn parse(raw: &[u8]) -> Result<(u16, Vec<u8>), String> {
    let unparsed = || format!("parse: {:?}", String::from_utf8_lossy(raw));
    let end = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(unparsed)?;
    let head = std::str::from_utf8(&raw[..end]).map_err(|_| unparsed())?;
    if !head.contains("\r\nConnection: close") {
        return Err(unparsed());
    }
    let status = head
        .get("HTTP/1.1 ".len().."HTTP/1.1 ".len() + 3)
        .and_then(|code| code.parse().ok())
        .ok_or_else(unparsed)?;
    Ok((status, raw[end + 4..].to_vec()))
}

/// The bytes of a C7 request `POST <target>` with the JSON `body`.
pub(crate) fn request(target: &str, body: &[u8]) -> Vec<u8> {
    let mut out = format!(
        "POST {target} HTTP/1.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    out.extend_from_slice(body);
    out
}

/// What `server` answers on a socketpair whose client sent `sent`.
pub(crate) fn served<C: Clock>(server: &mut Server<C>, sent: &[u8]) -> (u16, Vec<u8>) {
    let (mut client, stream) = UnixStream::pair().unwrap();
    client.write_all(sent).unwrap();
    client.shutdown(Shutdown::Write).unwrap();
    server.serve(stream);
    read_all(&mut client)
        .and_then(|raw| parse(&raw))
        .unwrap_or_else(|e| panic!("{e}"))
}

/// The `200` body of the answer of `server` to `method` with `body` on a socketpair.
pub(crate) fn call<C: Clock>(
    server: &mut Server<C>,
    method: &str,
    body: &serde_json::Value,
) -> Vec<u8> {
    let body = body.to_string();
    let (mut client, end) = UnixStream::pair().unwrap();
    write!(
        client,
        "POST /v1/{method} HTTP/1.1\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    client.shutdown(Shutdown::Write).unwrap();
    server.serve(end);
    let mut raw = Vec::new();
    client.read_to_end(&mut raw).unwrap();
    let start = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
    assert!(raw.starts_with(b"HTTP/1.1 200 "));
    raw.split_off(start)
}

/// The owner's name in [`owner_garden`].
pub(crate) const OWNER_NAME: &str = "Ada Example";

/// The owner's aliases in [`owner_garden`].
pub(crate) const OWNER_ALIASES: [&str; 2] = ["Ada", "A. Example"];

/// An empty lexical garden whose store keeps the owner [`OWNER_NAME`] with [`OWNER_ALIASES`].
pub(crate) fn owner_garden() -> Garden {
    let mut store = Store::open_in_memory().unwrap();
    store
        .keep_owner(OWNER_NAME, &OWNER_ALIASES.map(String::from))
        .unwrap();
    lexical(store)
}

/// An owner's candidate from `msg:<n>` about `entity` of `kind`.
pub(crate) fn cand_of(
    entity: &str,
    kind: c7::EntityKind,
    fact: &str,
    n: usize,
) -> c7::ProposeRequest {
    c7::ProposeRequest {
        kind: Some(kind),
        source_ref: format!("msg:{n}"),
        ..cand(entity, fact)
    }
}

/// Writes `records` through C7 `propose` at `now`, then processes them through `seedbed_done`
/// at `now + 1`, the night's import path; the outcome of each record, in order.
pub(crate) fn bulk_import(
    g: &mut Garden,
    records: &[c7::ProposeRequest],
    now: i64,
) -> Vec<c7::ProposeResponse> {
    let refs: Vec<String> = records
        .iter()
        .map(|c| g.garden_propose(c, now).unwrap().proposal_id)
        .collect();
    let mut outcomes = Vec::with_capacity(records.len());
    for chunk in refs.chunks(MAX_SEEDBED_BATCH) {
        let done = c7::SeedbedDoneRequest {
            items: chunk
                .iter()
                .map(|r| c7::SeedbedDoneItem {
                    r#ref: r.clone(),
                    candidates: None,
                })
                .collect(),
        };
        let answer = g.garden_seedbed_done(&done, now + 1).unwrap();
        assert!(answer.failed.is_none(), "{:?}", answer.failed);
        outcomes.extend(answer.items.into_iter().flat_map(|item| item.outcomes));
    }
    outcomes
}

/// Writes `req` through the seedbed and the edge at `now`; the fact's id.
pub(crate) fn accept(g: &mut Garden, req: &c7::ProposeRequest, now: i64) -> String {
    let seeded = g.garden_propose(req, now).unwrap();
    let done = c7::SeedbedDoneRequest {
        items: vec![c7::SeedbedDoneItem {
            r#ref: seeded.proposal_id,
            candidates: None,
        }],
    };
    let items = g.garden_seedbed_done(&done, now).unwrap().items;
    let outcome = &items[0].outcomes[0];
    assert_eq!(outcome.status, c7::ProposalStatus::Accepted, "{}", req.fact);
    outcome.fact_id.clone().unwrap()
}

/// The judge of [`done`].
pub(crate) const JUDGE: &str = "scripted judge-v1";

/// The judge's `relation` of a fact to its hint `hint`, for the reason `note`.
pub(crate) fn verdict(
    hint: &str,
    relation: c7::ReconcileRelation,
    note: &str,
) -> c7::ReconcileVerdict {
    c7::ReconcileVerdict {
        hint: hint.into(),
        relation,
        note: Some(note.into()),
    }
}

/// Judges each fact of `items` with its verdicts through C7 `reconcile_done` at `now`; what was
/// applied to each, in order.
pub(crate) fn done(
    g: &mut Garden,
    items: Vec<(String, Vec<c7::ReconcileVerdict>)>,
    now: i64,
) -> Vec<c7::ReconcileDoneItem> {
    let req = c7::ReconcileDoneRequest {
        judge: JUDGE.into(),
        items: items
            .into_iter()
            .map(|(fact_id, verdicts)| c7::ReconcileJudged { fact_id, verdicts })
            .collect(),
        stats: None,
    };
    let answer = g.garden_reconcile_done(&req, now).unwrap();
    assert!(answer.failed.is_none(), "{:?}", answer.failed);
    answer.items
}

/// What C7 `reconcile_take` lists at `now` after the queue place `after`.
pub(crate) fn taken(g: &mut Garden, after: Option<u64>, now: i64) -> Vec<c7::ReconcileItem> {
    let take = c7::ReconcileTakeRequest {
        limit: None,
        after,
        hint: None,
    };
    g.garden_reconcile_take(&take, now).unwrap().items
}

/// The C7 view of the person `p`, the owner's without one.
fn view(p: Option<&str>) -> Option<c7::View> {
    p.map(|p| c7::View { person: p.into() })
}

/// The facts C7 `search` answers `p` (the owner without one) for `q` at `now`, at most `k`, with
/// no miss recorded.
#[allow(clippy::cast_precision_loss)]
pub(crate) fn searched(
    g: &mut Garden,
    p: Option<&str>,
    q: &str,
    as_of: Option<i64>,
    private: Option<bool>,
    k: Option<u64>,
    now: i64,
) -> Vec<c7::Fact> {
    let req = c7::SearchRequest {
        q: q.into(),
        k,
        as_of: as_of.map(|t| t as f64),
        private,
        no_miss: Some(true),
        view: view(p),
    };
    g.garden_search(&req, now).unwrap().response.facts
}

/// The card of `id` at `now`, within its bound of bytes.
pub(crate) fn card(g: &Garden, id: &str, now: i64) -> c7::PersonResponse {
    let req = c7::PersonRequest { entity: id.into() };
    let answer = g.garden_person(&req, now).unwrap();
    assert!(serde_json::to_vec(&answer).unwrap().len() <= MAX_PAGE_BYTES);
    answer
}

/// At most `limit` facts of `id` in `part` after `offset` others at `now`, within the bound of
/// bytes.
pub(crate) fn facts_page(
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

/// The page of at most `limit` people matching `q` after `offset` others at `now`, within its
/// bound of bytes.
pub(crate) fn people_page(
    g: &Garden,
    q: Option<&str>,
    limit: u64,
    offset: u64,
    now: i64,
) -> c7::PeopleResponse {
    let req = c7::PeopleRequest {
        q: q.map(Into::into),
        limit: Some(limit),
        offset: Some(offset),
    };
    let answer = g.garden_people(&req, now).unwrap();
    assert!(serde_json::to_vec(&answer).unwrap().len() <= MAX_PAGE_BYTES);
    answer
}

/// The people due a summary at `now` but those of `skip`, at most `limit` of them, with the facts
/// it may rest on, `min_facts` or more for one neither the owner nor important; within the bound
/// of bytes.
pub(crate) fn due_page(
    g: &Garden,
    min_facts: u64,
    limit: Option<u64>,
    skip: &[String],
    now: i64,
) -> c7::SummaryTakeResponse {
    let req = c7::SummaryTakeRequest {
        min_facts,
        limit,
        skip: (!skip.is_empty()).then(|| skip.to_vec()),
    };
    let answer = g.garden_summary_take(&req, now).unwrap();
    assert!(serde_json::to_vec(&answer).unwrap().len() <= MAX_PAGE_BYTES);
    answer
}

/// The entry of `id` among the people due a summary at `now`, if they are.
pub(crate) fn due(g: &Garden, id: &str, now: i64) -> Option<c7::SummaryPerson> {
    let page = due_page(g, 1, Some(100), &[], now);
    assert!(!page.more);
    page.people.into_iter().find(|p| p.entity == id)
}

/// A statement `text` resting on `facts`.
pub(crate) fn statement(text: &str, facts: &[&str]) -> c7::SummaryStatement {
    c7::SummaryStatement {
        text: text.into(),
        facts: facts.iter().map(|f| (*f).to_owned()).collect(),
    }
}

/// Hands the summaries `items` to C7 `summary_done` at `now`; the outcomes.
pub(crate) fn hand(
    g: &mut Garden,
    items: Vec<c7::SummaryWritten>,
    now: i64,
) -> Vec<c7::SummaryDoneItem> {
    let req = c7::SummaryDoneRequest {
        model: "sample-model".into(),
        prompt_version: "summary-v1".into(),
        items,
    };
    g.garden_summary_done(&req, now).unwrap().items
}

/// Stores a summary of `id`, due one at `now`, of one statement resting on `facts`.
pub(crate) fn summarise(g: &mut Garden, id: &str, facts: &[&str], now: i64) {
    let item = c7::SummaryWritten {
        entity: id.into(),
        basis: due(g, id, now).unwrap().basis,
        statements: vec![statement(&format!("In short, {id}."), facts)],
    };
    let stored = c7::SummaryDoneItem {
        entity: id.into(),
        outcome: c7::SummaryOutcome::Stored,
        reason: None,
    };
    assert_eq!(hand(g, vec![item], now), [stored]);
}

/// The summary of the live person `id` at `now`, the same on their card and in the list of people.
pub(crate) fn summary_of(g: &Garden, id: &str, now: i64) -> Option<c7::PersonSummary> {
    let shown = card(g, id, now).summary;
    let people = people_page(g, None, 200, 0, now).people;
    let listed = people.into_iter().find(|p| p.entity == id).unwrap();
    assert_eq!(listed.summary, shown, "{id}");
    shown
}

/// The owner's forget of `source` at `now`, or its undo.
pub(crate) fn ask_forget(g: &mut Garden, source: &str, undo: bool, now: i64) {
    let asked = c7::ForgetRequest {
        refs: vec![source.into()],
        reason: Some("Not true.".into()),
        provenance: "s1-t1".into(),
        undo: undo.then_some(true),
    };
    g.garden_forget(&asked, now).unwrap();
}

/// Clears the one waiting row of the forget queue at `now` as the night does.
pub(crate) fn clear_forgotten(g: &mut Garden, now: i64) {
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

/// The entity, its kind and the text of each fact C7 `search` finds for `q` at `now`.
pub(crate) fn hits(
    g: &mut Garden,
    q: &str,
    now: i64,
) -> Vec<(String, Option<c7::EntityKind>, String)> {
    searched(g, None, q, None, None, None, now)
        .into_iter()
        .map(|f| (f.entity, f.kind, f.fact))
        .collect()
}

/// Proposes `c` at `now`, which repeats a current fact.
pub(crate) fn repeat(g: &mut Garden, c: &c7::ProposeRequest, now: i64) {
    let outcome = &bulk_import(g, std::slice::from_ref(c), now)[0];
    assert_eq!(outcome.status, c7::ProposalStatus::Duplicate, "{outcome:?}");
}

/// The ids of the facts and records `facts`, in order.
pub(crate) fn fact_ids(facts: Vec<c7::Fact>) -> Vec<String> {
    facts.into_iter().map(|f| f.fact_id.unwrap()).collect()
}

/// The ids C7 `pointers` points `p` (the owner without one) to for `q` at `now`.
#[allow(clippy::cast_precision_loss)]
pub(crate) fn pointed(
    g: &Garden,
    p: Option<&str>,
    q: &str,
    as_of: Option<i64>,
    private: Option<bool>,
    now: i64,
) -> Vec<String> {
    let req = c7::PointersRequest {
        q: q.into(),
        k: None,
        as_of: as_of.map(|t| t as f64),
        private,
        view: view(p),
    };
    let pointers = g.garden_pointers(&req, now).unwrap().pointers;
    pointers
        .into_iter()
        .map(|pointer| pointer.fact_id)
        .collect()
}

/// Lets every fact waiting for the night's judge into the garden of `store` at `now`: hints it
/// lexically and judges it with no verdict.
pub(crate) fn settle(store: &mut Store, now: i64) {
    let config = EdgeConfig::default();
    judge::hint_again(store, config, None, now).unwrap();
    judge::hint_lexically(store, config, true, None, now).unwrap();
    loop {
        let hinted = judge::waiting(store, 0, 100).unwrap();
        if hinted.is_empty() {
            break;
        }
        for w in hinted {
            let compatible = c7::ReconcileJudged {
                fact_id: w.fact.id.0,
                verdicts: Vec::new(),
            };
            judge::apply(store, config, &compatible, "scripted", now).unwrap();
        }
    }
    let left = judge::stats(store).unwrap();
    assert_eq!((left.waiting, left.hinted), (0, 0), "facts still wait");
}

/// [`settle`] over C7, where `ask` answers a method's body from a daemon without an embedder.
pub(crate) fn settle_over(mut ask: impl FnMut(&str, &serde_json::Value) -> Vec<u8>) {
    loop {
        let taken = ask("reconcile_take", &serde_json::json!({}));
        let taken: c7::ReconcileTakeResponse = serde_json::from_slice(&taken).unwrap();
        if taken.items.is_empty() {
            break;
        }
        let compatible: Vec<_> = taken
            .items
            .iter()
            .map(|i| serde_json::json!({"fact_id": i.fact.fact_id, "verdicts": []}))
            .collect();
        let request = serde_json::json!({"judge": "scripted", "items": compatible});
        ask("reconcile_done", &request);
    }
    let health: c7::Health =
        serde_json::from_slice(&ask("health", &serde_json::json!({}))).unwrap();
    let left = health.reconcile.unwrap();
    assert_eq!((left.waiting, left.hinted), (0, 0), "facts still wait");
}

/// 00:00 UTC of the day `YYYY-MM-DD`.
pub(crate) fn midnight(day: &str) -> i64 {
    parse_day(day).unwrap() * 86_400
}

/// An in-memory store holding the people `(id, name)`.
pub(crate) fn people_store(people: &[(&str, &str)]) -> Store {
    let mut store = Store::open_in_memory().unwrap();
    for (id, name) in people {
        store
            .upsert_entity(&entity(id, EntityKind::Person, name, &[]))
            .unwrap();
    }
    store
}

/// The space `chat` of the channel `telegram`.
pub(crate) fn space(chat: &str) -> Space {
    Space {
        channel: "telegram".into(),
        chat: chat.into(),
    }
}

/// The source `source_ref`, observed and posted in `space` at `at`.
pub(crate) fn posted(source_ref: &str, space: &Space, at: i64) -> Source {
    Source {
        source_ref: source_ref.into(),
        observed_at: at,
        posted: Some(Posted {
            space: space.clone(),
            at,
        }),
    }
}

/// The person `id` as a viewer.
pub(crate) fn person(id: &str) -> Viewer {
    Viewer::Person(entity_id(id))
}

/// Opens the interval of `person` in `space` at `joined` and closes it at `left`, if any.
pub(crate) fn member(
    store: &mut Store,
    person: &str,
    space: &Space,
    joined: i64,
    left: Option<i64>,
) {
    store.join_space(&entity_id(person), space, joined).unwrap();
    if let Some(left) = left {
        store.leave_space(&entity_id(person), space, left).unwrap();
    }
}

/// When [`visibility_garden`] starts.
pub(crate) const T0: i64 = 1_800_000_000;

/// When Bob joins `group` of [`visibility_garden`].
pub(crate) const BOB_JOINS: i64 = T0 + 10 * 3_600;
/// When Bob leaves `group` of [`visibility_garden`].
pub(crate) const BOB_LEAVES: i64 = T0 + 20 * 3_600;
/// When Bob joins `group` of [`visibility_garden`] again.
pub(crate) const BOB_REJOINS: i64 = T0 + 30 * 3_600;

/// A group fact `id` posted in `group` at `at`, of sensitivity `sensitivity`.
fn group_fact(store: &mut Store, id: &str, at: i64, sensitivity: Sensitivity) {
    let f = Fact {
        sensitivity,
        ..fact(id, "p-alice", "Alice plans a trip to Lisbon", at, T0)
    };
    let source = posted(&format!("msg:{id}"), &space("group"), at);
    store.insert_sourced_fact(&f, &[source]).unwrap();
}

/// The synthetic garden of the visibility rule: Alice (`p-alice`), Bob (`p-bob`) and Carol
/// (`p-carol`); the spaces `group` and `alice`, Alice's private chat with the bot. Alice is in
/// both from [`T0`] on; Bob is in `group` over [`BOB_JOINS`] to [`BOB_LEAVES`] and again from
/// [`BOB_REJOINS`]; Carol is in neither. Its facts, all about Alice but `cake`:
/// - `before`, `while-in`, `gap` and `back`: public, posted in `group` an hour before Bob joins,
///   an hour after he joins, an hour after he leaves, and an hour after he rejoins;
/// - `both`: public, one source in `alice` and one in `group`, both while Bob was in `group`;
/// - `private` and `secret`: posted in `group` an hour after Bob rejoins;
/// - `owner-said` and `cake` (about the item `i-cake`): written by `Store::insert_fact`, with
///   no space.
pub(crate) fn visibility_garden() -> Store {
    let mut store = people_store(&[("p-alice", "Alice"), ("p-bob", "Bob"), ("p-carol", "Carol")]);
    store
        .upsert_entity(&entity("i-cake", EntityKind::Item, "Lemon cake", &[]))
        .unwrap();
    let (group, alice) = (space("group"), space("alice"));
    member(&mut store, "p-alice", &group, T0, None);
    member(&mut store, "p-alice", &alice, T0, None);
    member(&mut store, "p-bob", &group, BOB_JOINS, Some(BOB_LEAVES));
    member(&mut store, "p-bob", &group, BOB_REJOINS, None);
    let hour = 3_600;
    for (id, at) in [
        ("before", BOB_JOINS - hour),
        ("while-in", BOB_JOINS + hour),
        ("gap", BOB_LEAVES + hour),
        ("back", BOB_REJOINS + hour),
    ] {
        group_fact(&mut store, id, at, Sensitivity::Public);
    }
    group_fact(
        &mut store,
        "private",
        BOB_REJOINS + hour,
        Sensitivity::Private,
    );
    let vault_ref = "vault:alice-passport".to_owned();
    group_fact(
        &mut store,
        "secret",
        BOB_REJOINS + hour,
        Sensitivity::Secret { vault_ref },
    );
    let at = BOB_JOINS + hour;
    store
        .insert_sourced_fact(
            &fact("both", "p-alice", "Alice moves to Porto", at, T0),
            &[
                posted("msg:both", &alice, at),
                posted("msg:both-group", &group, at),
            ],
        )
        .unwrap();
    store
        .insert_fact(&fact("owner-said", "p-alice", "Alice likes jazz", T0, T0))
        .unwrap();
    store
        .insert_fact(&fact(
            "cake",
            "i-cake",
            "The lemon cake needs two lemons",
            T0,
            T0,
        ))
        .unwrap();
    store
}

/// When the garden of [`leak_garden`] is read: after every write of it.
pub(crate) const LEAK_NOW: i64 = T0 + 40 * 3_600;

/// The fake embedder of [`leak_garden`].
pub(crate) fn leak_embedder() -> HashEmbedder {
    HashEmbedder::new(256)
}

/// The curated document of the passage of [`leak_garden`].
pub(crate) const LEAK_DOC: &str = "notes/servers.md#Admin";

/// The C7 garden of the read leak test: [`visibility_garden`] with the fake embedder
/// [`leak_embedder`] and every fact embedded, and besides:
/// - `bob`, Bob's private chat with the bot, Bob in it from [`T0`], and `bob-said` about Bob,
///   posted there an hour later;
/// - Carol in `group` from [`T0`] + 8 h to [`T0`] + 15 h and again from [`T0`] + 25 h;
/// - the owner's grants of `owner-said` to Carol and of the item `i-cake` to Bob;
/// - `seed:1`, the section [`ADMIN_SECTION`] of [`LEAK_DOC`] processed into [`ADMIN_FACT`], a
///   passage, and `seed:2`, the owner's unprocessed record that Bob sings in a choir.
pub(crate) fn leak_garden() -> Garden {
    let hour = 3_600;
    let mut store = visibility_garden();
    let (group, bob) = (space("group"), space("bob"));
    member(&mut store, "p-bob", &bob, T0, None);
    member(
        &mut store,
        "p-carol",
        &group,
        T0 + 8 * hour,
        Some(T0 + 15 * hour),
    );
    member(&mut store, "p-carol", &group, T0 + 25 * hour, None);
    let said = fact("bob-said", "p-bob", "Bob adopts a beagle", T0 + hour, T0);
    store
        .insert_sourced_fact(&said, &[posted("msg:bob-said", &bob, T0 + hour)])
        .unwrap();
    let owner_said = GrantTarget::Fact(FactId("owner-said".into()));
    store.grant(&owner_said, &entity_id("p-carol"), T0).unwrap();
    let cake = GrantTarget::Entity(entity_id("i-cake"));
    store.grant(&cake, &entity_id("p-bob"), T0).unwrap();
    let mut g = Garden::new(
        store,
        Hybrid::new(Some(Box::new(leak_embedder())), Box::new(NoReranker)),
        ApiConfig::default(),
        ProducerKey::from_bytes(&[0x5a; 32]).unwrap(),
    );
    let section = admin_section(LEAK_DOC);
    let r = g
        .garden_propose(&section, T0 + 35 * hour)
        .unwrap()
        .proposal_id;
    lift_admin_fact(&mut g, &r, &section, T0 + 36 * hour);
    let choir = c7::ProposeRequest {
        source_ref: "msg:choir".into(),
        ..cand("Bob", "Bob sings in a choir")
    };
    let seeded = g.garden_propose(&choir, T0 + 37 * hour).unwrap();
    assert_eq!(seeded.status, c7::ProposalStatus::Seeded);
    index_missing(&mut g.store_mut(), &leak_embedder(), 64).unwrap();
    g
}

/// When the facts of [`links_garden`] are first posted.
pub(crate) const POSTED: i64 = T0 + 3_600;

/// When the judge, the edge and the merge act on [`links_garden`]: after its writes, before
/// [`LEAK_NOW`].
pub(crate) const LINKED_AT: i64 = T0 + 20 * 3_600;

/// The synthetic lexical C7 garden of the merge rule (ADR-0181 section 6): Alice (`p-alice`)
/// and Bob (`p-bob`) in `group`, and Carol (`p-carol`) in `carol`, her private chat with the
/// bot, all from [`T0`]; the items Sailboat (`i-boat`), Bicycle (`i-bike`), Tent (`i-tent`) and
/// Kite (`i-kite`) and the people Dana (`p-dana`) and Dee (`p-dee`), members of no space. Its
/// facts, each `<id>` from `msg:<id>`, valid from when they are said:
/// - posted in `group` at [`POSTED`]: `boat-group`, `bike-group`, `tent-group`, `kite-group`
///   and `dana-city`, Dana's `city`; `tent-again`, restating `tent-group`, an hour later;
/// - posted in `carol` at [`POSTED`]: `dana-chess` and `dee-sings`;
/// - owner-only, by `Store::insert_fact`: `boat-owner`, restating `boat-group`, and `dee-city`,
///   Dee's `city`, at [`POSTED`]; `dee-reads`; `bike-owner`, a later colour of the bicycle, an
///   hour later.
pub(crate) fn links_garden() -> Garden {
    let mut store = people_store(&[
        ("p-alice", "Alice"),
        ("p-bob", "Bob"),
        ("p-carol", "Carol"),
        ("p-dana", "Dana"),
        ("p-dee", "Dee"),
    ]);
    for (id, name) in [
        ("i-boat", "Sailboat"),
        ("i-bike", "Bicycle"),
        ("i-tent", "Tent"),
        ("i-kite", "Kite"),
    ] {
        store
            .upsert_entity(&entity(id, EntityKind::Item, name, &[]))
            .unwrap();
    }
    let (group, carol) = (space("group"), space("carol"));
    member(&mut store, "p-alice", &group, T0, None);
    member(&mut store, "p-bob", &group, T0, None);
    member(&mut store, "p-carol", &carol, T0, None);
    let later = POSTED + 3_600;
    let said = |id: &str, e: &str, text: &str, at: i64| fact(id, e, text, at, at);
    for (id, e, text, space, at) in [
        (
            "boat-group",
            "i-boat",
            "The sailboat is moored in Porto",
            &group,
            POSTED,
        ),
        (
            "bike-group",
            "i-bike",
            "The bicycle is blue",
            &group,
            POSTED,
        ),
        (
            "tent-group",
            "i-tent",
            "The tent sleeps four",
            &group,
            POSTED,
        ),
        (
            "tent-again",
            "i-tent",
            "The tent sleeps four people",
            &group,
            later,
        ),
        ("kite-group", "i-kite", "The kite is yellow", &group, POSTED),
        ("dana-chess", "p-dana", "Dana plays chess", &carol, POSTED),
        ("dee-sings", "p-dee", "Dee sings in a choir", &carol, POSTED),
    ] {
        let source = posted(&format!("msg:{id}"), space, at);
        store
            .insert_sourced_fact(&said(id, e, text, at), &[source])
            .unwrap();
    }
    let city = attributed(
        "city",
        said("dana-city", "p-dana", "Dana lives in Porto", POSTED),
    );
    store
        .insert_sourced_fact(&city, &[posted("msg:dana-city", &group, POSTED)])
        .unwrap();
    store
        .insert_facts(&[
            said(
                "boat-owner",
                "i-boat",
                "The sailboat is moored at Porto",
                POSTED,
            ),
            attributed(
                "city",
                said("dee-city", "p-dee", "Dee lives in Lisbon", POSTED),
            ),
            said("dee-reads", "p-dee", "Dee reads poetry", POSTED),
            said("bike-owner", "i-bike", "The bicycle is red", later),
        ])
        .unwrap();
    lexical(store)
}

/// Queues the fact `id` of `g` for the night's judge and gives it its lexical hints at `now`;
/// them.
pub(crate) fn judge_hints(g: &mut Garden, id: &str, now: i64) -> Vec<String> {
    g.store_mut()
        .conn()
        .execute(
            "INSERT INTO reconcile_queue (fact, candidate) VALUES (?1, '{}')",
            [id],
        )
        .unwrap();
    hint(g, id, now)
}

/// Gives the waiting fact `id` its (lexical) hints at `now`; them.
pub(crate) fn hint(g: &mut Garden, id: &str, now: i64) -> Vec<String> {
    match Edge::new(&mut g.store_mut(), EdgeConfig::default())
        .hint(&FactId(id.into()), None, now)
        .unwrap()
    {
        Hinted::Hints(hints, _) => hints.into_iter().map(|h| h.0).collect(),
        other => panic!("{other:?}"),
    }
}

/// Every row of every table outside the lexical index, as text, sorted.
pub(crate) fn all_rows(store: &Store) -> Vec<String> {
    let conn = store.conn();
    let tables: Vec<String> = conn
        .prepare(
            "SELECT name FROM sqlite_master
             WHERE type = 'table' AND name NOT LIKE 'fact_fts%'",
        )
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let mut rows = Vec::new();
    for table in tables {
        let mut select = conn.prepare(&format!("SELECT * FROM {table}")).unwrap();
        let columns = select.column_count();
        let mut found = select.query([]).unwrap();
        while let Some(row) = found.next().unwrap() {
            let cells: Vec<String> = (0..columns)
                .map(|col| format!("{:?}", row.get_ref(col).unwrap()))
                .collect();
            rows.push(format!("{table}: {}", cells.join(" | ")));
        }
    }
    rows.sort();
    rows
}

/// Whether the fact version `id` is current.
pub(crate) fn current(store: &Store, id: &str) -> bool {
    let f = store.fact(&FactId(id.into())).unwrap().unwrap();
    f.superseded_at.is_none()
}

/// A link to `other` of `reason` written at `at`.
pub(crate) fn link(other: &str, reason: LinkReason, at: i64) -> Link {
    Link {
        other: FactId(other.into()),
        reason,
        at,
    }
}

/// A public entity without a domain or attributes.
pub(crate) fn entity(id: &str, kind: EntityKind, name: &str, aliases: &[&str]) -> Entity {
    Entity {
        id: EntityId(id.into()),
        kind,
        name: name.into(),
        aliases: aliases.iter().map(|a| (*a).to_owned()).collect(),
        domain: None,
        attrs: Attrs::None,
    }
}

/// A current, open-ended, public personal fact about `e` the owner said at `recorded_at`.
pub(crate) fn fact(id: &str, e: &str, text: &str, valid_from: i64, recorded_at: i64) -> Fact {
    Fact {
        id: FactId(id.into()),
        entity: EntityId(e.into()),
        text: text.into(),
        domain: None,
        attribute: None,
        ttl: TtlKind::Personal,
        valid_from,
        valid_to: None,
        recorded_at,
        superseded_at: None,
        superseded_by: None,
        provenance: Provenance {
            kind: SourceKind::Owner,
            source_ref: format!("msg:{id}"),
            observed_at: recorded_at,
            quote: None,
            proof_count: 1,
        },
        expires_at: None,
        sensitivity: Sensitivity::Public,
        confidence: 1.0,
    }
}

/// `fact` setting the single-valued `attribute`.
pub(crate) fn attributed(attribute: &str, fact: Fact) -> Fact {
    Fact {
        attribute: Some(attribute.into()),
        ..fact
    }
}

/// The visit `v-1` of `place` at `1_800_000_000` with `with`, rated 4.
pub(crate) fn visit_with(place: &str, with: &[&str]) -> Entity {
    Entity {
        attrs: Attrs::Visit(VisitAttrs {
            place: EntityId(place.into()),
            at: 1_800_000_000,
            rating: Some(4),
            with: with.iter().map(|w| EntityId((*w).into())).collect(),
        }),
        ..entity("v-1", EntityKind::Visit, "Lunch at Lumen", &[])
    }
}

/// The preference `pr-1` of `holder` for `object` with `weight`.
pub(crate) fn preference(holder: &str, object: &str, weight: f32) -> Entity {
    Entity {
        attrs: Attrs::Preference(PreferenceAttrs {
            holder: EntityId(holder.into()),
            object: EntityId(object.into()),
            polarity: Polarity::Like,
            weight,
            hardness: Hardness::Soft,
        }),
        ..entity("pr-1", EntityKind::Preference, "Mira likes Cafe Lumen", &[])
    }
}

/// A candidate about the entity named `Mira` from `msg:7`, as `source` said it.
pub(crate) fn candidate(text: &str, source: c7::SourceKind) -> c7::ProposeRequest {
    c7::ProposeRequest {
        fact: text.into(),
        entity: Some("Mira".into()),
        source_ref: "msg:7".into(),
        valid_from: None,
        kind: None,
        domain: None,
        attribute: None,
        valid_to: None,
        source_kind: Some(source),
        observed_at: None,
        confidence: None,
        ttl_kind: None,
        secret_ref: None,
        private: None,
        pin: None,
    }
}

/// An owner's candidate about the person `entity` from `msg:1`.
pub(crate) fn cand(entity: &str, fact: &str) -> c7::ProposeRequest {
    c7::ProposeRequest {
        fact: fact.into(),
        entity: Some(entity.into()),
        source_ref: "msg:1".into(),
        valid_from: None,
        kind: Some(c7::EntityKind::Person),
        domain: None,
        attribute: None,
        valid_to: None,
        source_kind: Some(c7::SourceKind::Owner),
        observed_at: None,
        confidence: None,
        ttl_kind: None,
        secret_ref: None,
        private: None,
        pin: None,
    }
}

/// [`cand`] setting the address of Ada Example from `from`, as `source` said it.
pub(crate) fn address(fact: &str, source: c7::SourceKind, from: f64) -> c7::ProposeRequest {
    c7::ProposeRequest {
        attribute: Some("address".into()),
        source_kind: Some(source),
        valid_from: Some(from),
        ..cand("Ada Example", fact)
    }
}

/// `c` without a `valid_from` of its own, observed at `at`.
#[allow(clippy::cast_precision_loss)]
pub(crate) fn observed(c: c7::ProposeRequest, at: i64) -> c7::ProposeRequest {
    c7::ProposeRequest {
        valid_from: None,
        observed_at: Some(at as f64),
        ..c
    }
}

/// The `seq` of the seedbed record of `c` that `store` writes at `written_at`.
pub(crate) fn seed_record(store: &mut Store, c: &c7::ProposeRequest, written_at: i64) -> i64 {
    store.write_seed(c, None, None, written_at).unwrap()
}

/// The text of [`admin_section`]: a URL, a path and a phone.
pub(crate) const ADMIN_SECTION: &str = "The admin panel is https://admin.example.org/panel, its \
    data lives in /srv/example/data and the on-call phone is +1 555 0100.";

/// The fact the night lifts from [`admin_section`], with none of its identifiers.
pub(crate) const ADMIN_FACT: &str = "Ada runs the admin panel.";

/// Raw material about Ada from `source_ref` whose text is [`ADMIN_SECTION`].
pub(crate) fn admin_section(source_ref: &str) -> c7::ProposeRequest {
    c7::ProposeRequest {
        source_ref: source_ref.into(),
        source_kind: Some(c7::SourceKind::Raw),
        ..cand("Ada", ADMIN_SECTION)
    }
}

/// Processes the record `r` of `c` through `seedbed_done` at `now` into the one fact
/// [`ADMIN_FACT`] from the `source_ref` of `c`, and lets it in ([`settle`]).
pub(crate) fn lift_admin_fact(g: &mut Garden, r: &str, c: &c7::ProposeRequest, now: i64) {
    let done = c7::SeedbedDoneRequest {
        items: vec![c7::SeedbedDoneItem {
            r#ref: r.into(),
            candidates: Some(vec![c7::ProposeRequest {
                source_ref: c.source_ref.clone(),
                ..cand("Ada", ADMIN_FACT)
            }]),
        }],
    };
    let items = g.garden_seedbed_done(&done, now).unwrap().items;
    assert_eq!(items[0].outcomes[0].status, c7::ProposalStatus::Accepted);
    settle(&mut g.store_mut(), now);
}

/// One entity of a merge as `merge_review` and `merge_undo` name it.
pub(crate) fn merge_party(entity: &str, name: &str) -> c7::MergeParty {
    c7::MergeParty {
        entity: entity.into(),
        name: name.into(),
    }
}

/// The entity id `id`.
pub(crate) fn entity_id(id: &str) -> EntityId {
    EntityId(id.into())
}

/// Merges `from` into `into` at `at` for the night; the merge's id.
pub(crate) fn merge(g: &mut Garden, from: &str, into: &str, at: i64) -> i64 {
    let night = MergeOrigin::new("night");
    g.store_mut()
        .merge_entities(&entity_id(from), &entity_id(into), &night, at)
        .unwrap()
        .id
}

/// When the decisions of [`decide`] start; they are a second apart.
pub(crate) const DECIDED: i64 = 1_900_000_000;

/// The active place `name` of the bed, written by name at `at` from `import:places.md`.
pub(crate) fn place(store: &mut Store, name: &str, at: i64) -> EntityId {
    Bed::new(store)
        .place(
            &PlaceWrite {
                place: PlaceRef::Name(name),
                status: Status::Active,
                source: "import:places.md",
                osm_id: None,
                location: None,
            },
            at,
        )
        .unwrap()
        .id()
        .clone()
}

/// The synthetic garden of the decision journal in `store`: the people Ada Example (`p-ada`,
/// alias `Ada  E.`), Ada (`p-ada-2`), Bob (`p-bob`) and Bobby (`p-bobby`); the fact of Ada
/// Example from `archive:7`; the places Sample Cafe, with `osm_id` `node/9000001`, and Sample
/// Bakery; and the seedbed record `seed:1` of the owner saying Ada Example moved to Porto.
pub(crate) fn journal_garden(store: &mut Store) {
    for e in [
        entity("p-ada", EntityKind::Person, "Ada Example", &["Ada  E."]),
        entity("p-ada-2", EntityKind::Person, "Ada", &[]),
        entity("p-bob", EntityKind::Person, "Bob", &[]),
        entity("p-bobby", EntityKind::Person, "Bobby", &[]),
    ] {
        store.upsert_entity(&e).unwrap();
    }
    let mut archived = fact(
        "f-archive",
        "p-ada",
        "Ada Example lives in Porto",
        DECIDED - 100,
        DECIDED - 100,
    );
    archived.provenance.source_ref = "archive:7".into();
    store.insert_fact(&archived).unwrap();
    sample_places(store, DECIDED - 10);
    seed_record(
        store,
        &cand("Ada Example", "Ada Example moved to Porto"),
        DECIDED - 10,
    );
}

/// The places Sample Cafe, with `osm_id` `node/9000001`, and Sample Bakery, written at `at`.
fn sample_places(store: &mut Store, at: i64) {
    let cafe = place(store, "Sample Cafe", at);
    let osm = Observation {
        key: "osm_id",
        value: "node/9000001",
        checked_at: Some(at),
        source: "fixture-osm",
        confidence: 1.0,
    };
    Bed::new(store).observe(&cafe, &osm, at).unwrap();
    place(store, "Sample Bakery", at);
}

/// The last entity by id, not merged away, whose name or an alias is `name`.
pub(crate) fn entity_named(store: &Store, name: &str) -> EntityId {
    store.find_entities(name).unwrap().pop().unwrap().id
}

/// The decisions on [`journal_garden`], a second apart from [`DECIDED`]: the night judge merges
/// Bobby into Bob; the owner merges Ada into Ada Example, gives Sample Cafe the verdict `+1`
/// over Sample Bakery from `chat:msg-1`, then forgets `archive:7` by the command `s1-t2` and
/// `seed:1` by `s1-t3`. Returns the owner's merge.
pub(crate) fn decide(store: &mut Store) -> Merged {
    let night = MergeOrigin {
        by: "night".into(),
        judge: Some("judge-model merge-v1".into()),
        reason: Some("one man under two names".into()),
    };
    store
        .merge_entities(&entity_id("p-bobby"), &entity_id("p-bob"), &night, DECIDED)
        .unwrap();
    let merged = store
        .merge_entities(
            &entity_id("p-ada-2"),
            &entity_id("p-ada"),
            &MergeOrigin::new("owner"),
            DECIDED + 1,
        )
        .unwrap();
    let (cafe, bakery) = (
        entity_named(store, "Sample Cafe"),
        entity_named(store, "Sample Bakery"),
    );
    let verdict = VerdictWrite {
        verdict: 1,
        note: Some(" good soup "),
        said_at: DECIDED - 60,
        source_ref: "chat:msg-1",
        better_than: Some(&bakery),
    };
    Bed::new(store)
        .verdict(&cafe, &verdict, DECIDED + 2)
        .unwrap();
    store
        .forget(
            &[ForgetRef::Journal("archive:7".into())],
            "not about Ada",
            "s1-t2",
            DECIDED + 3,
        )
        .unwrap();
    store
        .forget(&[ForgetRef::Seed(1)], "a wrong move", "s1-t3", DECIDED + 4)
        .unwrap();
    merged
}

/// Makes the store file at `path` one of version 19 that keeps its decisions but has no
/// journal, no links and no marks of people, running `sql` on it as well.
pub(crate) fn before_the_journal(path: &Path, sql: &str) {
    rusqlite::Connection::open(path)
        .unwrap()
        .execute_batch(&format!(
            "DROP TABLE important_people; DROP TABLE fact_links; DROP TABLE decision_journal; {sql}
             PRAGMA user_version = 19;"
        ))
        .unwrap();
}

/// Performs the decisions of `old` in `new` at `at`; the report's lines.
pub(crate) fn apply(new: &mut Garden, old: &mut Garden, at: i64) -> Vec<String> {
    new.store_mut()
        .apply_decisions(&mut old.store_mut(), at)
        .unwrap()
        .lines()
}

/// When a garden of [`fed`] imports its records, before the decisions of [`DECIDED`].
pub(crate) const FED: i64 = DECIDED - 1_000;

/// The records a garden is rebuilt from: `msg:1` to `msg:4` about the people Ada Example, Ada,
/// Bob and Bobby, and `archive:7` about Ada Example.
pub(crate) fn archive_records() -> Vec<c7::ProposeRequest> {
    let person = c7::EntityKind::Person;
    vec![
        cand_of("Ada Example", person, "Ada Example moved to Porto", 1),
        cand_of("Ada", person, "Ada plays chess", 2),
        cand_of("Bob", person, "Bob sails on weekends", 3),
        cand_of("Bobby", person, "Bobby fixed the boat", 4),
        c7::ProposeRequest {
            source_ref: "archive:7".into(),
            ..cand_of("Ada Example", person, "Ada Example reads poetry", 7)
        },
    ]
}

/// A lexical garden over a fresh in-memory store, keeping the owner [`OWNER_NAME`] with
/// [`OWNER_ALIASES`] when `owner`, with the places Sample Cafe, with `osm_id` `node/9000001`,
/// and Sample Bakery, fed `records` through the night's import path at [`FED`], each accepted.
pub(crate) fn fed(owner: bool, records: &[c7::ProposeRequest]) -> Garden {
    let mut g = if owner {
        owner_garden()
    } else {
        lexical(Store::open_in_memory().unwrap())
    };
    sample_places(&mut g.store_mut(), FED);
    for o in bulk_import(&mut g, records, FED) {
        assert_eq!(o.status, c7::ProposalStatus::Accepted, "{o:?}");
    }
    g
}

/// The owner's decisions on a garden [`fed`] the [`archive_records`], a second apart from
/// [`DECIDED`] on: merges Ada Example into Ada; forgets `seed:3`, the record of Bob, by the
/// command `s1-t2` and `archive:7` by `s1-t3`; gives Sample Cafe the verdict `+1` over Sample
/// Bakery from `chat:msg-1`; merges Bobby into Bob and unmerges them.
pub(crate) fn archive_decisions(store: &mut Store) {
    let owner = MergeOrigin::new("owner");
    let (ada_example, ada) = (
        entity_named(store, "Ada Example"),
        entity_named(store, "Ada"),
    );
    store
        .merge_entities(&ada_example, &ada, &owner, DECIDED + 1)
        .unwrap();
    store
        .forget(&[ForgetRef::Seed(3)], "not about Bob", "s1-t2", DECIDED + 2)
        .unwrap();
    store
        .forget(
            &[ForgetRef::Journal("archive:7".into())],
            "a wrong source",
            "s1-t3",
            DECIDED + 3,
        )
        .unwrap();
    let (cafe, bakery) = (
        entity_named(store, "Sample Cafe"),
        entity_named(store, "Sample Bakery"),
    );
    let verdict = VerdictWrite {
        verdict: 1,
        note: Some("good soup"),
        said_at: DECIDED - 60,
        source_ref: "chat:msg-1",
        better_than: Some(&bakery),
    };
    Bed::new(store)
        .verdict(&cafe, &verdict, DECIDED + 4)
        .unwrap();
    let (bobby, bob) = (entity_named(store, "Bobby"), entity_named(store, "Bob"));
    let merged = store
        .merge_entities(&bobby, &bob, &owner, DECIDED + 5)
        .unwrap();
    store.unmerge(merged.id, "owner", DECIDED + 6).unwrap();
}
