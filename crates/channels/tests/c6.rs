//! The engine link of `paseka-tg` against a fake C6 engine on a Unix socket and the fake Bot API:
//! turns and commands reach their C6 methods, each accepted turn is read to its end, and its
//! replies and failures reach the owner.

#[allow(
    dead_code,
    reason = "tests/bot_api.rs and tests/tg.rs use other parts of the shared support"
)]
mod support {
    pub(crate) mod fake_bot_api;
    pub(crate) mod fake_c6;
    pub(crate) mod fake_clock;
    pub(crate) mod scratch;
}

use std::fs;
use std::os::unix::net::UnixListener;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use paseka_channels::bot_api::{Client as BotClient, Config, Sender};
use paseka_channels::c6::Client;
use paseka_channels::ingress::{Command, MessageKind, Output, Turn};
use paseka_channels::render::{SendOptions, TYPING_INTERVAL, plan_reply};
use paseka_channels::tg::{
    Dispatch, EMPTY_ANSWER, FailureReply, Hold, Link, Outbound, SentTexts, refusal_line,
    spawn_vital, switch_line,
};
use paseka_civil::Zone;
use paseka_contracts::config::Language;
use paseka_contracts::generated::c6::{ModelSwitch, Refusal};
use serde_json::{Value, json};
use support::fake_bot_api::{self, FakeBotApi, Recorded, typing_calls};
use support::fake_c6::{Answer, FakeC6, Gate, Socket, end, error, ok, page, start, text};
use support::fake_clock::FakeClock;
use support::scratch::Scratch;

const CHAT: i64 = 1001;
const OTHER_CHAT: i64 = 1002;
/// Chats whose typing keeps the typing thread busy.
const BUSY_CHATS: [i64; 4] = [1003, 1004, 1005, 1006];
const KEY: &str = "agent:main:telegram:dm:1001";
const SINCE: f64 = 1_790_003_600.0;

/// The link and delivery threads of `paseka-tg` over the fakes, on virtual time.
struct Harness {
    bot: FakeBotApi,
    clock: Arc<FakeClock>,
    outbound: Outbound,
    link: Link,
    socket: Socket,
}

impl Harness {
    fn new(call_timeout: Duration) -> Self {
        Self::in_language(call_timeout, Language::En)
    }

    /// The harness whose failure replies are in `language`.
    fn in_language(call_timeout: Duration, language: Language) -> Self {
        Self::with(call_timeout, language, Zone::utc(), Hold::DEFAULT)
    }

    /// The harness whose replies are in `language` with their times in `zone`.
    fn in_zone(call_timeout: Duration, language: Language, zone: Zone) -> Self {
        Self::with(call_timeout, language, zone, Hold::DEFAULT)
    }

    /// The harness whose engine thread holds work for an engine away by `hold`.
    fn holding(call_timeout: Duration, hold: Hold) -> Self {
        Self::with(call_timeout, Language::En, Zone::utc(), hold)
    }

    fn with(call_timeout: Duration, language: Language, zone: Zone, hold: Hold) -> Self {
        let bot = FakeBotApi::start();
        let mut config = Config::new("123456:TEST", Some(&bot.base_url()));
        config.read_timeout = Duration::from_secs(2);
        let clock = Arc::new(FakeClock::new(Duration::ZERO));
        let sender = Sender::new(BotClient::new(config), Arc::clone(&clock) as Arc<_>);
        let outbound = Outbound::start(Arc::new(sender), SentTexts::new()).expect("outbound");
        let socket = Socket::new("c6");
        let client = Client::new(&socket.0, Duration::from_secs(1), call_timeout).expect("client");
        let link = Link::start_holding(client, outbound.outbox(), zone, language, true, hold)
            .expect("link");
        Self {
            bot,
            clock,
            outbound,
            link,
            socket,
        }
    }

    fn engine(&self) -> FakeC6 {
        FakeC6::start(&self.socket.0)
    }

    fn turn(&mut self, message_id: i64, text: &str, context: Option<&str>) {
        self.link.dispatch(Output::Turn(Turn {
            chat_id: CHAT,
            message_id: Some(message_id),
            update_id: message_id,
            date: 1_790_000_000,
            kind: MessageKind::Text,
            text: text.to_owned(),
            context: context.map(str::to_owned),
            attachments: Vec::new(),
            transcripts: Vec::new(),
            reply: None,
            internal: false,
        }));
    }

    fn command(&mut self, message_id: i64, command: Command) {
        self.link.dispatch(Output::Command {
            chat_id: CHAT,
            message_id,
            command,
        });
    }

    /// Waits until `count` typing actions went out to the chat.
    fn wait_for_typing(&self, count: usize) {
        self.bot
            .wait_until(&format!("{count} typing actions"), |r| {
                typing_calls(r, CHAT) >= count
            });
    }

    /// Stops both threads once their queues are done; the messages sent.
    fn finish(self) -> Vec<(Option<i64>, String)> {
        self.link.finish().expect("link finished");
        self.outbound.finish().expect("outbound finished");
        replies(&self.bot)
    }

    /// [`Self::finish`] that also shows the chat's typing stopped with its turns: once the
    /// readers are done, time passes and the chat gets no further `typing`.
    fn finish_with_typing_stopped(self) -> Vec<(Option<i64>, String)> {
        let Self {
            bot,
            clock,
            outbound,
            link,
            socket: _socket,
        } = self;
        let outbox = outbound.outbox();
        link.finish().expect("link finished");
        // The other chat's first action follows every typing job of the readers.
        outbox.turn_started(OTHER_CHAT).expect("queued");
        bot.wait_until("the other chat's typing", |r| {
            typing_calls(r, OTHER_CHAT) == 1
        });
        let typed = typing_calls(&bot.requests(), CHAT);
        outbox.turn_ended(OTHER_CHAT).expect("queued");
        clock.advance(TYPING_INTERVAL * 2);
        outbox.turn_ended(OTHER_CHAT).expect("queued");
        drop(outbox);
        outbound.finish().expect("outbound finished");
        assert_eq!(typing_calls(&bot.requests(), CHAT), typed);
        replies(&bot)
    }
}

/// The messages sent, as `(reply_to, text)`.
fn replies(bot: &FakeBotApi) -> Vec<(Option<i64>, String)> {
    bot.calls("sendMessage")
        .iter()
        .map(Recorded::json)
        .map(|m| {
            (
                m["reply_parameters"]["message_id"].as_i64(),
                m["text"].as_str().expect("text").to_owned(),
            )
        })
        .collect()
}

/// The English text of `reply`, the language of a config without `engine.language`.
fn en(reply: FailureReply) -> &'static str {
    reply.text(Language::En)
}

/// The text Telegram gets for the reply `markdown` to `reply_to`.
fn sent(reply_to: i64, markdown: &str) -> (Option<i64>, String) {
    let plan = plan_reply(markdown, Some(reply_to), true, &SendOptions::default());
    (Some(reply_to), plan.messages[0].text.clone())
}

fn script_sends(bot: &FakeBotApi, count: i64) {
    for id in 0..count {
        bot.script(
            "sendMessage",
            fake_bot_api::ok(json!({ "message_id": 500 + id })),
        );
    }
}

fn accepted(position: u64) -> Answer {
    ok(json!({
        "accepted": true,
        "turn": format!("t-{position}"),
        "position": position,
        "queue_depth": position,
    }))
}

fn status(running: bool, queue_depth: u64, last_turn: bool) -> Answer {
    let mut body = json!({
        "session": KEY,
        "running": running,
        "since": SINCE,
        "queue_depth": queue_depth,
        "route": "main",
    });
    if last_turn {
        body["last_turn"] = json!({ "turn": "t-0", "state": "ended" });
    }
    ok(body)
}

fn interrupted(yes: bool) -> Answer {
    let mut body = json!({ "interrupted": yes, "queue_depth": 0 });
    if yes {
        body["turn"] = json!("t-0");
    }
    ok(body)
}

/// The whole event list of a turn that ran to `completed` without an answer.
fn completed(turn: &str) -> Answer {
    page(
        turn,
        "ended",
        &[
            json!({ "seq": 1, "type": "start" }),
            json!({ "seq": 2, "type": "end", "outcome": "completed" }),
        ],
    )
}

fn bodies(engine: &FakeC6, method: &str) -> Vec<Value> {
    engine
        .calls()
        .into_iter()
        .filter(|(m, _)| m == method)
        .map(|(_, body)| body)
        .collect()
}

#[test]
fn a_text_turn_reaches_submit_turn_with_its_context_on_the_chats_session() {
    let mut h = Harness::new(Duration::from_secs(2));
    let engine = h.engine();
    engine.script("submit_turn", accepted(0));
    engine.script("turn_events", completed("t-0"));
    h.turn(7, "запиши задачу", Some("- 👍 на моё сообщение #5"));
    assert_eq!(h.finish(), []);
    assert_eq!(
        bodies(&engine, "submit_turn"),
        [json!({
            "session": KEY,
            "prompt": "запиши задачу",
            "channel": "telegram",
            "context": "- 👍 на моё сообщение #5",
            "message_id": 7,
            // The Telegram `date` of the message in milliseconds: the start of the response
            // time the owner feels (C6 0.16.0, ADR-0134).
            "received_at": 1_790_000_000_000_u64,
        })]
    );
}

#[test]
fn a_reaction_event_sets_the_emoji_on_the_named_message_before_the_answer() {
    let mut h = Harness::new(Duration::from_secs(2));
    let engine = h.engine();
    script_sends(&h.bot, 1);
    engine.script("submit_turn", accepted(0));
    engine.script(
        "turn_events",
        page(
            "t-0",
            "ended",
            &[
                json!({ "seq": 1, "type": "start" }),
                json!({ "seq": 2, "type": "reaction", "text": "👍", "message_id": 7 }),
                json!({ "seq": 3, "type": "final", "text": "Записал." }),
                json!({ "seq": 4, "type": "end", "outcome": "completed" }),
            ],
        ),
    );
    h.turn(7, "запиши задачу", None);
    h.bot.wait_sent(1);
    let reactions: Vec<Value> = h
        .bot
        .calls("setMessageReaction")
        .iter()
        .map(Recorded::json)
        .collect();
    assert_eq!(
        reactions,
        [json!({
            "chat_id": CHAT,
            "message_id": 7,
            "reaction": [{ "type": "emoji", "emoji": "👍" }],
        })]
    );
    let order: Vec<String> = h
        .bot
        .requests()
        .iter()
        .map(|r| r.method().to_owned())
        .filter(|m| m == "setMessageReaction" || m == "sendMessage")
        .collect();
    assert_eq!(order, ["setMessageReaction", "sendMessage"]);
    assert_eq!(h.finish(), [sent(7, "Записал.")]);
}

#[test]
fn an_emoji_telegram_refuses_as_a_reaction_is_replaced_by_a_thumbs_up() {
    let mut h = Harness::new(Duration::from_secs(2));
    let engine = h.engine();
    script_sends(&h.bot, 1);
    h.bot.script(
        "setMessageReaction",
        fake_bot_api::fail(400, "Bad Request: REACTION_INVALID", None),
    );
    h.bot
        .script("setMessageReaction", fake_bot_api::ok(json!(true)));
    engine.script("submit_turn", accepted(0));
    engine.script(
        "turn_events",
        page(
            "t-0",
            "ended",
            &[
                json!({ "seq": 1, "type": "start" }),
                json!({ "seq": 2, "type": "reaction", "text": "✅", "message_id": 7 }),
                json!({ "seq": 3, "type": "final", "text": "Done." }),
                json!({ "seq": 4, "type": "end", "outcome": "completed" }),
            ],
        ),
    );
    h.turn(7, "note the task", None);
    h.bot.wait_sent(1);
    let emoji: Vec<Value> = h
        .bot
        .calls("setMessageReaction")
        .iter()
        .map(|call| call.json()["reaction"][0]["emoji"].clone())
        .collect();
    assert_eq!(emoji, [json!("✅"), json!("👍")]);
    assert_eq!(h.finish(), [sent(7, "Done.")]);
}

#[test]
fn a_second_turn_while_the_session_is_busy_is_submitted_for_the_engine_to_queue() {
    let mut h = Harness::new(Duration::from_secs(2));
    let engine = h.engine();
    engine.script("submit_turn", accepted(0));
    engine.script("submit_turn", accepted(1));
    engine.script("turn_events", completed("t-0"));
    engine.script("turn_events", completed("t-1"));
    h.turn(7, "first", None);
    h.turn(8, "second", None);
    assert_eq!(h.finish(), []);
    let prompts: Vec<Value> = bodies(&engine, "submit_turn")
        .into_iter()
        .map(|b| b["prompt"].clone())
        .collect();
    assert_eq!(prompts, [json!("first"), json!("second")]);
}

#[test]
fn new_stops_the_running_turn_and_the_next_turn_starts_a_new_session() {
    let mut h = Harness::new(Duration::from_secs(2));
    let engine = h.engine();
    script_sends(&h.bot, 1);
    engine.script("status", status(true, 0, true));
    engine.script("interrupt", interrupted(true));
    engine.script("submit_turn", accepted(0));
    engine.script("submit_turn", accepted(0));
    engine.script("turn_events", completed("t-0"));
    engine.script("turn_events", completed("t-0"));
    h.command(7, Command::New);
    h.turn(8, "привет", None);
    h.turn(9, "ещё", None);
    let sent_texts = h.finish();
    assert_eq!(
        sent_texts,
        [sent(7, "✨ Сеанс сброшен! Начинаем с чистого листа.")]
    );
    let methods: Vec<String> = engine
        .methods()
        .into_iter()
        .filter(|m| m != "turn_events")
        .collect();
    assert_eq!(
        methods,
        ["status", "interrupt", "submit_turn", "submit_turn"]
    );
    let turns = bodies(&engine, "submit_turn");
    assert_eq!(turns[0]["new"], json!(true));
    assert_eq!(turns[1].get("new"), None);
}

#[test]
fn stop_interrupts_the_running_turn() {
    let mut h = Harness::new(Duration::from_secs(2));
    let engine = h.engine();
    script_sends(&h.bot, 1);
    engine.script("interrupt", interrupted(true));
    h.command(7, Command::Stop);
    assert_eq!(
        h.finish(),
        [sent(7, "⚡ Остановлено. Вы можете продолжить этот сеанс.")]
    );
    assert_eq!(
        engine.calls(),
        [("interrupt".to_owned(), json!({ "session": KEY }))]
    );
}

#[test]
fn status_shows_the_session_state() {
    let mut h = Harness::new(Duration::from_secs(2));
    let engine = h.engine();
    script_sends(&h.bot, 1);
    engine.script("status", status(true, 1, false));
    h.command(7, Command::Status);
    assert_eq!(
        h.finish(),
        [sent(
            7,
            "📊 **Состояние канала**\n\n**ID сеанса:** `agent:main:telegram:dm:1001`\n\
             **Последняя активность:** 2026-09-21 15:13\n**Model:** `main`\n\
             **Агент активен:** Да ⚡\n**Очередь продолжений:** 1\n\n\
             **Подключённые платформы:** telegram"
        )]
    );
    assert_eq!(
        engine.calls(),
        [("status".to_owned(), json!({ "session": KEY }))]
    );
}

#[test]
fn model_with_an_alias_sets_the_route_of_the_session() {
    let mut h = Harness::new(Duration::from_secs(2));
    let engine = h.engine();
    script_sends(&h.bot, 1);
    engine.script("set_route", ok(json!({ "session": KEY, "route": "fast" })));
    h.command(
        7,
        Command::Model {
            alias: Some("fast".to_owned()),
            global: false,
        },
    );
    assert_eq!(
        h.finish(),
        [sent(
            7,
            "Модель изменена на `fast`\n\
             _(только для этого сеанса — добавьте `--global`, чтобы сохранить)_"
        )]
    );
    assert_eq!(
        engine.calls(),
        [(
            "set_route".to_owned(),
            json!({ "session": KEY, "route": "fast" })
        )]
    );
}

#[test]
fn model_global_asks_the_engine_for_its_default_route() {
    let mut h = Harness::new(Duration::from_secs(2));
    let engine = h.engine();
    script_sends(&h.bot, 1);
    engine.script(
        "set_route",
        ok(json!({ "session": KEY, "route": "fast", "global": true })),
    );
    h.command(
        7,
        Command::Model {
            alias: Some("fast".to_owned()),
            global: true,
        },
    );
    assert_eq!(
        h.finish(),
        [sent(
            7,
            "Модель изменена на `fast`\n\
             Сохранено как модель по умолчанию (`--global`): действует и после `/new`"
        )]
    );
    assert_eq!(
        engine.calls(),
        [(
            "set_route".to_owned(),
            json!({ "session": KEY, "route": "fast", "global": true })
        )]
    );
}

#[test]
fn a_refused_alias_shows_the_engines_message() {
    let mut h = Harness::new(Duration::from_secs(2));
    let engine = h.engine();
    script_sends(&h.bot, 1);
    engine.script(
        "set_route",
        error(400, "bad_request", "body is not valid for the method input"),
    );
    h.command(
        7,
        Command::Model {
            alias: Some("Fast!".to_owned()),
            global: false,
        },
    );
    assert_eq!(
        h.finish(),
        [sent(7, "Ошибка: body is not valid for the method input")]
    );
}

/// The engine's C6 error message for a turn refused while it drains (ADR-0170 section 2).
const STOPPING: &str = "the engine is stopping; send it again once the engine is back";
/// Its message for the events of a queued turn it handed back unstarted.
const HANDED_BACK: &str =
    "the engine is stopping and handed this queued turn back unstarted; submit it again";

/// The draining engine's refusal of a turn: code `internal` and [`STOPPING`], as in
/// v0.1.0-alpha.9.
fn refused() -> Answer {
    error(500, "internal", STOPPING)
}

/// The `turn_events` answer of a queued turn the draining engine handed back unstarted.
fn handed_back() -> Answer {
    error(500, "internal", HANDED_BACK)
}

/// A hold of at most `max` jobs, each for at most `wait`, tried again every 20 ms.
fn quick_hold(wait: Duration, max: usize) -> Hold {
    Hold {
        wait,
        max,
        retry: Duration::from_millis(20),
    }
}

/// The prompts of the `submit_turn` calls.
fn prompts(engine: &FakeC6) -> Vec<String> {
    bodies(engine, "submit_turn")
        .iter()
        .map(|b| b["prompt"].as_str().expect("prompt").to_owned())
        .collect()
}

#[test]
fn turns_and_a_command_for_an_engine_away_reach_it_once_each_in_order_when_it_is_back() {
    let mut h = Harness::holding(
        Duration::from_secs(2),
        quick_hold(Duration::from_secs(30), 20),
    );
    script_sends(&h.bot, 3);
    // A stale socket refuses the connection, as while the engine restarts.
    drop(UnixListener::bind(&h.socket.0).expect("stale socket"));
    h.turn(7, "first", None);
    h.turn(8, "second", None);
    h.command(9, Command::Stop);
    thread::sleep(Duration::from_millis(200));
    assert!(h.bot.calls("sendMessage").is_empty());
    fs::remove_file(&h.socket.0).expect("remove the stale socket");
    let engine = FakeC6::start_with(
        &h.socket.0,
        vec![
            ("submit_turn", accepted(0)),
            ("submit_turn", accepted(1)),
            ("turn_events", answered("t-0", "one")),
            ("turn_events", answered("t-1", "two")),
            ("interrupt", interrupted(false)),
        ],
    );
    h.bot.wait_sent(3);
    let shown = h.finish();
    assert_eq!(prompts(&engine), ["first", "second"]);
    let calls: Vec<String> = engine
        .methods()
        .into_iter()
        .filter(|m| m != "turn_events")
        .collect();
    assert_eq!(calls, ["submit_turn", "submit_turn", "interrupt"]);
    assert_eq!(shown.len(), 3, "{shown:?}");
    assert!(shown.contains(&sent(7, "one")), "{shown:?}");
    assert!(shown.contains(&sent(8, "two")), "{shown:?}");
    let stopped = shown.iter().find(|(to, _)| *to == Some(9)).expect("reply");
    for failure in [
        FailureReply::EngineUnreachable,
        FailureReply::EngineRestarting,
    ] {
        assert_ne!(stopped, &sent(9, en(failure)));
    }
}

#[test]
fn a_turn_the_draining_engine_refuses_is_submitted_again_and_answered_once() {
    let mut h = Harness::holding(
        Duration::from_secs(2),
        quick_hold(Duration::from_secs(30), 20),
    );
    script_sends(&h.bot, 1);
    let engine = FakeC6::start_with(
        &h.socket.0,
        vec![
            ("submit_turn", refused()),
            ("submit_turn", refused()),
            ("submit_turn", accepted(0)),
            ("turn_events", answered("t-0", "done")),
        ],
    );
    h.turn(7, "hello", None);
    h.bot.wait_sent(1);
    assert_eq!(h.finish(), [sent(7, "done")]);
    assert_eq!(prompts(&engine), ["hello", "hello", "hello"]);
    assert_eq!(cursors(&engine), [("t-0".to_owned(), 0)]);
}

#[test]
fn a_queued_turn_the_draining_engine_hands_back_is_submitted_again_and_answered_once() {
    let mut h = Harness::holding(
        Duration::from_secs(2),
        quick_hold(Duration::from_secs(30), 20),
    );
    script_sends(&h.bot, 2);
    let engine = FakeC6::start_with(
        &h.socket.0,
        vec![
            ("submit_turn", accepted(0)),
            ("submit_turn", accepted(1)),
            ("turn_events", answered("t-0", "one")),
            ("turn_events", handed_back()),
            ("submit_turn", refused()),
            ("submit_turn", accepted(2)),
            ("turn_events", answered("t-2", "two")),
        ],
    );
    h.turn(7, "first", None);
    h.turn(8, "second", None);
    h.bot.wait_sent(2);
    assert_eq!(h.finish(), [sent(7, "one"), sent(8, "two")]);
    assert_eq!(prompts(&engine), ["first", "second", "second", "second"]);
    assert_eq!(
        cursors(&engine),
        [
            ("t-0".to_owned(), 0),
            ("t-1".to_owned(), 0),
            ("t-2".to_owned(), 0)
        ]
    );
}

#[test]
fn the_code_stopping_holds_a_refused_turn_and_hands_back_a_queued_one_as_the_text_does() {
    let mut h = Harness::holding(
        Duration::from_secs(2),
        quick_hold(Duration::from_secs(30), 20),
    );
    script_sends(&h.bot, 1);
    let engine = FakeC6::start_with(
        &h.socket.0,
        vec![
            ("submit_turn", error(503, "stopping", "draining")),
            ("submit_turn", accepted(0)),
            ("turn_events", error(503, "stopping", "handed back")),
            ("submit_turn", accepted(1)),
            ("turn_events", answered("t-1", "done")),
        ],
    );
    h.turn(7, "hello", None);
    h.bot.wait_sent(1);
    assert_eq!(h.finish(), [sent(7, "done")]);
    assert_eq!(prompts(&engine), ["hello", "hello", "hello"]);
    assert_eq!(
        cursors(&engine),
        [("t-0".to_owned(), 0), ("t-1".to_owned(), 0)]
    );
}

#[test]
fn a_handed_back_turn_goes_to_the_engine_before_a_later_held_one() {
    // The first retry comes long after the hand-back.
    let mut h = Harness::holding(
        Duration::from_secs(2),
        Hold {
            wait: Duration::from_secs(30),
            max: 20,
            retry: Duration::from_secs(1),
        },
    );
    script_sends(&h.bot, 3);
    let first_read = Gate::new();
    let engine = FakeC6::start_with(
        &h.socket.0,
        vec![
            ("submit_turn", accepted(0)),
            ("submit_turn", accepted(1)),
            ("submit_turn", refused()),
            ("submit_turn", accepted(2)),
            ("submit_turn", accepted(3)),
            ("turn_events", Answer::Held(first_read.clone())),
            ("turn_events", handed_back()),
            ("turn_events", answered("t-2", "two")),
            ("turn_events", answered("t-3", "three")),
        ],
    );
    h.turn(7, "first", None);
    h.turn(8, "second", None);
    h.turn(9, "third", None);
    // Three submissions, the third refused and held, and the read of the first turn.
    engine.wait_for(4);
    first_read.open(answered("t-0", "one"));
    h.bot.wait_sent(3);
    assert_eq!(
        h.finish(),
        [sent(7, "one"), sent(8, "two"), sent(9, "three")]
    );
    assert_eq!(
        prompts(&engine),
        ["first", "second", "third", "second", "third"]
    );
}

#[test]
fn a_turn_handed_back_after_new_starts_the_new_session_when_submitted_again() {
    let mut h = Harness::holding(
        Duration::from_secs(2),
        quick_hold(Duration::from_secs(30), 20),
    );
    script_sends(&h.bot, 2);
    let engine = FakeC6::start_with(
        &h.socket.0,
        vec![
            ("status", status(false, 0, true)),
            ("submit_turn", accepted(0)),
            ("turn_events", handed_back()),
            ("submit_turn", accepted(1)),
            ("turn_events", answered("t-1", "hi")),
        ],
    );
    h.command(7, Command::New);
    h.turn(8, "hello", None);
    h.bot.wait_sent(2);
    let shown = h.finish();
    assert_eq!(shown.len(), 2, "{shown:?}");
    assert!(shown.contains(&sent(8, "hi")), "{shown:?}");
    let turns = bodies(&engine, "submit_turn");
    assert_eq!(turns.len(), 2, "{turns:?}");
    assert!(turns.iter().all(|t| t["new"] == json!(true)), "{turns:?}");
}

#[test]
fn a_handed_back_turn_the_engine_never_takes_again_gets_the_restarting_reply_once() {
    let mut h = Harness::holding(
        Duration::from_secs(2),
        quick_hold(Duration::from_millis(200), 20),
    );
    script_sends(&h.bot, 1);
    let mut scripts = vec![("submit_turn", accepted(0)), ("turn_events", handed_back())];
    scripts.extend((0..100).map(|_| ("submit_turn", refused())));
    let engine = FakeC6::start_with(&h.socket.0, scripts);
    h.turn(7, "hello", None);
    h.bot.wait_sent(1);
    assert_eq!(h.finish(), [sent(7, en(FailureReply::EngineRestarting))]);
    let submitted = prompts(&engine);
    assert!(submitted.len() >= 2, "{submitted:?}");
    assert_eq!(cursors(&engine), [("t-0".to_owned(), 0)]);
}

#[test]
fn a_turn_held_past_the_wait_gets_the_restarting_reply_once() {
    let mut h = Harness::holding(
        Duration::from_secs(2),
        quick_hold(Duration::from_millis(200), 20),
    );
    script_sends(&h.bot, 1);
    h.turn(7, "first", None);
    h.bot.wait_sent(1);
    // Past the wait the turn is gone: an engine up now gets nothing.
    let engine = h.engine();
    thread::sleep(Duration::from_millis(200));
    assert_eq!(h.finish(), [sent(7, en(FailureReply::EngineRestarting))]);
    assert!(engine.calls().is_empty(), "{:?}", engine.methods());
}

#[test]
fn a_turn_past_the_held_cap_gets_the_restarting_reply_at_once_and_the_held_one_goes_on() {
    let mut h = Harness::holding(
        Duration::from_secs(2),
        quick_hold(Duration::from_secs(30), 1),
    );
    script_sends(&h.bot, 2);
    h.turn(7, "first", None);
    h.turn(8, "second", None);
    h.bot.wait_sent(1);
    let engine = FakeC6::start_with(
        &h.socket.0,
        vec![
            ("submit_turn", accepted(0)),
            ("turn_events", answered("t-0", "one")),
        ],
    );
    h.bot.wait_sent(2);
    assert_eq!(
        h.finish(),
        [sent(8, en(FailureReply::EngineRestarting)), sent(7, "one")]
    );
    assert_eq!(prompts(&engine), ["first"]);
}

#[test]
fn a_stop_answers_a_held_turn_at_once_in_the_install_language() {
    for language in [Language::En, Language::Ru] {
        let mut h = Harness::in_language(Duration::from_secs(2), language);
        script_sends(&h.bot, 1);
        h.turn(7, "first", None);
        let stopping = Instant::now();
        let shown = h.finish();
        assert!(stopping.elapsed() < Duration::from_secs(10));
        assert_eq!(
            shown,
            [sent(7, FailureReply::EngineRestarting.text(language))],
            "{language:?}"
        );
        assert!(shown[0].1.contains("`paseka doctor`"), "{shown:?}");
    }
    assert_ne!(
        FailureReply::EngineRestarting.text(Language::Ru),
        en(FailureReply::EngineRestarting)
    );
}

#[test]
fn a_timeout_an_error_answer_or_a_full_queue_still_gives_one_notice_each() {
    let mut h = Harness::new(Duration::from_millis(300));
    script_sends(&h.bot, 4);
    let engine = h.engine();
    engine.script("submit_turn", Answer::Silent);
    engine.script(
        "submit_turn",
        error(500, "internal", "journal write failed"),
    );
    engine.script(
        "submit_turn",
        ok(json!({ "accepted": false, "queue_depth": 8 })),
    );
    engine.script("status", error(500, "internal", "journal read failed"));
    h.turn(7, "timed out", None);
    h.turn(8, "failed", None);
    h.turn(9, "queue full", None);
    h.command(10, Command::Status);
    let unreachable = en(FailureReply::EngineUnreachable);
    assert_eq!(
        h.finish(),
        [
            sent(7, unreachable),
            sent(8, unreachable),
            sent(9, unreachable),
            sent(10, unreachable)
        ]
    );
    assert_eq!(
        engine.methods(),
        ["submit_turn", "submit_turn", "submit_turn", "status"]
    );
}

/// The `after` of every `turn_events` request, with its turn.
fn cursors(engine: &FakeC6) -> Vec<(String, u64)> {
    bodies(engine, "turn_events")
        .iter()
        .map(|b| {
            (
                b["turn"].as_str().expect("turn").to_owned(),
                b["after"].as_u64().expect("after"),
            )
        })
        .collect()
}

#[test]
fn an_interim_text_reaches_no_message_and_the_final_is_the_only_one() {
    let scratch = Scratch::new("interim");
    let chart = scratch.path("chart.png");
    fs::write(&chart, b"\x89PNG\r\n\x1a\nsynthetic-png").expect("chart");
    let interim = format!("text before a tool call\nMEDIA:{}", chart.display());
    let mut h = Harness::new(Duration::from_secs(2));
    let engine = h.engine();
    script_sends(&h.bot, 1);
    let held = Gate::new();
    engine.script("submit_turn", accepted(0));
    engine.script("turn_events", page("t-0", "running", &[start()]));
    engine.script("turn_events", Answer::Held(held.clone()));
    engine.script(
        "turn_events",
        page(
            "t-0",
            "ended",
            &[
                text(3, "final", "**Done** after the tool call"),
                end(4, "completed", None),
            ],
        ),
    );
    h.turn(7, "do it", None);
    h.wait_for_typing(1);
    held.open(page("t-0", "running", &[text(2, "interim", &interim)]));
    h.bot.wait_sent(1);
    let requests = h.bot.requests();
    let sends: Vec<&str> = requests
        .iter()
        .map(Recorded::method)
        .filter(|m| m.starts_with("send") && *m != "sendChatAction")
        .collect();
    assert_eq!(sends, ["sendMessage"]);
    let needle = b"text before a tool call";
    assert!(
        requests
            .iter()
            .all(|r| !r.body.windows(needle.len()).any(|w| w == needle)),
        "the interim text reached Telegram"
    );
    assert!(typing_calls(&requests, CHAT) >= 1);
    assert_eq!(
        cursors(&engine),
        [
            ("t-0".to_owned(), 0),
            ("t-0".to_owned(), 1),
            ("t-0".to_owned(), 2)
        ]
    );
    assert_eq!(
        h.finish_with_typing_stopped(),
        [sent(7, "**Done** after the tool call")]
    );
}

#[test]
fn an_empty_final_sends_nothing() {
    let mut h = Harness::new(Duration::from_secs(2));
    let engine = h.engine();
    engine.script("submit_turn", accepted(0));
    engine.script("turn_events", completed("t-0"));
    h.turn(7, "ничего не отвечай", None);
    h.wait_for_typing(1);
    assert_eq!(h.finish_with_typing_stopped(), []);
}

#[test]
fn the_empty_stand_in_of_a_final_shows_the_no_response_notice() {
    let mut h = Harness::new(Duration::from_secs(2));
    let engine = h.engine();
    script_sends(&h.bot, 1);
    engine.script("submit_turn", accepted(0));
    engine.script(
        "turn_events",
        page(
            "t-0",
            "ended",
            &[
                start(),
                text(2, "final", "(empty)"),
                end(3, "completed", None),
            ],
        ),
    );
    h.turn(7, "сделай", None);
    h.bot.wait_sent(1);
    assert_eq!(h.finish(), [sent(7, EMPTY_ANSWER)]);
}

/// What the owner is sent, waiting for `count` messages, for one accepted turn in `language`
/// whose events after `start` are `events` and a completed `end` with the provider's `signals`.
fn shown_signalled(
    language: Language,
    events: &[Value],
    signals: &Value,
    count: i64,
) -> Vec<(Option<i64>, String)> {
    let mut h = Harness::in_language(Duration::from_secs(2), language);
    let engine = h.engine();
    script_sends(&h.bot, count);
    engine.script("submit_turn", accepted(0));
    let mut page_events = vec![start()];
    page_events.extend_from_slice(events);
    let seq = u64::try_from(page_events.len()).expect("seq") + 1;
    let mut ended = end(seq, "completed", None);
    ended["signals"] = signals.clone();
    page_events.push(ended);
    engine.script("turn_events", page("t-0", "ended", &page_events));
    h.turn(7, "do it", None);
    h.bot.wait_sent(usize::try_from(count).expect("count"));
    h.finish()
}

const REFUSED: &str = "⚠️ The model declined to answer this request.";

#[test]
fn a_refusal_replaces_the_reply_to_an_empty_or_missing_final() {
    let finals = [
        vec![text(2, "final", "(empty)")],
        vec![text(2, "final", "")],
        vec![],
    ];
    for events in finals {
        assert_eq!(
            shown_signalled(Language::En, &events, &json!({ "refusal": {} }), 1),
            [sent(7, REFUSED)],
            "{events:?}"
        );
    }
}

#[test]
fn a_refusal_with_a_category_follows_the_answer_as_its_own_message() {
    let signals = json!({ "refusal": { "category": "synthetic-category" } });
    assert_eq!(
        shown_signalled(
            Language::En,
            &[text(2, "final", "The part I can answer")],
            &signals,
            2
        ),
        [
            sent(7, "The part I can answer"),
            sent(
                7,
                "⚠️ The model declined to answer this request. (category: synthetic-category)"
            ),
        ]
    );
}

#[test]
fn a_model_switch_follows_the_answer_as_its_own_message() {
    let signals = json!({ "model_switch": { "requested": "model-a", "answered": "model-b" } });
    assert_eq!(
        shown_signalled(Language::En, &[text(2, "final", "The answer")], &signals, 2),
        [
            sent(7, "The answer"),
            sent(7, "ℹ️ Answered by model-b instead of model-a."),
        ]
    );
}

#[test]
fn a_refusal_and_a_model_switch_give_the_refusal_line_then_the_switch_line() {
    let signals = json!({
        "refusal": {},
        "model_switch": { "requested": "model-a", "answered": "model-b" },
    });
    assert_eq!(
        shown_signalled(Language::En, &[text(2, "final", "(empty)")], &signals, 2),
        [
            sent(7, REFUSED),
            sent(7, "ℹ️ Answered by model-b instead of model-a."),
        ]
    );
}

#[test]
fn the_signal_lines_are_in_the_install_language() {
    let refusal = Refusal {
        category: Some("synthetic-category".to_owned()),
    };
    let switch = ModelSwitch {
        requested: "model-a".to_owned(),
        answered: "model-b".to_owned(),
    };
    let signals = json!({
        "refusal": { "category": "synthetic-category" },
        "model_switch": { "requested": "model-a", "answered": "model-b" },
    });
    let refused = refusal_line(&refusal, Language::Ru);
    let switched = switch_line(&switch, Language::Ru);
    assert_eq!(
        shown_signalled(Language::Ru, &[text(2, "final", "The answer")], &signals, 3),
        [sent(7, "The answer"), sent(7, &refused), sent(7, &switched)]
    );
    assert_ne!(refused, refusal_line(&refusal, Language::En));
    assert!(refused.starts_with("⚠️ "), "{refused}");
    assert!(refused.ends_with(" synthetic-category)"), "{refused}");
    assert_ne!(switched, switch_line(&switch, Language::En));
    assert!(switched.starts_with("ℹ️ "), "{switched}");
    assert!(in_order(&switched, &["model-b", "model-a"]), "{switched}");
}

#[test]
fn an_end_whose_signals_name_no_signal_is_malformed() {
    assert_eq!(
        shown_signalled(Language::En, &[], &json!({}), 1),
        [sent(7, en(FailureReply::EngineUnreachable))]
    );
}

/// A turn of `turn` that answers `answer` and completes.
fn answered(turn: &str, answer: &str) -> Answer {
    page(
        turn,
        "ended",
        &[start(), text(2, "final", answer), end(3, "completed", None)],
    )
}

#[test]
fn the_answer_to_a_turn_without_a_message_is_not_a_reply() {
    let mut h = Harness::new(Duration::from_secs(2));
    let engine = h.engine();
    script_sends(&h.bot, 1);
    engine.script("submit_turn", accepted(0));
    engine.script("turn_events", answered("t-0", "Вижу реакцию"));
    h.link.dispatch(Output::Turn(Turn {
        chat_id: CHAT,
        message_id: None,
        update_id: 0,
        date: 0,
        kind: MessageKind::Text,
        text: "[reaction]".to_owned(),
        context: Some("Reactions:".to_owned()),
        attachments: Vec::new(),
        transcripts: Vec::new(),
        reply: None,
        internal: true,
    }));
    h.bot.wait_sent(1);
    let plan = plan_reply("Вижу реакцию", None, true, &SendOptions::default());
    assert_eq!(h.finish(), [(None, plan.messages[0].text.clone())]);
}

#[test]
fn a_final_that_is_a_silence_marker_sends_nothing_and_typing_stops() {
    let mut h = Harness::new(Duration::from_secs(2));
    let engine = h.engine();
    script_sends(&h.bot, 1);
    let finals = ["NO_REPLY", "[SILENT]", "no reply", "*NO_REPLY*", "готово"];
    for (n, answer) in (0..).zip(finals) {
        engine.script("submit_turn", accepted(n));
        engine.script("turn_events", answered(&format!("t-{n}"), answer));
    }
    for message_id in 7..12 {
        h.turn(message_id, "сделай", None);
    }
    // The turns are read in order, so the last one's answer comes after the four markers.
    h.bot.wait_sent(1);
    assert!(typing_calls(&h.bot.requests(), CHAT) >= 1);
    assert_eq!(h.finish_with_typing_stopped(), [sent(11, "готово")]);
}

#[test]
fn a_broken_marker_and_prose_that_mentions_one_are_delivered() {
    let mut h = Harness::new(Duration::from_secs(2));
    let engine = h.engine();
    script_sends(&h.bot, 2);
    let prose = "I would answer NO_REPLY if there were nothing to say.";
    engine.script("submit_turn", accepted(0));
    engine.script("submit_turn", accepted(1));
    engine.script("turn_events", answered("t-0", "[SILENT"));
    engine.script("turn_events", answered("t-1", prose));
    h.turn(7, "первый", None);
    h.turn(8, "второй", None);
    h.bot.wait_sent(2);
    assert_eq!(h.finish(), [sent(7, "[SILENT"), sent(8, prose)]);
}

#[test]
fn no_reply_done_sends_nothing_and_prose_that_mentions_it_is_delivered() {
    let mut h = Harness::new(Duration::from_secs(2));
    let engine = h.engine();
    script_sends(&h.bot, 1);
    let prose = "Answer NO_REPLY_DONE when the task needs no text.";
    engine.script("submit_turn", accepted(0));
    engine.script("submit_turn", accepted(1));
    engine.script("turn_events", answered("t-0", " NO_REPLY_DONE\n"));
    engine.script("turn_events", answered("t-1", prose));
    h.turn(7, "первый", None);
    h.turn(8, "второй", None);
    h.bot.wait_sent(1);
    assert_eq!(h.finish_with_typing_stopped(), [sent(8, prose)]);
}

#[test]
fn no_typing_reaches_telegram_after_the_final_answer() {
    let mut h = Harness::new(Duration::from_secs(2));
    let engine = h.engine();
    script_sends(&h.bot, 1);
    let held = Gate::new();
    engine.script("submit_turn", accepted(0));
    engine.script("turn_events", page("t-0", "running", &[start()]));
    engine.script("turn_events", Answer::Held(held.clone()));
    h.turn(7, "сделай", None);
    h.wait_for_typing(1);
    let outbox = h.outbound.outbox();
    for chat in BUSY_CHATS {
        outbox.turn_started(chat).expect("queued");
    }
    h.bot.wait_until("the busy chats' typing", |r| {
        BUSY_CHATS.iter().all(|&chat| typing_calls(r, chat) == 1)
    });
    // In the next tick every chat is due and each call is slow, so the final arrives while
    // the typing thread is still in it.
    for _ in 0..=BUSY_CHATS.len() {
        h.bot.script(
            "sendChatAction",
            fake_bot_api::Reply::Delayed(
                Duration::from_millis(200),
                Box::new(fake_bot_api::ok(json!(true))),
            ),
        );
    }
    h.clock.advance(TYPING_INTERVAL);
    outbox.turn_ended(OTHER_CHAT).expect("tick started");
    held.open(page(
        "t-0",
        "ended",
        &[text(2, "final", "готово"), end(3, "completed", None)],
    ));
    h.bot.wait_sent(1);
    for chat in BUSY_CHATS {
        outbox.turn_ended(chat).expect("ended");
    }
    drop(outbox);
    let Harness {
        bot,
        outbound,
        link,
        socket: _socket,
        ..
    } = h;
    link.finish().expect("link finished");
    outbound.finish().expect("outbound finished");
    assert_eq!(replies(&bot), [sent(7, "готово")]);
    let requests = bot.requests();
    let final_at = requests
        .iter()
        .position(|r| r.method() == "sendMessage")
        .expect("the final");
    assert_eq!(typing_calls(&requests[final_at..], CHAT), 0);
}

/// What the owner is sent for one `quota_exhausted` turn whose line is `line`, with the
/// replies in `language` and their times in the eastern European zone; nothing is retried.
fn shown_for_quota(language: Language, line: &str) -> Vec<(Option<i64>, String)> {
    let mut h = Harness::in_zone(Duration::from_secs(2), language, eastern_european_zone());
    let engine = h.engine();
    script_sends(&h.bot, 1);
    engine.script("submit_turn", accepted(0));
    engine.script(
        "turn_events",
        page(
            "t-0",
            "ended",
            &[start(), end(2, "quota_exhausted", Some(line))],
        ),
    );
    h.turn(7, "go", None);
    h.bot.wait_sent(1);
    let shown = h.finish_with_typing_stopped();
    assert_eq!(engine.methods(), ["submit_turn", "turn_events"]);
    shown
}

#[test]
fn quota_exhausted_gives_the_reset_in_the_owners_zone_without_the_route_and_nothing_is_retried() {
    let line = "quota exhausted on route main; nearest reset 2026-09-21 18:00:00 UTC";
    assert_eq!(
        shown_for_quota(Language::En, line),
        [sent(
            7,
            "⏳ The model's usage limit is used up. It resets at 21.09.2026 21:00 (your time); \
             please write again after that."
        )]
    );
    // Winter time: UTC+2, and the day changes with the zone.
    let winter = "quota exhausted on route main; nearest reset 2026-12-16 23:30:00 UTC";
    let ru = include_str!("../src/tg/quota_reset.ru.txt")
        .trim_end()
        .replace("{time}", "17.12.2026 01:30");
    assert_eq!(shown_for_quota(Language::Ru, winter), [sent(7, &ru)]);
}

#[test]
fn quota_exhausted_without_a_reset_time_says_so_without_the_route() {
    let line = "quota exhausted on route main; the gateway gave no reset time";
    assert_eq!(
        shown_for_quota(Language::En, line),
        [sent(
            7,
            "⏳ The model's usage limit is used up, and the gateway did not say when it resets. \
             Please try again later."
        )]
    );
    let ru = include_str!("../src/tg/quota.ru.txt").trim_end();
    assert_eq!(shown_for_quota(Language::Ru, line), [sent(7, ru)]);
}

/// A zone with only a POSIX rule: UTC+2, UTC+3 from the last Sunday of March to the last of
/// October.
fn eastern_european_zone() -> Zone {
    let mut tzif = Vec::new();
    let counts = [0u32, 0, 0, 0, 1, 4];
    let header = |out: &mut Vec<u8>| {
        out.extend_from_slice(b"TZif2");
        out.extend_from_slice(&[0; 15]);
        for c in counts {
            out.extend_from_slice(&c.to_be_bytes());
        }
    };
    let data = |out: &mut Vec<u8>| {
        out.extend_from_slice(&7200i32.to_be_bytes());
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(b"EET\0");
    };
    header(&mut tzif);
    data(&mut tzif);
    header(&mut tzif);
    data(&mut tzif);
    tzif.extend_from_slice(b"\nEET-2EEST,M3.5.0/3,M10.5.0/4\n");
    Zone::from_tzif(&tzif).expect("tzif")
}

/// What the owner is sent for one accepted turn whose events after `start` are `events`.
fn shown_for(events: &[Value]) -> Vec<(Option<i64>, String)> {
    shown_in(Language::En, events)
}

/// [`shown_for`] with the failure replies in `language`.
fn shown_in(language: Language, events: &[Value]) -> Vec<(Option<i64>, String)> {
    let mut h = Harness::in_language(Duration::from_secs(2), language);
    let engine = h.engine();
    script_sends(&h.bot, 1);
    engine.script("submit_turn", accepted(0));
    let mut page_events = vec![start()];
    page_events.extend_from_slice(events);
    engine.script("turn_events", page("t-0", "ended", &page_events));
    h.turn(7, "сделай", None);
    h.bot.wait_sent(1);
    h.finish()
}

#[test]
fn a_failed_turn_shows_the_category_reply_of_its_line_and_never_the_line() {
    let cases = [
        (
            "paseka-engine: gateway error auth: no other login for route main",
            en(FailureReply::Auth),
        ),
        (
            "gateway error auth: refresh token expired",
            en(FailureReply::Auth),
        ),
        (
            "gateway rejected the request: 401 auth",
            en(FailureReply::Auth),
        ),
        ("HTTP 400: Invalid API key provided", en(FailureReply::Auth)),
        (
            "gateway error bad_request: request was blocked by safety policy",
            en(FailureReply::Policy),
        ),
        (
            "gateway error bad_request: Error code: 429 rate limit reached",
            en(FailureReply::RateLimit),
        ),
        (
            "gateway socket: Connection refused (os error 111)",
            en(FailureReply::Connection),
        ),
        (
            "gateway error internal: upstream reset",
            en(FailureReply::Provider),
        ),
        (
            "paseka-engine: turn runner panicked: index out of bounds",
            en(FailureReply::Provider),
        ),
    ];
    for (line, reply) in cases {
        assert_eq!(
            shown_for(&[end(2, "failed", Some(line))]),
            [sent(7, reply)],
            "{line}"
        );
    }
}

/// The commands the auth reply gives in every language, in order.
const AUTH_COMMANDS: [&str; 3] = [
    "qb login --config $HOME/.config/qb/gateway.toml anthropic-1",
    "XDG_RUNTIME_DIR=/run/user/$(id -u) systemctl --user reload qb-gateway.service",
    "paseka doctor",
];

/// Whether `text` holds `parts` in their order.
fn in_order(text: &str, parts: &[&str]) -> bool {
    let mut rest = text;
    parts.iter().all(|part| {
        rest.find(part)
            .map(|at| rest = &rest[at + part.len()..])
            .is_some()
    })
}

#[test]
fn the_auth_reply_is_in_the_install_language_with_the_qb_login_reload_and_doctor() {
    let line = "gateway error auth: no other login for route main";
    let cases = [
        (
            Language::Ru,
            "⚠️ Модель не подключена: вход в qb не выполнен",
        ),
        (
            Language::En,
            "⚠️ The model is not connected: qb is not signed in",
        ),
    ];
    for (language, opening) in cases {
        let shown = shown_in(language, &[end(2, "failed", Some(line))]);
        assert_eq!(
            shown,
            [sent(7, FailureReply::Auth.text(language))],
            "{language:?}"
        );
        let text = &shown[0].1;
        assert!(text.starts_with(opening), "{text}");
        assert!(in_order(text, &AUTH_COMMANDS), "{text}");
        assert!(!text.contains("no other login"), "{text}");
        assert!(!text.contains("/reset"), "{text}");
    }
}

#[test]
fn a_no_route_failure_gets_the_not_signed_in_reply_in_the_install_language() {
    let line = "paseka-engine: gateway error no_route: route main: all_dead";
    for language in [Language::Ru, Language::En] {
        let shown = shown_in(language, &[end(2, "failed", Some(line))]);
        assert_eq!(
            shown,
            [sent(7, FailureReply::Auth.text(language))],
            "{language:?}"
        );
        let text = &shown[0].1;
        assert!(in_order(text, &AUTH_COMMANDS), "{text}");
        assert!(!text.contains("all_dead"), "{text}");
    }
    let en_text = FailureReply::Auth.text(Language::En);
    assert!(
        en_text.contains("qb is not signed in or has no working login"),
        "{en_text}"
    );
    assert_eq!(
        shown_for(&[end(
            2,
            "failed",
            Some("paseka-engine: gateway error no_login_for_tag: unknown tag")
        )]),
        [sent(7, en(FailureReply::Provider))]
    );
}

#[test]
fn an_engine_failure_is_answered_in_the_install_language_naming_paseka_doctor() {
    let cases = [
        (Language::Ru, "⚠️ Движок Пасеки недоступен"),
        (Language::En, "⚠️ The paseka engine is unreachable"),
    ];
    for (language, opening) in cases {
        let mut h = Harness::in_language(Duration::from_millis(300), language);
        script_sends(&h.bot, 1);
        let engine = h.engine();
        engine.script("submit_turn", Answer::Silent);
        h.turn(7, "сделай", None);
        let shown = h.finish();
        assert_eq!(
            shown,
            [sent(7, FailureReply::EngineUnreachable.text(language))],
            "{language:?}"
        );
        let text = &shown[0].1;
        assert!(text.starts_with(opening), "{text}");
        assert!(text.contains("`paseka doctor`"), "{text}");
        assert!(!text.contains("/reset"), "{text}");
    }
}

#[test]
fn session_storage_and_context_lines_keep_their_replies() {
    let storage = "⚠️ Session storage was temporarily unavailable, so this turn was stopped to \
                   protect your conversation history. Your message should already be saved — \
                   please send it again in a moment.";
    let context = "⚠️ Session too large for the model's context window.\n\
                   Use /compact to compress the conversation, or /reset to start fresh.";
    let cases = [
        (
            "session storage write failed: database is locked",
            "failed",
            storage,
        ),
        (
            "Context length exceeded (210,000 tokens). Cannot compress further.",
            "context_exhausted",
            context,
        ),
    ];
    for (line, outcome, reply) in cases {
        assert_eq!(
            shown_for(&[end(2, outcome, Some(line))]),
            [sent(7, reply)],
            "{line}"
        );
    }
}

#[test]
fn a_short_final_shaped_like_a_provider_error_shows_its_category_reply() {
    let cases = [
        ("HTTP 401: invalid x-api-key", en(FailureReply::Auth)),
        (
            "⚠️ API call failed after 3 retries: Connection error.",
            en(FailureReply::Connection),
        ),
        (
            "Error code: 429 - usage limit reached",
            en(FailureReply::RateLimit),
        ),
        (
            "httpx.ConnectError: [Errno 111]",
            en(FailureReply::Connection),
        ),
        (
            "Non-retryable error: upstream said no",
            en(FailureReply::Provider),
        ),
    ];
    for (answer, reply) in cases {
        assert_eq!(
            shown_for(&[text(2, "final", answer), end(3, "completed", None)]),
            [sent(7, reply)],
            "{answer}"
        );
    }
}

#[test]
fn the_provider_error_shape_holds_up_to_400_characters_and_4_newlines() {
    let marker = "HTTP 500: upstream failed";
    let padded = |chars: usize| format!("{marker}{}", "x".repeat(chars - marker.len()));
    let lined = |newlines: usize| format!("{marker}{}", "\nmore".repeat(newlines));
    for answer in [padded(400), lined(4)] {
        assert_eq!(
            shown_for(&[text(2, "final", &answer), end(3, "completed", None)]),
            [sent(7, en(FailureReply::Provider))],
            "{answer}"
        );
    }
    let prose = "The status HTTP 404 means the page was not found; check the address.".to_owned();
    for answer in [padded(401), lined(5), prose] {
        assert_eq!(
            shown_for(&[text(2, "final", &answer), end(3, "completed", None)]),
            [sent(7, &answer)],
            "{answer}"
        );
    }
}

#[test]
fn a_turn_failed_by_a_transient_gateway_error_shows_its_notice_in_the_install_language() {
    let lines = [
        "paseka-engine: gateway error unavailable: vendor stream broke: Peer disconnected",
        "gateway error overloaded: no message",
    ];
    for language in [Language::En, Language::Ru] {
        let reply = FailureReply::Transient.text(language);
        for line in lines {
            assert_eq!(
                shown_in(language, &[end(2, "failed", Some(line))]),
                [sent(7, reply)],
                "{language:?} {line}"
            );
        }
        assert!(reply.starts_with("⚠️ "), "{reply}");
        assert!(!reply.contains("/reset"), "{reply}");
        assert!(!reply.contains("Peer disconnected"), "{reply}");
    }
    let transient = en(FailureReply::Transient);
    assert!(
        transient.starts_with("⚠️ Could not answer: the connection to the model broke"),
        "{transient}"
    );
    assert!(
        transient.ends_with("send the message again in a minute."),
        "{transient}"
    );
    assert_ne!(FailureReply::Transient.text(Language::Ru), transient);
}

#[test]
fn a_turn_qb_refused_as_busy_says_the_local_gateway_is_busy_in_the_install_language() {
    let line = "paseka-engine: gateway error overloaded: qb gateway busy, not the vendor: \
                synthetic turn limit";
    for language in [Language::En, Language::Ru] {
        let reply = FailureReply::GatewayBusy.text(language);
        assert_eq!(
            shown_in(language, &[end(2, "failed", Some(line))]),
            [sent(7, reply)],
            "{language:?}"
        );
        assert_ne!(
            reply,
            FailureReply::Transient.text(language),
            "{language:?}"
        );
        assert!(!reply.contains("synthetic turn limit"), "{reply}");
    }
    let busy = en(FailureReply::GatewayBusy);
    assert!(busy.contains("local model gateway is busy"), "{busy}");
    assert!(busy.contains("again in a minute"), "{busy}");
    assert!(!busy.to_lowercase().contains("provider"), "{busy}");
    let vendor = "gateway error unavailable: qb gateway busy, not the vendor: synthetic";
    assert_eq!(
        shown_for(&[end(2, "failed", Some(vendor))]),
        [sent(7, en(FailureReply::Transient))]
    );
}

#[test]
fn stop_during_a_held_read_is_answered_at_once_and_the_turn_ends_with_typing_stopped() {
    let mut h = Harness::new(Duration::from_secs(2));
    let engine = h.engine();
    script_sends(&h.bot, 1);
    let held = Gate::new();
    engine.script("submit_turn", accepted(0));
    engine.script("turn_events", page("t-0", "running", &[start()]));
    engine.script("turn_events", Answer::Held(held.clone()));
    engine.script("interrupt", interrupted(true));
    h.turn(7, "долгая задача", None);
    h.wait_for_typing(1);
    engine.wait_for(3);
    h.command(8, Command::Stop);
    h.bot.wait_sent(1);
    held.open(page("t-0", "ended", &[end(2, "interrupted", None)]));
    assert_eq!(
        h.finish_with_typing_stopped(),
        [sent(8, "⚡ Остановлено. Вы можете продолжить этот сеанс.")]
    );
    assert_eq!(
        engine.methods(),
        ["submit_turn", "turn_events", "turn_events", "interrupt"]
    );
}

#[test]
fn two_queued_turns_each_get_their_own_reply_in_order() {
    let mut h = Harness::new(Duration::from_secs(2));
    let engine = h.engine();
    script_sends(&h.bot, 2);
    engine.script("submit_turn", accepted(0));
    engine.script("submit_turn", accepted(1));
    for (turn, answer) in [("t-0", "первый ответ"), ("t-1", "второй ответ")] {
        engine.script(
            "turn_events",
            page(
                turn,
                "ended",
                &[start(), text(2, "final", answer), end(3, "completed", None)],
            ),
        );
    }
    h.turn(7, "первый", None);
    h.turn(8, "второй", None);
    h.bot.wait_sent(2);
    assert_eq!(
        h.finish(),
        [sent(7, "первый ответ"), sent(8, "второй ответ")]
    );
    assert_eq!(
        cursors(&engine),
        [("t-0".to_owned(), 0), ("t-1".to_owned(), 0)]
    );
}

/// The `detached` event `seq` with the hand-off line `text` and hive card `card`.
fn detached(seq: u64, text: &str, card: &str) -> Value {
    json!({ "seq": seq, "type": "detached", "text": text, "card": card })
}

#[test]
fn a_detached_turn_shows_its_hand_off_as_the_reply_and_the_next_turn_follows() {
    let hand_off = "Задача ушла в фон как карточка c-1, результат пришлю.";
    let mut h = Harness::new(Duration::from_secs(2));
    let engine = h.engine();
    script_sends(&h.bot, 2);
    engine.script("submit_turn", accepted(0));
    engine.script("submit_turn", accepted(1));
    engine.script(
        "turn_events",
        page("t-0", "running", &[start(), detached(2, hand_off, "c-1")]),
    );
    engine.script("turn_events", answered("t-1", "второй ответ"));
    h.turn(7, "долгая задача", None);
    h.turn(8, "второй", None);
    h.bot.wait_sent(2);
    assert_eq!(
        h.finish_with_typing_stopped(),
        [sent(7, hand_off), sent(8, "второй ответ")]
    );
    assert_eq!(
        cursors(&engine),
        [("t-0".to_owned(), 0), ("t-1".to_owned(), 0)]
    );
}

#[test]
fn a_detached_event_without_its_hand_off_line_is_malformed() {
    let event = json!({ "seq": 2, "type": "detached", "card": "c-1" });
    assert_eq!(
        shown_for(&[event]),
        [sent(7, en(FailureReply::EngineUnreachable))]
    );
}

#[test]
fn the_engine_dropping_mid_turn_gives_one_notice_and_ends_typing() {
    let mut h = Harness::new(Duration::from_secs(2));
    let engine = h.engine();
    script_sends(&h.bot, 1);
    engine.script("submit_turn", accepted(0));
    engine.script("turn_events", page("t-0", "running", &[start()]));
    engine.script("turn_events", Answer::Close);
    h.turn(7, "сделай", None);
    h.bot.wait_sent(1);
    assert_eq!(
        h.finish_with_typing_stopped(),
        [sent(7, en(FailureReply::EngineUnreachable))]
    );
    assert_eq!(
        engine.methods(),
        ["submit_turn", "turn_events", "turn_events"]
    );
}

#[test]
fn a_read_that_reaches_the_call_timeout_is_made_again_with_the_same_cursor() {
    let mut h = Harness::new(Duration::from_millis(300));
    let engine = h.engine();
    script_sends(&h.bot, 1);
    engine.script("submit_turn", accepted(0));
    engine.script("turn_events", page("t-0", "running", &[start()]));
    engine.script("turn_events", Answer::Silent);
    engine.script(
        "turn_events",
        page(
            "t-0",
            "ended",
            &[text(2, "final", "готово"), end(3, "completed", None)],
        ),
    );
    h.turn(7, "сделай", None);
    h.bot.wait_sent(1);
    assert_eq!(h.finish(), [sent(7, "готово")]);
    assert_eq!(
        cursors(&engine),
        [
            ("t-0".to_owned(), 0),
            ("t-0".to_owned(), 1),
            ("t-0".to_owned(), 1)
        ]
    );
}

/// Set in the child run of the test below, which re-runs it in a process of its own.
const PANIC_CHILD: &str = "PASEKA_TG_TEST_PANIC_CHILD";

#[test]
fn a_panic_of_the_engine_thread_exits_the_process_with_status_one_and_one_line() {
    let name = "a_panic_of_the_engine_thread_exits_the_process_with_status_one_and_one_line";
    if std::env::var_os(PANIC_CHILD).is_some() {
        let worker = spawn_vital("engine", || panic!("synthetic worker fault")).unwrap();
        let joined = worker.join();
        panic!("the process outlived the panic: {joined:?}");
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture", "--test-threads=1"])
        .env(PANIC_CHILD, "1")
        .output()
        .unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    let line = "paseka-tg: engine thread panicked: synthetic worker fault";
    assert_eq!(stderr.lines().filter(|l| *l == line).count(), 1, "{stderr}");
}
