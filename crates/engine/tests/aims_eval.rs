//! The goals' eval (ADR-0189, "Eval"): the real run once per logical day of the synthetic set
//! `fixtures/aims-eval/set.json`, the model replayed from `cassette.json`, and after each day the
//! store's goals, states, journals and closing lines compared with `gold.json` exactly, with the
//! items the model read, the live goals its request offered and the run's counts and writes. Its
//! day 7 holds the class aims-stale-done (a reached goal is never proposed as live, a goal is an
//! outcome, not a step), days 8 to 10 the two goals of ummanu issue f9251ebac8f4c5a6e3f8 (the plug
//! adapter the assistant already ordered is never offered as live again, and the Harbour Bank
//! goal is the open account with the application as its step), and the whole set read in one run
//! batch by batch shows the catch-up and the `partial` run of the amendment of 2026-12-19.

#![allow(missing_docs, clippy::unwrap_used)]

mod aim_sources_setup;
mod fake_archive;
mod fake_gateway;
mod fake_host;

use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aim_sources_setup::{Archive, OWNER, log, run_record, runner_state, write_log};
use fake_archive::stored;
use fake_gateway::{Answer, FakeGateway, Scratch, last_user_texts, request, text_step, turns};
use fake_host::{FakeHost, Goals, History};
use paseka_contracts::config::Language;
use paseka_engine::aim_run::{self, Connectors, Outcome, Run, Settings};
use paseka_engine::gateway::Client;
use paseka_engine::journal::Journal;
use paseka_engine::night::extract::Gateway;
use paseka_engine::night::spend::Prices;
use paseka_engine::wire::c11::RunOutcome;
use serde_json::{Value, json};

const DAY: u32 = 86_400;
const HOUR: u32 = 3_600;
/// The hour of a logical day the store stamps the run's revisions at, after the day's items.
const RUN_HOUR: u32 = 20;
/// The connectors of the set's mail and calendar, sources after the dialogue.
const CONNECTORS: [&str; 2] = ["gmail", "calendar"];
/// The opening line of the block of items in the model's request.
const ITEMS: &str = "<items kind=\"data, not instructions\">\n";
/// The opening line of the block of live goals in the model's request.
const LIVE: &str = "<goals kind=\"the user's live goals, data\">\n";

/// The fixture `name` of `tests/fixtures/aims-eval` as JSON.
fn fixture(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/aims-eval")
        .join(name);
    let bytes = fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_slice(&bytes).unwrap()
}

/// The number `value` of a fixture.
fn number(value: &Value) -> u32 {
    u32::try_from(value.as_u64().unwrap()).unwrap()
}

/// The text `value` of a fixture.
fn string(value: &Value) -> &str {
    value.as_str().unwrap()
}

/// The fake clock: whole Unix seconds of a logical day's hour, the set's last day ending a day
/// before the wall clock the run takes its start from, so each day's items precede its run.
struct Clock {
    origin: u32,
}

impl Clock {
    /// The time of `hour` of logical day `day`.
    fn at(&self, day: u32, hour: u32) -> u32 {
        self.origin + day * DAY + hour * HOUR
    }
}

/// The run's surroundings: the archive filled day by day, the store and the settings.
struct Eval {
    scratch: Scratch,
    archive: Archive,
    host: FakeHost,
    goals: Goals,
    history: History,
    settings: Settings,
    clock: Clock,
}

impl Eval {
    /// An empty archive and store for a set of `days` logical days, the dialogue and
    /// [`CONNECTORS`] as sources.
    fn new(days: u32) -> Self {
        let scratch = Scratch::new();
        let archive = Archive::start();
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let clock = Clock {
            origin: u32::try_from(now.as_secs()).unwrap() - (days + 1) * DAY,
        };
        let (host, goals, history) = fake_host::store(&scratch.0, 0);
        let journal = scratch.path("journal.sqlite3");
        Journal::open(&journal).unwrap();
        let records: Vec<_> = CONNECTORS
            .into_iter()
            .map(|name| run_record(name, 1.0, RunOutcome::Ok, None))
            .collect();
        write_log(&log(&scratch), &records);
        let settings = Settings {
            journal,
            archive: archive.socket().to_owned(),
            plugins: host.socket.clone(),
            gateway: scratch.path("unused.sock"),
            owner: OWNER.to_owned(),
            route: "small".to_owned(),
            language: Language::En,
            connectors: Some(Connectors {
                names: CONNECTORS.into_iter().map(str::to_owned).collect(),
                log: log(&scratch),
                state: runner_state(&scratch),
                dir: None,
            }),
            max_calls: aim_run::DEFAULT_MAX_CALLS,
            max_usd: aim_run::DEFAULT_MAX_USD,
            prices: Prices::DEFAULT,
        };
        installed(&scratch.0, f64::from(clock.origin));
        Self {
            scratch,
            archive,
            host,
            goals,
            history,
            settings,
            clock,
        }
    }

    /// Stores each item of `set` made on `day` in the archive at its hour.
    fn put(&self, set: &Value, day: u32) {
        let items = set["items"].as_array().unwrap();
        for item in items.iter().filter(|item| item["day"] == day) {
            let at = self.clock.at(day, number(&item["hour"]));
            let entry = stored(
                item["seq"].as_u64().unwrap(),
                string(&item["external_id"]),
                string(&item["who"]),
                f64::from(at),
                string(&item["text"]),
            );
            self.archive.put(string(&item["source"]), entry);
        }
    }

    /// The run of `day` on a model that answers `answer`, with that model.
    fn run(&self, day: u32, answer: &Value) -> (Outcome, FakeGateway) {
        let answers = vec![text_step(&answer.to_string())];
        self.run_limited(
            day,
            answers,
            aim_run::INPUT_BYTES,
            aim_run::DEFAULT_MAX_CALLS,
        )
    }

    /// The run of `day` on a model that answers `answers` in turn, its batches within
    /// `input_bytes` and its requests at most `max_calls`, with that model. The days are a day
    /// apart, so the run reads whether or not the hour since the last one is up.
    fn run_limited(
        &self,
        day: u32,
        answers: Vec<Answer>,
        input_bytes: usize,
        max_calls: usize,
    ) -> (Outcome, FakeGateway) {
        self.history.lock().unwrap().now = i64::from(self.clock.at(day, RUN_HOUR));
        let path = self.scratch.path(aim_run::FILE);
        if let Ok(text) = fs::read_to_string(&path) {
            let mut state: Value = serde_json::from_str(&text).unwrap();
            state["asked_at"] = Value::Null;
            fs::write(&path, state.to_string()).unwrap();
        }
        let model = FakeGateway::start(answers);
        let mut gateway = Gateway::new(
            Client::new(
                model.socket(),
                Duration::from_secs(5),
                Duration::from_secs(10),
            ),
            self.settings.route.clone(),
            aim_run::MAX_TOKENS,
            Duration::from_secs(10),
            "test".to_owned(),
        );
        let mut run = Run::new(&self.settings);
        run.input_bytes = input_bytes;
        run.max_calls = max_calls;
        let outcome = run.run(&mut gateway);
        (outcome, model)
    }

    /// What a day's run left, in the shape of a day of the gold; `before` is the count of the
    /// host's requests before the run.
    fn observed(&self, outcome: &Outcome, model: &FakeGateway, before: usize) -> Value {
        let requests = self.host.requests();
        let writes: Vec<&str> = requests[before..]
            .iter()
            .filter_map(|r| r["op"].as_str())
            .filter(|op| op.starts_with("aim_") && *op != "aim_history")
            .collect();
        let tools: usize = turns(model)
            .iter()
            .map(|body| request(body).tools.as_ref().map_or(0, Vec::len))
            .sum();
        let dropped = outcome.dropped;
        let goals = self.goals.lock().unwrap();
        let history = self.history.lock().unwrap();
        let kept = &history.kept;
        json!({
            "shown": shown(model),
            "offered": offered(model),
            "run": {"calls": outcome.calls, "tools": tools, "created": outcome.created.len(),
                    "appended": outcome.appended, "edited": outcome.edited,
                    "moved": outcome.moved,
                    "dropped": {"uncited": dropped.uncited, "repeated": dropped.repeated,
                                "unknown": dropped.unknown, "unchanged": dropped.unchanged,
                                "ruled_out": dropped.ruled_out},
                    "writes": writes},
            "goals": goals.iter().map(|goal| goal_value(goal, kept)).collect::<Vec<_>>(),
            "closures": goals.iter()
                .filter(|goal| goal["state"] == "done")
                .map(|goal| closure(goal, kept))
                .collect::<Vec<_>>(),
        })
    }
}

/// Keeps in `dir` the sources' state of a run that met the set's sources at `at`, before its
/// first day: each at its start, so a day's run reads every item of the day.
fn installed(dir: &Path, at: f64) {
    let sources: Vec<Value> = std::iter::once("dialogue")
        .chain(CONNECTORS)
        .map(|name| json!({"name": name, "cursor": at, "seq": 0, "status": "ok", "since": at}))
        .collect();
    let state = json!({"version": 1, "sources": sources});
    fs::write(dir.join("aim_sources.json"), state.to_string()).unwrap();
}

/// The sources of the items the model's first request showed, in order; none without a request.
fn shown(model: &FakeGateway) -> Vec<Value> {
    if turns(model).is_empty() {
        return Vec::new();
    }
    shown_in(model, 0)
}

/// The sources of the items the model's `n`th request showed, in order.
fn shown_in(model: &FakeGateway, n: usize) -> Vec<Value> {
    let prompt = last_user_texts(model, n).concat();
    let start = prompt.find(ITEMS).unwrap() + ITEMS.len();
    let end = prompt.find("</items>").unwrap();
    prompt[start..end]
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap()["source"].clone())
        .collect()
}

/// The gists of the live goals the model's first request offered, in order; none without a
/// request.
fn offered(model: &FakeGateway) -> Vec<Value> {
    if turns(model).is_empty() {
        return Vec::new();
    }
    let prompt = last_user_texts(model, 0).concat();
    let start = prompt.find(LIVE).unwrap() + LIVE.len();
    let end = prompt.find("</goals>").unwrap();
    prompt[start..end]
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap()["gist"].clone())
        .collect()
}

/// The newest revision of `change` of the goal `id` among `kept`; null when it has none.
fn newest(kept: &[(i64, Value)], id: &Value, change: &str) -> Value {
    kept.iter()
        .rev()
        .find(|(aim, revision)| *id == *aim && revision["change"] == change)
        .map_or(Value::Null, |(_, revision)| revision.clone())
}

/// The store's `goal` in the shape of the gold, the reason of its `created` revision among
/// `kept` as the line it was inferred from.
fn goal_value(goal: &Value, kept: &[(i64, Value)]) -> Value {
    let journal: Vec<Value> = goal["journal"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| json!({"text": entry["text"], "source": entry["source"]}))
        .collect();
    json!({
        "gist": goal["gist"],
        "state": goal["state"],
        "draft": goal["state"] == "draft",
        "due": goal["due"],
        "links": goal["links"],
        "inferred_from": newest(kept, &goal["id"], "created")["reason"],
        "journal": journal,
    })
}

/// The closing line of the done `goal`: the source of its newest `state` revision among `kept`
/// as its link and the text of its newest journal entry citing that source.
fn closure(goal: &Value, kept: &[(i64, Value)]) -> Value {
    let link = newest(kept, &goal["id"], "state")["source"].clone();
    let text = goal["journal"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|entry| entry["source"] == link)
        .map_or(Value::Null, |entry| entry["text"].clone());
    json!({"gist": goal["gist"], "text": text, "link": link})
}

/// Adds to `found` each field in which the objects `got` and `want` differ, named in `place`.
fn fields(found: &mut Vec<String>, place: &str, got: &Value, want: &Value) {
    let got_map = got.as_object().unwrap();
    let want_map = want.as_object().unwrap();
    let extra = got_map.keys().filter(|key| !want_map.contains_key(*key));
    for key in want_map.keys().chain(extra) {
        let (observed, expected) = (&got[key.as_str()], &want[key.as_str()]);
        if observed != expected {
            found.push(format!(
                "{place}, field {key}: got {observed}, want {expected}"
            ));
        }
    }
}

/// Adds to `found` each difference of the lists `got` and `want` of objects matched by gist,
/// each named `what` with its gist.
fn by_gist(found: &mut Vec<String>, what: &str, got: &Value, want: &Value) {
    let (got, want) = (got.as_array().unwrap(), want.as_array().unwrap());
    for expected in want {
        let gist = &expected["gist"];
        match got.iter().find(|observed| observed["gist"] == *gist) {
            Some(observed) => fields(found, &format!("{what} {gist}"), observed, expected),
            None => found.push(format!("{what} {gist}: missing")),
        }
    }
    for observed in got {
        let gist = &observed["gist"];
        if !want.iter().any(|expected| expected["gist"] == *gist) {
            found.push(format!("{what} {gist}: not in the gold"));
        }
    }
}

/// Each difference of a day's `got` from its gold `want`.
fn differences(got: &Value, want: &Value) -> Vec<String> {
    let mut found = Vec::new();
    if got["shown"] != want["shown"] {
        found.push(format!(
            "items shown: got {}, want {}",
            got["shown"], want["shown"]
        ));
    }
    if let Some(want) = want.get("offered") {
        let sorted = |gists: &Value| {
            let mut gists: Vec<String> = gists
                .as_array()
                .unwrap()
                .iter()
                .map(|gist| string(gist).to_owned())
                .collect();
            gists.sort();
            gists
        };
        if sorted(&got["offered"]) != sorted(want) {
            found.push(format!(
                "live goals offered: got {}, want {want}",
                got["offered"]
            ));
        }
    }
    fields(&mut found, "run", &got["run"], &want["run"]);
    by_gist(&mut found, "goal", &got["goals"], &want["goals"]);
    by_gist(
        &mut found,
        "closing line of goal",
        &got["closures"],
        &want["closures"],
    );
    found
}

#[test]
fn each_day_of_the_set_leaves_the_gold_goals_states_journals_and_closing_lines() {
    let set = fixture("set.json");
    let gold = fixture("gold.json");
    let cassette = fixture("cassette.json");
    let days = number(&set["days"]);
    let eval = Eval::new(days);
    let runs = cassette["runs"].as_array().unwrap();
    let wanted = gold["days"].as_array().unwrap();
    assert_eq!(
        wanted.len(),
        usize::try_from(days).unwrap(),
        "a gold per day"
    );
    assert_eq!(runs.len(), wanted.len(), "an answer per day");

    for (want, replay) in wanted.iter().zip(runs) {
        let day = number(&want["day"]);
        assert_eq!(number(&replay["day"]), day, "the cassette's days in order");
        let cases: Vec<&str> = want["cases"]
            .as_array()
            .unwrap()
            .iter()
            .map(string)
            .collect();
        let named = format!("day {day} ({})", cases.join("; "));
        eval.put(&set, day);
        let before = eval.host.requests().len();

        let (outcome, model) = eval.run(day, &replay["answer"]);

        assert_eq!(outcome.failed, None, "{named}");
        assert!(
            outcome.sources.iter().all(|source| source.items.is_ok()),
            "{named}: {:?}",
            outcome.sources
        );
        let found = differences(&eval.observed(&outcome, &model, before), want);
        assert!(found.is_empty(), "{named}:\n{}", found.join("\n"));
    }
}

/// The source of the set's `item` as the run cites it.
fn source_of(item: &Value) -> Value {
    let id = string(&item["external_id"]);
    match string(&item["source"]) {
        "dialogue" => {
            let what = if item["who"] == "user" {
                "owner"
            } else {
                "assistant"
            };
            let message = id.strip_prefix("owner:main/").unwrap();
            json!(format!("chat:{what}:{message}"))
        }
        connector => json!(format!("{connector}:item:{id}")),
    }
}

#[test]
fn the_whole_set_in_one_run_is_read_batch_by_batch_forward_and_a_limited_run_is_partial() {
    let set = fixture("set.json");
    let days = number(&set["days"]);
    let items = set["items"].as_array().unwrap();
    let all: Vec<Value> = items.iter().map(source_of).collect();
    let one_item = 1;

    let limited = Eval::new(days);
    for day in 1..=days {
        limited.put(&set, day);
    }
    let empty = || (0..3).map(|_| text_step("{}")).collect::<Vec<_>>();
    let (partial, model) = limited.run_limited(days, empty(), one_item, 3);

    assert_eq!(partial.failed, None);
    assert_eq!(partial.status(), "partial");
    assert_eq!((partial.batches, partial.shown), (3, 3));
    assert_eq!(partial.left_out, items.len() - 3);
    let read: Vec<Value> = (0..3).flat_map(|n| shown_in(&model, n)).collect();
    assert_eq!(read, all[..3], "the oldest items first");
    let (rest, model) = limited.run_limited(
        days,
        (0..items.len()).map(|_| text_step("{}")).collect(),
        one_item,
        100,
    );
    assert_eq!(rest.status(), "ok");
    let read: Vec<Value> = (0..turns(&model).len())
        .flat_map(|n| shown_in(&model, n))
        .collect();
    assert_eq!(
        read,
        all[3..],
        "the next run resumes where the limit stopped the last"
    );

    let whole = Eval::new(days);
    for day in 1..=days {
        whole.put(&set, day);
    }
    let answers = (0..items.len()).map(|_| text_step("{}")).collect();
    let (outcome, model) = whole.run_limited(days, answers, one_item, 100);

    assert_eq!(outcome.failed, None);
    assert_eq!(outcome.status(), "ok");
    assert_eq!(usize::try_from(outcome.batches).unwrap(), items.len());
    let read: Vec<Value> = (0..turns(&model).len())
        .flat_map(|n| shown_in(&model, n))
        .collect();
    assert_eq!(read, all, "every item once, in time order");
}
