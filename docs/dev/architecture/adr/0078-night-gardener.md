# ADR-0078: The night gardener `ulei-engine night`: the seedbed, the forget queue and the archive history into the garden

Status: accepted
Date: 2026-11-26
Affects: crates/engine, crates/garden, crates/memory, contract:C7, contract:C9, contract:C10, deploy/systemd, deploy/install.sh, ci/release.sh, ci/install_run.py, ci/units_run.py, .github/workflows/ci.yml
Amended by: ADR-0079 (the forest stage), ADR-0096 (stage d, the judge, with its own budget),
ADR-0156 (section 2: the garden refuses no value for looking like a secret), ADR-0161 (section 3:
the input and the rules of stages a and c), ADR-0178 (stage e, the merge of entities), ADR-0186
(stage c: the queue over the sources it reads).

## Context

The garden has a seedbed (ADR-0055) and a forget queue (ADR-0051 section 5), and C7 has
`seedbed_take` and `seedbed_done` for the night stage that sorts them. No process calls them
(issue:509d9dc62473f22ed7d7). A deployment holds no facts and about 10,000 unprocessed seedbed
records, and its archive (C10, ADR-0058) holds the whole history of the previous runtime, which
the owner wants sorted into the garden before the cutover (blocker B1, part 5). ADR-0051 names the
night stage as the one that clears the facts a forget reaches (12:39) and that makes the forest's
compressed form from the archive; ADR-0055 section 5 leaves "the night process" to this issue.

The night needs a model. Only the engine calls models, and only through the qb gateway (ADR-0009,
ADR-0012); the garden holds no client of a model gateway (`crates/garden/AGENTS.md`). The engine
already has the C4G client (`gateway.rs`), a C7 client (`garden.rs`) and a C10 client
(`archive.rs`) over the same HTTP reader.

Neither port map nor reference has a night stage: this is an owner-designed addition, not a
port (as ADR-0016 section 15).

## Decision

### 1. Where it lives: a subcommand of `ulei-engine`

`ulei-engine night [--config PATH] [--dry-run] [--stage a|b|c|g[,...]] [--limit-sessions N]` runs
once and exits. It is code of `crates/engine` (`src/night.rs` and `src/night/`), beside `run` and
`serve`, and reuses the engine's gateway client and its HTTP reader for C7 and C10.

Reasons: a module crate depends only on `ulei-contracts` (ADR-0001 section 3), so a night stage
in the garden or the archive would need its own C4G client, which the garden's rules forbid and
ADR-0009 gives to the engine alone; a shared client crate would be a new class of crate with an
ADR of its own and a move of the engine's reader. A subcommand adds no binary to the release, the
install script or the budgets: `ulei-engine` is 2.8 MiB of its 4 MiB (ADR-0053), and the night
adds code, not dependencies. The daemon path does not reach the night's code, so the `serve` and
`run` budgets are unchanged.

Rejected:
- `ulei-garden night`: a model client in the garden, against ADR-0009 and the garden's rules.
- A binary of its own in a new crate: a fourth copy of the HTTP-over-UDS reader, or a move of the
  engine's into a shared crate that ADR-0001 does not have.
- A binary of its own in `crates/engine`: a second fat-LTO link of most of the engine, a release
  line and a budget for the same code.

### 2. Stages and order

A run performs the stages `b`, `a`, `c`, `g` in this order (`--stage` selects some): the forget queue
first, since it costs nothing and an owner's forget must not wait behind a spend limit, then the
seedbed, then the history, then the summaries of people. The judges, stages d (ADR-0096) and e
(ADR-0178), run between `c` and `g`.

**Stage b, forget.** C7 0.8.0 adds `forget_take` (read only, the untaken rows by `id` after a
cursor) and `forget_done` (per row, in its own unit of work: a queued fact still current is closed
on the transaction axis with no new version, and the row is marked taken; a row already taken
changes nothing; an unknown id is `not_found` before any row). The night takes the queue in pages
of 100 and hands every page to `forget_done`. No model is called. A fact is closed, never deleted,
so `as_of` before the forget still answers it (ADR-0044); "clears" in ADR-0051 section 5 means this.

**Stage a, the seedbed.** `seedbed_take` in pages, oldest first, with a new optional `after` ref
(C7 0.8.0) so a batch left for the next night does not block the ones behind it within a run.
Records with `secret_ref` or `pin` go to `seedbed_done` without candidates: the edge decides their
own candidate, and no model sees a secret pointer or changes the owner's pin. The rest go in
batches of `night.seed_batch` records (default 20, see the amendment), cut earlier when the estimated prompt passes
`night.max_prompt_tokens`, one model call per batch. The answer names every record of the batch
once with its candidates (empty: the record is dropped as noise or a duplicate). Each candidate
keeps the record's `source_ref`, `source_kind`, `observed_at` and `private`, so its provenance is
the record's evidence (ADR-0055 section 6); the model gives entity, kind, attribute, fact, valid
time, TTL kind and confidence. `seedbed_done` with those candidates lets the edge decide: low
confidence, contradictions and ambiguous entities go to the digest as the edge already does.

**Stage c, history.** Stage c reads the archive sources `night.sources` lists (the engine's
`dialogue` and any imported ones, by name in config; no source name is in code), or every source
the archive names when it is `*`; an empty `night.sources` sorts no history. Over them it runs the
queue of ADR-0186: it lists every entry with C10 `list` (section 4), cuts the entries into units (a
run of a session's messages, a mail thread's or a calendar day's, a document, the slices of a file),
screens what holds nothing about the owner without the model, and sends the units that matter most
first. Tool output and system text are screened; every other author's messages are kept. A message
is cut at `night.message_chars` (default 3,000) because many user messages of an old runtime are
long injected prompts, and the lines of a call are numbered `[1]`, `[2]` and so on. One model call
per unit, or per pack of small units (ADR-0186 section 7). The answer holds the candidates, each
naming the number of the message that states it, and a short summary. Each candidate is proposed
with `source_kind` `raw` (`agent` for a retold one, ADR-0186 section 5), `source_ref`
`archive:<id>` of that message's item and `observed_at` its `at` (ADR-0055 section 6), and the
seeded records are handed to `seedbed_done` at once without candidates, so the edge decides them
the same night and stage a never sends them to the model again. The summary goes to the forest with
the time span of the unit's messages (ADR-0079).

Before it takes stock, stage c asks the archive once per run to pull the engine's
dialogue (C10 `sync`), since `list` pulls nothing (section 4) and the archive pulls on its own only
at its start and on `search`: the stock then holds the dialogue up to the run's start. `pulled` of
the `total` line counts the items the pull put. When the pull answers `synced` false, or fails
after its tries, the night reads `health` for its `sync_error` and reads the archive as it is:
`pull_error` of the `total` line holds the failure with the `sync_error`, the summary line names
it, and the run's stop does not change.

Before stage d the night waits for the hints of the run's facts. The garden hints a fact its edge
accepted in the background, after embedding it, and `reconcile_take` hints lexically only facts
an hour old, or all of them in a garden without an embedder (ADR-0096 section 1). A run that is not
a dry run and selects stage d with stage a or c reads C7 `health` before its first stage: with
`dense` `off` stage d does not wait, since the take hints every waiting fact; otherwise
`reconcile.waiting` is the run's baseline. Before stage d takes its first item, when the edge
accepted a fact in the run, the night polls `health` every second until `reconcile.waiting` is
no more than the baseline or `dense` is `off`, at most `Settings::hint_wait` (600 s, no
`paseka.toml` key). The facts waiting at the run's start are earlier runs' facts that wait for
the hour rule or have no vector, so they do not hold the wait; an earlier fact that leaves the
queue during the run ends the wait one fact sooner, and a fact another writer proposes during the
run holds it. When the bound runs out stage d takes what the garden hinted; the summary line
names the timed-out wait (section 5). The `total` line has `hint_wait` (seconds waited),
`hint_wait_timed_out` and `hint_waiting` (the facts still waiting over the baseline when the
wait ran out, else 0).

**Stage g, the summaries of people.** The garden says who is due a summary and with which facts, and
keeps what the night hands back (C7 `summary_take` and `summary_done`, ADR-0199 section 7). The stage
runs last, so a summary rests on the merges and verdicts of the same night, and it runs after stage
a or c met their limit or failed, as the judges do. It walks `summary_take` until nobody is due or
its money ends (section 6), with `night.summary_min_facts` as the least number of facts of a person
who is neither the owner nor marked important. A call holds as many people as `night.max_tokens`
holds answers of `PACK_ANSWER_TOKENS` (two at the defaults), within `night.max_prompt_tokens` and
at most `MAX_SUMMARY_PROMPT_TOKENS`; a person's facts go newest first, as many as fit. The
prompt (`night/person_summary.txt`) gives names and facts as data and asks for one to five statements
per person in the language of the facts, each with the ids of its facts: who this is, how they
relate to the owner, what is going on now; nothing the facts do not say, nothing past as present, no
secret value.

No person is sent twice in a run, so stage g asks no malformed answer again. A person whose part of
the answer is defective, missing or repeated, or whose summary the garden refuses, keeps the summary
they had and is due on the next night; an unreadable answer costs only the people of its call. The
summary goes only to `summary_done`: the stage proposes no fact, and no stage reads a summary.

Every write of a fact goes through `propose` and `seedbed_done`, the garden's one write path (ADR-0055
section 2). The prompt asks the model to keep passwords, tokens, keys and card numbers out of
facts; the garden itself refuses no value for looking like a secret (ADR-0156 section 0.1).

### 3. The extraction call

One C4G `turn` per batch, or per unit or pack of units, on `night.route` (default `small`, the cheap
alias of the example config), with `night.max_tokens` output tokens (default 8,192), no tools, no
cache mode, within `night.timeout` seconds (default 600). The system prompt fixes a strict JSON
answer: an object with exactly the keys of its stage, candidates with exactly `entity`, `kind`,
`fact`, `about` and the optional `attribute`, `valid_from`, `valid_to` (dates `YYYY-MM-DD`, a date
before 1970 proposed as a negative Unix time, C7 0.22.0), `ttl_kind`, `confidence` and, in stage c,
`message`. A code fence around the object is accepted. The answer is malformed when it is no JSON
object, has another top-level key, lacks its summary, gives `records` or `candidates` that is not a
list, names a record ref that is missing, unknown or repeated, or stops at `max_tokens`. A
candidate that breaks its own schema (another key, a wrong type, a missing required key, an unknown
kind or `about`, a confidence outside 0 to 1, a message number not in the request) is dropped alone
and the rest of the answer is kept; its batch's or call's report line lists each drop under
`dropped` with its reason, key and value (a number or a short word, never the fact's text), and the
`total` line counts them in `dropped`. An unknown `ttl_kind` is read as absent, and so is a
`valid_from` or `valid_to` text that is no full date: a day without its year (`05-14`, `May 14`) or
any other text. The prompts ask to leave such a day out of the dates and keep it in the fact as
written, so a yearly date (a birthday, an anniversary) is a fact without a start, never a dropped
candidate. A malformed answer is asked once more with the same system prompt and the prompt
extended by one line that names the parse error and asks for an answer in the schema (stage g asks
once, section 2); a second malformed answer leaves the batch or the call's units as they are: its records stay unprocessed, its
units stay in the queue for the next night, and the run goes on with the next. No record is marked
done without an outcome.

`about` says whom or what the fact is about: `owner`, the owner themself; `person`, someone in
the owner's life named by the entity; `world`, a place, item, event or other thing of the owner's
life; `assistant`, the assistant's own operation (its servers, deployments, code changes, cards,
jobs, tokens, credentials' expiry, disk and backups); `outsider`, a person or family the owner only
discussed, helped with a document or read about, with no stated tie to the owner. Both prompts
define the five values and say that a fact about someone else's relatives, age or plans is never
written on the owner's entity. The screen is deterministic and lives in the one function that
turns a candidate into a `propose` request for both stages: a candidate with `about` `assistant`
or `outsider` never reaches `propose` or `seedbed_done`, nothing else about it is written, and the
report's `total` line counts it in `screened_assistant` or `screened_outsider`. The same function
proposes a candidate with `about` `owner` on the entity of id `owner` as a person, whatever entity
name and kind the model gave it (C7 0.21.0). The garden screens no text (ADR-0156 section 0.1).

A call the garden answers `503 busy`, and a call to the garden, the archive or the gateway whose
connection is reset, breaks or ends before the whole answer, is sent again after 1, 2, 4, 8 and
16 s: at most 6 tries and 31 s of waiting (the tests set a smaller base). A garden or archive
call is sent again only where a repeat applies nothing twice: the reads (`seedbed_take`,
`forget_take`, `reconcile_take`, `merge_take`, `summary_take`, `list`, `health`), `sync` (a pull
puts only what the archive lacks), `seedbed_done` (a processed record
answers its stored outcomes), `forget_done` (a taken row changes nothing), `reconcile_done` (a
judged fact answers its stored outcomes; the repeat leaves out the judge's counts, which the
garden adds before the items, so they may be lost but never counted twice), `summary_done` (a
summary takes the place of the person's previous one) and `forest_put` (an equal record answers
`duplicate`) after either failure; `propose` after `busy` only, since a lost
answer may have recorded a refusal; `merge_done` never, since each call adds a verdict row per
pair. A failed try of a model call charges nothing. The `total` line counts the repeats in
`repeated`, and the summary shows them when there are any. Any other gateway error
(`quota_exhausted`, `unavailable`, `overloaded`, a timeout), any other failure of the garden or
the archive, and the last failure of the tries stop the run with exit 1, except a failed pull
before stage c (section 2), the error in the
summary with the number of tries; what was done stays done.

The prompt estimate is `ceil(ascii / 3.5 + other / 2)` characters, since Cyrillic text takes
about two characters per token where English takes about four.

### 4. C10 `list` and the archive's entry order

C10 0.5.0 adds `list`: the entries of one source after a cursor `seq`, ascending, at most `limit`
(1 to 500), each with its item id, metadata and the head of its indexed text (`text_chars`, at
most 16,384), never the original bytes; a page ends early before 786,432 bytes of body, and
`more` says whether entries follow. It runs no `sync`.

`seq` is a new table of the archive (schema version 4): one row per `(source, external_id)` with
an `AUTOINCREMENT` key, filled at the upgrade in the order the archive already lists entries
(`put_at`, rowid) and for every later entry in the transaction that stores it. The implicit rowid
of `entries` is no cursor, since `VACUUM` may renumber it, and stored rows are never rewritten
(ADR-0076), so the order lives in a table of its own. A deleted entry leaves a gap; a `seq` is
never given twice.

### 5. The cursor and the report

The night keeps its state in the directory `night.state` (`ULEI_NIGHT_STATE` wins; the unit sets
it to its `StateDirectory`), owner-only:

- the queue's files (ADR-0186 section 6). A unit is appended to `queue-done.txt` once its forest
  record is stored, so a stopped run resumes at the next unsent unit and a unit done is never sent
  twice. Between a unit's last `propose` and that line a kill sends the unit again on the next run;
  `propose` of an equal candidate answers the stored record (ADR-0055 section 2), so the garden
  gets no second record. A unit whose answer was malformed twice gets no line: it stays in the
  queue and is sent again on every later night.
- `people.json`, the ledger of people (ADR-0186 section 8).
- `cursor.json`, in a directory where a release before the queue walked a list: read as the floor
  under the queue (ADR-0186 section 6), never written.
- `runs/<start>-<pid>.jsonl`, one JSON line per call (stage, batch or unit, its counts, tokens,
  USD and, for a unit, its forest record) and a last `total` line; written as it goes, so a
  killed run keeps its lines.

Stages a and b keep no cursor: the garden's `processed_at` and `taken_at` are theirs.

The one-line summary on stderr: `ulei-engine night: <stop> taken <n> proposed <n> accepted <n>
digest <n> refused <n> malformed <n> dropped <n> cleared <n> sessions <n> waiting <n> judged <n>
tokens <in>/<out> usd <x> [repeated <n>] in <s> s`, then `: <error>` when the run failed,
`; <n> facts deferred to the next night` when stage d left any, or that their count could not be
read (ADR-0186 section 8),
`; summaries written <n> refused <n> left <n> calls <n> usd <x>` when stage g ran,
`; archive pull failed: <error>` when the pull before stage c failed (section 2),
`; hint wait timed out after <s> s with <n> waiting` when the wait for hints before stage d ran
out (section 2), and, when stage c is selected, one segment per source it reads, a list in
configuration order:

- `; <source> taken <n> [skipped <n> (<reason> <n>, ...)] [stopped]`: `taken` counts the entries
  of the units this run sent and the model answered; `skipped` the source's other entries, by
  reason in the order below, a reason of 0 left out and the parenthesis absent when nothing was
  skipped. `stopped` marks a source with units left in the queue.
- `; <source> empty`: the archive holds no entry of the source. C10 `list` answers a source name
  the archive does not hold with no entry, so a misspelt name reads `empty` too.
- `; <source> not_reached`: the run failed before its stock was counted.

The reasons:

- `role`: the screen left the entry out (ADR-0186 section 2: a service role, a duplicate, blank
  text and the like);
- `earlier`: an earlier run sent it;
- `not_reached`: a unit of it is left in the queue, because the run stopped before it (session
  limit, spend limit, failure) or its answer was malformed.

A dry run prints the same segments, counting as taken the units it would send. The `total` line's
`sources` holds the same per source: `source`, `state` (`walked`, `empty`, `stopped` or
`not_reached`), `taken`, `skipped` and `reasons`, an object of every reason with its count.
Its `summaries` holds stage g's `written`, `refused`, `left`, `calls` and `usd`, `null` when the
stage did not run; the calls and the USD are part of the run's own.

### 6. Money

One budget bounds stages a, c and g of a run (`night/budget.rs`), the first of these that is known:

1. `night.max_usd` or its variable when set, 0 included; nothing is asked then;
2. `night.weekly_share` (above 0 and at most 1, default 0.05) of the weekly limit of the
   subscriptions `night.route` runs on, as they stand now;
3. the same share of that limit with at least one login by its stored estimate, at most 14 days
   old, in `weekly-limits.json` of the state directory;
4. 1 USD, with the reason no limit is known.

The weekly limit (`weekly_limit.rs`) is, per login of the route's vendors, the cost at the night's
prices of the tokens the gateway's usage ledger counts since the login's weekly window opened, over
the share of the window qbd says is used. It needs `api.qbd_bearer_file`; qbd answers at
`api.qbd_socket` (default `/run/qb/qb.sock`). A share under 0.05 gives no estimate. The night asks
once, at the start of a run with stage a, c or g that is not dry, and no failure of qbd or of the
ledger ends a run. The summary line names the budget and its source after the USD spent, and the
`total` line in `budget`: `usd` and `source`, which is `max_usd`; `estimate` with the `used` share
of the week; `last estimate` with the `date` of the oldest one; or `default` with the `reason`. An
estimate that leaves logins out counts them in `left_out`; no login is named.

A run with stage g and stage a or c sets a tenth of the budget (`SUMMARY_SHARE`) aside for stage g
before the first call, so a long history cannot keep the summaries waiting for months. A tenth of
the default budget covers, at the default prices, three calls of the largest prompt with their
answers: the owner's and two for the people behind them. Beside stage g, stages a and c keep their
answers within their own part: a call of theirs starts only when that part covers, beside the calls
in flight, its estimated input and `PACK_ANSWER_TOKENS` of output per unit (a seedbed batch or a
label call counts as one), at most `night.max_tokens`, and the judge's reserve (ADR-0186 section 8)
takes nothing the calls in flight hold. Only answers longer than that can take them over their part,
and what they spend over it comes out of stage g's share. What stage g does not need of its share
stays unspent. A run with stage g and neither a nor c gives it the whole budget. A call of stage g
starts only when the money left covers its input and `PACK_ANSWER_TOKENS` of output per person,
several times what the prompt asks for, so the summaries do not take a run over its budget; a call
of several people that it does not cover is sent person by person.

The judges have budgets of their own, `night.judge_max_usd` each (ADR-0096 section 3, ADR-0178
section 6); stage d's also draws on this one (ADR-0186 section 8).

The cost of a call is its last C4G `usage` event priced by `night.price_input`, `price_output`,
`price_cache_read` and `price_cache_write` (USD per million tokens; defaults 1.0, 5.0, 0.1 and 1.25,
to be set to the route's model). A judge's call, and without stage g a call of stages a and c,
starts only while the spend so far plus its estimated input cost stays under its budget, and the
stages stop once the spend reaches it, so they pass it by at most the output of the calls in flight.
The stop is clean: the queue and the garden hold exactly what was done, and the next run goes on
from there. C4G's `GET /v1/model/spend` answers only the gateway's own uid and counts per login, not
per caller, so the night cannot use it. A call without a `usage` event is priced from its estimates.

`--dry-run` calls no model and writes nothing to the garden, the archive or the state directory, so
it asks the archive for no pull, estimates stage c over the dialogue of the archive's last pull,
stage d over the facts already hinted, without the wait for hints, and stage g over everyone due: it
reads the same pages and prints per stage the records, units (`sessions`), messages and calls it
would send, the estimated input tokens and the estimated cost, the output taken as a quarter of the
input and at most `night.max_tokens` per call. `--limit-sessions N` ends stage c after N calls.

### 7. Unit and timer

`deploy/systemd/ulei-night.service` is `Type=oneshot` with `ExecStart=%h/.local/bin/ulei-engine
night`, `StateDirectory=ulei/night`, writes only that directory, `RestrictAddressFamilies=AF_UNIX`
(the gateway, the garden and the archive by their sockets), the hardening of its neighbours,
`MemoryMax=256M`, `TasksMax=17` (the main thread and the 16 callers of the most
`night.concurrency`, ADR-0186 section 7) and `TimeoutStartSec=6h`. Without `[Install]`: the timer
`ulei-night.timer` (`OnCalendar=*-*-* 03:30:00`, `RandomizedDelaySec=15min`, `Persistent=true`)
starts it. `deploy/install.sh` installs both and prints the timer's enable command as a step of its
own, after a dry run; `ci/units_run.py` starts the service once on its synthetic config.

### 8. C9

Section `night`: `route`, `state`, `max_usd`, `weekly_share` (section 6), the four prices,
`max_prompt_tokens` (1,000 to 100,000, default 60,000), `max_tokens`, `timeout`, `seed_batch` (1
to 100), `sources`, `separator`, `roles`, `message_chars` (200 to 16,384) and `summary_min_facts` (1
to 100, default 5). `separator` and
`roles` have no effect: the engine does not read them, and a file that sets them loads. It also
reads `qb.socket`, `garden.socket`, `memory.socket`, `api.qbd_socket` and `api.qbd_bearer_file`;
stage c needs the archive only when `sources` names one.

## Consequences

- The seedbed is emptied night by night within the spend limit, and the imported history is
  sorted unit by unit over as many nights as its budget needs; the runbook
  `docs/dev/runbooks/night-gardener.md` starts with a dry run.
- A live `dialogue` session is sent as the part written before the night and its continuation on
  a later night; the continuation's transcript starts where the last one ended.
- A queued fact that expired before the night is already closed by the expiry pass, which writes
  a current history copy with a `valid_to` in the past; `forget_done` answers it `closed: false`
  and drops its re-check, and the copy answers only questions about a valid time before the
  expiry.
- `ci/night_run.py` checks the night end to end on the released `ulei-engine`, `ulei-garden` and
  `ulei-memory` with a scripted gateway, in the `release` job.

## Amendment: seedbed batches that hit `max_tokens`, and the night on a host of case (b)

Date: 2026-11-26

On a real seedbed of about 10,000 records, 30 of 40 batches of 50 records answered with a
`max_tokens` stop on both attempts at `night.max_tokens` 8,192: about 160 output tokens per record,
so 50 records need about 16,000. Both attempts were paid for and the batches were left. Asking the
same prompt again cannot help. With 20 records every batch was done on its first attempt.

- The default of `night.seed_batch` is 20 (C9 0.9.1, description only); its range stays 1 to 100.
- In stage a, an answer that stops at `max_tokens` is not asked again. The batch is split into two
  halves, sent in turn, each split again on the same stop down to one record. A single record
  whose answer still stops at `max_tokens` is left with `why` `the answer hit max_tokens`. Each
  half keeps the outcome rules of a batch: done with its outcomes, or left; no record is lost or
  done without an outcome. The report has one `seedbed` line with `outcome` `split` per split
  and the `total` line counts them in `split`. The spend limit is checked before every call, so
  it may stop a run between two halves; the records not yet sent stay in the seedbed. The dry run
  still estimates one call per batch of `night.seed_batch`.
- Stage c keeps its behaviour: a unit answered at `max_tokens` is asked once more, then left. A
  unit's summary covers it whole; halving it would need a new rule for units and summaries, which
  this change does not make.
- On a host of case (b) (ADR-0069 section 2) `ulei-night.service` takes the clients' drop-in
  `deploy/systemd/system/client-no-userns.conf` as `90-system-engine.conf`, like the other user
  units that reach the engine's or the inbox's sockets; `docs/dev/runbooks/night-gardener.md`
  section 1 and `docs/dev/runbooks/mvp-pilot-cutover.md` 6.3 install it.

## Amendment: a failed unit does not end the history

Date: 2026-11-26

On a real history of about 5,000 sessions about 1 of 45 sessions answered malformed twice. A run
that stopped at such a session needed hundreds of nights for a full pass, and its `done` said the
history was sorted when it was not.

- A failed unit stays in the queue and the run goes on with the next one. It is sent once per run,
  on every later night until it is done.
- A run whose stages end while failed units wait stops `done_with_failures`, a clean end with exit
  0. The `total` line and the stderr summary count them in `waiting`.
- The dry run counts a failed unit in `sessions` with every other unit of the queue.
