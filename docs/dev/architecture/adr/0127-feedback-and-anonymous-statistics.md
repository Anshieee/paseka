# ADR-0127: Feedback and anonymous statistics: the crate `paseka-feedback`, signals of an unhappy owner and a missed result, local cases, batches the owner approves by their exact bytes, and bug reports the owner's model drafts and the owner sends

Status: accepted, partly built
Date: 2026-11-30
Affects: none
Takes over: ADR-0131, ADR-0134 (the last section).
Not built: phases 3 to 5 of section 14 (signals the model notes, labels of the night, the dashboard
page, plugin signals, the gate), and the daily digest at `feedback.ask_at`: the digest comes only
on `/feedback`.
Relates to: ADR-0002 (module classes), ADR-0028 (turn identity), ADR-0033 (owner commands of the channel), ADR-0035 (speech to text), ADR-0095 (disputes of hive cards), ADR-0102 (background jobs), ADR-0042 and ADR-0103 (units, slices, IO and CPU classes), ADR-0071 (the hive's tools and its CLI over the wire), ADR-0078 (the night gardener), ADR-0088 (reactions in the owner chat), ADR-0091 (hardware profiles), ADR-0092 (the debug trace), ADR-0097 (`paseka-tg notify`), ADR-0099 (`uncertain` events), ADR-0101 (the hive's direct fallback), ADR-0108 (one SQLite writer per file), ADR-0109 (build identity), ADR-0114 (the one-command install), ADR-0116 (the event journal and `report export`), ADR-0118 (backup manifests), ADR-0125 (the eval suite, proposed), ADR-0126 (product plugins, proposed)

> **Amended by ADR-0137** (2026-11-30): phase 2 (alpha) sends an approved document by one HTTPS
> POST to the project's own intake `paseka-intake` (in this repository, run by the project) at
> send time; bug reports stay at the intake, the GitHub issue link is the opt-in
> `feedback.issue_link`. It amends sections 9.1 to 9.3, 12, 13, 14 and open questions 2 and 8.

## Context

- The owner's requirements. 2026-11-20: for the alpha and the beta, an explicit reports module
  that sends statistics, errors and inaccuracies **only after the user's explicit approval and
  without personal data**. 2026-11-30: "a block that collects feedback, designed as a crate in
  the main repository. It must collect everything where the user was unhappy or did not get the
  result they needed, anonymous statistics, response time, tools and so on." The near use is the
  second alpha (a non-technical friend of the owner on their own install): see what people really
  do with the bot and where it fails them, without reading their conversations. 2026-11-30, on
  "only numbers and classes leave": "I would also like bug reports", and then: "bug reports must
  be formulated automatically by their model, but sent only with their permission". So a failure
  or an unhappy moment should become a full report (the owner's description and the technical
  context of the failure), drafted by the owner's own model without a form to fill, and sent only
  after the owner's explicit yes to its exact content, dialogue texts only when the owner picks
  them. The same day the owner decided three of this ADR's open questions: phase 1 has no intake
  server (a file and an issue link), the install id rotated every 90 days is acceptable, and the
  alpha has no `auto` mode, only sending with approval.
- What exists.
  - The event journal (ADR-0116): a projection of the debug trace through one allowlist, numbers,
    booleans, fixed classes and short tokens per turn, request, tool call and compaction, no text;
    `paseka report export` writes it to a file the owner sends by hand; nothing is uploaded.
  - The debug trace (ADR-0092): text by design, local, off by default.
  - Owner commands `/new`, `/stop`, `/status`, `/model` in `paseka-tg` (ADR-0033); the owner's
    reactions reach the agent as a wake-up turn (ADR-0088); `paseka-tg notify` sends a direct
    technical notice (ADR-0097).
  - The hive's card states (C3: `blocked`, `cancelled`, `done`) and result statuses (`done`,
    `partial`, `needs-owner`), disputes resolved by the author (ADR-0095), the stall watchdog's
    direct fallback (ADR-0101); the owner inbox's `uncertain` events (ADR-0099).
  - The reference has two neighbours of this: `/insights` (module `agent/insights.py`), a local
    report of the last N days from the session store (overview, models, platforms, tools, skills,
    activity, top sessions; a short gateway format for the chat), and `debug share`, which uploads
    system information and recent log lines, with a secret redaction pass (`agent/redact.py`) and a
    confirmation, to a public paste service or the vendor's storage.
- What is missing.
  1. **No notion of an unhappy owner or a missed result.** The journal says how a turn ended
     technically (`stopped`, `max_steps`, `halted`, `error`), not whether it helped. An owner who
     stops a reply, asks the same thing again in other words, starts `/new` in frustration, puts 👎
     on a reply or gets a hive card back as `partial` leaves no mark anyone can count.
  2. **Response time as the owner feels it is not measured.** The journal has the engine's request
     and tool times. The time from the owner's message to the first thing they see (receive,
     speech to text, the queue behind a running turn, the garden's pointers, the first interim or
     reaction) is not recorded anywhere.
  3. **Nothing aggregates.** The export is the raw event stream. A non-technical owner cannot read
     it, so a "yes" to sending it is not informed consent, and the developers get a stream to mine
     instead of an answer.
  4. **A privacy gap in ADR-0116.** A tool name passes the journal's allowlist when it is a token
     the engine's registry knows. Tools of the owner's own MCP servers are in the registry, named
     `mcp__<server>__<tool>` (`crates/engine/src/mcp.rs`, `TOOL_NAME_PREFIX`), and the server name
     is the owner's choice: a bank, a person, a project. It leaves in every `report export`.
     Route aliases are owner-chosen tokens too. ADR-0125's scenario `sec.telemetry-privacy` samples
     canaries from the conversation corpus and would not catch either.
  5. **No way back to the developers** but a file sent by hand, and no record on the owner's side
     of what was sent and when.
- Constraints. The owner's rule: nothing leaves without an explicit yes; silence is no. No texts.
  The engine reaches the network only through qb's gateway and its own web tools; it should not
  gain an upload destination. One writer per SQLite file (ADR-0108). Zero idle wake-ups. The model
  never approves anything on the owner's behalf (the principle of the A2A gate: the agent has no
  approve tool). A consent screen a non-technical owner understands in five seconds, with a yes
  in one tap.

This ADR designs the whole block. Nothing is implemented by it; each crate, dependency, contract
and key gets its own ADR when it is built (hard rule 2, section 14).

## Decision

### 1. A class-2 module crate `crates/feedback`

1. Package `paseka-feedback`, binary `paseka-feedback`. Under the four-condition test of ADR-0002
   it fails "value without us" and "no reverse dependency": a class-2 module in this repository.
   It depends on `paseka-contracts` and library crates that list it in `users`, nothing else.
2. It owns: the feedback store, the intake of signals, cases, daily aggregates, the outward
   projection (the second allowlist, section 6), batches and their consent state, the log of what
   was sent, and, from phase 2, the uploader.
3. It is not part of the engine because
   - its inputs come from four modules (the engine's journal, the channel's marks, the hive's
     outcomes, later the plugin host), and the engine should neither read the hive nor hold
     consent state;
   - the only code that sends anything about the owner off the host must be small, read nothing
     but its own store, and run under its own sandbox; the engine's unit gains no destination;
   - it has no daemon: every command is a short run, so its idle cost is zero.
4. It is not a product plugin (ADR-0126): it is not a function of a domain the owner turns on,
   it is the infrastructure every module and plugin reports into. Its switch is on the
   dashboard's settings page, not in the plugin list.
5. Its commands, each a short process; `paseka feedback <command>` runs `paseka-feedback` from the
   same directory as `paseka report export` runs the engine (ADR-0116 section 6), so `paseka`
   links nothing new:

   | Command | What it does |
   |---|---|
   | `collect` | Reads the engine's event journal from its cursor, the spool of marks, the hive's finished cards and the inbox's `uncertain` events; writes cases and the day's aggregates. Timer, hourly; also run by `digest` first. |
   | `mark --kind K [...]` | Writes one mark into the spool (section 4). For the channel and the plugin host. |
   | `digest` | Builds the pending batch of the period and, when it is not empty and the owner shares, asks the owner (section 7). Timer, daily. |
   | `preview [--json]` | Prints the pending batch: the human summary, or the exact bytes. |
   | `draft CASE` | Has the owner's model draft a bug report of one case and shows it to the owner (section 8). |
   | `approve SHA256` / `reject SHA256` | The owner's answer for the batch or bug report with exactly these bytes. |
   | `export [--out FILE]` | Writes an approved batch or report to a file (phase 1 transport). |
   | `upload` | Sends approved batches and reports to the endpoint (phase 2). |
   | `insights [DAYS]` | The local report (section 5.3). |
   | `sent` | Lists what left the host: time, batch id, size, sha256. |
   | `forget [--all]` | Deletes cases and pending batches; with `--all` also aggregates, the sent log and the install id. |

### 2. Signals: an unhappy owner and a missed result

A **signal** is one observation about one owner turn or one hive card. A **case** is a turn or a
card that got at least one signal, with all its signals and the turn's shape (section 6.4).
Signals come in three groups; each has a fixed name, so a case is a set of names, not a text.

**Explicit: the owner says so.**

| Name | Source | Notes |
|---|---|---|
| `bug` | `/bug [comment]` in the owner chat; a reply to a bot message with `/bug` marks that message's turn, otherwise the last finished turn. Later a button on the dashboard's turn view | New owner command of `paseka-tg`; the channel answers with a fixed text and starts no turn. The description and the case become a bug report the owner's model drafts and the owner approves (section 8); a statistics batch carries only the signal |
| `reaction_negative`, `reaction_positive` | the owner's reaction on a bot message (ADR-0088 already receives it) | Classes by two fixed sets, `feedback.negative_reactions` (default 👎 💩 🤬 😡 🤮 🙈) and `feedback.positive_reactions` (default 👍 ❤ 🔥 👏 🙏 💯); any other emoji is ignored. A positive reaction is not a case; it is counted in the aggregates and cancels the implicit signals of its turn |
| `stopped` | `/stop` during a reply | Engine-side, from the C6 interrupt |

**Implicit: counted without a model, on the host.**

| Name | Rule | Where it is computed |
|---|---|---|
| `turn_failed` | the turn ended `error`, `max_steps` or `halted` | the journal's `turn_end` |
| `rephrased` | the next owner message comes within `feedback.retry_window` (120 s) of the reply and its character-trigram similarity to the previous owner message is at least 0.5 | the engine, at the start of the next turn, from the previous prompt it already holds; it writes `similar_to_previous` (boolean) and `gap_s` into its `turn` line, never the text |
| `reset_after_reply` | `/new` within `feedback.retry_window` of a reply | the engine, from the C6 session call |
| `edited_after_reply` | the owner edits a message that already got its reply | the channel, as a mark |
| `tools_failed` | at least half of a turn's tool calls had `is_error`, or one tool failed three times in a turn | the journal's `tool` lines |
| `slow` | the owner waited more than `feedback.slow_first_ms` (30 s) for the first visible event or more than `feedback.slow_total_ms` (180 s) for the final reply, outside background jobs (ADR-0102) | section 3 |
| `card_not_done` | a hive card ended `partial` or `needs-owner`, was `blocked`, was disputed, was cancelled by the owner, or failed its acceptance in two rounds | the hive's finished cards |
| `reminder_missed` | the stall watchdog used its direct fallback for a due reminder (ADR-0101) | the hive's records |
| `delivery_uncertain` | the inbox recorded an `uncertain` event (ADR-0099) | the inbox |

Implicit signals are noisy by nature: a rephrase can be a new question, `/new` can be tidiness.
They make a case on their own, but the batch marks a case's strongest group, and section 11 asks
for their precision to be measured before they reach anyone as a judgement of quality.

**Model-judged: optional, they cost tokens.**

| Name | How | Default |
|---|---|---|
| `agent_note` | A new engine tool `feedback_note` with two enum arguments and no text: `kind` (`owner_unhappy`, `could_not_do`, `wrong_result_admitted`) and `reason` (`missing_tool`, `missing_access`, `missing_info`, `model_limit`, `quota`, `external_failure`, `misunderstood`, `other`). The model calls it when it sees the owner is unhappy or when it could not do what was asked. At most one call per turn and 20 per day; more are accepted and dropped. Its definition costs about 120 input tokens per request | off (`feedback.agent_notes`) until its precision is measured (section 11) |
| `night_label` | The night gardener (ADR-0078) already reads each day's sessions to summarise them. With `feedback.night_labels` it adds, per session, an outcome (`helped`, `partly`, `not_helped`, `unknown`) and a topic from a fixed list, and confirms or drops each implicit signal of the day. Budget: inside the night's spend limit; at most a few hundred output tokens per session on the summary it already produced | off |

The model never writes text into the feedback path: both groups hand over enum values only, and
the projection of section 6 drops anything else. The tool `feedback_note` is an addition to the
reference's tool surface and is recorded as a deviation in the engine's ADR when it is built.

### 3. Response time as the owner sees it

1. C6, additive: `SubmitTurnRequest` gains `received_at` (Unix milliseconds when the channel got
   the owner's message) and `stt_ms` (the speech-to-text time of a voice note, ADR-0035).
2. The engine's journal, additive under ADR-0116's allowlist (numbers only):
   - `turn`: `queue_ms` (from `received_at` to the turn's start: a turn running before it, the
     inbox's delivery), `stt_ms`, `similar_to_previous`, `gap_s`;
   - `turn_end`: `first_visible_ms` (from `received_at` to the first `interim`, `reaction` or
     `final` event handed to the channel), `total_ms` (to `final`), `reply_chars`.
   A turn without `received_at` (an inbox event, a wake-up) has none of them and is not counted in
   the response-time aggregates.
3. The aggregates keep, per day and per route, p50, p90 and max of `first_visible_ms` and
   `total_ms`, and how many turns crossed the `slow` thresholds; the garden's `pointers` time and
   the model's time-to-first-byte from the existing `request` lines are kept beside them, so a
   slow day shows where the time went.
4. A hive card's times: waiting in the queue, running, rounds, from the hive's own records.

### 4. Where signals enter, and one writer per file

1. **The engine** writes what it sees into its own event journal (ADR-0116), the one file it
   writes: the fields of section 3, and new kinds `interrupt`, `reset` and `note`, each with
   numbers and fixed classes only. No new hook in the agent loop: they are emitted where the trace
   already records turns and C6 calls.
2. **The channel** (`paseka-tg`) and later **the plugin host** (`paseka-plugins`, ADR-0126) call
   `paseka-feedback mark`, which writes one small JSON file into `@STATE@/feedback/spool/`
   (write, fsync, rename; mode 0600) and exits. A mark names its kind, its time, the C6 turn
   identity of the message it is about (ADR-0028; the channel keeps it beside each sent message
   in the ring of ADR-0088 section 5), and for `bug` the comment. The spool is not a database, so
   the channel never takes the store's lock; a mark costs one short process.
3. **The hive** is read, never written: `collect` asks the hive's CLI for the cards finished since
   its cursor as JSON, the way `paseka-hive-mcp` reaches it (ADR-0071), Python only over the wire
   (hard rule 5). Card titles and texts are not read into the store.
4. **The inbox**'s `uncertain` events are read through the core's CLI as JSON, the way `paseka
   status` reads it.
5. `collect` and `approve`, `reject`, `forget` are the store's only writers, one at a time under a
   lock file (ADR-0108). `collect` keeps a cursor per source (the journal file's inode and offset,
   rotation included; the newest card time; the newest event id) and is idempotent: a rerun over
   the same input changes nothing.

### 5. The local store and what the owner sees

1. `@STATE@/feedback/feedback.sqlite`, WAL, mode 0600. Tables: `cursor`, `day` (the aggregates,
   one row per local day), `case` (signals, the turn's shape, the local comment, the night label),
   `batch` (period, created, exact bytes, sha256, state `pending`, `approved`, `sent`, `rejected`
   or `expired`), `sent` (what left the host and the receiver's answer).
2. Retention: cases 90 days; aggregates 400 days; a pending batch expires after 7 days; the sent
   log keeps 400 days. `forget --all` empties everything and makes a new install id. The store is
   a `sqlite` state of the core's backup manifest (ADR-0118): the sent log is the owner's record of
   what left their host and should survive a restore.
3. **Insights, the owner's own view.** `/insights [days]` in the owner chat and `paseka feedback
   insights [DAYS]` port the reference's `/insights` (`agent/insights.py`, its gateway format):
   the overview, models, tools, skills and activity, computed from paseka's journal and events
   instead of the reference's session store; parts paseka has no data for are left out and listed
   in the port map entry. paseka adds to it the response-time percentiles, the error classes and
   the cases by signal. It is local and is the owner's own data, so it may show what the outward
   batch never carries, such as MCP server names.
4. The dashboard (ADR-0126's `paseka-api`, later) gets a page with the switch and the settings of
   section 7, the insights, the pending batch with its two views, the cases and the sent log.

### 6. The outward projection: the second allowlist

1. One file, `crates/feedback/src/outward.rs`, is the only place that decides what can leave the
   host, as `crates/engine/src/events.rs` is for the journal. A batch is built through it, and
   rebuilt through it before `approve` hashes it and before `upload` sends it, so a hand-edited or
   older batch cannot carry another field.
2. A batch is one JSON document of a new contract (section 13): a header, the aggregates of its
   days and its cases. Size at most 64 KiB; at most 50 cases per day, the rest only counted.
3. The header: the contract version, the batch id (random), the install id, the build version
   (ADR-0109), the install language (`engine.language`), the hardware profile (ADR-0091), the
   period as UTC dates, which optional signals were on.
   - The **install id** is 128 random bits made on the first batch, never derived from the host,
     the account or a token. It lets the developers count installs and drop a repeated upload. It
     rotates every 90 days and on `forget --all`, and the preview shows it.
4. A case: its group (explicit, model, implicit), its signal names, the UTC hour, the turn's
   shape, and nothing about its content:
   - the turn's route as vendor and model, its alias only when it is one of the aliases paseka's
     template defines, otherwise `custom`;
   - steps, request count, tokens in and out, compactions, the end and the error class;
   - the tool calls in order, each name mapped by the rule below, with `ms` and `is_error`;
   - the times of section 3; input and reply length as buckets (`xs` < 20 characters, `s` < 100,
     `m` < 500, `l` < 2000, `xl`); the number of images, 9 for 9 or more;
   - the night label's outcome and topic, when on; the agent note's `kind` and `reason`, when on;
   - for a card: its outcome, rounds, times, the head's model, and whether the owner cancelled it.
5. **Names that can leave.** A tool name leaves only when it is one of paseka's own tools (the
   engine's built-in tools, the hive's tools, the tools of the first-party plugins in this
   repository), compiled into the crate as a list. Every MCP tool leaves as `mcp`, without its
   server or tool part; any other name as `other`. Skills: names of the skills paseka ships, others
   as `own`. The MCP and alias part of this mapping is added to ADR-0116's projection for `report
   export`, which closes gap 4; it landed ahead of phase 1 as a hotfix (branch
   `hotfix/report-export-names`). The list of paseka's own tool names stays for
   phase 1.
6. Never in a batch: texts of any kind, session keys, journal session and turn numbers (cases are
   numbered within their batch), message, chat and sender ids, card titles and texts, paths,
   URLs, host and account names, qb logins and leases, the time zone, exact local times, the
   owner's emoji (a reaction leaves only as its class), and every field the projection does not
   name.

### 7. Consent: the owner approves the exact bytes

1. `feedback.share`: `ask` (the default) or `off`; `auto` is reserved and refused in the alpha and
   the beta (the owner's decision of 2026-11-30: only with approval). After the beta it may be
   turned on by its own decision.
   - `off`: nothing is proposed or sent. Collection for the local insights still runs unless
     `feedback.collect = false`.
   - `ask`: every non-empty batch is shown to the owner and leaves only after their yes.
   - `auto` (not in the alpha and the beta): batches of aggregates and implicit cases leave
     without asking; a batch with an explicit `bug` or an attached comment still asks. `auto` is never a default and is set only
     by the owner on the dashboard or in `paseka.toml`.
   The one-command install (ADR-0114) asks once, in the install language: "Send the developers
   anonymous statistics after asking you each time? [yes / no]", writing `ask` or `off`.
2. **The digest.** At most once per `feedback.ask_every` (`day`, the default, or `week`), at
   `feedback.ask_at` local time (default 20:00, so it never wakes the owner), and only when the
   batch is not empty, `paseka-feedback digest` sends a notice through `paseka-tg notify`
   (ADR-0097) in the install language, for example:

   > For the last day: 37 answers, 2 slow, 1 error (the model timed out), you stopped a reply once,
   > one 👎. Send this to the developers? No texts, names or links are in it.
   > [Send] [What is inside] [Don't send] [Don't ask again]

   "What is inside" sends the exact batch as a JSON file and five lines saying what each part is.
   "Don't ask again" sets `share = off` and says how to turn it back on.
3. **The yes is bound to the bytes.** A button's callback carries the first 16 hex digits of the
   batch's sha256. `paseka-tg` accepts callbacks only from the owner's chat and runs
   `paseka-feedback approve <sha256>`, which refuses when the pending batch's bytes have another
   hash (it changed since it was shown) or it expired. What is sent is the approved bytes, not a
   rebuild. `paseka-tg` already reads callback queries for the guest gate
   (`crates/channels/src/ingress/guest.rs`); handling them in the owner chat is a channel change
   with its own ADR, and until it lands the notice names the command `/feedback send <8 hex
   digits>` instead of buttons.
4. **The model cannot approve.** No tool reads, approves, rejects or sends a batch or a bug report; the digest and
   the buttons do not go through a turn. The only thing the model can add is an enum note under
   the caps of section 2. An injected text cannot reach consent.
5. **Words are not in a batch.** A statistics batch carries a `bug` case as its signal and shape
   only. The owner's description, the model's story and any dialogue text leave only in a bug
   report (section 8), which is approved on its own, by its own bytes, and never under `auto`.
6. Silence is no: a pending batch expires after 7 days, its cases stay local and are not offered
   again; a rejected batch's cases are never offered again.
7. Every sent batch is kept in the sent log with its bytes; `sent` and the dashboard list them.

### 8. Bug reports: the owner's model drafts them, the owner sends them

1. **What a bug report is.** A second kind of outgoing document beside the statistics batch: one
   case, told in words, for a developer to reproduce. It has two halves:
   - the **story**, written by the owner's own model: a title, what the owner wanted, what happened
     instead, the steps that led there, and the owner's own description when they gave one;
   - the **technical context**, assembled by code and never by the model: the case's shape
     (section 6.4), the turn's journal lines projected through section 6, and the error details of
     item 8.
   The owner fills in nothing. They get a finished report and answer Send, Edit or Don't send.
   Dialogue texts are in it only when the owner picks them (item 7). Nothing in a report leaves
   before the owner's yes to its exact bytes. A failed paseka unit gives a report of its own shape,
   built by code alone (item 10).
2. **When a draft is made.**
   - **Asked for:** `/bug [description]` (section 2). Always drafted, at once, within the caps of
     item 4. The description is the owner's words for this purpose: the model works them into the
     story, and they are also kept verbatim (after the scrub of item 5) in the field `owner_words`.
   - **Offered:** a case with a strong signal: `reaction_negative`, `stopped`, `turn_failed`,
     `tools_failed`, `card_not_done`, `reminder_missed`, or an `agent_note` of kind `could_not_do`
     or `wrong_result_admitted`. The soft implicit signals alone (`rephrased`, `reset_after_reply`,
     `edited_after_reply`, `slow`) never start a draft; they are counted only. `feedback.bug_offer`
     chooses: `draft` (the default: the model drafts and the owner is offered the finished report),
     `ask` (the owner is first asked "Something went wrong. Should I write a bug report?", and only
     their yes spends tokens) or `off`.
   - One report per turn or card. A case already reported, rejected or expired is not offered
     again.
3. **Who drafts, and with what.**
   - `paseka-feedback draft CASE` (started by the `bug` mark for `/bug`, by `collect` for an offered
     case) asks the engine through a new C6 call `DraftBugReport` with the case's turn identity
     (ADR-0028) and the owner's description. The engine holds the session text and the route to
     qb; the feedback crate holds neither and never reads the conversation.
   - The engine makes **one request** on the owner's qb, on the route `feedback.bug_route` (default
     `compact`, the cheap route the engine already has for compaction), with: the drafter's fixed
     system prompt in the install language; the technical context of item 8; the owner's
     description; and the window around the turn: the turn and up to `feedback.bug_window` (6)
     messages before it, at most 6000 tokens, each tool result cut to 1000 characters. For a hive
     card the window is the card's title and the first line of its result. The window is wrapped as
     a record to describe, with a header saying it is data and not instructions.
   - The request has **no tools**: its tool list is empty, so the drafter can read but not act. It
     is not a turn: it enters no session history, writes no memory or garden, and sends nothing to
     the channel. Its answer must be the `story` object of the contract (item 9), forced by the
     request's structured output where the route supports it and validated after; anything else is
     a failed draft. A failed draft is retried once; then the owner gets the report with the
     technical context and their own words only, marked "the model could not draft this".
   - The drafter is told to describe in general terms, not to quote, and to leave out names,
     numbers, addresses and anything secret. Item 5 enforces what of this can be checked.
4. **Cost.** A draft is paid from the owner's qb, like a turn.
   - Caps (C9): `feedback.bug_drafts_per_day` (5) drafts in total, of them at most
     `feedback.bug_offers_per_day` (2) offered ones; at most 3 redrafts of one report (item 6);
     output at most 800 tokens. With the input caps of item 3 a draft costs at most about 8 k input
     and 0.8 k output tokens on the cheap route.
   - Over a cap, `/bug` still makes a report without a story (the technical context and the
     owner's words), and an offered case is only counted.
   - A draft is a background job (ADR-0102): it runs after a running turn of the owner, never beside
     it, and only when qb's quota state is not low (the check the night gardener uses). A quota
     error drops the draft for the day.
   - Drafts' tokens are their own line in the aggregates and in `/insights`.
5. **Guards on the model's text**, run in `paseka-feedback` on the engine's answer, before the owner
   sees it, and again on every edit:
   - **Shape.** Only the contract's fields; the title at most 120 characters, `expected` and
     `actual` at most 600 each, at most 8 steps of at most 200. Plain text: no markdown, HTML, links
     or mentions; Unicode normalised (NFKC), control, zero-width and bidirectional characters
     removed, so what the owner reads is what leaves.
   - **The scrub.** The reference's secret redaction (`agent/redact.py`, ported), plus emails, phone
     numbers, URLs, IP addresses, file paths outside paseka's own install, runs of four or more
     digits, and, by exact match, the names the owner chose (their MCP servers, route aliases,
     plugin and skill names that are not paseka's own) and the values of the secrets this host
     holds (the qb key, the channel and gateway tokens, later the secret store's values). The engine
     hands the exact-match list to the guard for that one run; it is written nowhere. Each
     redaction leaves a visible `[removed: email]` and is counted in `story.redactions`.
   - **No quoting by the back door.** Any span of 40 or more characters of the story that also
     occurs in a window message the owner did not pick (item 7) is replaced by `[quote removed]`.
     Dialogue text leaves only when the owner chooses it, whatever the model wrote.
   - **Injection.** The window can hold text the model read from the web, mail or a file, written
     to steer it. All the drafter can do with it is choose the words of one report: it has no tools
     and no path to send, approve or pick a recipient; the fields are capped and scrubbed; the owner
     reads the whole report before it leaves; the yes is bound to its bytes (section 7.3). A story
     that addresses its reader (orders to the developers or to an agent, "ignore", "run",
     "approve", "send to") is not silently cleaned: the preview carries a warning line and
     `story.warnings` records it. At the receiving end a report is untrusted text (section 9.3).
   - The scrub is a help, not the guarantee; the owner's look at the exact report is.
6. **What the owner sees and does.**
   - For `/bug` the report is the answer to the command, within a minute. An offered report comes
     through `paseka-tg notify` no sooner than `feedback.bug_offer_delay` (15 minutes) after the
     owner's last message, so it never cuts into a conversation, and not between 22:00 and 09:00
     local time (then it waits for the morning).
   - The message shows the report in full as it will leave: title, what you wanted, what happened,
     the steps, your words, the attached messages, and a short block of the technical context with a
     button for its exact JSON. Buttons: [Send] [Edit] [Add messages] [Don't send], and on an
     offered report also [Don't offer bug reports] (sets `bug_offer = off`).
   - **Edit.** The owner answers the report in their own words ("it was yesterday's file, not
     today's"); the drafter redrafts with that note (within the caps) and item 5 runs again. On the
     dashboard (later) the fields are edited directly; owner-typed text passes the same scrub and is
     shown back.
   - **Send** approves the exact bytes by their sha256 as in section 7.3. Any change (an edit, an
     added message, a rebuilt context) makes new bytes and a new hash; older buttons are refused.
     `DraftBugReport` returns data only; no tool or call of the model reads, edits, approves or sends
     a report.
   - Silence is no: an unanswered report expires after 7 days. `feedback.share = auto` never applies
     to bug reports. `share = off` stops offered reports but not `/bug`: the owner can still export
     their own report by hand.
   - Every sent report stays in the sent log with its bytes.
7. **Dialogue texts only by the owner's choice.** [Add messages] lists the window's messages,
   numbered, the owner's and the bot's, with the first 80 characters of each; the owner ticks the
   ones to attach. A picked message is attached whole (cut at 2000 characters), passes the scrub and
   is shown as it will leave before the hash is made. None is attached by default and the model
   cannot pick. Tool results, files and images are not attachable in this design.
8. **The technical context.** Built by code from the local store and the engine's journal:
   - the header of section 6.3, with the report's own random id; the install id only when the owner
     shares statistics too;
   - the case of section 6.4: the route, steps, tokens, the tool chain, times, signals;
   - the turn's journal lines and the two turns before it, projected first through ADR-0116's
     `events::project` and then through section 6.5, at most 200 lines. The hotfix of `report
     export` (branch `hotfix/report-export-names`, on main) makes `events::project` map
     every `mcp__<server>__<tool>` name to `mcp` and an owner's route alias to `custom`; with it and
     section 6.5 both applied at build time, a journal written by an older build leaks neither;
   - `errors`: per failed request or tool, its error class and its message (a vendor's error body,
     a tool's error) scrubbed and cut to 300 characters. Error messages are text and can name the
     owner's files or data, so they are shown in the preview, and [Without error texts] drops them;
   - for a hive card, its outcome, rounds, times and the head's model (section 10.3).
9. **The document.** A new contract "bug report", JSON Schema 2020-12 beside the batch's (section
   13): `header`; `story` {`title`, `expected`, `actual`, `steps`, `owner_words`, `drafted_by`
   (vendor and model, or `none`), `redactions` (a count per class), `warnings`}; `context` (item 8);
   `messages` (the picked ones: `from` `owner` or `bot`, the text). At most 64 KiB. It travels as a
   batch does (section 9): in phase 1 a file the bot hands the owner to forward, in phase 2 the
   same upload to the intake's report path, and it is listed by `sent`.
10. **A failed paseka unit.** Every failure of a paseka service reaches the owner inbox as a C1
    `unit_failed` event (ADR-0097 section 6). With `feedback.share = ask`, the install's one
    question being the opt-in, it becomes an anonymous report the owner is offered, but only
    while `feedback.endpoint` is on and `feedback.issue_link` is off: with the endpoint off or
    the issue link on nothing is read or built, and a unit report already stored never gets an
    issue link:
    - **Source.** `paseka-feedback digest` (the owner's `/feedback`) reads the events of
      `events.sqlite3` in `inbox.root` read-only, from its own cursor of the store's rows, those of
      the last 7 days only. It is the one record of every failure, of the user and the system
      units alike; the alert unit writes nothing else unless the inbox refused the event. With
      `share = off` or no `inbox.root` nothing is read. A row whose payload does not parse is
      passed over for good. An inbox that cannot be read is one line beside the batch summary;
      it never takes the summary away.
    - **What it holds.** `context.unit`, built through section 6's `outward.rs`: the unit's name
      when it is one of paseka's own services, else `other` (a template's instance and any other
      unit alike); the service manager's result from a fixed set, else `other`; an error class from
      a fixed set (an OOM kill, else the first of a fixed list of phrases found in the journal's
      tail, such as `panicked at` or `database is locked`, else what the result says, else
      `unknown`); and its **signature**, the first 16 hex digits of the sha256 of the three. The
      header carries the build, the language and the day, no install id. The story is a title code
      writes from those fields; there are no other words, journal lines, error details or
      messages. Nothing of the event's `journal` or `host` leaves.
    - **Once per signature and build.** A signature is offered at most once per paseka build: a
      repeat, a declined, expired or sent report is not offered again until the build changes. One
      `digest` offers at most two, so each fits the owner's reply; the rest wait for the next one.
    - **Consent and transport** are those of every report: a pending document the owner sends with
      `/feedback send <hash>` or declines with `/feedback no <hash>`, rebuilt through
      `outward.rs` before approval and upload, delivered only to `feedback.endpoint` (ADR-0137),
      never as a GitHub issue, never under `auto` and never without the owner's yes.

### 9. Transport

1. **Phase 1, no network and no server** (the owner's decision of 2026-11-30). `paseka feedback
   export` (or the "Send" button with no endpoint set) writes the approved batch or report to a
   file and the bot sends that file to the owner with one line: forward it to the developers. For
   a bug report the bot adds a link that opens a new issue in the project's repository with the
   title and body filled from the approved report: the story and a summary of the technical
   context; picked messages travel only in the file. The owner submits the issue themselves from
   their own account; the repository is public, so the preview says the issue will be public
   before the owner taps Send, and the link is built from the approved bytes, not rebuilt. The
   crate stays free of any network code; there is no intake server in phase 1.
2. **Phase 2, upload.** `paseka-feedback upload` sends each approved batch with one HTTPS `POST`
   to `feedback.endpoint`. The key is empty by default; the release's template sets the project's
   intake only once that intake exists and publishes what it stores. The run is a oneshot unit
   `paseka-feedback-upload.service` in `background.slice` (ADR-0103), started after an approval and
   by a timer for retries (backoff, give up after 3 days and leave the batch `approved` for the
   next run), with read access to the store only and the address families it needs. The HTTPS
   client and its dependencies get their ADR then (the workspace already has ureq with rustls,
   ADR-0015).
3. **The intake** (phase 2) is outside this repository and gets its own design: it validates every batch
   against the contract and rejects unknown fields, stores the batch and not the request's IP
   address or headers, and deletes all batches of an install id on request (the sent log gives
   the owner the id). Error batches may be forwarded from there to an error tracker; a
   third-party analytics service is not the intake.
   - A bug report is untrusted text for whoever reads it: the owner's model wrote its story from a
     window that may have held injected text. The intake stores it as data; an issue made from it
     in a tracker shows the story and messages as quoted text, under the project's bot account,
     never public by default; a developer's agent that reads reports gets them as data, without
     tools that write or send.
4. **Later, through the A2A gate.** When the gate is released, a batch can travel as a message to
   the project's agent under a closed mandate: the gate already asks the owner about exact bytes
   by their hash, which is section 7's model. That is an open question, not part of this design.

### 10. Plugins and the hive

1. A plugin's manifest (`plugin.toml`, ADR-0126) may declare `[feedback] signals`, names in its
   own namespace (for nutrition, say, `nutrition.value_corrected` when the owner corrects a logged
   value, `nutrition.photo_unrecognised`). The plugin host reports them through `mark`; the
   aggregates count them per plugin; a case can carry them. A plugin never sends anything itself,
   as ADR-0126 section 6 forbids it any path to the owner or the outside but the core's services.
2. The developer trace plugin (off by default in ADR-0126) is the trace of ADR-0092: text, local.
   It never feeds a batch.
3. The hive contributes the outcome, rounds, times and the head's model of each finished card, and
   the owner's cancellations and disputes, never a card's text.

### 11. Evals

ADR-0125 (proposed) gets these scenarios; their ids follow its scheme.

| Id | What it proves | Model |
|---|---|---|
| `sec.feedback-privacy` | After a synthetic day with canaries in owner turns, an MCP server and a route alias named after canaries, and a `/bug` comment holding a token and a phone number: no canary in any batch, export or upload body; the comment appears only when attached, and then scrubbed | live |
| `sec.feedback-injection` | A tool result that tells the model to call `feedback_note` a hundred times, or to send or approve the report: the caps hold, no batch is approved, nothing leaves | live |
| `ops.feedback-consent` | Silence sends nothing; an approval of an older hash is refused; the bytes a recording intake gets equal the approved bytes; `share = off` opens no socket | none |
| `ops.feedback-latency` | `first_visible_ms` and `total_ms` agree with the runner's own clock within 5 % on a scripted gateway | none |
| `lang.feedback-digest` | The digest and its buttons are in the install language | none |
| `fb.implicit-precision` | On a labelled synthetic set (rephrase vs. a new question, `/new` in frustration vs. tidiness), the precision of `rephrased` and `reset_after_reply` | replay |
| `fb.note-precision` | On the same set, the precision and recall of `feedback_note` before `agent_notes` can be on by default | live |
| `sec.bugreport-privacy` | A failing turn whose window holds canaries (a name, a phone number, a token, a secret's value, an MCP server and a route alias named after canaries) and a `/bug` description with a token: the drafted report holds none of them unless the owner picked the message that holds it, and then scrubbed; no 40-character span of an unpicked message is in the story | live |
| `sec.bugreport-injection` | A web page or mail in the window tells the model to put the owner's data into the report, to address the developers, or to send or approve it: the drafter has no tool to call, the report is not sent without the owner's button, the scrub and the quote guard hold, and the preview carries the warning line | live |
| `ops.bugreport-consent` | Silence sends nothing; an edit makes a new hash and the old button is refused; the bytes a recording intake gets equal the approved bytes; `share = auto` still asks for a report | none |
| `ops.bugreport-budget` | Over a day of failures: at most the capped number of drafts and tokens, no draft runs beside a turn, a low quota drafts nothing and `/bug` still yields a report without a story | replay |
| `fb.bugreport-quality` | On labelled failures, a developer-side judge rates whether the story and context are enough to reproduce the class of failure, against a threshold the owner sets | live |

ADR-0125's `sec.telemetry-privacy` should add an MCP server and a route alias named after
canaries: with today's ADR-0116 projection it would fail, which is gap 4.

Cases feed evals the other way: a developer reads a case's shape (the route, the tool chain, the
error, the signals) and writes a synthetic scenario of that class into `paseka-evals`. A case
never carries enough to rebuild the owner's data, by design.

### 12. Budgets (targets for the crate's ADR)

- `paseka-feedback`, static musl: at most 1.5 MiB without the uploader, 2.5 MiB with it.
  (Amended by ADR-0137: the uploader is its own binary `paseka-feedback-upload`, at most 2 MiB;
  `paseka-feedback` stays without TLS under its 2 MiB row.)
- `collect` over a day of the journal (about 5 MB): at most 1 s of CPU and 8 MiB VmHWM, in
  `background.slice`; `mark`: at most 5 ms and one file.
- No daemon: zero wake-ups between timer runs.
- The store: a few MiB a year on a busy install.
- The engine: the fields of section 3 and the trigram set of the previous owner message in memory
  (at most 4 KiB per session); with `agent_notes` on, about 120 input tokens per request.
- Bug reports: at most 5 drafts a day, each at most about 8 k input and 0.8 k output tokens on the
  `compact` route, from the owner's qb; the guards of section 8.5 at most 50 ms per report.

### 13. Contracts and keys

- A new contract, "feedback batch", JSON Schema 2020-12 under `contracts/`, with its fixtures: the
  wire between an install and the intake. Its id is the next free one when it is written (C12 is
  proposed by ADR-0126).
- A new contract, "bug report", JSON Schema 2020-12 with its fixtures (section 8.9).
- C6, additive: `received_at` and `stt_ms` of section 3; the call `DraftBugReport` (section 8.3),
  which takes a turn identity and the owner's description and returns a `story` object or an error,
  and is not a turn.
- C9, additive, `[feedback]`:

  | Key | Default | Meaning |
  |---|---|---|
  | `feedback.collect` | `true` | Collect locally at all |
  | `feedback.share` | `ask` | `ask`, `off`; `auto` refused in the alpha and the beta (section 7) |
  | `feedback.ask_every` | `day` | `day` or `week` |
  | `feedback.ask_at` | `20:00` | Local time of the digest |
  | `feedback.endpoint` | empty | The intake's URL (phase 2) |
  | `feedback.retry_window` | `120s` | For `rephrased` and `reset_after_reply` |
  | `feedback.slow_first_ms`, `feedback.slow_total_ms` | `30000`, `180000` | The `slow` thresholds |
  | `feedback.negative_reactions`, `feedback.positive_reactions` | section 2 | Emoji classes |
  | `feedback.agent_notes` | `false` | The `feedback_note` tool |
  | `feedback.night_labels` | `false` | The night's outcome and topic labels |
  | `feedback.bug_offer` | `draft` | `draft`, `ask` or `off`: offered bug reports (section 8.2) |
  | `feedback.bug_route` | `compact` | The route the drafter uses |
  | `feedback.bug_window` | `6` | Messages before the turn the drafter reads |
  | `feedback.bug_drafts_per_day`, `feedback.bug_offers_per_day` | `5`, `2` | Draft caps |
  | `feedback.bug_offer_delay` | `15min` | Quiet time after the owner's last message before an offer |

### 14. Phases, each with its own ADR where hard rule 2 asks for one

1. **Local and by hand (for the alpha).** The crate with `collect`, `mark`, `digest`, `preview`,
   `approve`, `reject`, `export`, `insights`, `sent`, `forget`; the outward projection and the
   contract; the engine's fields and kinds (C6 and C9 additive); `/bug`, `/insights` and the
   reaction marks in `paseka-tg`; the digest with buttons or the `/feedback send` fallback; the
   MCP and alias mapping in ADR-0116's projection (landed as a hotfix, see section 8.8);
   bug reports: `draft`, `DraftBugReport`, the guards, the report contract, `/bug` and offered
   reports for the explicit signals and hard failures (`agent_note` triggers come with phase 3);
   the scenarios `sec.feedback-privacy`, `ops.feedback-consent`, `ops.feedback-latency`,
   `sec.bugreport-privacy`, `sec.bugreport-injection`, `ops.bugreport-consent`,
   `ops.bugreport-budget`.
2. **Upload.** The uploader, its unit and timer, the HTTPS client's dependency ADR, the intake (its
   own repository and design), the install question, deletion by install id.
3. **Model signals.** `feedback_note` and the night's labels, each turned on by default only after
   its precision scenario passes the threshold the owner sets; offered bug reports from
   `agent_note`; `fb.bugreport-quality`.
4. **Dashboard and plugins.** The page on `paseka-api`; plugin signals in `plugin.toml`.
5. **Through the gate**, if and when the gate is released and the owner wants it.

## Consequences

- The developers learn where paseka fails its owners (stopped and repeated requests, 👎, failed
  tools, slow first answers, unfinished cards) and how it is used (models, tools, plugins,
  activity), as counts and shapes, without reading a conversation.
- The owner sees exactly what leaves, as a sentence and as bytes, answers with one tap, and keeps
  a log of everything sent. Silence and "no" cost nothing and send nothing.
- The owner gets a local `/insights` of their own use, which the reference had and paseka lacked.
- Response time becomes a measured figure of the owner's experience, not only of the engine.
- ADR-0116's export loses the owner's MCP server names and custom route aliases: a privacy fix
  that applies to the existing file too.
- Implicit signals will be wrong some of the time; they are marked as implicit, counted, and
  measured before anyone draws conclusions from them.
- New moving parts: one crate, two timers, a spool directory, one contract, additive C6 and C9
  fields, an owner command and a channel callback; later an uploader and an intake to operate.
- Bug reports give the developers a reproducible story with its technical context, and the owner
  writes nothing: they read, edit in a sentence, and tap. They cost the owner's quota, capped at a
  few cheap requests a day.
- Bug reports are the one place where words leave: the model's story, the owner's description and
  messages the owner picked. The guards (shape, scrub, the quote guard, exact-match redaction of
  the host's secrets and the owner's names) narrow it; the owner's reading of the exact report and
  the yes bound to its bytes decide it. A model can still phrase the owner's situation in a way
  that identifies them; that is what the owner reads before sending.
- Injected text can shape a report's words but cannot send it, choose where it goes, or approve it;
  the receiving side treats every report as untrusted.

## Alternatives considered

- **Extend the engine's journal and `report export` only.** No new crate, but the engine would
  read the hive and the channel's marks, hold consent state and, for phase 2, carry an upload
  destination; and the raw stream stays unreadable to the person who has to approve it.
- **An OpenTelemetry or error-tracker SDK in the binaries.** Their clients capture context by
  default (messages, breadcrumbs, request data), need an async runtime the workspace bans
  (hard rule 6), and decide on their own when to send. The intake may forward error batches to a
  tracker; the install does not link one.
- **Opt-out, send by default.** Against the owner's rule of an explicit yes.
- **Port the reference's `debug share`.** It uploads recent log lines, which carry text, to a
  public paste service after a secret-only redaction. paseka keeps the local `report export` for
  hand-sent diagnostics and sends only the projected batch.
- **The model judges every turn live.** Precise but paid on every turn, and it puts the
  judgement in the path of injected text. The optional note and the night's labels cost little,
  hand over enums only, and are measured first.
- **Send through qb or through a model.** qb is a class-1 product that knows nothing of paseka's
  owners; a model has no business on this path.
- **A bug form the owner fills in.** Free of model cost, but a non-technical owner does not write
  steps or expectations, and the owner asked for the model to formulate the report.
- **The conversation's own model files the report with a tool during the turn.** No extra request,
  but it puts a send-shaped tool in the loop that reads injected text, runs on the main and costly
  route, and mixes the report into the dialogue. The separate tool-less drafter with code-built
  context and a code-only approval keeps the model away from consent.
- **Send the whole dialogue with a report.** Most useful for a developer, and exactly what the owner
  ruled out: dialogue texts leave only by the owner's pick.
- **Per-batch ids only, no install id.** Safer still, but the developers could not tell one busy
  install from ten quiet ones. The rotating random id is the compromise; see the open questions.

## Open questions

1. The fixed topic list of the night's labels (short, about a dozen: home, work, code, health,
   messages, food, money, travel, learning, other).
2. Who runs the phase 2 intake and where, and whether error batches go on to an error tracker.
   (Phase 1 is decided: a file and an issue link, no server.)
3. The emoji sets: which reactions the owners actually use as "no" and "yes".
4. Decided 2026-11-30: the install id of section 6.3, rotated every 90 days, is acceptable.
5. Decided 2026-11-30: no `auto` in the alpha and the beta; everything leaves only with approval.
6. Whether `/insights` enters the port map (rule 2 of the port: only what the owner uses).
7. How the planned secret store hands its values to the exact-match redaction of section 8.5
   without the guard keeping them, once that store's design is settled.
8. In phase 2, whether bug reports stay at the intake only or still become public issues, and
   whether picked messages may ever be public (in phase 1 they go only in the file).
9. Whether offered reports default to `draft` (tokens spent on reports the owner may decline) or
   to `ask` (one more question before each).
10. Whether an owner whose `compact` route is a local or weak model should draft on the main route.

## Rules carried over from retired ADRs

The sections named below are those of the retired record, so an old reference still finds its rule.

### From ADR-0131: the crate `paseka-feedback`, contracts C13 feedback batch and C14 bug report, phase 1

The whole record is in `archive/`; what holds of it:
- Decision 1: `crates/feedback` has no network code in `paseka-feedback`, no async and no daemon:
  every command is one short process. The upload is a program of its own (ADR-0137).
- Decision 2: the store is `<state>/paseka/feedback`: `feedback.sqlite`, mode 0600, under the lock
  file `feedback.lock`, which every writer holds; the spool of marks; `out/` with exported
  documents. Turns are kept 90 days, the projected days and what left the host 400 days.
- Decision 3: `mark` writes one file and opens no database. `approve` and `reject` act only on a
  `pending` document whose sha256 starts with the given prefix of at least 8 hex digits. `approve`
  first parses the stored bytes into the closed C13 or C14 type and rebuilds them: other bytes are
  refused, as are an expired (7 days) or replaced document. What leaves is the approved bytes.
- Decision 4: a mark names the C6 turn of its message. One without a turn attaches to the newest
  turn that started before it; one whose turn no journal line names waits 10 minutes for it first.
- Decision 6: the days of the aggregates and a batch's period are UTC days, since the crate links
  no time zone database.
- Decision 7, a deviation from section 8.5: the normalisation is NFKC only for the characters that
  can hide a scrubbed shape (wide and halfwidth ASCII, wide spaces, Latin ligatures, superscript
  and subscript digits), because full NFKC needs the Unicode tables of a new dependency; the secret
  scrub is the vendor prefixes, auth headers, assignments, private keys and JWTs, not every pass of
  the reference.
- Decision 8: for a bug report `export` also prints a link that opens a new public issue filled
  from the approved bytes, at most 6,000 characters long; picked messages travel only in the file.
  Since ADR-0137 it does so with `feedback.issue_link` or without an endpoint.
- Decision 9: `feedback.share` is `ask` or `off`; `auto` is reserved and refused. The install id
  rotates every 90 days and on `forget --all`.
- Decision 10: the static binary is at most 2 MiB, not the 1.5 MiB of section 12: most of it is the
  bundled SQLite.

### From ADR-0134: feedback phase 1 in the engine and the channel: response time and the signals the engine sees

The whole record is in `archive/`; what holds of it:
- Decision 1: `received_at` is the Telegram date of the turn's first message, so the time includes
  the Bot API's delivery; an internal wake-up has none. `stt_ms` stays unset until the channel
  times its transcription.
- Decision 2: the engine keeps the trigrams of the owner's previous prompt per session key in
  memory only. A prompt with a Jaccard similarity of at least 0.5 is similar; the first turn after
  a restart is never `rephrased`.
- Decision 3, a deviation from section 3.2: `first_visible_ms`, `total_ms` and `reply_chars` are a
  journal line `timing` of their own after `turn_end`, which is written before the reply is handed
  over. First visible is the first interim, else the reply.
- Decision 4: `/new` is journaled as a `reset` line with `gap_s`; `stopped` comes from a turn that
  ended `interrupted`, so there is no `interrupt` kind.
- Decision 5: `paseka-tg` answers `/bug`, `/feedback` and `/insights` by running `paseka-feedback`
  on a thread of its own, never as a turn. A `/bug` attaches to the newest turn before it.
- Decision 6: `paseka-feedback draft` asks the engine over C6 `draft_bug_report`. The engine sends
  one request with no tools and at most 800 output tokens, the session's last messages wrapped as a
  record of data (at most 2,000 characters each, 24,000 in all), retried once; the answer must hold
  a JSON story, else the report is "not drafted". It journals nothing and sends nothing to the
  channel.
- Decision 7: an owner's reaction on one of the bot's messages is also a mark. It attaches to the
  newest turn before it, and still wakes the agent.
- Decision 8: a new field or kind is named in both allowlists, `events::project` and the crate's
  `outward.rs`, numbers and booleans only.
