# Runbook: the night gardener

A procedure run on a live host, never in CI: the owner, or an agent on the owner's behalf, runs it on the deployment
host, as the account that runs the paseka units. It sets up `paseka-engine night` (ADR-0078) under
its timer, checks a dry run first, makes the first full pass over an imported history within a
budget, and reads the run report and the digest. Every step names its command, what it must show,
and how to roll it back. A step that fails stops the run: record the command, its output and exit
code and `journalctl --user -u paseka-night -n 50`, then roll back from that step upwards.

Placeholders. Fill them on the host only; never write a value into this repository.

| Placeholder | Meaning |
|---|---|
| `<PASEKA_CHECKOUT>`, `<RELEASE_DIR>` | A checkout of the release's commit and the release directory, as in `docs/dev/runbooks/mvp-pilot-cutover.md` 1.3. |
| `<CONFIG_HOME>`, `<STATE_HOME>`, `<RUNTIME_DIR>` | `$XDG_CONFIG_HOME` (default `$HOME/.config`), `$XDG_STATE_HOME` (default `$HOME/.local/state`) and `$XDG_RUNTIME_DIR` (`/run/user/<uid>`) of the account. |
| `<ROUTE>` | The cheap route alias of the gateway the night calls; it must be in the gateway's config. |
| `<PRICES>` | The USD prices per million tokens of `<ROUTE>`'s model: input, output, cache read, cache write. |
| `<SOURCE>` | An archive source the history comes from: `dialogue` for the engine's own, or the name an import gave (`docs/dev/runbooks/memory-archive.md`). |
| `<BUDGET>` | The USD stages a, c and g of one night may spend. |

The night needs the gateway (`qb.socket`), the garden (`garden.socket`, `docs/dev/runbooks/garden-service.md`)
and, for the history, the archive (`memory.socket`, `docs/dev/runbooks/memory-archive.md`) running.
Its unit writes only `<STATE_HOME>/paseka/night/` and reaches the three by their sockets.
Its stage f, on by default, also asks the engine (`engine.c6_socket`) to write the previous day's
summary (ADR-0188); the engine writes it, and the night's summary line ends with
`day summary <day>: <state>`, which never changes the run's exit status.

## 1. Install

`deploy/install.sh` puts `paseka-night.service` and `paseka-night.timer` in place with the other
units; the night is the subcommand `night` of `paseka-engine`, so no binary is added:

```sh
<PASEKA_CHECKOUT>/deploy/install.sh <RELEASE_DIR>
systemctl --user daemon-reload
systemctl --user cat paseka-night.service paseka-night.timer
```

Expected: both units printed. The timer is not enabled yet.

On a host whose engine runs as the system unit (`mvp-pilot-cutover.md` 6.3, case (b)), give the
night the clients' drop-in, as for the inbox, the channel, the archive and the garden; without it
the run cannot reach the sockets and stops at its first call:

```sh
d=${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/paseka-night.service.d
install -d -m 0755 "$d"
install -m 0644 <PASEKA_CHECKOUT>/deploy/systemd/system/client-no-userns.conf "$d/90-system-engine.conf"
systemctl --user daemon-reload
```

The file is `~/.config/systemd/user/paseka-night.service.d/90-system-engine.conf`.

Roll back: nothing to undo; the units stay unused until the timer is enabled. Remove the drop-in
with the rest of case (b).

## 2. `[night]` in `paseka.toml`

Add the section of `docs/paseka.example.toml`, with a small fixed budget for the first runs:

```toml
[night]
route = "<ROUTE>"
state = "<STATE_HOME>/paseka/night"
max_usd = "0.5"
price_input = "<input price>"
price_output = "<output price>"
price_cache_read = "<cache read price>"
price_cache_write = "<cache write price>"
sources = "*"
```

`sources` names what stage c reads: `"*"` every source of the archive, which the template of a new
install writes, or a list such as `"dialogue,<SOURCE>"` those sources only. The night takes stock of
them and sends the groups that matter most first, the rest staying as a queue in `state`
(ADR-0186). It reads files, mail by thread, calendar events by the day they happen, one session
each, and every author's messages of a conversation. The archive gives no thread id, so a thread is
the mails of one source with the same subject, reply and forward marks left out: unrelated mails of
one subject are read together, and a reply under a new subject apart.
A rerun of `deploy/bootstrap.sh` keeps the list an install has. Changing the list sends no unit
again: `state` keeps what was done of every source, listed or not. What an earlier release sorted
of a listed source, by its `cursor.json` in `state`, is not sent again either; the files, mail,
calendar events and other people's turns it left out of that source are.
`state` is the unit's state directory; the unit also sets `PASEKA_NIGHT_STATE` to it. Tool output
and system text stay out of the transcripts; a message is cut at `message_chars` (default 3,000).
The keys `separator` and `roles` have no effect; a `paseka.toml` that sets them still loads.

`max_usd` fixes the budget of stages a, c and g (section 6d). Without it a run spends `weekly_share` (default
`"0.05"`) of the weekly limit of the subscriptions `<ROUTE>` runs on, at `<PRICES>` (ADR-0078
section 6). That needs `api.qbd_bearer_file`, which `deploy/bootstrap.sh` sets in root mode, and the
gateway's usage ledger with a line from before the weekly window opened. A week used under 5% gives
no estimate; the last one, kept 14 days in `state`, stands in, and without one the budget is 1 USD.
Once the runs of steps 3 and 4 look right, remove `max_usd` to follow the subscription.

Roll back: remove the section.

## 3. A dry run

```sh
PASEKA_NIGHT_STATE=<STATE_HOME>/paseka/night ~/.local/bin/paseka-engine night --dry-run
```

Expected: exit 0 and one JSON line per stage: `b` the forget rows waiting, `a` the seedbed
records and the calls they make, `c` the units of the history not yet sorted (`sessions`), their
messages and calls, each with `tokens_in`, `tokens_out` (taken as a quarter of the input) and `usd`;
`d` the facts already hinted for the judge and its calls (ADR-0096), with no wait for the
hints of new facts (section 6); `e` the pairs of entities
one `merge_take` offers and the merge judge's calls over them (ADR-0178); `g` the people due a
summary and the calls for them (section 6d).
Nothing is sent to the model and nothing is written, so the archive is asked for no pull: `c`
counts the dialogue up to the archive's last pull. The sum of `usd` is what a full pass costs at
`<PRICES>`; `--stage c --limit-sessions 20` estimates the first twenty calls only. The summary
line on stderr ends with the source segments of section 4, counting as taken what a run would
send.

Of stage `c`, `items` counts every entry of the sources read, `sessions` the units no earlier night
did, the failed ones among them, and `calls` is smaller than `sessions` when small units share a
call. Labels and quotas are not estimated: a run whose budget does not fit every unit also spends
up to 12% of it on label calls, and sends the units in another order. The dry run reads the text of
every pending unit, so it takes longer the more is left.

Roll back: nothing to undo.

## 4. One small run by hand

```sh
systemctl --user start paseka-night.service
journalctl --user -u paseka-night -n 5
```

Expected: the start returns once the run ends; the journal's last line is
`paseka-engine night: <stop> taken <n> proposed <n> accepted <n> digest <n> refused <n> malformed <n>
dropped <n> cleared <n> sessions <n> waiting <n> judged <n> tokens <in>/<out> usd <x> budget <y>
(<source>) in <s> s`, then one segment per source read, a list in its order, and
`; report <file>`. `<stop>` is `done`; `done_with_failures` when `waiting` units of the history
failed and are tried again on the next runs, or when an answer of the garden or the archive over
the client's body limit (1 MiB) ended a stage early; or `spend_limit` when the budget ran out
first, for the extraction, for the facts earlier nights left to the judge (section 6) or for the
summaries of people (section 6d). All three
are clean ends with exit 0. A garden answer `busy` and a connection to the garden, the archive or
the gateway lost before the answer are sent again, at most 6 tries within 31 s (ADR-0078 section
3); the line then shows `repeated <n>` before `in <s> s`. `failed` (exit 1) names the daemon or
the gateway error after `in <s> s`, with `after <n> tries` when the tries ran out; what was done
before it stays done.

`budget <y>` is what stages a, c and g could spend, while `usd <x>` counts the judges' calls too; a
run without any of the three names none. `<source>` is `max_usd`; `estimate, <n>% of the week used`;
`last estimate of <date>` (UTC) when a login counts by its stored estimate; or
`default: <reason>`, where the reason says what to repair: `api.qbd_bearer_file is not set`, qbd
out of reach, no usage ledger in the gateway, or a week too fresh. `, logins left out: <n>`
follows an estimate that misses logins of the route's vendors, so the real limit is higher.

When facts still wait for the judge or for their hints as a run with stage d ends, `; <n> facts
deferred to the next night` follows: they are out of the garden until a later night judges them
(section 6). `; the count of deferred facts could not be read: <error>` means the garden's `health`
failed after the last stage: the run's work is done and its `<stop>` stands; read the count by hand
(section 6).

When stage g ran, `; summaries written <n> refused <n> left <n> calls <n> usd <x>` follows: the people
whose summary the garden stored, refused and never got, and what the stage cost, part of `usd <x>`
(section 6d).

Before it reads the history, stage c asks the archive to pull the engine's dialogue, so it sees
the dialogue up to the run's start. When that pull fails (the archive answers `synced` false, or
the call fails after its tries), `; archive pull failed: <error>` follows, before the source
segments, naming the call's failure and the archive's `sync_error`; the run goes on with the
archive as it is and keeps its `<stop>`. Check the engine's C6 socket the archive pulls from
(`docs/dev/runbooks/memory-archive.md`).

When stage d's wait for the hints of the run's facts ran out (section 6), `; hint wait timed out
after <s> s with <n> waiting` follows, before the source segments: the judge took what the
garden had hinted, and the `<n>` facts wait for a later night.

When an answer over the client's body limit ended a stage, `; stage <letter>: <daemon>: <method>:
body over the limit` follows, before the source segments, and the run report holds an
`over_limit` line with the stage, the method and that error; the next stages still ran. What the
stage left waits for the next night.

When the OS refused a thread of stage c's parallel callers, the run report holds one `callers`
line with the callers asked for (`asked`), those that ran (`running`, 0 when the stage called the
model on its own thread) and the OS error (`why`); the stage still ran to its end. Lower
`night.concurrency` or raise the unit's `TasksMax` in a drop-in.

Each source segment reads `; <source> taken <n> skipped <n> (<reason> <n>, ...)`, with only
`taken <n>` when nothing was skipped and ` stopped` at its end when units of the source are left in
the queue; `; <source> empty` when the archive holds no entry of it; `; <source> not_reached`
when the run failed before it counted its stock. The reasons (ADR-0078 section 5): `role` counts
the entries the screen dropped (tool output, duplicates, blank text and the like), `earlier` those
an earlier night sent, the ones of an earlier release's `cursor.json` among them, and `not_reached`
those left in the queue. A part of a session starts at its first message not sent before and holds
every one after it, so `taken` may count some an earlier release sent. A source with nothing new
reads `taken 0` with its past in `earlier`. A source that reads `empty` while it should have history
is a misspelt name in `night.sources` or a source the archive does not import.

To try a few calls first: `PASEKA_NIGHT_STATE=<STATE_HOME>/paseka/night ~/.local/bin/paseka-engine
night --stage c --limit-sessions 5`.

Roll back: the garden keeps what the run proposed; a fact is withdrawn with the engine's `forget`
of its evidence, which the next night clears (stage b).

## 5. Reading the report

The report is `<STATE_HOME>/paseka/night/runs/<start>-<pid>.jsonl`, one JSON line per call and a
last `total` line:

- `forget`: forget queue rows taken and facts closed.
- `seedbed`: a batch of records with its outcome: `done` with the edge's outcomes (`accepted`,
  `digest`, `refused`, `duplicate`), `as_written` for secret pointers and pins the edge decided as
  written, or `left` with `why` when the answer was malformed twice; its records wait for the next
  night. An answer that hits `max_tokens` is not asked again: the batch's line reads `split` and
  its two halves follow as lines of their own, halved again down to one record. A single record
  whose answer still hits `max_tokens` is `left` with `why` `the answer hit max_tokens`.
- `session`: a call of stage c, one unit of the history or a pack of small ones (`units`), with its
  source, group, first unit (`session`), messages, the id of its first forest record (`forest`),
  candidates and their outcomes; `left` with `why` when its answer was malformed twice. A `left`
  unit does not stop the run: the night goes on with the next one, and the unit stays in the queue
  and is tried again on each later run.
- `summary`: a call of stage g (section 6d).
- `dropped` on a `seedbed` or `session` line: the candidates of its answer dropped for breaking
  their schema, each with `why`, `key` and `value` (a number or a short word such as
  an unknown kind, never the fact's text); the rest of the answer went on (ADR-0078 section 3).
- `total`: the run's counts, `stop`, tokens and `usd`; `budget` holds the budget of stages a, c and
  g in `usd` with its `source` (`max_usd`, `estimate`, `last estimate` or `default`) and that
  source's `used`, `date`, `reason` and `left_out` (`null` when none of them ran);
  `summaries` holds stage g's `written`, `refused`, `left`, `calls` and `usd` (`null` without the
  stage); `split` counts
  the batches split, `dropped` the candidates dropped for breaking their schema, `waiting` the
  units of the history that failed in this run and are tried again;
  `pulled` counts the dialogue items the archive's pull before stage c put, and `pull_error`
  holds why that pull failed (`null` when it did not); `sources` holds the source segments'
  counts, one object per source with `source`, `state`, `taken`, `skipped` and `reasons`;
  `hint_wait` the seconds stage d waited for the hints of the run's facts, `hint_wait_timed_out`
  whether that wait ran out and `hint_waiting` the facts still waiting then (else 0);
  `deferred` the facts left for the next night (`null` without stage d, or when the count failed
  for the reason in `deferred_error`);
  `screened_assistant` and `screened_outsider` count the candidates dropped before the garden
  because the model classed them as about the assistant's own operation or about a person outside
  the owner's life (ADR-0078 section 3).

```sh
tail -n 1 <STATE_HOME>/paseka/night/runs/*.jsonl | tail -n 1
grep '"type":"session"' <STATE_HOME>/paseka/night/runs/<report> | head -n 3
```

The summaries are in the forest (ADR-0079), section 5a.

## 5a. Checking the forest after a night

Each unit stage c sent is a forest record in the archive's file: its summary, time
span, the run and route that made it, and links to the archive items it compresses. With the
`c10` helper of `docs/dev/runbooks/memory-archive.md` section 5:

```sh
c10 health '{}'
c10 forest_search '{"q":"<WORD>","limit":3}'
c10 forest_search '{"q":"<WORD>","source":"<SOURCE>","since":<UNIX_FROM>,"until":<UNIX_TO>}'
```

Expected: `forest` in `health` is about the `sessions` of the run reports since the first night;
`forest_search` answers `hits`, each with `session`, `text`, `from`, `to`, `producer` (`run` names
the report `runs/<run>.jsonl`) and `links`. A unit sent again (a run killed
before it wrote the unit to `queue-done.txt`) replaces its record: the old one stays in the file
and is never found. To the owner bot: `Search the archive
for <WORD>`; the answer's `forest` list holds the record with its `forest:<id>` ref and
`archive:<id>` refs, and the archive is not searched.

Fail: `forest` absent from `health` after a run with `sessions` above 0: the run's `total` line
has `stop` `failed` and its stderr line names the archive's error (`journalctl --user -u
paseka-night.service`); the unsent unit waits for the next run. A `forest_put` refused
`not_found` names an entry deleted from the archive during the run; the next run sends that
unit again without it.

Forget a summary with the engine's `forget` and its ref `forest:<id>`; `undo` brings it back. A
summary of a dialogue session that holds a message forgotten in the journal is never shown by
`archive_search`.

## 6. The digest, the judge and its changes

Candidates of low confidence, contradictions of an attribute and ambiguous entity names wait in
the garden's digest for the owner, and so do the contradictions the judge of stage d recorded
between a new fact and an earlier one, each with the judge's one-line reason in `note`
(ADR-0096). Nothing is pushed to the owner; the digest is read on demand:

```sh
curl -sS --unix-socket <RUNTIME_DIR>/paseka/garden.sock -d '{}' http://localhost/v1/digest
```

Expected: the open items with their reasons. The owner settles each with C7 `resolve`; the
night never decides them.

A new fact without an attribute is not in the garden until stage d judged it or the garden found
nothing to compare it with: `search`, `pointers`, `dated`, `people` and the core profile leave it
out, also for an `as_of` in the past (ADR-0096 section 1). Until then the record of what was said in the day
answers for it, marked `unprocessed`; a fact from the imported history has no such stand-in. When
a fact the night accepted is not found, look at `health.reconcile` first: `waiting` counts the
facts without hints yet, `hinted` those the judge has left. Run stage d alone to let them in:

```sh
curl -sS --unix-socket <RUNTIME_DIR>/paseka/garden.sock -d '{}' http://localhost/v1/health
~/.local/bin/paseka-engine night --config <CONFIG_HOME>/paseka/paseka.toml --stage d
```

Expected: `waiting` and `hinted` fall to 0 unless the judge's budget ran out, its call failed or
left a fact undecided, or the embedder is down (hints then come after an hour).

Stage d also merges a new fact into an earlier one that says the same (the earlier wording stays
and its `proof_count` rises) and applies a supersede its rule allows (ADR-0096 section 2),
silently. Each change is recorded with both facts, the judge's model and reason and the
embedder's model, and can be listed and reversed:

```sh
curl -sS --unix-socket <RUNTIME_DIR>/paseka/garden.sock -d '{"limit": 20}' \
  http://localhost/v1/reconcile_review
curl -sS --unix-socket <RUNTIME_DIR>/paseka/garden.sock -d '{"change_id": 42}' \
  http://localhost/v1/reconcile_undo
```

Stage e's entity merges (section 6b) are listed and reversed the same way:

```sh
curl -sS --unix-socket <RUNTIME_DIR>/paseka/garden.sock -d '{"limit": 20}' \
  http://localhost/v1/merge_review
curl -sS --unix-socket <RUNTIME_DIR>/paseka/garden.sock -d '{"merge_id": 7}' \
  http://localhost/v1/merge_undo
```

Stage e never offers a pair of two kinds, such as a flat stored as a place and as an item. Merge
one by hand with the kind that stays in `into_kind`; the answer's `outcome` is `merged` with its
`merge_id`, or `refused` with `why`:

```sh
curl -sS --unix-socket <RUNTIME_DIR>/paseka/garden.sock -d '{"judge": "owner", "items": [{"a": "<ITEM_ID>",
  "b": "<PLACE_ID>", "decision": "same", "reason": "<WHY>", "into_kind": "place"}]}' \
  http://localhost/v1/merge_done
```

An undo writes the retracted fact back as current and keeps the pair from the judge for good;
a merge undone brings the merged-away entity back with its names and facts, and its pair is not
offered again. An agent reads both lists with its tool `garden_review`, the merges with `list:
merges`. The run report has one `judge` line per
call with counts only, and the totals `judged`, `merged`, `superseded`, `contradictions`,
`stale`, `judge_failures`, `judge_timeouts`, `judge_dropped` and `judge_usd`; the garden's `health` has the
anonymous counters under `reconcile` (facts waiting and hinted, verdicts, undos, the judge's
calls and tokens, the wait from a fact to its verdict in buckets). They stay on the host.

The answer is read per new fact: a fact the answer leaves out, names twice or names with a
defective verdict (a hint that is not one of that fact's own, an unknown relation, another key)
is left undecided, none of its verdicts applied, and waits for the next night; the call's other
facts are applied. The `judge` line counts such facts in `dropped`, the totals in
`judge_dropped`; nothing is reported to the owner. Only an answer with no JSON object of items,
or one that decides no fact, is malformed: asked once more, then the call's facts wait
(`judge_failures`).

Before its first take, stage d waits for the hints of the facts the run's stages a and c had
accepted, so the judge sees them whatever the speed of the garden's embedding (ADR-0078 section
2): the night reads the garden's `health` once before its first stage and polls it every second
until `reconcile.waiting` falls back to that count, for at most 600 s. A garden without an
embedder (`dense` `off`) is not waited for. A wait that ends in time shows only in the total's
`hint_wait`; one that runs out is named on the summary line (section 4). A timeout every night
points at the embedder: check the garden's `health` for `dense`, `vectors_missing` and
`passages_skipped` (`docs/dev/runbooks/garden-service.md` section 5).

The judge spends from `night.judge_max_usd` (default 0.5 USD), beside the budget of stages a and
c, and runs after stage a or c met their limit; facts it leaves wait for the next night, out of
the garden, and the run counts them in `deferred`. The next night judges them before it extracts
anything new (ADR-0186 section 8); when `night.judge_max_usd` ends on them it goes on with money
of that budget, counted in the total's `judge_reserved`, and the extraction runs on the rest. When
both end first the run extracts nothing and stops `spend_limit`. A `deferred` that stays above 0
night after night means the judge's load is over both budgets, its calls fail (`judge_failures`,
`judge_dropped`) or the garden's embedder is down: raise `night.judge_max_usd` for the first. A
run with `--stage d` judges only, on `night.judge_max_usd` alone. Before trusting a new route as
the judge, run the judge eval by hand:

```sh
python3 ci/judge_eval.py --gateway <RUNTIME_DIR>/qb.sock --route small
```

Without a qb route, the same eval runs through the Claude Code CLI on the account it is logged
in to (each call a context-free headless session: empty working directory, the judge prompt as
the whole system prompt, no tools; `--limit 6` is a cheap smoke run):

```sh
python3 ci/judge_eval.py --claude --model sonnet --out judge-eval.json
```

It prints case accuracy overall and per gold relation with the number of cases `scored`; cases
of failed calls (`cases_failed`) and dropped ones (`cases_dropped`) are unscored and counted
apart, so compare runs on the same `scored` count. `--save-raw DIR` keeps the raw replies of
calls with a malformed attempt or a dropped case; `--rescore FILE` scores an earlier `--out`
file again without a model.

With `--gate` the eval exits 1 unless the judge meets all of:

| Metric | Threshold |
|---|---|
| silent-damage rate (`duplicate` or `supersedes` on a pair known compatible) | at most 0.5 % |
| duplicate precision | at least 0.98 |
| contradiction precision | at least 0.80 |
| supersedes recall (gold fact among the hints) | at least 0.75 |
| contradiction recall (gold fact among the hints) | at least 0.60 |
| failed calls' cases plus dropped cases, of all cases | at most 5 % |

These thresholds are provisional: they were set from the first three-model run (report E19,
judge-v1 on Haiku, Sonnet and Opus). The recall floors are deliberately loose, because a miss
leaves memory untouched while damage does not; the damage and precision bounds are the ones a
route must not fall below before it judges silently.

### 6a. The judge eval in CI

The workflow `judge-eval.yml` runs the same eval through the Claude Code CLI (`--claude --gate`,
default model `sonnet`) against a real model. It is informational and never a required check. It
runs:

- on pull requests into main from branches of this repository that change the judge's prompt
  (`crates/engine/src/night/judge.txt`), its parser and stage (`night/judge.rs`, `extract.rs`,
  `stages.rs`, the prompt's golden file), the garden's hint selection (`crates/garden/src/judge.rs`,
  `edge.rs`), `ci/judge_eval.py`, `ci/reconcile_eval/`, the pinned CLI in `ci/claude-cli/` or
  the workflow itself; a fork's pull request skips it, since the run would hold the credential;
- weekly, Wednesdays 03:41 UTC, to catch drift of the model behind the alias;
- by hand: `gh workflow run judge-eval.yml -R pasekahq/paseka -f model=sonnet`, with
  `-f limit=25` for a smoke run of the first 25 cases.

It needs one of two repository secrets, used only by this workflow: `CLAUDE_CODE_OAUTH_TOKEN`, a
subscription token (`claude setup-token` on a machine logged in to the subscription, then
`gh secret set CLAUDE_CODE_OAUTH_TOKEN -R pasekahq/paseka` and paste it), or `ANTHROPIC_API_KEY`
(`gh secret set ANTHROPIC_API_KEY -R pasekahq/paseka`); with both set, the token is used. With
neither, the job ends green with the notice `judge eval skipped: no Claude credential` and
calls nothing. A full run on Haiku took about 6 minutes and cost about 0.05 to 0.07 USD; on Sonnet
it costs more.

The step summary shows the model id, cases scored of 419, failed calls, dropped facts, accuracy,
precision and recall per relation, silent damage, each gate threshold with pass or fail, the
cost and the wall time; the artifact `judge-eval` (30 days) holds `judge-eval.json` and the raw
replies of calls with a malformed attempt or a dropped case. The job fails when the gate fails
(the unscored-cases threshold covers failed calls), and with the CLI's own message when the
credential is refused or a usage limit is hit.

Read a red run with the noise in mind: two Haiku runs of the same prompt differed in 18 of the
419 cases (9 each way), and per-relation rates moved by up to 1.5 points. Haiku clears the
recall floors by a few cases only (supersedes 0.806 against 0.75, contradiction about 0.70
against 0.60), so a single run that misses one recall threshold by a case or two is not yet a
regression: run it again before acting. A miss of silent damage or duplicate
precision is not noise.

## 6b. Stage e: entities that are one

Stage e runs after stage d. It takes from the garden the pairs of entities of one kind that may
be one (`merge_take`, 100 pairs per take), asks the "same entity?" judge in calls of 10 pairs
(fewer when the prompt would pass `night.max_prompt_tokens`), and hands every verdict with its
one-line reason to `merge_done`. The garden merges a pair judged `same` into the entity with more
current facts; when current facts of one attribute keep the pair apart, it first settles them by
the rank order of stage d's supersede rule and tries once more. `different` and `unsure` are only
recorded. Every verdict handed over is recorded, so the garden never offers that pair again.

A pair the answer leaves out, names twice or names with a defective item stays undecided; an
answer that decides no pair is malformed, asked once more, then its pairs are left. A left pair
is offered again on the next night; a run never sends one pair twice, and the stage ends when a
take brings no pair the run has not sent.

The stage spends from a budget of its own, `night.judge_max_usd` again (default 0.5 USD), apart
from stage d's and from the budget of stages a, c and g: neither judge can starve the other, and both
run after stage a or c met their limit. A run with `--stage e` merges only.

The run report has one `merge` line per call with counts only, no names, ids or reasons:
`pairs`, the garden's outcomes `merged`, `refused` (judged `same` but still not mergeable),
`recorded` and `stale` (an entity of the pair was merged away), `dropped` (pairs left
undecided), `superseded` (facts retracted so that a pair could merge), `attempts`, `tokens_in`,
`tokens_out` and `usd`; a call malformed twice reads `outcome` `left` with `why`. The totals add
`merge_judged`, `merged_entities`, `merge_refused`, `merge_failures`, `merge_dropped` and
`merge_usd`, and `merge_timeouts` counts the merge judge's calls that timed out.

## 6c. One-off merge pass over a garden copy

`paseka-engine merge-pass` runs stage e's walk once against the garden its config names, with a
report of every pair. Run it against a copy of the store first; nothing in this section touches the
live store. Nothing runs it on its own.

Copy the store while the garden runs, and write a second config: a copy of `paseka.toml` whose
`[garden]` has `store` the copy and a `socket` of its own, without `core_file`, so the copy's
daemon leaves the live core profile alone, and whose `[inbox]` has `socket` a path in the copy's
directory that nothing listens on. The garden publishes its misses (searches that found nothing)
to `inbox.socket`; the key is required, but an inbox that does not answer only keeps them queued
in the copy's store for a later retry, and the daemon serves as usual. `inbox.socket` is the
only socket the garden connects to; `producer_key_file` may stay, the daemon only reads it:

```sh
c=<STATE_HOME>/paseka/merge-copy
install -d -m 0700 "$c"
sqlite3 -readonly <STATE_HOME>/paseka/garden/garden.sqlite3 ".backup $c/garden.sqlite3"
cp <CONFIG_HOME>/paseka/paseka.toml "$c/paseka.toml"
chmod 0600 "$c/paseka.toml"
"${EDITOR:-vi}" "$c/paseka.toml"   # [garden] store = "<c>/garden.sqlite3", socket = "<c>/garden.sock", no core_file; [inbox] socket = "<c>/inbox.sock"
~/.local/bin/paseka-garden serve --config "$c/paseka.toml" &
```

Expected: the copy's daemon answers on `$c/garden.sock`, `$c/inbox.sock` does not exist, and the
live garden's and inbox's sockets are unchanged.

The dry run, the default, judges the pairs and sends no `merge_done`:

```sh
~/.local/bin/paseka-engine merge-pass --config "$c/paseka.toml" --out "$c/dry.jsonl"
```

Expected: exit 0 and one stdout line `paseka-engine merge-pass: <stop> pairs <n> same <n> different
<n> unsure <n> left <n> merged <n> refused <n> recorded <n> stale <n> usd <x>; report <file>`.
Without `merge_done` the garden offers the same pairs again, so a dry run judges the pairs of its
first take, 100 at most, each once. The pass spends from `night.judge_max_usd` of that config; a
spent budget ends it with `spend_limit`, exit 0. A failed daemon or gateway exits 1, a refused
config 2, and an `--out` that exists is refused with exit 2 before anything is sent.

The report, mode 0600, has one line per judged pair: `a` and `b` (`entity` and `name`), `kind`,
`signals`, `decision` (`same`, `different`, `unsure`, or `left` when the answer did not decide the
pair) and `reason`; then a `total` line with `pairs`, `same`, `different`, `unsure`, `left`,
`merged`, `refused`, `recorded`, `stale`, `usd` and `stop`. It holds names and reasons: keep it
with the copy and delete it with it. Read the `same` lines before going further.

To see what the garden does with the verdicts, apply them to the copy:

```sh
~/.local/bin/paseka-engine merge-pass --config "$c/paseka.toml" --out "$c/apply.jsonl" --apply
```

Expected: as the dry run, each line also carries the garden's `outcome` (`merged`, `refused`,
`recorded`, `stale`) with `into`, `merge_id`, `superseded` and `why`. Every pair handed over is
recorded in the copy, so a second `--apply` judges only the pairs left.

Roll back: stop the copy's daemon (`kill %1`, or its pid) and remove `$c`.

## 6d. Stage g: the summaries of people

Stage g runs last. It takes from the garden the people whose summary is due (`summary_take`): the
owner, the people marked important and everyone with at least `night.summary_min_facts` facts
(default 5) who has no summary yet or whose facts changed since. It asks the model for one to five
short statements about each, every one with the ids of the facts it rests on, and hands them to
`summary_done`. The garden checks the citations and refuses a summary that breaks its rules; `people`
and `person` show what it stored. The stage writes no fact.

A run asks about nobody twice. A person whose answer could not be read, or whose summary was refused,
keeps the previous summary and is due again on the next night; the run goes on with the others.

The stage's money is a tenth of the run's budget, set aside before stages a and c, so it also runs
after they met their limit. Beside it those two start a call only when their own part covers the
expected answer too, so they stop a little earlier and leave the tenth whole; only answers longer
than expected cut into it (ADR-0078 section 6). At 1 USD and the default prices the tenth covers the
owner and at least two more people a night. A run that ends with people still due stops with
`spend_limit`, and the next night goes on with them. To write the first summaries of a filled garden
at once, give the stage a run of its own, which spends the whole budget on it, after its dry run:

```sh
PASEKA_NIGHT_STATE=<STATE_HOME>/paseka/night ~/.local/bin/paseka-engine night --stage g --dry-run
PASEKA_NIGHT_MAX_USD=<BUDGET> PASEKA_NIGHT_STATE=<STATE_HOME>/paseka/night \
  ~/.local/bin/paseka-engine night --stage g
```

Expected: the dry run prints one line, stage `g`, with the people due in `items`; the run's last line
holds `summaries written <n>`, and a second dry run counts fewer `items`.

The run report has one `summary` line per call with counts only, no names, ids or text: `people`,
`written`, `refused` with the garden's `reasons` (`outdated_basis` when a fact changed during the
call, `unknown_fact` or `other_person` for a citation the model made up), `left` (people without a
readable summary in the answer), `tokens_in`, `tokens_out` and `usd`; a call whose answer could not
be read at all reads `outcome` `left` with `why`, and so does the line of people none of whose facts
fits a prompt, for whom no call is made.

Roll back: to keep the timer's runs without the stage, name the others in a drop-in of the unit
(`ExecStart=` with `--stage f,b,a,c,d,e`). A stored summary is replaced when its person's facts
change.

## 7. The first full pass over an imported history

Set `max_usd` to `<BUDGET>` for one run by hand, or let the timer do it night by night on the
budget of step 2:

```sh
PASEKA_NIGHT_MAX_USD=<BUDGET> PASEKA_NIGHT_STATE=<STATE_HOME>/paseka/night \
  ~/.local/bin/paseka-engine night --stage c
```

The queue is in `<STATE_HOME>/paseka/night/`: `queue-done.txt` names the units done,
`queue-units.tsv` those left, in the order the next runs take them, and `queue.json` the groups by
rank. A run stopped by the limit, a timeout or a kill resumes at the next unsent unit; no unit done
is sent twice. A failed unit does not stop the pass; it stays in the queue until it is done. A pass
larger than one night's budget continues on the next nights. Check the dry run of step 3 again
between runs: its stage `c` shrinks to the history still unsorted.

Roll back: stop the run (`systemctl --user stop paseka-night.service`); the queue stays consistent.
Deleting `queue-done.txt` would send the history again, and so would deleting a `cursor.json` an
earlier release left there.

A garden rebuilt from the archive (a new store, then this pass) ends with the owner's decisions of
the old store applied again (ADR-0178 section 10). The daemon is the one process that opens its
store, so stop it for the apply:

```sh
systemctl --user stop paseka-garden.service
~/.local/bin/paseka-garden decisions apply \
  --from <STATE_HOME>/paseka/garden/garden-old.sqlite3 <STATE_HOME>/paseka/garden/garden.sqlite3
systemctl --user start paseka-garden.service
```

The first line counts the old journal's entries: `applied`, `present`, `pending` and `refused`.
Each pending or refused entry, and each split applied in part with the facts that stayed, follows
on its own line with its id, kind and reason. Check the
`pending` count: an entry naming an entity, place or record the new garden does not hold yet stays
pending, and the same command applies it after a later import brings that in. A second run
applies nothing new.

## 8. Enable the timer

```sh
systemctl --user enable --now paseka-night.timer
systemctl --user list-timers paseka-night.timer
```

Expected: the next run at 03:30 within 15 minutes. A night missed while the user manager was down
runs at its next start (`Persistent=true`).

Roll back: `systemctl --user disable --now paseka-night.timer`.
