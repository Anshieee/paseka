//! The schemas and the descriptions `tools/list` serves, equal to the C2 definitions.

use serde_json::{Value, json};

const CARD_ID: &str = "^h_[0-9a-f]{8}$";

const LABEL: &str = "^[A-Za-z0-9][A-Za-z0-9._:@/+-]{0,127}$";

fn card_id_schema() -> Value {
    json!({"type": "string", "description": "Card id, e.g. `h_48b892d9`.", "pattern": CARD_ID})
}

/// The input schema of each tool: the C2 definitions, `HiveCreateInput` without its top-level
/// `oneOf`, which the server enforces.
pub fn input_schemas() -> [(&'static str, Value); 16] {
    [
        ("hive_create", create_schema()),
        ("hive_list", list_schema()),
        (
            "hive_show",
            json!({
                "type": "object",
                "description": "Reference to a Hive card.",
                "properties": {"card_id": card_id_schema()},
                "required": ["card_id"],
                "additionalProperties": false
            }),
        ),
        (
            "hive_steer",
            json!({
                "type": "object",
                "description": "Send a steering note to the head working on a card.",
                "properties": {
                    "card_id": card_id_schema(),
                    "note": {
                        "type": "string",
                        "description": "Note text the head gets in its session or its next round.",
                        "minLength": 1,
                        "maxLength": 4000
                    }
                },
                "required": ["card_id", "note"],
                "additionalProperties": false
            }),
        ),
        (
            "hive_cancel",
            json!({
                "type": "object",
                "description": "Cancel a card; its active heads are stopped.",
                "properties": {
                    "card_id": card_id_schema(),
                    "reason": {
                        "type": "string",
                        "description": "Why, kept on the card.",
                        "minLength": 1,
                        "maxLength": 1000
                    }
                },
                "required": ["card_id", "reason"],
                "additionalProperties": false
            }),
        ),
        (
            "hive_resolve",
            json!({
                "type": "object",
                "description": "Decide a disputed card (state blocked, wait disputed) as its author: accept finishes it done with the head's result, rework queues a new round.",
                "properties": {
                    "card_id": card_id_schema(),
                    "action": {
                        "type": "string",
                        "description": "`accept`: the dispute is right, the card is done. `rework`: a new round follows `text`.",
                        "enum": ["accept", "rework"]
                    },
                    "text": {
                        "type": "string",
                        "description": "Why (accept) or the instructions of the next round (rework), kept on the card.",
                        "minLength": 1,
                        "maxLength": 4000
                    }
                },
                "required": ["card_id", "action", "text"],
                "additionalProperties": false
            }),
        ),
        ("hive_reminder", reminder_schema()),
        ("hive_cooldown_clear", cooldown_clear_schema()),
        ("hive_inspect", card_ref_schema()),
        ("hive_health", empty_schema()),
        ("hive_file", file_schema()),
        ("hive_register_turn", register_turn_schema()),
        ("hive_turn_ended", turn_ended_schema()),
        ("hive_accept_review", accept_review_schema()),
        ("hive_ask", ask_schema()),
        ("hive_answer", answer_schema()),
    ]
}

fn ask_schema() -> Value {
    json!({
        "type": "object",
        "description": "A head asks the owner a clarifying question on its card while it runs (`hive.py ask`, ADR-0140 section 11): the card waits for the owner in state `blocked`, wait `owner`, shown in the board's column `waiting` as waiting for the owner's answer, while the head goes on; the question reaches the owner inbox once, as a `task_blocked` event of the card with `owner_question`. Refused for a card without a running head. The asker is not an input: the server sets it from its config.",
        "properties": {
            "card_id": card_id_schema(),
            "question": {"type": "string", "description": "The question for the owner, one or two sentences. Not blank.", "minLength": 1, "maxLength": 4000, "pattern": "\\S"}
        },
        "required": ["card_id", "question"],
        "additionalProperties": false
    })
}

fn answer_schema() -> Value {
    json!({
        "type": "object",
        "description": "Bring the owner's answer back to the card that waits for it (state `blocked`, wait `owner`; `hive.py answer`, ADR-0140 section 11): a head still running gets it as a steer and the card runs on in its round; a head that ended gets it as the instructions of the card's next round, a `turn` card's engine through its client's `answer JOB`. Refused for a card not waiting for the owner's answer.",
        "properties": {
            "card_id": card_id_schema(),
            "text": {"type": "string", "description": "The owner's answer, in the owner's words where they are short. Not blank.", "minLength": 1, "maxLength": 4000, "pattern": "\\S"}
        },
        "required": ["card_id", "text"],
        "additionalProperties": false
    })
}

fn register_turn_schema() -> Value {
    json!({
        "type": "object",
        "description": "Register an owner turn the engine detached, still running, as a hive card of class `turn` (`hive.py register-turn`, ADR-0140 section 4): created `running`, its one run on the hive's external executor `engine` with the turn's id as the job, holding a head slot through the urgent lane and never refused for lack of room. The hive never sends or restarts it; it polls the engine for its answer, the card's result. A second call with the same `turn_id` changes only the title and the description and answers `created` false. The caller is not an input: the server sets `created_by` from its config.",
        "properties": {
            "turn_id": {"type": "string", "description": "The detached turn's C6 `TurnId`, the run's job for the engine's client.", "pattern": "^[a-zA-Z0-9:._-]{1,128}$"},
            "title": {"type": "string", "description": "Short title: the first words of the owner's message, later the cheap tier's title.", "minLength": 1, "maxLength": 200},
            "goal": {"type": "string", "description": "The owner's words, verbatim; kept as given on a second call.", "minLength": 1, "maxLength": 8000},
            "description": {"type": "string", "description": "What the turn does: the first words of the owner's message, later the cheap tier's description.", "minLength": 1, "maxLength": 4000},
            "details": {"type": "string", "description": "The owner session and the turn's id, the card's details below the description; kept as given on a second call.", "minLength": 1, "maxLength": 32000}
        },
        "required": ["turn_id", "title", "goal", "description", "details"],
        "additionalProperties": false
    })
}

fn turn_ended_schema() -> Value {
    json!({
        "type": "object",
        "description": "Tell the hive that an owner turn the engine detached and registered with `hive_register_turn` has ended (`hive.py turn-ended`, ADR-0140 section 4): the hive marks the active run of the `turn` card whose job is the turn's id due and wakes its dispatcher, whose next pass polls that run for the turn's answer without waiting for `poll_s`. A repeat changes nothing. Refused for a turn id that is the job of no `turn` card and for a run that already ended. The answer's `message` is the hive's line.",
        "properties": {
            "turn_id": {"type": "string", "description": "The ended turn's C6 `TurnId`, the job of its turn card's run.", "pattern": "^[a-zA-Z0-9:._-]{1,128}$"}
        },
        "required": ["turn_id"],
        "additionalProperties": false
    })
}

fn accept_review_schema() -> Value {
    json!({
        "type": "object",
        "description": "Give a task card that has not reached its gate (state created, queued or running) a judge (`hive.py accept-review`): its gate becomes a non-empty `REPORT.md` and the judge checks the report against `criteria`, as `hive_create`'s `accept_review` does. A `turn` card has no judge until this.",
        "properties": {
            "card_id": card_id_schema(),
            "criteria": {"type": "string", "description": "Criteria the judge checks the report against. Not blank.", "minLength": 1, "maxLength": 4000, "pattern": "\\S"}
        },
        "required": ["card_id", "criteria"],
        "additionalProperties": false
    })
}

fn list_schema() -> Value {
    json!({
        "type": "object",
        "description": "List cards, newest first; every filter given must hold.",
        "properties": {
            "state": {
                "type": "string",
                "description": "Filter by state; without it cancelled cards are left out.",
                "enum": ["created", "queued", "running", "check", "review", "done", "blocked", "cancelled"]
            },
            "limit": {
                "type": "integer",
                "description": "Maximum number of cards; default 20.",
                "minimum": 1,
                "maximum": 200
            },
            "card_class": {
                "type": "string",
                "description": "Only cards of this class (`--class`).",
                "enum": ["owner_task", "system", "followup", "series_run", "turn"]
            },
            "parent": {"type": "string", "description": "Only the children of this epic (`--parent`).", "pattern": CARD_ID},
            "followup_of": {"type": "string", "description": "Only the followups of this card (`--followup-of`).", "pattern": CARD_ID},
            "created_by": {"type": "string", "description": "Only cards this actor created (`--creator`).", "pattern": LABEL},
            "placement": {
                "type": "string",
                "description": "`board`: cards on the board or in its archive; `hidden`: the rules of schedules and series and the series runs without a followup link (`--placement`).",
                "enum": ["board", "hidden"]
            },
            "query": {"type": "string", "description": "Case-insensitive text in the title or goal (`--query`).", "minLength": 1, "maxLength": 200}
        },
        "required": [],
        "additionalProperties": false
    })
}

fn card_ref_schema() -> Value {
    json!({
        "type": "object",
        "description": "Reference to a Hive card.",
        "properties": {"card_id": card_id_schema()},
        "required": ["card_id"],
        "additionalProperties": false
    })
}

fn empty_schema() -> Value {
    json!({
        "type": "object",
        "description": "No arguments.",
        "properties": {},
        "required": [],
        "additionalProperties": false
    })
}

fn reminder_schema() -> Value {
    json!({
        "type": "object",
        "description": "Act on a due reminder or watchdog alert (a card waiting `blocked`, wait `reminder`): claim it first, then send it as is or edited, or withdraw it with a reason.",
        "properties": {
            "card_id": card_id_schema(),
            "action": {
                "type": "string",
                "description": "`claim`: take a `due` one, which stops the hive's own send while you decide. `send`: send a claimed one to the owner through Telegram, the original text or `text`. `withdraw`: drop a claimed one with `reason`; nothing is sent.",
                "enum": ["claim", "send", "withdraw"]
            },
            "text": {
                "type": "string",
                "description": "Only with `send`: the text the owner gets instead of the original, verbatim. Not blank, at most 32768 bytes of UTF-8.",
                "minLength": 1,
                "maxLength": 32_768
            },
            "reason": {
                "type": "string",
                "description": "Only with `withdraw`, and required there: why the owner does not get it, kept on the card.",
                "minLength": 1,
                "maxLength": 1000
            }
        },
        "required": ["card_id", "action"],
        "additionalProperties": false
    })
}

fn cooldown_clear_schema() -> Value {
    json!({
        "type": "object",
        "description": "Lift the hive's pause of a vendor or an external executor (its provider or executor cooldown) once the cause is fixed, such as a renewed login; the next tick may start the cards that waited for it.",
        "properties": {
            "name": {
                "type": "string",
                "description": "The vendor or executor whose cooldown ends, as the hive names it, e.g. `claude`.",
                "minLength": 1,
                "maxLength": 64,
                "pattern": "^[a-z0-9][a-z0-9_-]*$"
            },
            "reason": {
                "type": "string",
                "description": "What was fixed, kept in the hive's journal. Not blank.",
                "minLength": 1,
                "maxLength": 1000,
                "pattern": "\\S"
            }
        },
        "required": ["name", "reason"],
        "additionalProperties": false
    })
}

fn file_schema() -> Value {
    json!({
        "type": "object",
        "description": "Read one file or list one directory of a card's workspace, read-only: a relative path inside it, or `@out/<name>` for a results file the card's own goal, details or acceptance names. No `..`, no absolute path, no symlink, no name that looks like a secret (`.env`, `token`, `key`, ...).",
        "properties": {
            "card_id": card_id_schema(),
            "path": {
                "type": "string",
                "description": "Relative path in the workspace, such as `REPORT.md`, `ev/log.txt` or `ev`; or `@out/<name>`.",
                "minLength": 1,
                "maxLength": 512,
                "pattern": "^[^/]"
            },
            "offset": {"type": "integer", "description": "Byte offset to start reading at; default 0.", "minimum": 0},
            "limit": {"type": "integer", "description": "At most this many bytes; default and maximum 262144.", "minimum": 1, "maximum": 262_144}
        },
        "required": ["card_id", "path"],
        "additionalProperties": false
    })
}

fn create_schema() -> Value {
    json!({
        "type": "object",
        "description": "Create a Hive card: the fields of `hive.py create` a delegation may set. Exactly one of `acceptance` and `accept_review`. The caller is not an input: the server sets `created_by` from its config. No field names a script, an executor, a model, a delivery or a path; the result always comes back to the secretary through the owner inbox. Timing is the hive's own scheduler (ADR-0082): `not_before` holds a one-off card until a time; with `reminder` the card is a reminder, whose exact text falls due then and runs no head; `every` or `cron` (with `tz`) make a series that creates one card per period, bounded by `until` or `max_runs` (`every` needs one of them); `recheck_every` with `recheck_until` or `recheck_max` re-runs the acceptance of a done card and reports when it fails (a watcher of a condition). Times are RFC 3339 with an offset, durations `Ns`, `Nm`, `Nh` or `Nd`.",
        "properties": {
            "title": {"type": "string", "description": "Short title.", "minLength": 1, "maxLength": 200},
            "goal": {"type": "string", "description": "What the head must achieve.", "minLength": 1, "maxLength": 8000},
            "details": {"type": "string", "description": "Further context for the head, the card's body (`--body`).", "maxLength": 32000},
            "acceptance": {"type": "string", "description": "Mechanical acceptance: a bash command run in the card workspace, exit 0 = pass. A bare `test -s REPORT.md` needs `review`; for criteria a judge checks use `accept_review` instead.", "minLength": 1, "maxLength": 2000},
            "accept_review": {"type": "string", "description": "Criteria the judge checks the report against, instead of `acceptance` (`--accept-review`; the gate is a non-empty `REPORT.md`). Judge only: it adds no reviewer; set `review` for one.", "minLength": 1, "maxLength": 4000},
            "step": {"type": "integer", "description": "Difficulty step 1..5.", "minimum": 1, "maximum": 5},
            "source": {"type": "string", "description": "Where the request came from (`--source`), such as `msg:<id>`, `issue:<n>` or `manual`.", "pattern": LABEL},
            "kind": {"type": "string", "description": "Card class (`--kind`); default `owner_task`. Leave it out with `every` or `cron`: a series is `series_run`.", "enum": ["owner_task", "system", "followup"]},
            "review": {"type": "boolean", "description": "Independent review by the other vendor (`--review`). Off by default; only `review: true` turns it on, never `accept_review`, `kind` or `step`. Set it for code cards (pull requests, code changes) first, for complex research that needs a second check, and for anything else the author decides to review; small errands (look, switch, check a status) go without."},
            "urgent": {"type": "boolean", "description": "The owner waits for this result now (`--urgent`): the card runs on the hive's urgent lane, first in its queue and past its IO gate, in a free head slot or in the hive's urgent headroom above its concurrency, which ordinary cards never use. Only for a card of the owner's own request on the main chat; the engine refuses it on any other turn (ADR-0103). Only with kind `owner_task` (the default) and a head: not with `every`, `cron` or `reminder`."},
            "privileged": {"type": "boolean", "description": "Run the card's heads without the hive's head isolation (`--privileged`), so they may `sudo` and list every card's workspace. Default false. Set only at create and only by the owner or the secretary; not with `reminder`."},
            "via": {"type": "string", "description": "The card's own access path of its heads (`--via`), a name the hive's config defines under `[via.<name>]`, such as a paid API key through the gateway: its heads run only on that path and never fall back to the plain subscription or another vendor (ADR-0157). Only when the owner asks for it for this card; the hive refuses a name its config does not define. Not with `reminder`.", "pattern": "^[a-z][a-z0-9_]{0,31}$"},
            "hold": {"type": "boolean", "description": "Park the card until the owner runs `hive.py release`. Not with `not_before`, `every` or `cron`."},
            "owner_visible": {"type": "boolean", "description": "Notify the owner about the result; default by class. A series (`series_run`) reports only news unless this is true."},
            "idem_key": {"type": "string", "description": "Idempotency key of the request: a second create with it returns the first card.", "pattern": LABEL},
            "not_before": {"type": "string", "description": "Hold the card until this time, then run it once (`--not-before`): RFC 3339 with an offset, such as `2026-11-27T09:00:00+03:00`. With `every` or `cron` the first period starts then. Not with `hold`.", "pattern": "^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(\\.[0-9]{1,6})?(Z|[+-][0-9]{2}:[0-9]{2})$"},
            "every": {"type": "string", "description": "Make a series: one card per period of this length (`--every`), `Ns`, `Nm`, `Nh` or `Nd` up to 366 days, such as `15m`. Needs `until` or `max_runs`; not with `cron`, `kind`, `hold` or a recheck.", "pattern": "^[1-9][0-9]{0,6}[smhd]$"},
            "cron": {"type": "string", "description": "Make a series on a five-field cron schedule (`--cron`), such as `*/15 9-18 * * 1-5` or `0 9 * * *`; minute hour day month weekday, single spaces. Unbounded unless `until` or `max_runs`; not with `every`, `kind`, `hold` or a recheck.", "maxLength": 100, "pattern": "^[A-Za-z0-9*/,?#-]+( [A-Za-z0-9*/,?#-]+){4}$"},
            "tz": {"type": "string", "description": "IANA time zone of `cron` (`--tz`), such as `Europe/Moscow`; default the hive's owner zone. Only with `cron`.", "maxLength": 64, "pattern": "^[A-Za-z][A-Za-z0-9_+-]{0,31}(/[A-Za-z0-9_+-]{1,32}){0,2}$"},
            "until": {"type": "string", "description": "No period of the series starts at or after this time (`--until`): RFC 3339 with an offset. Only with `every` or `cron`.", "pattern": "^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(\\.[0-9]{1,6})?(Z|[+-][0-9]{2}:[0-9]{2})$"},
            "max_runs": {"type": "integer", "description": "At most this many cards of the series (`--max-runs`). Only with `every` or `cron`.", "minimum": 1, "maximum": 10000},
            "recheck_every": {"type": "string", "description": "After the card is done, run its acceptance again every this long (`--recheck-every`), `Ns`, `Nm`, `Nh` or `Nd` up to 366 days; a failed recheck blocks the card and reports it. Needs `recheck_until` or `recheck_max`; not with `every` or `cron`.", "pattern": "^[1-9][0-9]{0,6}[smhd]$"},
            "recheck_until": {"type": "string", "description": "No recheck at or after this time (`--recheck-until`): RFC 3339 with an offset. Only with `recheck_every`.", "pattern": "^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(\\.[0-9]{1,6})?(Z|[+-][0-9]{2}:[0-9]{2})$"},
            "recheck_max": {"type": "integer", "description": "At most this many rechecks (`--recheck-max`). Only with `recheck_every`.", "minimum": 1, "maximum": 1000},
            "reminder": {"type": "string", "description": "Make the card a reminder (`--reminder`): this exact text, verbatim, falls due at `not_before` (or each period of `every` or `cron`, or when the owner releases a `hold`) and comes back to you as a `reminder_due` event to claim, then send or withdraw with `hive_reminder`; no head runs. Not blank, at most 32768 bytes of UTF-8. Give `acceptance` `true`; not with `accept_review`, `review` or a recheck.", "minLength": 1, "maxLength": 32_768}
        },
        "required": ["title", "goal", "step", "source"],
        "additionalProperties": false
    })
}

/// What each tool does, for the model.
fn description(name: &str) -> &'static str {
    match name {
        "hive_create" => {
            "Delegate a task to the hive: create a card that a hive head carries out; its result comes back to you through the owner inbox. Give exactly one of `acceptance` (a bash check, exit 0 = done) and `accept_review` (criteria a judge checks the report against). Hive heads run isolated (no_new_privs): they cannot `sudo` and report a command that needs root as a blocker; when the owner asks for root on a card, create it with `privileged` true. The hive is also the scheduler. A reminder (\"remind me tomorrow at 9\") is one card with `reminder` the exact text the owner gets, `not_before` set to that time with its offset, such as `2026-11-27T09:00:00+03:00`, and `acceptance` `true`; no head runs, and at that time you get a `reminder_due` event to send it with `hive_reminder`. A watch (\"check every 15 minutes until evening\") is a series: `every` `15m` with `until` the evening's time (or `max_runs`), or `cron` such as `*/15 9-18 * * *` with `tz` such as `Europe/Moscow`; leave `kind` out. A series reports only news (a result line `RESULT: ... [NEWS]`) unless `owner_visible` is true; its own card waits in state `blocked` and makes one card per period, and `hive_cancel` on it ends the series. Set `urgent` only when the owner, in this turn on the main chat, waits for the result now: it runs ahead of and above the other cards. Answers the card id, its state and class."
        }
        "hive_list" => {
            "List hive cards, newest first: optionally of one state or class, the children of an epic, the followups of a card, the cards an actor created, those on the board or hidden from it (series runs, schedule rules), and with a text in the title or goal. Use it before `hive_create` to find a card the new one would duplicate."
        }
        "hive_show" => {
            "Show a hive card: state, round, title, the first line of its result and of its last report."
        }
        "hive_steer" => {
            "Send a clarification to the head working on a hive card; a card without a live head gets it in its next round."
        }
        "hive_cancel" => "Cancel a hive card with a reason; its active heads are stopped.",
        "hive_resolve" => {
            "Decide a disputed hive card (a head answered `RESULT: disputed`; the card is `blocked`, waiting `disputed` for its author). `accept`: the head is right, the card finishes done with its result; `text` says why. `rework`: the card goes back to the queue and its next round follows `text` as instructions. Only the card's author, the secretary or the owner may decide; any other card or state is refused."
        }
        "hive_reminder" => {
            "Act on a due reminder or hive watchdog alert (a `reminder_due` or `watchdog_alert` event; its card waits `blocked`, wait `reminder`). `claim` it first: that stops the hive sending it by itself while you decide. Then `send` it, the original text or your edited `text`, which the owner gets through Telegram, or `withdraw` it with a `reason` when the owner does not need it; nothing else sends it, and your own reply never repeats it. Unclaimed after the event's `unclaimed_s`, or claimed and silent for its `claim_silence_s`, the hive sends the original itself. A refusal names why (not a reminder, not due, already claimed, sent or withdrawn); a failed send stays claimed and is retried."
        }
        "hive_cooldown_clear" => {
            "End the hive's pause of a vendor (such as `claude`) or an external executor: its provider or executor cooldown, which holds that vendor's heads or that executor's sends after failures, such as an expired login (a `vendor_cooldown` or `vendor_auth` watchdog alert names the vendor). Use it only once the cause is fixed, with `reason` saying what was fixed; the next tick may start the cards that waited. A refusal says when no cooldown of that name is active."
        }
        "hive_inspect" => {
            "Look inside a hive card, read-only, as of now: every round with its runs (worker or reviewer, model, effort, unit, start, end, outcome, report), the gate's result, the judge's or reviewer's verdict and reason (why a round was sent back); the live heads (systemd unit, the command each waits on and for how long, its last actions with their times, the units it started, the pull requests and CI runs it waits on with their checks; command lines and actions have credentials masked); the workspace's repositories (branch, last commit, latest pull request); where the card waits (board column, queue position, who holds the slots, hold, backoff, blockers, budget); its chain (parent, children, followup_of, followups, blockers); steers with their text and delivery; whether its result reached your inbox and your ACK; the workspace's files for `hive_file`. `waiting_on` is the one-line answer to «is it working or stuck»."
        }
        "hive_health" => {
            "The hive as a whole, read-only, as of now: config limits (slots and the urgent lane's headroom above them, the ladder of models and efforts per step, vendors), whether the dispatcher ticks and its last tick, every run holding a slot (series runs and reviewers too), the launch queue, every series with its schedule and next start, cooldowns, and the outbox of events for you with their inbox status."
        }
        "hive_register_turn" => {
            "The engine's own call when it moves a long owner turn to the background: register that running turn as a hive card of class `turn` holding a slot, or give an already registered turn a new title and description. Not for delegating work: use `hive_create`. Answers the card id, its state and class."
        }
        "hive_turn_ended" => {
            "The engine's own call when a turn it moved to the background and registered with `hive_register_turn` ends: the hive polls that turn's card for its answer at once. Not for ending or cancelling work: use `hive_cancel`."
        }
        "hive_accept_review" => {
            "Assign a judge to a hive card after its creation, before its gate (for example a background `turn` card, which has none): the judge checks the card's report against `criteria` before it is done."
        }
        "hive_ask" => {
            "Ask the owner a clarifying question on the card your head works on, while it runs. The card waits for the owner's answer (state `blocked`, wait `owner`) and the question reaches the owner through the active head only; you never write to the owner yourself. Go on with what does not depend on the answer: it comes back to you as a steer. A head that ends its round instead writes `RESULT: needs-owner` with the question as its report's first line."
        }
        "hive_answer" => {
            "Bring the owner's answer back to a hive card that waits for it (a `task_blocked` event with `owner_question`; the card is `blocked`, wait `owner`). The head that asked gets it: as a steer while it still runs, else as the instructions of the card's next round. Only the card's author, the secretary or the owner may answer; a card not waiting for the owner's answer is refused."
        }
        "hive_file" => {
            "Read a file of a hive card's workspace, read-only: a path from `hive_inspect`'s `files`, such as `REPORT.md` or `ev/<name>`, a directory to list it, or `@out/<name>` for a results file the card's goal names. Up to 256 KiB per call; `offset` reads on."
        }
        _ => "",
    }
}

/// The `tools` of `tools/list`.
pub fn list_tools() -> Value {
    let tools: Vec<Value> = input_schemas()
        .into_iter()
        .map(|(name, schema)| {
            json!({
                "name": name,
                "description": description(name),
                "inputSchema": schema,
            })
        })
        .collect();
    json!({ "tools": tools })
}
