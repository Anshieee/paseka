# AGENTS.md: `paseka-engine`

The ecosystem's own synchronous agent loop: tool loop, tools, sessions, the `paseka-engine` binary.

Read the root `AGENTS.md` first. Rules specific to this crate:

- Every model call goes to the qb gateway over its contract and nowhere else (ADR-0009): no
  vendor adapter, vendor host, vendor credential path or vendor SDK crate. The contract is C4G,
  qb's own file vendored at the qb pin of `ecosystem.lock` (ADR-0038).
- Tests use a scripted fake gateway and never reach a vendor. The fake is
  `tests/fake_gateway/`; a test crate includes it with `mod fake_gateway;`. It
  answers in the vendored C4G form only, built from the generated types; a test of a field the
  types do not know sends raw bytes (`Answer::Raw`, `FakeGateway::answer_once`).
- A test of the garden's C7 or the archive's C10 uses the same fake as its socket, answering
  `POST /v1/<method>` through `FakeGateway::respond`; the archive's `sources` and `list` over one
  store of entries are `tests/fake_archive/` (`mod fake_gateway; mod fake_archive;`). A test of the
  plugin host's client socket uses `tests/fake_host/` (`mod fake_host;`) with its own answers. A test
  of the weekly limit uses `tests/fake_limits/` (`mod fake_gateway; mod fake_limits;`): synthetic
  subscriptions behind a fake gateway with a usage ledger and a fake qbd that answers C4's
  `GET /v1/state` to its bearer.
- The garden reaches the model in three ways, all only with `garden.socket` or `garden.core_file`
  set (ADR-0077): the core profile block that ends the system prompt, re-read every turn and
  stored only when it changed; the recall of an owner turn, the text of the facts C7 `search` finds
  for its message (`prompt::garden::recall`, ADR-0156), into its ephemeral context, within
  `garden.pointers_deadline_ms` (`garden::DEFAULT_POINTERS_DEADLINE`, 750 ms, when unset;
  ADR-0107), a failure one stderr line and never a failed or delayed turn; and the tools
  `garden_search` and `garden_propose`, registered only when the socket is set, with
  `garden_review` (C7 `reconcile_review`, what the night's judge changed on its own, and with
  `list: merges` C7 `merge_review`, the entities the garden merged; it never reports them
  unasked). `tests/garden.rs` runs them on the fake and once on a real `paseka-garden serve`.
- The one test of a real gateway is `tests/qb_contract.rs`: qb's binary at the pin, on fake vendors,
  ignored in the ordinary run and run by the CI job `qb-contract` (ADR-0038 section 6).
- MCP servers are reached only on loopback over the `gateway.rs` reader (ADR-0015, ADR-0026);
  tests use the fake Streamable HTTP server `tests/fake_mcp/` with `mod fake_gateway; mod fake_mcp;`.
- The owner's images (`src/images.rs`, ADR-0085, ADR-0184): only the turn's own images reach a
  request as pixels; every image the history points to is labelled `[Image imgN: …]` in the
  request's copy only, and `view_image(id)` (`src/tools/view_image.rs`, registered for the owner's
  turns) shows an earlier one, its image block sent after the step's results for that turn only and
  never kept in the journal.
- The policy `owner-urgent` (`src/policy/owner_urgent.rs`, ADR-0103), always in the chain, is the
  one place that decides who may ask for urgent work: a tool call whose arguments set `urgent` to
  `true`, such as `hive_create`'s, is refused unless the turn is `Origin::TopLevelOwner`. An
  owner-designed addition, not a port.
- Synchronous: no async runtime, no background threads or timers when idle, except a lane's idle
  compaction in `serve` (ADR-0025 section 4), whose thread waits only after a turn left its
  session at the compaction threshold and ends with that compaction or the next turn's start,
  and the one `day-summary` thread of a day summary being written (ADR-0188), which ends with it.
- `paseka-engine` is held to the daemon budgets of ADR-0010; a new dependency needs its own ADR.
- The mail and calendar tools (`src/tools/connectors.rs`, ADR-0194) are an owner-designed
  addition, not a port, registered for a turn when `connectors.run_dir` is set and
  `connectors.enabled` lists `gmail` or `calendar`. They are thin: each call is one C11
  `AssistantCall` line (tool, arguments, the turn's `<session>:<turn number>`, optional `confirm`)
  on the connectors runner's `<connectors.run_dir>/assistant.sock` and one `AssistantReply` back;
  the runner builds the Google requests and holds the grant, the engine never, which also keeps
  the engine within its binary budget. `mail_send`, `mail_trash` and `calendar_delete` come back
  `awaiting_confirmation` with a one-time token; the tool passes it back only on a turn of
  `Origin::TopLevelOwner` and refuses it on any other turn before it connects. Tests:
  `tests/connectors.rs` and the replayed eval
  `tests/mail_eval.rs` on the fake socket `tests/fake_assistant/` (`mod fake_assistant;`).
- The owner's stash (`src/tools/stash.rs`, ADR-0128) is an owner-designed addition, not a
  port: `secrets_list` lists names and comments, never values; `Registry::execute` and
  `Registry::detach` resolve `{{secret:NAME}}` in `terminal` (into `${PASEKA_SECRET_<i>}` and the
  command's environment), `write_file` and `patch` only when the tool runs, so arguments, journal
  and transcripts keep the reference, refuse an unknown name before anything runs, and replace
  every stored value in every tool result by its reference. The engine only reads the store
  (`paseka-stash`, `stash.dir`); `paseka-tg` writes it. Tests: `tests/stash.rs`.
- Sort through `crate::sort`, not the slice sorts or a collected `BTreeSet` or JSON `Map`:
  each such call site links its own copy of the sort (ADR-0027).
- TLS (aws-lc-rs, ADR-0185) lives only in the `paseka-web` helper (ADR-0015, ADR-0021); `ring`
  reaches `paseka-engine` only through `paseka-stash` for AES-256-GCM (ADR-0128): `ureq` is
  used only in `src/bin/paseka-web.rs`, and the helper's logic in `src/web*` compiles only with
  the `web` feature. `paseka-engine` never gets the feature. The helper's tests in
  `tests/web.rs` and the end-to-end run of `serve` in `tests/e2e.rs` need `--all-features` and
  use the fake Exa `tests/fake_exa/` on loopback, never the network.
- Tests that drive `paseka-engine serve` over its C6 socket start it and call it through
  `tests/c6_wire/` (`mod fake_gateway; mod c6_wire;`).
- Settings: `src/config.rs` reads `paseka.toml` only through `paseka_contracts::config` (ADR-0040):
  the file is required and checked whole against C9, and each `PASEKA_*` setting variable wins
  over its key. A test, fake or CI driver that starts `paseka-engine` writes a valid C9 document or
  points at an empty one.
- `skill_view` (`src/tools/skills.rs`) appends `<unix seconds>\t<name>` to
  `<engine.skills_dir>/.usage.log` (`tools::USAGE_LOG`, 0600) after it served a skill's
  `SKILL.md`, and ignores any failure of that write; it is the engine's only part of the plugin
  host's skills curator (ADR-0195 section 3), which reads and compacts the file. Keep it that
  small: the release binary is close to its budget.
- `night` (`src/night.rs`, `src/night/`) is the night gardener of ADR-0078, an owner-designed
  addition, not a port: `paseka-engine night` runs once and exits, under
  `deploy/systemd/paseka-night.service` and its timer. It reaches the gateway, qbd
  (C4, `GET /v1/state` only), the garden (C7) and the archive (C10) only over their sockets through
  `gateway.rs`, writes the garden only through `propose`, `seedbed_done`, `forget_done`,
  `reconcile_done`, `merge_done` and `summary_done`, writes the forest only through `forest_put`
  (ADR-0079; no tool writes it), and keeps its queue and run reports in `night.state`. Stage c runs one queue
  (ADR-0186, `night/stages/queue.rs`) over the sources
  `night.sources` lists or, for `*`, over every source of the archive; it reads the `cursor.json` of
  an earlier release as a floor and never writes it. A record or unit is never marked done without
  an answer of the model or the edge; a malformed answer is asked once more (not in stage g), then
  left for the next night; a left unit of the history does not stop the run and stays in the queue,
  and the run then stops `done_with_failures`. An answer of the garden or the archive over the client's body limit
  (`night/client.rs`, 1 MiB) ends only the stage that asked for it, with an `over_limit` report
  line naming the method; the run goes on to its next stage and stops `done_with_failures`. A seedbed batch whose answer hits `max_tokens` is split in halves
  instead, down to one record, and a stage c pack whose answer hits it is split into its units,
  each sent alone in the same run. A seed line carries the record's `source_ref` and, from a
  `#YYYY-MM-DD...` fragment of it, its `section_date`; an undated candidate starts on that date and
  the file's later date never reaches the model, and both extraction prompts keep the subject of a
  clause (ADR-0161). Every candidate carries `about`; one about the assistant's own operation or an
  outsider is dropped before `propose` and counted, and one about the owner is proposed on entity
  `owner` as a person (ADR-0078 section 3).
  A call of stages a, c and g starts only under the run's budget (`night/budget.rs`, ADR-0078 section
  6): `night.max_usd` when set, else `night.weekly_share` of the weekly limit of the route's
  subscriptions (`src/weekly_limit.rs`, its last estimates in `weekly-limits.json` of
  `night.state`), else 1 USD. The limit is asked once a run; a failure is a reason in the report and
  never ends the run. Stage d, the judge (ADR-0096, `night/judge.rs`, its prompt `night/judge.txt`,
  `judge::PROMPT_VERSION`), takes the facts the garden hinted with `reconcile_take`, sends whole
  entities per call up to `night.judge_batch` new facts, reads the answer per new fact (a fact left
  out or named by a defective item waits, none of its verdicts applied, counted in `judge_dropped`;
  an answer deciding no fact is malformed) and hands the verdicts with its own counts to
  `reconcile_done`; it spends from `night.judge_max_usd`, a budget of its own, and for each accepted
  fact a reserve from the budget of stages a and c, and runs after stage a or c met their limit;
  facts it leaves wait in the garden, are counted in `deferred`, and are judged by the next night
  before it extracts, also on the extraction's money (ADR-0186 section 8). Its report lines hold
  counts and refs, never fact text. The judge's accuracy is measured
  outside CI by `ci/judge_eval.py`. Stage e, the "same entity?" judge (ADR-0178,
  `night/stages/merge.rs`, its judge `night/merge_judge.rs`, its prompt `night/merge_judge.txt`,
  `merge_judge::MERGE_PROMPT_VERSION`), runs after stage d: it takes the pairs of entities that may
  be one with `merge_take`, sends `merge_judge::MERGE_BATCH` pairs per call, reads `same`,
  `different` or `unsure` with a reason per pair (a pair named by a defective item or twice stays
  undecided) and hands every verdict to `merge_done`, which merges a `same` and records the others.
  It spends from a second budget of `night.judge_max_usd`, apart from stage d's, and also runs after
  stage a or c met their limit; a pair it leaves is offered again on the next night, never twice in
  one run. Its report lines hold counts only. Stage g, the summaries of people (ADR-0078 sections 2
  and 6, `night/stages/summary.rs`, its cards and parser `night/person_summary.rs`, its prompt
  `night/person_summary.txt`, `person_summary::SUMMARY_PROMPT_VERSION`: raise it with every change of
  the prompt), runs last, also after stage a or c met their limit or failed: it walks `summary_take`,
  asks once per person and run, and hands the statements to `summary_done`, whose refusals are the
  only check of the citations. It spends `night::SUMMARY_SHARE` of the run's budget, set aside before
  stages a and c, or the whole budget without them; beside it `Night::call_cost` makes those two
  reserve the expected answer of each call too, so that they leave the share whole. It proposes nothing, no
  stage reads a summary, and its report lines hold counts and refusal reasons only. `--dry-run` calls
  no model and writes nothing.
  `paseka-engine merge-pass --out PATH [--apply]` runs stage e's walk alone over the garden its
  config names, by hand on a copy (runbook `night-gardener.md` 6c): it judges every pair, hands the
  verdicts to `merge_done` only with `--apply`, and writes names, reasons and outcomes per pair to
  the new file `--out`. Its tests are the unit tests in `src/night/`, `tests/weekly_limit.rs`,
  `tests/night.rs` on the fake gateway as gateway, garden and archive, and `ci/night_run.py` on the
  released binaries.
- The day summary (`src/day_summary.rs`, ADR-0188) is an owner-designed addition, not a port:
  C6 `day_summary` answers the stored summary of a past logical day (`engine.timezone`,
  `engine.day_start`), one `DaySummary` JSON file per day in `day-summaries/` beside the journal,
  0700/0600, written whole through a temporary file and never rewritten; `serve` is its only
  writer. With `generate`, a day without one starts one generation on the thread `day-summary`,
  at most one at a time and `day_summary::MAX_GENERATIONS` in 24 hours; a failure is kept in
  memory and answered `failed` for `day_summary::RETRY_AFTER`, never as a file. A generation reads
  the archive (C10 `sources`, then `list` twice: the metadata of every entry, then the text of the
  window's entries), keeping what the night's screen keeps, never an entry of `who` `assistant`,
  and of `dialogue` only the owner's messages of `engine.owner_session` that are not forgotten;
  and the plugin host's `days` of the day as raw JSON (ADR-0187). It sends one request without
  tools on `night.route`, asked once more when malformed, the records framed as data, about what
  happened to the owner and never what agents did; a day with no record is stored empty without a
  request. Stage f of `night`, on by default, only asks `serve` for the previous day over
  `engine.c6_socket` and never changes the night's exit status. Tests: `tests/day_summary.rs`
  (`serve` with the fake gateway as model and archive, and `night --stage f`) and the unit tests
  of `day_summary`.
- The goals' run (`src/aim_run.rs`, `src/aim_sources.rs`, `src/aim_explore.rs`, the binary
  `src/bin/paseka-aims.rs`, ADR-0189 sections 10 and 11 and its amendments of 2026-12-19, ADR-0193
  section 12) is an owner-designed addition, not a port. `paseka-engine` never links it, so it
  stays out of `serve`'s size and RSS. One run pulls the dialogue and collects every source from
  its cursor (a source met for the first time starts at the archive's end and reads no history),
  waits while the conversation is active unless the hour since the last reading run is up or the
  last run ended `partial`, cleans the goals' journals, proposes the recipes of at most 3 explored
  custom connectors (one request each with no tools, the listing as data, the proposal checked
  against it and written only through `connector_custom_recipe`), then reads the new items batch by
  batch forward in time, one request with no tools per batch whose answer only the schema of
  `aim_run::SYSTEM` admits,
  writes what passes the checks through the host's `aim_*` ops and commits the cursors after each
  batch, until it has read everything (`ok`) or meets `night.aims_max_calls`,
  `night.aims_max_usd` or its time (`partial`); `register` and `unregister` make and stop its
  Hive series through the hive's CLI. Tests: `tests/aim_run.rs`, `tests/aim_sources.rs`,
  `tests/aim_explore.rs`, `tests/aims_eval.rs` and the unit tests of `aim_run`.
- The core's prompts (`src/prompt/store.rs`, ADR-0138) are an owner-designed addition, not a
  port: the code holds only the seeds (`prompt::core`: the six safeguards and meta-skills and
  the guidance texts, `owner_channel`, the rules of every turn with the owner of ADR-0138
  section 7, in the install language (the Russian one in `src/prompt/owner_channel.ru.md`),
  `background_work`, the owner's flow for long work of ADR-0140 section 8,
  with its seed in the install language of `engine.language`, the Russian one in the locale file
  `src/prompt/background_work.ru.md`, enabled only with an MCP server `hive`; a seed names an
  optional tool only when `prompt::core::Offered` has it, ADR-0020 section 6), and `memory_guidance`, also in the install language (the
  Russian one in `src/prompt/memory_guidance.ru.md`), which sends facts the owner asks to remember
  to the garden through `garden_propose` and keeps MEMORY.md and USER.md for short working
  agreements (ADR-0161); the texts in force live in `prompts.sqlite3` beside the journal, its
  own file so that an older engine runs on the same journal. A new session's prompt takes the
  text in force of each id; a store that cannot be read is one stderr line and the seeds. A new
  seed is followed only while a seed version is in force. The owner edits, restores and decides
  over C6 (`core_prompt*`); the agent has only `core_prompt_propose`, whose version stays pending
  until the owner confirms it. Tests: `tests/core_prompts.rs` and the unit tests of the store.
- The goal nudges (`src/goals.rs`, ADR-0143 section 5) are an owner-designed addition, not a
  port: only a top-level owner turn (`Origin::TopLevelOwner`) with `plugins.socket` set asks the
  plugin host's client op `goals_context`, the whole call within `goals::DEADLINE` (400 ms, its own bound); a late or
  failed call is one stderr line and the turn runs without it. An offer becomes the
  `<goals-today>` block after the garden's pointers in the turn's ephemeral context, never
  journaled, framed by the core prompt `goal_nudges` in force (a guidance text of the store that
  never reaches the system prompt, `core::TURN_ONLY`); the line has no tone of its own, it speaks
  in the agent's usual voice (ADR-0143, amendment of the tone).
  `goals::Nudge` removes the marker `⟦goal⟧` from every interim and final text and from the
  journal: the first marked line of a turn with an offer is kept, every other marked line is
  dropped, and then the client op `goals_nudged {offer_id, used}` is reported. Tests: `tests/goals.rs`
  (`serve` with a fake plugin host) and the unit tests of `goals`.
- The core's goals in the owner turn (ADR-0189, amendment of 2026-12-19) are served by the
  plugin host, not the engine: `goals_context`'s answer may carry `aims`, the `<goals-live>` block,
  which `journaled` puts after `<goals-today>` in the ephemeral context, never journaled; the tools
  `aim_close`, `aim_update` and `aim_step` come from the host's MCP face. Test: `tests/goals.rs`.
- The product plugins for the agent (`src/tools/plugins.rs`, `src/prompt/plugins.rs`, ADR-0129,
  amendment of 2026-12-06) are an owner-designed addition, not a port: `plugins_list`,
  `plugin_enable` and `plugin_disable` over the client ops `plugins` and `toggle` on `plugins.socket`, the
  console's own operations, registered only with that socket and the MCP server `plugins`
  (`plugins::SERVER`); enable and disable run only in a top-level owner turn. A top-level owner
  turn reads the catalog of the plugins that are off and not declined within
  `plugins::CATALOG_DEADLINE` (400 ms) and replaces it in the stored system prompt before the
  garden's core profile block, only when it changed; any other turn and a failed or late read
  keep it. A plugin's tools come through the MCP server, listed when each turn starts. Tests:
  `tests/plugins.rs` (`serve` with a fake host and its MCP server) and the unit tests of
  `prompt::plugins`.
- The agent's own skills (ADR-0195 section 2): `skill_manage` is the plugin host's tool, reached
  over its MCP server `plugins`; the engine only offers its texts, when `prompt::core::Offered`
  has `skills` (that server in `engine.mcp_servers` and `engine.skills_dir` set): the memory
  guidance ends with the reference's skill sentence and skills guidance, the skills index names
  `skill_manage`, and a top-level owner turn whose loaded history ends with a turn of at least
  `skills::NUDGE_STEPS` (10) steps with tool calls, none calling `skill_manage`, gets one line of
  `skills::nudge` in its ephemeral context, never journaled. Tests: `tests/plugins.rs`,
  `tests/prompt.rs` and the unit tests of `skills`.
- The debug trace (`src/trace.rs`, ADR-0092) is an owner-designed addition, not a port: with
  `engine.trace_file` set, one JSON line per turn, turn context, model request, tool call,
  compaction and `prefix_break` (a request whose messages before the turn context's tail do not
  start with the session's previous request's, with its `cause` and `expected`, ADR-0022), never
  a message or tool text but the masked command of a `terminal` call with its class (amendment of
  2026-12-15); unset, nothing is written and no prefix is hashed. A trace failure is one
  stderr line per process and never fails a turn; the model never sees the file.
- The event journal (`src/events.rs`, ADR-0116) is an owner-designed addition, not a port: with
  `engine.events_file` set, each trace line projected through the one allowlist in
  `events::project` (numbers, booleans, fixed-set values, short tokens; an error only as a class
  of `events::ERROR_CLASSES`) with the build version, whether or not the trace is on. A field or
  kind reaches it only by being named there. A tool of an MCP server (`mcp__<server>__<tool>`)
  is kept only as `mcp`, and a route alias other than paseka's own (`main`, `compact`, `small`)
  only as `custom`: the owner's server and route names never leave. `paseka-engine report export` applies the allowlist
  again and writes the owner's report file; it sends nothing.
- The owner call budget (`src/jobs.rs`, ADR-0102) is an owner-designed addition, not a port: in
  `serve`, each tool call of an attached top-level owner turn keeps the turn waiting at most
  `engine.owner_call_budget` (45 s), the calls of a parallel segment from the segment's start;
  once the turn is detached the budget bounds none of its calls, a call it waits for included.
  Only a tool whose `Tool::detach` hands over owned work (`terminal`) goes on past it as a
  background job, and only with `inbox.socket` set; any other call is stopped through its own
  interrupt and gets the typed `timeout` result. A job is a journal row (table `jobs`) until the
  inbox confirms it with C6 `jobs_done`; every end wakes the inbox through C1 `pull`, never with
  content, and the engine holds no producer key. A job's thread and the pull thread exist only
  while there is work. `interrupt` leaves jobs alone; a start ends the jobs the journal still
  holds running `lost`. Its tests are `tests/budget.rs` (half a second budget, a fake inbox).
- The detach (`src/serve.rs` `detach_at`, ADR-0140 sections 1 to 3) is an owner-designed addition,
  not a port: in `serve`, a top-level owner turn still running `engine.detach_after` (90 s, 0 off)
  after its start, once its runner seats it (`Detach::seat`, held until the runner returns; a
  runner that seats later detaches then) and when no `interrupt` claimed it, goes on without
  being stopped. Under the lanes lock `journal::Home::detach` moves its writes to a background
  child session and appends the request and the fixed hand-off (`serve::hand_off`, by
  `engine.language`) to the owner session in one transaction; its events end with `detached`;
  its later interims, reactions and answer reach no stream, its ending only its
  `serve::DetachedTurn` record; the session's next queued turn starts at once. A run of it that
  ends `completed` without an answer runs once more on the owner's message, once per turn as its
  journal record's `unanswered_rerun` grants (`serve::end_detached_run`); a second such run ends
  it `failed` (`serve::NO_ANSWER_TWICE`), which `turn get` marks `failed`. Its hive card
  (ADR-0140 section 4) is registered before the detach commits through `Runner::register_card`
  (in `paseka-engine`, `src/hive.rs` on the MCP server `hive`); a refused registration leaves the
  turn attached and a lost race withdraws the card (`Runner::withdraw_card`); then
  `Runner::title_card` (route `small`) retitles it. Each end of a detached turn, `lost` at the
  start included, tells the hive once through `Runner::turn_ended` (`hive::turn_ended`, C2
  `hive_turn_ended`) after the end is recorded and outside the lanes lock, each wait bounded by
  `hive::TURN_ENDED_TIMEOUT`; a refused or failed call is one stderr line. C6
  `detached_turn`, `interrupt` with `turn`, `rerun_detached` and `answer_detached` (one more turn
  of an ended, not `lost`, detached turn with the owner's answer as its input, ADR-0140 section
  11) reach a detached turn by its id;
  `steer_turn` queues a steer for any running turn by its id (`agent::steer::Steers`, one per
  run, shared through `serve::Detach`), which the loop adds to its next model request and a
  stopping step takes as one more; a text the turn holds, queued or in its background session's
  journal, is acknowledged and not added again. `paseka-engine turn` (`src/executor.rs`) is the
  hive's executor client over them, `steer` and `answer` with the text on stdin. A turn with a
  card (`serve::Detach::card`, set at the detach) calls the hive's `hive_ask` on its own card:
  `hive::OwnCardAsk` sets `card_id`, and a request built once the card is known offers the tool
  without it. A background session's append
  ends its detached record in the same transaction. A turn of the owner's input that starts while
  detached turns of its session run gets them in its `serve::Detach::background`, read from their
  records at its start; a top-level owner turn carries them as the `<background-now>` block after
  `<goals-today>` and `<goals-live>` in its ephemeral context (`serve::background_block`: card, title, time run, step,
  last tool, framed in `engine.language`, the Russian in the locale file `src/background.ru.txt`),
  never journaled; any other turn carries none. Tests: `tests/detach.rs`.
- The journal (`src/journal.rs`, ADR-0014, ADR-0108) runs WAL and has one writer per process:
  every write goes through `journal::Writer` (`Writer::open(path)` hands out the process's one
  read-write `Journal`, made and switched to WAL at the start of `serve` and `run`; a file of
  another schema version is refused with one error naming it, never converted), holding it for
  one operation only, never across a model call, a tool run or network I/O. Every read opens
  `Journal::open_read_only`, which neither creates nor locks for writing. Do not open
  a second read-write `Journal` outside tests and do not add a retry on `SQLITE_BUSY`; a write
  that meets it writes one `journal busy:` stderr line. Tests: `tests/journal_wal.rs`.
- `inbox_turns` offers an inbox turn a channel took without a `report_delivery` again to the next
  request, before any turn not handed over, at most `serve::MAX_HANDOVERS` handovers in all; a
  report that came, stored or refused, ends the offers (ADR-0135).
- The drain at a stop (`serve::Stopper::drain`, ADR-0170) is an owner-designed fix, not a port:
  the first SIGTERM or SIGINT of `serve` (thread `signals`) starts it, and from then no turn
  starts (`submit_turn`, `rerun_detached` and `answer_detached` answer `serve::STOPPING`, `inject`
  is refused as busy before any delivery record, and a session's queued turns are handed back
  unstarted once its running turn ends or is detached: `turn_events` of each answers
  `serve::HANDED_BACK`, and the caller submits it again after the start); the running turns go
  on until `Drain::bound`, then the attached ones are interrupted; each turn that ended less than
  `Drain::handoff` ago is waited for until its last event was read by a `turn_events` page or,
  for an inbox turn, its delivery by a `status`, and each turn handed back less than
  `Drain::handoff` ago until its hand-back was written; then the server stops serving and the
  process exits 0 holding the journal's writer. Both answers keep code `internal`
  (`serve::DRAINING`) and the text v0.1.0-alpha.9's channel matches, not yet the C6 code
  `stopping`, which an alpha.9 client does not parse (ADR-0170, amendment of 2026-12-06). The
  units' `KillMode=mixed` and `TimeoutStopSec=` cover the drain. Tests: `tests/drain.rs`.
- The provider signals (`src/provider_signals.rs`, C6 `ProviderSignals`, ADR-0031 section 3) are
  an owner-designed addition, not a port: `serve` puts on a turn's `TurnReport` and `end` event a
  `refusal` when its last step stopped with reason `refusal`, with the `refusal_category` of that
  C4G `stop` as its `category`, and a `model_switch` when the model that answered its last routed
  step (the `stop` event's `model`, else its `route` event's) differs from the one the gateway
  lists for its route alias (`window::pinned_model`), both taken without a trailing `-YYYYMMDD`.
  The engine writes no owner text for them. Tests: `tests/serve.rs`.
- Talk to other modules only through `paseka-contracts` and the wire.
- Check: as the root `AGENTS.md`, "Commands", says.
