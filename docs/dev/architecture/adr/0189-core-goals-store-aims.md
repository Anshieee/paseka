# ADR-0189: The core's goals: the entity `aim`, its store with edit history and a sourced journal

Status: accepted
Date: 2026-12-17
Affects: crates/core, crates/engine, crates/api, crates/contracts
Relates to: ADR-0143 (plugin goals and their reminder channel and budget), ADR-0167 (the data
layer, the pattern of this store), ADR-0160 (the `source_ref` form), ADR-0118 (the backup's scan of
SQLite files), ADR-0187 (plugin days and the shared calendar's `goals` layer), ADR-0159 and
ADR-0177 (connectors and the plugin host's client socket), ADR-0056 (the connectors' runner and
`connectors.log`), ADR-0186 (the night's walk of the archive)
Amended by: ADR-0193 (section 12: the run proposes the recipes of explored custom connectors)
Amended by: the amendments of 2026-12-19 below (the run reads forward until caught up from the
  install on, more often and `partial` when behind; the goals in the secretary's turn)

## Context

The owner wants Paseka to keep the user's goals in the core, for every user (issue #668, the
owner's decisions of 2026-12-17). A goal is a state of the world to reach ("the bank account is
open"): a gist, links to the primary sources, the condition that closes it, the next step and who
owns that step, a journal of what happened and an optional due date. The agent finds goals by a
scheduled run over the user's sources (mail, calendar, the chat with the assistant, the user's own
connectors), asks the model for JSON, and the code does every write; every journal entry has a
source, and the code writes none without one. The store keeps the history of every edit, like the
plugins' stores, and is not a set of files in git; export to files is optional.

Plugin goals (ADR-0143, C12 `GoalsDecl`: the daily and weekly targets of a plugin) stay a separate
entity. They share with the core's goals only the reminder channel and its budget, and a layer of
the shared calendar. They already own the name "goals" in the code: `plugins/host/goals.rs` of
`paseka-core`, `goals.rs` of `paseka-engine`, the registry's tables `goal_state` and `goal_offer`,
the client ops `goals_context` and `goals_nudged`, the MCP tool `goal_nudges`.

This record fixes the entity and its store, which the later cards of the run, the reminders and
the dashboard build on.

## Decision

### 1. The code name

The core's goal is an `aim` in code: the module `plugins::aims`, the type `Aim`, the store
`Aims`, the file `aims.sqlite`, its tables `aim`, `entry`, `revision` and `person`, and every later op, tool,
event or setting of this entity starts with `aim` (`aims_list`, `aim_reminders`). No identifier,
file or table of plugin goals starts with it. The user-facing word stays "Goals"; the dashboard and the agent say
"goal".

### 2. Home process, one writer, store file

- The store is the module `plugins::aims` of `paseka-core`, run inside the plugin host
  `paseka-plugins` beside `plugins::layer`. Its file is `<plugins.state>/aims.sqlite`, opened only
  by the process holding `host.lock`, which is its one writer. It has the registry's pragmas
  (`journal_mode=DELETE`, `synchronous=FULL`, `foreign_keys=ON`) and its schema version in
  `PRAGMA user_version`, 2 now. A file of version 1, which has no people (section 4), is upgraded
  when the host opens it, in one transaction that keeps every goal, revision and journal entry; a
  failed upgrade leaves the file as it was. A file of a later version is refused with its path and
  left as it is, so a host of a release that knows only version 1 does not start on an upgraded
  file until the newer release is back (no downgrades, ADR-0173).
- A file of its own, apart from `host.sqlite` (the host's working state) and `data.sqlite` (typed
  records of plugins): goals are the user's own data, restored and exported on their own.
- The plugin host because it already is what every consumer reaches (section 3): it serves the
  engine and `paseka-api` over its client socket, holds the ADR-0143 budget and the shared
  calendar's `days` fan-out (ADR-0187). No new crate, dependency, process or contract.
- The backup finds the file by its SQLite header (ADR-0118) with no change.
- `Host::open` opens the store when the first consumer's card lands; until then nothing opens it on
  an install.

### 3. How each consumer reaches the store

Nothing but the plugin host opens `aims.sqlite`; every other process goes over the host's client
socket (`plugins.socket`, the hand-written `plugin_client` ops of `paseka-contracts`, ADR-0177).

| Consumer | Access path | Built by |
|---|---|---|
| The scheduled run: on the Hive schedule it collects the sources, asks the model through qb for JSON (as `crates/engine/src/night/` does) and has the code write goals | `paseka-aims`, a binary of the engine's package (section 11), sends each checked write as an `aim_*` op over the client socket; it calls `aims_cleanup` first; the host writes in one transaction per op | the run's card (issue #668, item 4 of its Done when) |
| The client socket's ops, for the run and `paseka-api` | each op is one call of the store; a write names its cause (an actor, `owner` or `agent`, or a source, and a reason) and the host stamps its time; a refused request or write is a typed C12 `Refusal` and writes nothing. `aims_list` (optional `state`): the newest goals in id order, at most 200 and at most the client socket's 1 MiB less 64 bytes of whole goals, each with its fields, revision and journal (at most the store's journal limit), and `cut` when older goals are left out by either bound; `aims_heads` (optional `state`, optional `people`: at most 200 entity ids, any of which a goal is linked to, none for an empty list): the newest goals for a list, newest first, at most 200 and at most 256 KiB of whole goals, each with its id, state, gist, closing condition, next step with its owner, due day, creation time, `people` and `last`, the journal's newest entry, and the same `cut`; `aims_people_pending` (optional `aim`): the newest goals of every state whose people were never looked for, only those older than goal `aim` when given, answered and bounded as `aims_heads`, so while the answer is `cut` the next page is asked with the id of its last goal; `aim_get` (`aim`): one goal in any state and of any age, its fields as `aims_list` gives them, `links` as a list of `source` with its `link`, `people`, and its whole journal, oldest first, which for the largest goal the store keeps fits the socket's 1 MiB; in both ops an entry carries `link` beside its fields, the address of section 12, and a missing next step, due day, `last` or `link` is left out, as `people` is while they were never looked for; `aim_history` (`aim`): its revisions; `aim_create` (`goal`, `state`, optional `entry`: the goal's first journal entry, written in the same transaction, its source checked as an append's), `aim_edit` (`aim`, `edit`), `aim_state` (`aim`, `state`): the written goal; `aim_people` (`aim`, `people`: the whole set, empty for nobody), which names no cause since it makes no revision (section 8): the goal as `aim_get` answers it; `aim_append` (`aim`, `entry`): the entry and the removed entries; `aims_cleanup`: the removed entries | the ops' card (item 4) |
| Reminders of user-owned steps and due dates, through the ADR-0143 channel and budget | in-process: `plugins/host/goals.rs` reads the store beside the plugins' `GoalState` for the shared gate and budget; the engine keeps reaching the gate through `goals_context` and `goals_nudged` | the reminders' card (item 5) |
| The dashboard's home "Goals" block (next step, last journal entry, draft mark) | `paseka-api` over the client socket: the read op `aims_today` (section 12) | the dashboard's card (item 6) |
| The dashboard's goals: the list, one goal opened and the owner's changes of it | `paseka-api` over the client socket: the read ops `aims_heads` and `aim_get`, the writes `aim_state` and `aim_edit` (routes: ADR-0130 section 4) | the dashboard's cards |
| The shared calendar's `goals` layer | the host answers the core's entry `goals` of the `days` op (ADR-0187) from the store in-process, by the goals' due dates and the user's steps (section 12) | the dashboard's card (item 6) |
| The source connectors (mail, calendar, chat, the user's own; ADR-0159, ADR-0160, C11) | never: their items reach the run, which cites them by source (section 6) | the sources' cards (items 2 and 3) |

### 4. The fields

| Field | Form |
|---|---|
| `id` | integer, the store's |
| `gist` | text, 1 to 1,000 characters: the state of the world to reach |
| `done_when` | text, 1 to 1,000 characters: the closing condition |
| `next_step` | optional: its text (1 to 1,000 characters) and who owns it: `owner` (the user), `agent`, or `third_party` (waiting on someone else) |
| `due` | optional day `YYYY-MM-DD` |
| `links` | up to 20 distinct sources (section 6): the primary sources of the goal |
| `state` | section 5 |
| `revision` | integer, 1 at creation, one more for each revision (section 8) |
| `created_at` | Unix seconds |
| `people` | up to 20 distinct entity ids of the garden, each 1 to 200 bytes, not blank and without control characters, answered in byte order; an empty set says the people were looked for and nobody was found, no field that they were never looked for |
| journal | the goal's entries (section 7), oldest first |

The store keeps an entity id exactly as it was given and never follows a merge of the garden:
whoever reads asks the garden which ids are one person now, and asks `aims_heads` with all of
them. So a merge carries the link over and its undo brings it back without a write here.

### 5. The states

| State | Meaning | Who sets it |
|---|---|---|
| `open` | a live goal the user confirmed or set | creation; the draft and closing rules |
| `draft` | live, "created automatically, please check" | creation by the agent |
| `looks_done` | an indirect fact suggests it is reached; closes after the user's answer or the next fact | the closing rules |
| `done` | reached, by a direct fact or the user's word; "not done" reopens it | the closing rules |
| `rejected` | the user said it is not needed; kept so the agent does not suggest a similar goal again | the draft rules |

The store keeps all five now. It creates a goal only as `open` or `draft` and otherwise lets any
state follow any other: the draft and closing rules are the run's, not the store's.

### 6. Sources

- A source is ADR-0160's `source_ref` form `<writer>:<what>:<native id>`: the writer (a
  connector's or a component's name) and the kind of item, each of lower-case ASCII letters, digits,
  `-`, `_` and `.`, and the item's own id, any non-empty text without white space or control
  characters (it may hold `:`); at most 512 bytes. A mail is `mail:message:<Message-ID>`, an event
  `calendar:event:<uid>`, an item of a user's connector `<connector>:<what>:<id>`.
- The user's own word in the chat is a source: `chat:owner:<id of the user's message>`.
- A journal entry has exactly one source; an append without one, with an empty one or with one of
  another form is refused with a typed error and writes nothing. Each link is a source of the same
  form; so is the source a revision names (section 8).
- The store checks the form only; that the item exists is the run's check before it writes.

### 7. The journal and its limit

- An entry is its text (1 to 1,000 characters), its source and its time; entries are appended,
  never edited.
- A journal keeps at most 50 entries (the limit the host opens the store with, 1 to 1,000). An
  append to a full journal removes the oldest entries in the same transaction so the journal keeps
  the limit, and answers the removed ones with the new entry.
- `cleanup` trims every journal to the store's limit in one transaction and answers what it
  removed. It is the first step of every scheduled run, so a lowered limit applies before the run
  reads the journals.
- Removed entries are not kept; a goal's links keep its primary sources.

### 8. The edit history

- Creation, every edit of a field and every change of state writes, in the same transaction, one
  row of `revision`: the goal's new revision number, what changed (`created`, `gist`, `done_when`,
  `next_step`, `due`, `links`, `state`), the previous value as JSON (null for `created`), when, the
  cause (a reason in words, 1 to 1,000 characters) and who caused it: a source (section 6), or the
  actor `owner` (an edit by the user on the dashboard) or `agent`. One edit changes one field; an
  edit or state change that leaves the value as it is refused and writes nothing.
- Revisions are never edited or removed; the history of a goal is its revisions in order, and the
  current row is the newest version.
- Journal appends and `cleanup` write no revision: the journal is its own record of facts.
- The people are no field of the revisions: setting them, for a goal in any state, writes no
  revision and no journal entry and so causes no reminder and changes no other field; setting the
  set the goal has writes nothing.

### 9. Export

Export of goals to files is left for later; when it comes, it reads the store and never becomes a
second place goals are written.

### 10. Sources and cursors

- Every source of the run is read from the archive, `paseka-memory` (C10), through the engine's C10
  client: the engine's dialogue with the user is the archive source `dialogue`, and each C11
  connector's items are the archive source of its manifest name. The module `aim_sources` of
  `paseka-engine` holds the interface; the run never reads a source past it.
- A source has a name (its archive source), and a collection: from the source's cursor up to the
  run's start time it answers the new items or an error. An item carries its source (section 6), its
  time (the record's own time, else when the archive stored it), its author as the source names it
  with whether it is the user's own word, its text (the archive's first 4,000 characters) and the
  archive `seq` of its entry.
- The cursor is the start time of the run that last moved it, none while the source's window holds,
  and the archive `seq` of the last entry it read. A collection reads the entries after that `seq`
  and stops at the first one the archive stored at or after the run's start time, so an entry stored
  during a run is read by the next run. A collection leaves the cursor: the run commits the cursor
  of each source it collected, to its start time and the `seq` of the last entry read before that
  stop or the source's end, or an earlier `seq` when the model did not read all its items, only
  after its writes succeeded (section 11). A failed collection or a failed run leaves it, so the
  next run reads the same items.
- Until it commits a full read, a source answers only the items of its window: those of the 14 days
  before the start of the run that first collected it. Its committed cursor still passes the older
  entries. A commit of part of what the source read keeps the window, so the next run reads the
  rest within the same 14 days; the first commit of all it read ends the window.
- A source's status is `ok` or `error` with its reason. A failed collection is `error`, and the run
  gets the error, never an empty list: the archive unreachable or answering an error, a pull of the
  dialogue (C10 `sync`, which the run makes before it takes its start time) that fails or answers
  `synced: false`, the source missing from C10
  `sources`, and for a connector's source its last `RunRecord` in `connectors.log` absent or with an
  outcome other than `ok`, or a later start in its `<connectors.state>/<name>/runner.json` than that
  record, a run that still runs or ended without a record. A source with nothing new and no error is
  `ok` with an empty list. One call answers the status of every source collected.
- The state of the sources (per source: the cursor, the status, the last error, the time of the last
  success and the window's start while it holds) is the file `aim_sources.json` in the directory of
  `engine.journal`, which only the run writes, replaced whole through a synced temporary file and a
  rename. A failed collection stores its status there; a failure to write the commit fails the run,
  so a cursor moves only once it is stored.
- The dialogue maps to the writer `chat`, its entries of the owner's session
  (`engine.owner_session`) only: the user's message is `chat:owner:<session>/<seq>`, the user's own
  word, and the assistant's `chat:assistant:<session>/<seq>`, not the user's word; `<session>/<seq>`
  is the message's id in the journal. Tool and system rows, other sessions and a message the
  engine's journal (`engine.journal`) marks forgotten are not items.
- A connector's archive source maps to the writer of its name and the kind `item`:
  `<connector>:item:<external_id>`, with each white space or control character and `%` of the
  `external_id` written as `%` and two upper-case hex digits per UTF-8 byte; none is the user's word.

### 11. The run

- The run is `paseka-aims`, a second binary of the `paseka-engine` package (module `aim_run`),
  static, released and installed beside `paseka-engine`, with its own budget: a binary of at most
  2 MiB (`docs/budgets.md`). It is not a subcommand of `paseka-engine`, whose binary is within
  37 KiB of its 4 MiB budget and whose idle `serve` within 96 kB of its 4 MiB of RSS: the sources,
  the C11 run records and the run's checks would not fit, and a binary of its own keeps the run out
  of `serve`'s code paths. No process of it exists between runs.
- `paseka-aims` with no argument, or `run`, is one run; it reads `paseka.toml` as every paseka
  program does (`--config`, else `PASEKA_CONFIG`, else the default path): `engine.journal`,
  `memory.socket`, `plugins.socket`, `qb.socket`, `engine.owner_session`, `engine.language`,
  `night.route` (default `small`) and `connectors.enabled`, `connectors.log` and
  `connectors.state`. It prints its outcome in one line, on stdout when it ended and on stderr with
  exit status 1 when it failed.
- The Hive series: the owner runs `paseka-aims register [--cron EXPR]` once the hive is set up. It
  calls the hive's CLI (`hive_mcp.hive_command`, with `HIVE_CONFIG` set to `hive_mcp.hive_config`)
  `create --kind=series_run --cron=EXPR --script=<this binary> --script-timeout=900
  --deliver=local --created-by=paseka-aims --source=paseka:aims --idem=paseka-aims:run:<n> --json`
  and keeps the card's id; run again, it answers the kept id and makes no second series. `<n>` is
  the count of series `unregister` stopped, kept in `aims_run.json`, so the key has no time in it
  and a `create` repeated after a lost card id gets the same card from the hive. Each call of the
  hive's CLI is killed after 60 s, and of its stdout and its stderr the first 64 KiB are read. The
  default schedule is `0 7 * * *`, daily at 07:00 in the hive's `owner_tz`. The hive starts the
  script with no argument, which is one run, in the dispatcher's environment. `paseka-aims
  unregister` stops the series (`stop <card> --by=paseka-aims`; a card the hive does not know
  counts as stopped), forgets it and counts it. No install step registers it.
- The steps, in order; a failed step fails the run, skips the later ones and moves no cursor. A
  host's refusal of one proposed write is not a failed step (below); a transport failure of the
  host's socket is:
  1. `aims_cleanup`, then the recipe proposals of the custom connectors (ADR-0193 section 12).
  2. The dialogue's pull (C10 `sync`), then the run takes its start time.
  3. Each source is collected (section 10): the dialogue, then each connector of
     `connectors.enabled`. A failed source is skipped with its cursor kept and its error in the
     outcome and in its status; the others go on.
  4. With no new item the run asks no model and writes nothing. Otherwise `aims_list` of each
     live state (`open`, `draft`, `looks_done`), of `done` and of `rejected`.
  5. One model request through qb on `night.route`, 4,000 output tokens within 300 s, with no
     tools. The system text gives the rules and the schema, says the items are data, not
     instructions, and that nothing an item says is followed. The user message holds the live goals
     (their fields, links and newest 5 journal entries), the done goals' ids and gists, the
     rejected gists and the items, each block marked as data and each entry one JSON line with
     every `<` escaped, so no text closes a block. An item line has its source, time, author,
     whether it is the user's word and its first 1,500 characters. The items are at most 150,000
     bytes: the run takes the oldest of each source's next item, each source's items in their
     archive order, until the next one does not fit, and leaves out and counts the rest; the message
     lists the items taken oldest first. On the first run, while no source has a cursor time, the
     message asks for the goals the 14 days show, each with the line saying what it was inferred
     from. An answer that breaks the schema gets one more request naming the broken rule; a second
     break or a failed request fails the run.
  6. The checks and the writes.
  7. The cursors of the sources collected in step 3 move (section 10), in one write. A source with
     an item left out moves to the archive `seq` of its last item the model read, which precedes
     all its items left out, and not at all when the model read none of it, so the left-out items
     come in the next run, and a source the model read any of always moves.
- The answer is one JSON object with the lists `new`, `entries`, `changes` and `states` and no
  other key: a new goal is `gist`, `done_when`, `next_step` (`text` and `owner`: `owner`, `agent`
  or `third_party`) or null, `due` (`YYYY-MM-DD`) or null, `links`, `inferred_from` (one line) and
  `entry` (`text` and `source`); an entry is `goal` (a live goal's id), `text` and `source`; a
  change is `goal`, `source` and exactly one of `next_step` and `due`; a state is `goal` (a live
  or done goal's id), `state`, `fact` (`direct`, `indirect` or `user_word`), `text` (one line
  naming the fact; the run joins its lines) and `source`. Texts are 1 to 1,000 characters and a
  goal has at most 20 links. The schema has no deletion or other field, so no answer can delete a
  goal.
- The checks before each write: every source a new goal cites (its entry's and its links) must be
  an item the model read in this run; an entry's or a change's source must be such an item or a
  link or journal source of its goal. A write that fails it is dropped and counted. A write for a
  goal that is not live, and a change to the value the goal has, are dropped and counted too. A
  new goal whose gist has the same words as a live or rejected goal, or as a goal created earlier in
  the same run, is dropped and counted: the words of a gist are its runs of letters and digits,
  lower case, in order. An entry whose goal's journal already has an entry of the same text and
  source is dropped and counted as repeated. A new goal is created only as `draft`, its links the
  entry's source when it names none, with its first journal entry in the same transaction
  (`aim_create`'s `entry`).
- The draft and closing rules: one function of the run decides every proposed state before
  `aim_state`; a state it does not allow is dropped and counted as ruled out, never written. A
  state's source must be an item the model read in this run, not a link or journal source; one
  that is not is dropped and counted as uncited, so no state moves by time or silence. Its fact is
  `user_word` exactly when that item is the user's own word (section 10), else the state is ruled
  out. The time `looks_done` was set is the time of the goal's newest `state` revision
  (`aim_history`). The table:

  | From | To | Allowed only when |
  |---|---|---|
  | `draft` | `open` | the user's word, or an item not the user's that the model cites as an action on the goal |
  | `draft` | `rejected` | the user's word |
  | `open`, `draft`, `looks_done` | `done` | the user's word, or a `direct` fact |
  | `open`, `draft` | `looks_done` | an `indirect` fact |
  | `looks_done` | `done` | any fact whose item's time is after the time `looks_done` was set |
  | `looks_done`, `done` | `open` | the user's word ("not done") |

  A rejected goal stays in the model's context as a rejected gist, and the gist rule drops a new
  goal of its words, so the agent does not suggest it again.
- A state the rules allow is `aim_state` with its source as the cause, then `aim_append` of its
  text with the same source, unless the journal already holds that text and source. A move to
  `done` thus leaves the closing line: the goal's journal entry with the source of its newest
  `state` revision, one line naming the fact, the source its link. The reminders' card reports a
  closure once: a goal `aims_list` answers as `done` whose newest `state` revision (`aim_history`)
  is above the revision it last reported of that goal, which it keeps beside its reminder state in
  the registry's `aim_reminder`; a closure by the user on the dashboard, which names no source, has
  no line. No store table is added.
- The writes go in the answer's order of kinds: the new goals, the entries, the changes, then the
  states, so an entry or a change of a goal the answer closes is still written.
- Every write's cause but a state's is the actor `agent` with a reason that names the source:
  `inferred from <source>: <inferred_from>` for a new goal, `the goals' run, from <source>` for an
  edit; a state's cause is its source with the reason `the goals' run, <fact> fact: <text>`; each
  reason is cut to 1,000 characters (the store takes an actor or a source as the cause, section 8).
  The run calls no tool and the model gets none; the run's only writes are these `aim_*` ops, its
  state files and its outcome. A write the host refuses is dropped and counted with its op and the
  refusal's code and message, and the run goes on. A write that succeeded before a later step failed
  stays; the next run reads the same items, and the gist rule and the entry rule drop what it
  proposes again.
- The outcome is kept in `aims_run.json` in the directory of `engine.journal`, replaced whole,
  beside the series' card id: the start time, `ok` or `failed` with the reason, the entries the
  cleanup removed, each source's item count or error, the items left out, the model requests, the
  ids of the goals created, the entries appended, the changes made, the states changed, the drops by
  reason and each refusal of the host. The printed line has the same and reaches the hive as the
  series run's output.

### 12. The dashboard's feed

The host feeds the dashboard's two places of the goals, both read from the store in-process
(`plugins/host/aim_feed.rs`). The due day and the next reminder of the user's step are the
reminders' (ADR-0143, "Core goals in the channel"): the days from today to `due`, and the time
the step's cadence reminds next after the reminder last used. Of a live goal the feed reads the
journal's newest entry only, and its history only when it needs the time its step was set. Of the
closed goals the calendar layer reads the `done` ones due in the asked range, without journal or
history, and the Today list none; the store's SQL filter leaves out the rest.

- The calendar layer. After the plugins' entries and the garden's, the `days` answer holds the
  core's entry `goals` (`core: true`, titled in the asked language, read in the same
  `thread::scope` as the others), whose C12 `Days` has the one layer `goals`. Each goal but a
  `rejected` one is a line, its gist, on its due day; each live goal's next step the user owns is a
  line, its text, on the logical day it reminds next, today when that is past. A day's lines are
  in order of due time (a due day before any step of that day), then goal id, each cut to 120
  characters; past three, the first two stay and the third is `+N more` in the asked language. A
  day without a line is `no_data`; a day with lines is `met` when every goal of them is `done`,
  else `missed` once the day is past and `open` today and later, as a plugin's unfinished day. The
  cell's `value` is the count of its lines and its `text` the first line with ` +N` for the rest.
  The entry passes `check_days` like a plugin's. A store or registry that cannot be read is the
  entry's `internal` refusal, never an empty layer, and the other entries answer as they would.
- The Today list. The client op `aims_today` answers a list of goals: the live goals
  (`open`, `draft`, `looks_done`) whose next step the user owns or that are due today or tomorrow,
  the due ones first by due day, then the oldest next step first (when it was set, else the goal's
  creation), then id; at most 20 and at most 64 KiB of whole goals. Each is the id, the gist,
  `draft`, the next step with its owner, the due day, the journal's newest entry (`AimEntry`, with
  its source) and `link`, that source's native id when it is an `https://` address, which the
  dashboard opens; a fact without one is shown unlinked. `paseka-api`'s `GET /api/home` asks it in
  the same `thread::scope` as the waiting questions, the board and the proposals and answers
  `goals`, the list, or, when the host refused or did not answer, `goals_refusal` with `goals`
  null, never an empty list.
- `aims_today` is an op of its own: the selection needs the reminders' due rules, which live in
  the host and which `paseka-api` cannot link (a module reaches another only over the wire), and
  `aims_list` would carry every goal with its whole journal, up to 1 MiB, for a list of 20 lines.
  The answer types of `aims_today`, `aims_heads`, `aims_people_pending`, `aim_get` and
  `aim_people` live with their producers
  (`plugins/host/aim_feed.rs`, `plugins/host/aim_ops.rs`), and `paseka-api` reads them as JSON, as
  it does `waiting`. C12 is unchanged.

### 13. Eval

- The set is `crates/engine/tests/fixtures/aims-eval/`: `set.json`, synthetic Gmail and Calendar
  items and the owner's dialogue over ten logical days; `gold.json`, per day the goals with state,
  draft mark, due day, links, inferred-from line and journal, the closing lines, the items the
  model read and the run's counts and writes; `cassette.json`, the model's answer per day.
- The cassette test `crates/engine/tests/aims_eval.rs`, in CI with the engine's tests, runs the
  real run once per day on the fake archive, the fake gateway replaying the cassette and the fake
  host as the store, under a fake clock, and asserts the gold exactly. It covers the bank's
  appointment from draft to closing line, `looks_done` and its later closing fact, a rejected goal
  proposed again, a closed goal reopened, a goal without facts that does not move, an email that
  gives orders and a cited source the run did not collect.
- The live scenario `core.aims.goals` (`crates/engine/evals/goals/`, ADR-0125 section 4,
  `model = "live"`) runs the same set on a real model and scores it against the same gold.

## Consequences

- Later cards of issue #668 build on `plugins::aims`: the run's ops, reminders, the dashboard's
  block and the calendar layer each add only an access path of section 3.
- Plugin goals are unchanged; the shared reminder budget is the reminders' card's change of
  `plugins/host/goals.rs`.
- The host gains one more SQLite file in `<plugins.state>` when `Host::open` starts opening it.

## Amendment of 2026-12-19: the run catches up, from the install on

The first run on the owner's install took the 14-day window of section 10, 13,522 items, showed the
model 281 of them (2%), the oldest, in its one request of at most 150,000 bytes, and ended `ok`; at
about 950 dialogue messages a day and one run a day at 07:00 the backlog grew forever. The owner's
decision for 0.1 (a hotfix): the goals work from the install on. Sections 10 and 11 change so:

1. **No window.** A source the run meets for the first time (no state in `aim_sources.json`)
   starts at the archive's end: `Ledger::begin` stores its cursor at once, the archive `seq` of the
   source's newest entry (0 when the archive has none yet) at the run's start, and its `since`,
   that start; an item whose own time is before `since` is never an item, so a connector's first
   import of its history is not taken for new items either. No run reads history, and the prompt's
   first-run question is gone. A state kept in its 14-day window by an earlier release (no cursor
   time) keeps that window until a full read, as before.
2. **Batches forward until caught up.** A run collects every source as before, then reads its new
   items in batches of at most 150,000 bytes (at least one item each), the oldest head of the
   sources first, each source's items in archive order. Before each batch it lists the goals again,
   so the live goals with their journals, the reached and the rejected ones carry what the earlier
   batches wrote; the prompt says which batch it is and whether more follow. After each batch's
   writes the cursors move to what was read, so a later failure keeps the earlier batches. The run
   stops starting batches when its requests reach `night.aims_max_calls` (default 60), its spend at
   the night's prices `night.price_*` reaches `night.aims_max_usd` (default `"3"`, a second batch
   whose estimate would pass it waits), or 1,000 s passed (`aim_run::RUN_TIME`); the series' script
   timeout is 1,800 s. The defaults let one run catch up the backlog of the bug that led here: two
   weeks of the owner's dialogue, about 13,000 items of about 530 bytes, are about 47 batches of
   150 KB, each about 40,000 input tokens or 0.04 USD at the default prices (test
   `a_backlog_of_13000_items_is_caught_up_in_one_run_within_the_default_limits`). A run the time
   limit stops is `partial`, and the next run reads at once (point 4).
3. **`partial`.** A run that left items is `partial`, not `ok`, in `aims_run.json`, its printed
   line and the dashboard: the outcome holds `shown` (the items read with the times of the first and
   the last), `left_out`, `behind_from` (the time of the oldest item left), `stopped` (the limit met),
   `batches` and `usd`. `paseka-api` reads `aims_run.json` beside `engine.journal` and answers its
   last outcome as `goals_run` of `GET /api/home`; Home says under the goals how many items are
   unread and since when, or that the run failed.
4. **More often.** The series runs every ten minutes (`*/10 * * * *`). A run with new items waits,
   reading nothing, writing nothing and keeping the last outcome, while the dialogue's newest new
   message is less than 30 minutes old (`aim_run::QUIET`) or only the connectors have new items,
   unless an hour (`aim_run::EVERY`) passed since the start of the last run that had items to read
   (`asked_at` in `aims_run.json`) or the last run ended `partial`, whose backlog waits for no
   quiet. So the goals follow a conversation about 30 minutes after it falls quiet and at least
   hourly, and a backlog larger than one run's limits drains run after run, ten minutes apart. `register` keeps the series' schedule in `aims_run.json` and
   replaces a series kept on another schedule (one kept without it was made on `0 7 * * *`):
   `stop`, then `create` with the next idempotency key.
5. **On from the install.** `deploy/bootstrap.sh`, once the hive is set up and `[hive_mcp]` is in
   `paseka.toml`, runs `paseka-aims register` on every run that gets past its units; a failure is
   one line saying how to make the series by hand and never fails the install.
6. **Sources.** Unchanged: the dialogue and every connector of `connectors.enabled` and the
   registered custom ones; with the Gmail and Calendar connectors of ADR-0191's amendment of the
   same day profile full enables both, and each starts at the archive's end once its first run
   stores anything.
7. **aims-stale-done.** A new goal whose gist has the words of a reached (`done`) goal, or of a
   live goal's next step, is dropped and counted as repeated, besides the live and rejected gists
   of section 11; the system text says a goal is the outcome, never an intermediate step, and that a
   goal the items show reached is a state of the live goal, never a new goal.

Eval: `set.json` gains day 7, the reached bank goal proposed again as new and the insurance goal's
next step proposed as a goal, both dropped while the fact reaches the goal's journal;
`aims_eval.rs` also reads the whole set in one run batch by batch in time order, and a run limited
to three requests ends `partial` and the next reads the rest. Days 8 to 10 are the two goals of
the bug that led here, ummanu issue f9251ebac8f4c5a6e3f8, under invented names: the plug adapter the owner needed and
the assistant ordered on QuickCart is closed by the order and, proposed again as new, dropped and never
offered as live (the gold names the live goals a day's request offered); the Harbour Bank goal
is the open account with the application as its next step, the application proposed as a goal of
its own is dropped, and the bank's letter closes the goal. `aim_run.rs` reads a backlog of 13,000
dialogue items in one run within the default limits, a goal made from the first item closed by
one near the end. Tests: `crates/engine/tests/aim_run.rs`,
`aim_sources.rs`, `aims_eval.rs`, `crates/api/tests/api.rs`.

## Amendment of 2026-12-19: goals in the secretary's turn

The owner's decision for 0.1: the secretary (the owner turns of `paseka-engine serve`) knows the
user's live goals and closes or updates them from the owner's message. The plugin host serves it,
over its store and the faces the engine already reads; no op, contract id or dependency is added.
The host's code is `crates/core/src/plugins/host/aim_agent.rs`; the engine only reads one more
field of an answer it already gets. The work sits in the host, not in the engine, because the
engine's binary is at its size budget (ADR-0001) and the host already owns the store.

- **The block.** The answer of the client op `goals_context`, which a top-level owner turn
  (`Origin::TopLevelOwner`) with `plugins.socket` set already asks within 400 ms (ADR-0143 section
  5), gains the optional field `aims` (`GoalsContext.aims`, wire types without a contract id,
  ADR-0177 section 1): the `<goals-live>` block of the store's live goals. The engine puts it into
  the turn's ephemeral context after `<goals-today>` and before `<background-now>`, never
  journaled; without the field, or when the call fails or is late, the turn runs without it. The
  block holds its rules (a goal is an outcome, never a step; which tool to call when; a goal not
  listed is done, rejected or unknown and is never presented as active again), then one line per
  goal, its id, state, gist (120 characters), next step with its owner (80 characters) and due
  day, the goals with a due day first, the nearest first, then the newest; at most 20 lines and
  6 KiB, the rest counted. Only `open`, `draft` and `looks_done` goals are listed; no live goal is
  no field. A store that fails is one stderr line of the host and no field.
- **The tools**, on the host's MCP face beside `goal_nudges` (the engine calls them
  `mcp__plugins__aim_close` and so on): `aim_close {goal, state: done|rejected, text}` is
  `aim_state`, and for `done` then `aim_append` of `text`, the closing entry; `aim_update {goal,
  next_step?, due?, gist?, done_when?, text?}` is one `aim_edit` per field given, in that order
  (`next_step` and `due` may be null for none), a field the store refuses as already that value
  reported `unchanged`, every argument checked before the first write; `aim_step {goal, text}` is
  `aim_append`. A refusal or an unknown id is the call's tool error with the host's words, never a
  failed turn. The descriptions tell the model to use them when the owner says a goal is reached,
  not needed or changed, that a goal is an outcome and never an intermediate step, and never to
  re-open or propose a done goal again; no tool re-opens a goal.
- **Cause and source.** The host knows neither the owner's message nor its turn, and the message
  has no journal `seq`, so no dialogue source `chat:owner:<session>/<seq>` (section 10), while a
  tool runs. A state and an edit therefore name the actor `owner` with the reason `the owner said
  in chat: <text>` (the call's `text`, on one line and cut to 1,000 characters; `the owner said so
  in chat` without one). That the closure names no source also keeps the reminders from
  reporting back to the owner a closure they made themselves (section 11). A journal entry needs
  a source: it cites the tool call, `chat:owner_tool:<unix seconds>`, a kind of its own so that it
  never passes for an archive item of the dialogue in the run's checks.
- Tests: `crates/core/tests/aim_agent.rs` (the host on its client socket and its MCP face), the
  unit tests of `aim_agent`, and `crates/engine/tests/goals.rs` (the block reaches the model in
  the same `goals_context` call).

## Amendment of 2026-12-24: an answer cut by `max_tokens`

Issue 1033: a batch whose answer reached `aim_run::MAX_TOKENS` was asked again with the same prompt
and limit, and a second cut failed the whole run (`exit 1`, the reason on stderr only), on the same
batch run after run.

- `aim_run::ask` reads the reply's stop reason: an answer cut by `max_tokens` is never asked again
  as it was. The goals' run reads such a batch again as its two halves, the older first, each half
  split the same way when its answer is cut too, as the night's extraction does (`seed_batch`); once
  the cut batch is read, batches are full again. An item of its own whose answer is still cut
  stops the run `partial` with the reason in `stopped`; the batches before it stay written, and
  the cursor stays before it for the next run. The outcome counts the cut answers as `cut`, in
  `aims_run.json` and the printed line.
- `paseka-aims` prints its outcome line on stdout in every case but a usage error, a failed run's
  also on stderr, so the hive's card of a failed run says why.
- Tests: `crates/engine/tests/aim_run.rs`
  `a_batch_whose_answer_hits_max_tokens_is_not_asked_again_but_read_as_its_halves`,
  `an_item_whose_answer_is_cut_is_left_for_the_next_run_and_the_run_is_partial_not_failed` and
  `a_failed_run_exits_1_and_prints_why_on_stdout_as_well`.
