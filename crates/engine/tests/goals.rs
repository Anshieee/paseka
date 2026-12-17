//! The core's goal nudges in owner turns (ADR-0143 section 5), on the layer the owner's channel
//! reads: `paseka-engine serve` with a fake plugin host on `plugins.socket`, the turn's C6
//! `interim` and `final` events, the input the model got and the host's `goals_context` and
//! `goals_nudged` calls.

#![allow(missing_docs, clippy::unwrap_used)]

mod c6_wire;
mod fake_gateway;

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use c6_wire::{Engine, OWNER, ended, start, submit, turn_events};
use fake_gateway::{
    FakeGateway, Scratch, call, last_user_texts, text, text_step, tool_step, turns,
};
use paseka_contracts::generated::c6::TurnEventType;
use serde_json::{Value, json};

const MARKER: &str = "⟦goal⟧";

/// What the fake host answers to one request, given the requests before it.
type Answer = dyn Fn(&Value, &[Value]) -> Option<Value> + Send + Sync;

/// A plugin host's client socket: one JSON line in, one out, each request recorded.
struct FakeHost {
    socket: PathBuf,
    requests: Arc<Mutex<Vec<Value>>>,
}

impl FakeHost {
    /// A host at `dir/plugins.sock` answering through `answer`, after `delay`; `None` from
    /// `answer` closes the connection without a line.
    fn start(dir: &Path, delay: Duration, answer: Box<Answer>) -> Self {
        let socket = dir.join("plugins.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut line = String::new();
                if BufReader::new(&stream).read_line(&mut line).is_err() {
                    continue;
                }
                let Ok(asked) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                let before = seen.lock().unwrap().clone();
                seen.lock().unwrap().push(asked.clone());
                std::thread::sleep(delay);
                if let Some(reply) = answer(&asked, &before) {
                    let _ = stream.write_all(format!("{reply}\n").as_bytes());
                }
            }
        });
        Self { socket, requests }
    }

    /// The host of the reference deployment's limit, N = 1: an offer about protein until a used
    /// one was reported, then `max_per_day`.
    fn limited(dir: &Path) -> Self {
        Self::start(
            dir,
            Duration::ZERO,
            Box::new(|asked, before| {
                Some(match asked["op"].as_str() {
                    Some("goals_context") => {
                        let used = before
                            .iter()
                            .any(|r| r["op"] == "goals_nudged" && r["used"] == true);
                        if used {
                            json!({"ok": true, "result": {"none": "max_per_day"}})
                        } else {
                            let n = before.iter().filter(|r| r["op"] == "goals_context").count();
                            offer(&format!("o-{}", n + 1))
                        }
                    }
                    Some("goals_nudged") => nudged(asked),
                    _ => json!({"ok": false, "refusal": {"code": "invalid", "message": "op"}}),
                })
            }),
        )
    }

    /// A host that always answers `goals_context` with no offer for `reason`.
    fn none(dir: &Path, reason: &'static str) -> Self {
        Self::start(
            dir,
            Duration::ZERO,
            Box::new(move |asked, _| {
                Some(match asked["op"].as_str() {
                    Some("goals_context") => json!({"ok": true, "result": {"none": reason}}),
                    _ => nudged(asked),
                })
            }),
        )
    }

    fn requests(&self) -> Vec<Value> {
        self.requests.lock().unwrap().clone()
    }

    fn ops(&self) -> Vec<String> {
        self.requests()
            .iter()
            .map(|r| r["op"].as_str().unwrap().to_owned())
            .collect()
    }
}

/// An offer `id` of one gap, protein 105 of 120 g; an offer has no tone (ADR-0143, amendment of
/// the tone).
fn offer(id: &str) -> Value {
    json!({"ok": true, "result": {"offer": {
        "id": id, "lang": "ru",
        "items": [{"kind": "plugin", "plugin": "nutrition", "label": "белок", "value": 105.0,
                   "min": 120.0, "remaining": 15.0, "unit": "г", "period": "day"}]
    }}})
}

fn nudged(asked: &Value) -> Value {
    let outcome = if asked["used"] == true {
        "used"
    } else {
        "skipped"
    };
    json!({"ok": true, "result": {"offer_id": asked["offer_id"], "outcome": outcome}})
}

/// `serve` against `fake` in `dir` with `engine.main_channel = "telegram"` and, when given, the
/// host's socket as `plugins.socket`.
fn serve(fake: &FakeGateway, dir: &Scratch, host: Option<&Path>) -> Engine {
    let config = c6_wire::config(&dir.0, fake.socket(), &dir.path("c6.sock"));
    let mut text = fs::read_to_string(&config).unwrap();
    text.push_str("main_channel = \"telegram\"\n");
    if let Some(socket) = host {
        text = format!("{text}\n[plugins]\nsocket = \"{}\"\n", socket.display());
    }
    fs::write(&config, text).unwrap();
    start(&dir.0, &config)
}

/// The owner's `prompt` on `channel`, run to its end; its interim and final texts.
fn owner_turn(engine: &Engine, prompt: &str, channel: &str) -> (Vec<String>, Option<String>) {
    let submitted = submit(
        &engine.socket,
        &json!({"session": OWNER, "prompt": prompt, "channel": channel}),
    );
    assert!(submitted.accepted);
    let turn = submitted.turn.unwrap();
    ended(&engine.socket, OWNER, &turn);
    let events = turn_events(&engine.socket, OWNER, &turn, 0).events;
    let texts = |kind: TurnEventType| {
        events
            .iter()
            .filter(|e| e.r#type == kind)
            .filter_map(|e| e.text.clone())
            .collect::<Vec<_>>()
    };
    (
        texts(TurnEventType::Interim),
        texts(TurnEventType::Final).pop(),
    )
}

/// The raw body of the `n`-th model request.
fn sent_body(fake: &FakeGateway, n: usize) -> String {
    String::from_utf8(turns(fake)[n].clone()).unwrap()
}

/// The next line `engine` wrote to stderr about the goals.
fn goals_line(engine: &mut Engine) -> String {
    engine.stderr_starting("paseka-engine: goals")
}

/// The `goals_nudged` reports the host got.
fn reports(host: &FakeHost) -> Vec<Value> {
    host.requests()
        .into_iter()
        .filter(|r| r["op"] == "goals_nudged")
        .collect()
}

#[test]
fn an_ordinary_reply_carries_exactly_one_goal_line_without_the_marker_and_the_limit_stops_the_next()
{
    let fake = FakeGateway::start(vec![
        text_step(
            "Да, Париж — столица Франции.\n\n⟦goal⟧ Белка ещё 15 г, иди жри творог.\n\
             ⟦goal⟧ И отожмись наконец.",
        ),
        text_step("Берлин."),
    ]);
    let dir = Scratch::new();
    let host = FakeHost::limited(&dir.0);
    let engine = serve(&fake, &dir, Some(&host.socket));

    let (_, first) = owner_turn(&engine, "Париж — столица Франции?", "telegram");
    assert_eq!(
        first.as_deref(),
        Some("Да, Париж — столица Франции.\n\nБелка ещё 15 г, иди жри творог.")
    );
    let sent = last_user_texts(&fake, 0);
    let [input, context] = &sent[..] else {
        panic!("{sent:?}")
    };
    assert_eq!(input, "Париж — столица Франции?");
    assert!(context.starts_with("<goals-today>\n"), "{context}");
    assert!(
        context.ends_with("\n\n- белок: ещё 15 г (105 из 120)\n</goals-today>"),
        "{context}"
    );
    assert!(
        context.contains("Begin the line with the marker ⟦goal⟧"),
        "{context}"
    );
    assert!(
        context.contains("Say it in your usual voice"),
        "the line speaks in the agent's own voice: {context}"
    );
    assert!(
        !context.contains("Tone:"),
        "no tone prompt in the block: {context}"
    );
    assert_eq!(host.ops(), ["goals_context", "goals_nudged"]);
    assert_eq!(
        reports(&host),
        [json!({"op": "goals_nudged", "offer_id": "o-1", "used": true})]
    );

    let (_, second) = owner_turn(&engine, "А Германии?", "telegram");
    assert_eq!(second.as_deref(), Some("Берлин."));
    let body = sent_body(&fake, 1);
    assert!(
        !body.contains("<goals-today>"),
        "the block is never journaled: {body}"
    );
    assert!(
        !body.contains(MARKER),
        "the journal keeps no marker: {body}"
    );
    assert!(
        body.contains("Белка ещё 15 г, иди жри творог."),
        "the kept line is history: {body}"
    );
    assert_eq!(
        host.ops(),
        ["goals_context", "goals_nudged", "goals_context"],
        "no offer, no report"
    );
}

#[test]
fn a_core_goal_is_one_line_of_the_block_and_the_reply_line_is_reported_used_or_skipped() {
    let fake = FakeGateway::start(vec![
        text_step("Noted.\n\n⟦goal⟧ The synthetic account still waits for your call."),
        text_step("Sure."),
    ]);
    let dir = Scratch::new();
    let host = FakeHost::start(
        &dir.0,
        Duration::ZERO,
        Box::new(|asked, before| {
            Some(match asked["op"].as_str() {
                Some("goals_context") => {
                    let n = before.iter().filter(|r| r["op"] == "goals_context").count();
                    let goal = json!({
                        "kind": "aim", "id": 7, "gist": "a synthetic\naccount is open",
                        "next_step": {"text": "call the synthetic bank", "owner": "owner"},
                        "due": "2030-03-18", "why": "step"
                    });
                    let id = format!("a-{}", n + 1);
                    json!({"ok": true, "result": {"offer": {"id": id, "lang": "en", "items": [goal]}}})
                }
                _ => nudged(asked),
            })
        }),
    );
    let engine = serve(&fake, &dir, Some(&host.socket));

    let (_, first) = owner_turn(&engine, "Note this down.", "telegram");
    assert_eq!(
        first.as_deref(),
        Some("Noted.\n\nThe synthetic account still waits for your call.")
    );
    let sent = last_user_texts(&fake, 0);
    let [_, context] = &sent[..] else {
        panic!("{sent:?}")
    };
    assert!(
        context.ends_with(
            "\n\n- goal 7: a synthetic account is open | next step (the owner): call the \
             synthetic bank | due 2030-03-18 | why now: a reminder of the owner's step\n\
             </goals-today>"
        ),
        "{context}"
    );
    let (_, second) = owner_turn(&engine, "Thanks.", "telegram");
    assert_eq!(second.as_deref(), Some("Sure."));
    assert_eq!(
        reports(&host),
        [
            json!({"op": "goals_nudged", "offer_id": "a-1", "used": true}),
            json!({"op": "goals_nudged", "offer_id": "a-2", "used": false}),
        ]
    );
}

#[test]
fn no_offer_from_the_host_means_no_block_no_line_and_no_report() {
    for reason in [
        "quiet",
        "last_call",
        "max_per_day",
        "min_gap",
        "no_gaps",
        "off",
        "paused",
    ] {
        // A model that writes a marked line without an offer: the engine drops it.
        let fake = FakeGateway::start(vec![text_step("Париж.\n⟦goal⟧ Белок!")]);
        let dir = Scratch::new();
        let host = FakeHost::none(&dir.0, reason);
        let engine = serve(&fake, &dir, Some(&host.socket));

        let (_, reply) = owner_turn(&engine, "Столица Франции?", "telegram");
        assert_eq!(reply.as_deref(), Some("Париж."), "{reason}");
        assert_eq!(last_user_texts(&fake, 0), ["Столица Франции?"], "{reason}");
        assert_eq!(host.ops(), ["goals_context"], "{reason}");
    }
}

#[test]
fn a_serious_topic_gets_the_full_list_in_the_block_and_a_reply_without_the_marker_is_skipped() {
    let fake = FakeGateway::start(vec![text_step(
        "Сочувствую. Позвони врачу сегодня, если боль не пройдёт.",
    )]);
    let dir = Scratch::new();
    let host = FakeHost::limited(&dir.0);
    let engine = serve(&fake, &dir, Some(&host.socket));

    let (_, reply) = owner_turn(&engine, "Болит спина после тренировки", "telegram");
    assert_eq!(
        reply.as_deref(),
        Some("Сочувствую. Позвони врачу сегодня, если боль не пройдёт.")
    );
    let sent = last_user_texts(&fake, 0);
    let [_, context] = &sent[..] else {
        panic!("{sent:?}")
    };
    for topic in [
        "1. health",
        "2. mental state",
        "3. food and body as distress",
        "4. death and grief",
        "5. relationships in trouble",
        "6. money trouble",
        "7. legal and official matters",
        "8. safety and emergencies",
        "9. work under pressure",
        "10. security and consent",
        "11. irreversible actions",
        "12. the owner unhappy with the assistant",
        "13. other people's words",
        "14. no room",
        "15. the assistant itself",
    ] {
        assert!(context.contains(topic), "{topic}: {context}");
    }
    assert!(
        context.contains(
            "No line when the reply, or any of the last few turns, touches a serious topic"
        ),
        "{context}"
    );
    assert_eq!(
        reports(&host),
        [json!({"op": "goals_nudged", "offer_id": "o-1", "used": false})],
        "a skipped offer does not count toward the day's limit"
    );
}

#[test]
fn an_interim_goal_line_is_the_turns_one_line_and_the_final_ones_is_dropped() {
    let fake = FakeGateway::start(vec![
        tool_step(vec![
            text("Сейчас посмотрю.\n⟦goal⟧ Белка ещё 15 г."),
            call("c1", "read_file", json!({"path": "absent.txt"})),
        ]),
        text_step("Файла нет.\n⟦goal⟧ И белка ещё 15 г."),
    ]);
    let dir = Scratch::new();
    let host = FakeHost::limited(&dir.0);
    let engine = serve(&fake, &dir, Some(&host.socket));

    let (interim, reply) = owner_turn(&engine, "Что в absent.txt?", "telegram");
    assert_eq!(interim, ["Сейчас посмотрю.\nБелка ещё 15 г."]);
    assert_eq!(reply.as_deref(), Some("Файла нет."));
    assert_eq!(
        reports(&host),
        [json!({"op": "goals_nudged", "offer_id": "o-1", "used": true})]
    );
}

#[test]
fn only_a_top_level_owner_turn_asks_and_none_without_the_socket() {
    let fake = FakeGateway::start(vec![
        text_step("one."),
        text_step("two."),
        text_step("three."),
    ]);
    let dir = Scratch::new();
    let host = FakeHost::limited(&dir.0);
    let engine = serve(&fake, &dir, Some(&host.socket));
    owner_turn(&engine, "From the web.", "web");
    let submitted = submit(
        &engine.socket,
        &json!({"session": OWNER, "prompt": "No channel."}),
    );
    ended(&engine.socket, OWNER, &submitted.turn.unwrap());
    assert!(host.requests().is_empty(), "{:?}", host.requests());
    assert!(!last_user_texts(&fake, 0).concat().contains("<goals-today>"));
    drop(engine);

    let dir = Scratch::new();
    let engine = serve(&fake, &dir, None);
    let (_, reply) = owner_turn(&engine, "Plain.", "telegram");
    assert_eq!(reply.as_deref(), Some("three."));
    assert_eq!(last_user_texts(&fake, 2), ["Plain."]);
}

#[test]
fn an_offer_after_the_old_150_ms_deadline_still_reaches_the_turn() {
    let fake = FakeGateway::start(vec![text_step("Берлин.\n\n⟦goal⟧ Белка ещё 15 г.")]);
    let dir = Scratch::new();
    let host = FakeHost::start(
        &dir.0,
        Duration::from_millis(250),
        Box::new(|asked, _| {
            Some(match asked["op"].as_str() {
                Some("goals_context") => offer("slow"),
                _ => nudged(asked),
            })
        }),
    );
    let engine = serve(&fake, &dir, Some(&host.socket));
    let (_, reply) = owner_turn(&engine, "А Германии?", "telegram");
    assert_eq!(reply.as_deref(), Some("Берлин.\n\nБелка ещё 15 г."));
    let sent = last_user_texts(&fake, 0);
    let [_, context] = &sent[..] else {
        panic!("{sent:?}")
    };
    assert!(context.contains("<goals-today>"), "{context}");
    assert_eq!(host.ops(), ["goals_context", "goals_nudged"]);
    assert_eq!(
        reports(&host),
        [json!({"op": "goals_nudged", "offer_id": "slow", "used": true})]
    );
}

#[test]
fn a_host_that_is_down_or_slow_leaves_the_turn_without_the_block_and_one_stderr_line() {
    let fake = FakeGateway::start(vec![text_step("fine."), text_step("still fine.")]);
    let dir = Scratch::new();
    let slow = FakeHost::start(
        &dir.0,
        Duration::from_secs(3),
        Box::new(|_, _| Some(offer("late"))),
    );
    let mut engine = serve(&fake, &dir, Some(&slow.socket));
    let started = Instant::now();
    let (_, reply) = owner_turn(&engine, "Hello.", "telegram");
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(reply.as_deref(), Some("fine."));
    assert_eq!(last_user_texts(&fake, 0), ["Hello."]);
    assert_eq!(
        goals_line(&mut engine),
        "paseka-engine: goals context: the plugin host timed out; the turn runs without it\n"
    );
    drop(engine);

    let dir = Scratch::new();
    let mut engine = serve(&fake, &dir, Some(&dir.path("absent.sock")));
    let (_, reply) = owner_turn(&engine, "Hello again.", "telegram");
    assert_eq!(reply.as_deref(), Some("still fine."));
    let line = goals_line(&mut engine);
    assert!(
        line.starts_with("paseka-engine: goals context: plugins socket: "),
        "{line}"
    );
}
