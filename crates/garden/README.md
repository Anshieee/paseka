# paseka-garden

The garden: typed facts about the owner's life with two time axes and provenance, the edge in front
of it that decides what enters, and retrieval over it in three tiers. It speaks C7 to its callers
and C1 (`garden_miss`) to the owner inbox. Decisions: ADR-0043 to ADR-0051 and ADR-0055 in
[`docs/dev/architecture/adr/`](../../docs/dev/architecture/adr/); rules for coding agents:
[`AGENTS.md`](AGENTS.md).

The model sees the garden through `paseka-engine` (ADR-0077): the core profile ends the system
prompt of every turn, an owner turn carries the text of the facts C7 `search` finds for its message
(ADR-0156; the engine no longer calls `pointers`), and the tools `garden_search` and
`garden_propose` call C7 `search` and `propose`. The second-level providers over the wire are
not built (ADR-0047 section 9). The daemon serves C7 on its socket to local clients of its own
uid. Both
binaries are in the release and run under the user unit `paseka-garden.service` (ADR-0075; below).

## What it holds

- Entities of six kinds (person, place, event, item, preference, visit) in domains bound to
  Wikidata classes; the 20 starting domains are `src/starting_domains.json` (ADR-0043).
- Facts on two time axes: valid time (`valid_from`, `valid_to`) and transaction time
  (`recorded_at`, `superseded_at`). A change closes the old version and writes a new one, so
  every past answer is reproducible with `as_of` (ADR-0044).
- Provenance on every fact (source kind owner, raw, internet or agent, `source_ref`,
  confidence) and a TTL kind whose row gives `expires_at`. An expired fact waits for the second
  level to find a new version (ADR-0044, ADR-0047 section 6).
- No secret screen (ADR-0156 section 0.1): a phone number, a code or any other value in a fact
  is stored and returned as text. A fact proposed with a `vault:` `secret_ref` is a secret
  pointer, kept out of the index and of search (ADR-0043, ADR-0044).
- The seedbed: `propose` writes a candidate as a record of the day once the edge's refusal
  screen passes it, and marks it disputed when it gives another value of an attribute a
  current fact of its entity holds; it writes no fact and tells the owner nothing (ADR-0055
  sections 2 and 4).
- Forget marks of seedbed records and the queue of the facts forgotten refs reach, which the
  night closes with no new version (ADR-0051 section 5; `forget` below).
- The edge: when the night's processing hands it a record, it accepts the candidate on its own
  unless it contradicts a current fact, has low confidence or names an ambiguous entity; those
  wait in the digest until the owner settles them with `resolve`. A new fact without an
  attribute gets as hints the five earlier facts of its entity nearest to it, which the night's
  judge weighs it against (ADR-0096): duplicates are merged into the earlier fact and supersedes
  applied silently, by source rank or, for a later dated `raw` or `owner` fact, over an
  open-ended earlier one; contradictions wait in the digest; `reconcile_review` lists these
  changes on demand and `reconcile_undo` reverses one. The garden offers pairs of entities that
  may be one to a judge (`merge_take`) and merges a pair judged `same` (`merge_done`,
  ADR-0178); the night's stage e calls both. `merge_review` lists the merges on demand and
  `merge_undo` reverses one. `split` moves chosen facts of an entity that mixes two people to a
  new or an existing entity, and `split_undo` reverses it.
- Summaries of people (ADR-0199 section 7): `summary_take` offers the people whose summary is due
  with the facts it may rest on, `summary_done` stores a summary whose every statement cites such
  facts, and `people` and `person` show it while all of them stand. No caller in this repository
  writes one.
- The places bed (ADR-0080): places as `place` entities with a status (`candidate`, `active`,
  `gone`) and the source that found them, typed attributes each with its own `checked_at`,
  `source`, `confidence` and a due time from the TTL of its key, the replaced and older values
  in a history, the owner's verdicts and the food profile. Bed rows are not facts: `search`,
  `pointers` and the core profile do not read them; `places_search` (`places_search`) is their
  one reader. Only `places::Bed` writes them, in process and for the C7 methods `places_write`,
  `places_verdict` and `places_profile`, which the `paseka-garden places` commands call (below).
  With a recheck source the worker's recheck pass queues the stale attributes, asks the source
  about the places with an `osm_id`, writes what it observes and sets a place with a past
  closing date `gone`, backing off a failed call from 1 hour to 7 days; `paseka-garden serve`
  has the source `none`, so stale values are only marked and demoted at search time
  (ADR-0080 section 6).

## Retrieval tiers

| Tier | Method | Decided in |
|---|---|---|
| Pinned core profile, rendered to `garden.core_file` within `garden.core_char_limit` | written by the daemon | ADR-0047 section 3a |
| Passive pointers, at most three lines without fact text, behind `PointerGate` | `pointers` | ADR-0047 section 3b, ADR-0045 section 3 |
| Full facts with provenance, up to 50 | `search` | ADR-0047 section 3c, ADR-0045 |

`search` and `pointers` fuse a lexical ranking (SQLite FTS5 bm25 over the text, the entity's
names, Russian stems and transliteration) with a dense ranking (the cosine of the embedder's
vectors, e5-small's in an install of the release, ADR-0171) by RRF.
Without the embedder (`health` answers `dense: off`) they are lexical; while its helper is down
they answer lexical with `lexical_only: true`. With a `view` they read for that person: only the
facts the person may see by their sources, membership intervals and the owner's grants, filtered
inside the store before ranking, and no seedbed record or passage (ADR-0181 section 7). Every
other method is the owner's and refuses a `view`.

The fusion is RRF with `rrf_k = 60`, dense weight 2 and lexical weight 1 (ADR-0045, amended
2026-12-09). A fact or a record whose evidence is a history archive item (`source_ref` starting
with `archive:`, what the night lifts from past conversations) ranks as any other:
`SearchParams::history_weight` is 1 by default, and a value below 1 multiplies such a hit's fused
score before the reranker and the cut to `k` (ADR-0081). The lexical side searches the query's
first 3000 and last 900 characters when it is longer than 4000; the dense side embeds only its
first 600 and last 200 when it is longer than 800, on a thread of its own while the lexical
side runs. These knobs are constants of the build, not keys of `paseka.toml`.

The seedbed records the night has not settled answer beside the facts (ADR-0055 section 3). A
record has no vector, so it ranks by the lexical side alone, and it answers a request from its
writing until its processing or, unless its evidence is a history archive item, until the night's
judge settled the fact it became or repeated (ADR-0096 section 1), within its valid interval,
before its expiry, while it is not forgotten and, when private, only with `private`. In `search`
it is a fact `seed:<seq>` with `unprocessed: true`, and with `disputed: true` and
`conflicts_with` when it disputes a current fact.
In `pointers` its hint is `there is an unprocessed record about <entity> (<kind>)`, or `(<kind>,
disputed)`, one pointer per entity and none for a record without an entity. A `search` that finds
only records is no miss.

Once settled, a record from a curated document (a `source_ref` that names no conversation,
archive item, session, import or internet page) stays in the lexical index as a passage, so an
identifier the night's facts dropped (a URL, a path, a phone) is still found (ADR-0055,
amendment of 2026-12-13). A passage answers a request at any valid time known at or after its
processing, while it is not forgotten and, when private, only with `private`. In `search` it is
a fact `seed:<seq>` with `passage: true` and the document's `source_ref`, ranked in the same
list as facts; `pointers` never returns it.

## Running the daemon

```sh
paseka-garden serve [--config PATH]
```

It reads `paseka.toml` in the path order of ADR-0040 section 2, opens the store, binds the
socket and prints one line `paseka-garden ready <socket>`. A failure to start is one stderr line:
exit 2 when the config is refused, which no restart fixes, else exit 1, a
`garden.producer_key_file` the inbox has not created yet included (ADR-0075 section 4). The keys are the `[garden]` section of
C9 ([`contracts/c9-paseka-toml.schema.json`](../../contracts/c9-paseka-toml.schema.json)),
explained in ADR-0047 section 4; it also reads `inbox.socket` to publish misses. A minimal
file, with placeholder paths:

```toml
[inbox]
socket = "<runtime>/paseka/inbox.sock"

[garden]
store = "<state>/paseka/garden/garden.sqlite3"
socket = "<runtime>/paseka/garden.sock"
producer_key_file = "<inbox-root>/producer.key"
core_file = "<state>/paseka/garden/core.md"
```

The socket's directory belongs to the daemon's account and no other user can enter it.

The embedding model runs only in the helper `paseka-garden-embed`, the binary of the package
`paseka-garden-embed` (`crates/garden-embed`, ADR-0104), released as a static musl build with the
encoder engine (`native`). With `garden.embedder.enabled = true` the daemon starts it and needs
`garden.embedder.helper`, `garden.embedder.model_dir` (holding the engine's weight file
`model.paseka-infer`, which `paseka-garden-embed convert` writes from an fp32 checkpoint) and
`garden.embedder.ort_library`, which C9 requires and the `native` backend ignores. A helper built
with `onnx` instead runs `onnx/model_quantized.onnx` and `tokenizer.json` of bge-m3 in the model
directory through the ONNX Runtime library `ort_library` names. The model stays outside the
repository and the release's archive: each release carries e5-small's weight file as an asset of its
own, which `deploy/bootstrap.sh` installs in profile full (ADR-0171). Nothing is downloaded at run
time (ADR-0045, ADR-0047 sections 1, 2 and 10, ADR-0087). The `native` helper maps the engine's
weight file `model.paseka-infer` in the model directory: replace it only by writing the new file
beside it and renaming it into place, never by writing over it or truncating it in place (`cp` onto
it, an editor saving in place), which changes or removes the pages the running helper reads
(ADR-0087 section 8).

## Places commands

```sh
paseka-garden places import FILE [--dry-run] [--config PATH]
paseka-garden places search [FILTER FLAGS] | --request JSON [--config PATH]
paseka-garden places add-candidate NAME --source SOURCE [--attr KEY=VALUE]... [--checked-at UNIX] [--config PATH]
paseka-garden places verdict (--id ID | --name NAME) --verdict -1|0|+1 --source-ref REF [--note TEXT] [--said-at UNIX] [--better-than ID] [--config PATH]
```

Clients of the daemon's socket (`garden.socket`), each printing one JSON object on stdout: the
answer with exit 0, or an error with exit 1 (exit 2 for arguments that form no command; the
import prints its usage on stderr then). `paseka-garden --help`, or `--help` after a places
command, prints every flag on stdout.

- `import` checks every line of a places file in the format of ADR-0080 section 4, rehearsing
  its writes on a scratch in-memory garden, and writes a file without a refused line through
  `places_write`, `places_verdict` and `places_profile`. The error lists every refused line
  with its number and rule. `--dry-run` prints the counts of the file and connects to nothing.
  Converting a free-form list into the format:
  [`docs/runbooks/places-import.md`](../../docs/runbooks/places-import.md).
- `search` sends the filter flags, or the whole `PlacesSearchRequest` of `--request`, to
  `places_search` and prints its `PlacesSearchResponse` as the daemon sent it.
- `add-candidate` writes one place with `status=candidate` and its `source` through
  `places_write`, its attributes with that source and `--checked-at` (default now), and
  prints the place's and its attributes' answer.
- `verdict` appends one verdict through `places_verdict` and prints `written` or `repeated`
  with the row's `seq` and the place's id.

A refused place, attribute or verdict writes nothing: `add-candidate` and `verdict --name`
rehearse their writes like the import first. The secretary's use of the three commands, with examples:
[`docs/runbooks/places-import.md`](../../docs/runbooks/places-import.md#single-places-from-the-command-line).

## Decision journal

```sh
paseka-garden decisions export STORE
paseka-garden decisions apply --from OLD_STORE NEW_STORE
```

The garden keeps the owner's merges, unmerges, place verdicts, forgets and marks of important
people, and every merge of two kinds, split and undo of a split whoever judged it, in an
append-only journal named by stable keys, written with each decision (ADR-0178 section 10).
`export` opens the store file `STORE`, upgrading it as the daemon does, and writes the entries of
the decisions it already holds: the owner's merges, the unmerges, the splits and their undos, the
live forget marks and forgotten refs, and the place verdicts. It prints one JSON object on stdout,
exit 0: `written` and `present` (decisions an entry of the journal already covers) per kind, and
every decision without a stable key under `unkeyed` and `unkeyed_decisions`. A second run writes
nothing. A missing store or a failure is an error, exit 1.

`apply` ends a rebuild of the garden from the archive: it runs `export` on `OLD_STORE`, then
performs each entry of its journal again in `NEW_STORE`, in journal order, by stable keys. It
prints `applied <n> present <n> pending <n> refused <n>` and one line per entry applied in part,
pending or refused (its id, kind and reason), exit 0. A split is applied in part when a source gave
facts to both entities: facts of the same text move, the line names the others. An entry whose
effect already holds is `present`, so a second run applies nothing; one naming what `NEW_STORE`
does not hold yet is `pending` until a later import brings it in. A store failure exits 1; bad
arguments or a missing store exit 2.

## Owner's namesakes

```sh
paseka-garden owner namesakes STORE [--apply] [--max-facts N]
```

The night proposes every fact about the owner on the entity `owner`, kind person. A garden
filled before that may hold many entities named like the owner, each with a fact or two: people,
and events, visits and preferences, the kinds a name does not identify. The command lists them:
the live entities of those kinds, other than `owner`, whose name or an alias is alike (equal, an
equal transliteration, or one edit apart) the name or an alias of `owner`. Places and items are
never listed. `owner` and its names come from `[garden.owner]`: set it and restart the daemon
once, which writes `owner` as a person, before the command can find a namesake named like the
owner. A dry run, the default, changes nothing. `--apply` merges into `owner` each namesake with
at most `N` current facts (default 1), whatever its kind, one row of the merge journal each,
which C7 `merge_undo` reverses, giving the namesake back its own kind and facts; a larger
namesake may be another person and is left. Each merge is also an entry of the owner's decision
journal, which `decisions apply` performs again on a rebuilt garden. A merge the store refuses,
such as one that would clash on a single-valued attribute, is reported and skipped. Stop the
daemon before `--apply`. It prints
`namesakes <n> mergeable <n> merged <n> refused <n> over_bound <n>`, then per namesake the line
`<id> facts <n> clashes <n>` with `mergeable` (within the bound, in a dry run), `over_bound`,
`merged <merge id>` or `refused <reason>`, and after it one line per clash,
`<id> clash <its fact id> <the owner's fact id> <attribute>`: two current facts of one attribute
over overlapping validity, which keep the namesake from merging until one is superseded. Exit 0.
A store failure exits 1, a store without `owner` included, and so does an `owner` of a kind other
than person, whose one line names `[garden.owner]` as the fix, with or without `--apply` and
before any merge. Bad arguments or a missing store exit 2.

## Release and unit

The release holds `paseka-garden` and `paseka-garden-embed` with `native`, both static musl like the
other binaries. On the host the helper needs the model directory with the engine's weight file, an
asset of the release beside the archive (ADR-0171); the daemon needs neither while the embedder is
off (ADR-0075, ADR-0104).

`deploy/install.sh` puts both binaries into `$HOME/.local/bin` and
`deploy/systemd/paseka-garden.service` into the user's unit directory. The unit runs `paseka-garden
serve` with the store and the core profile in `$XDG_STATE_HOME/paseka/garden/` and the socket in
`$XDG_RUNTIME_DIR/paseka/`, `AF_UNIX` only, and starts the helper as its child within its
`MemoryMax=3G` and `TasksMax=32`. It is restarted on a failure, not on exit 2. Setup, the
embedder and the move from a hand-made unit:
[`docs/dev/runbooks/garden-service.md`](../../docs/dev/runbooks/garden-service.md).

## C7 over the socket

One request per connection: `POST /v1/<method>`, HTTP/1.1 with a JSON body of at most 1 MiB,
answered `200` with the method's output or another status with C7 `Error`. Only the daemon's
own uid may connect. The schema and its `x-transport` are
[`contracts/c7-garden.schema.json`](../../contracts/c7-garden.schema.json); the statuses are in
ADR-0047 section 2.

| Method | Does |
|---|---|
| `search` | full facts for a query, with `as_of`, `private`, `k` and `view` |
| `pointers` | at most three pointer lines for a prompt, with `view` |
| `propose` | a candidate into the seedbed: `seeded` with its ref `seed:<seq>` and `conflicts_with` when disputed, or `rejected` by the refusal screen; a repeat of a stored record answers that record |
| `digest` | the items waiting for the owner |
| `resolve` | the owner's decision on a digest item |
| `health` | version, state of the dense side, failed proposes (`propose` calls and `seedbed_done`, `forget_done`, `reconcile_done` and `merge_done` items the store rolled back), unpublished misses, the judge's anonymous counters |
| `seedbed_take` | the night stage's batch: up to `limit` unprocessed seedbed records not forgotten written at or before `until` and after the record `after` by `seq`, oldest first; leases nothing |
| `seedbed_done` | hands each record, or the candidates given for it, to the edge and marks it processed; an unknown or forgotten ref is `404 not_found` before any item |
| `forget` | the owner's forget of `refs` with `reason` and `provenance`, or with `undo` its undo: marks or lifts seedbed records and queues or unqueues the facts the refs reach for the night |
| `forget_take` | the night stage's batch of the forget queue: up to `limit` rows not taken with an `id` after `after`, by `id`; leases nothing |
| `forget_done` | clears each row of `ids`: closes its fact if still current, with no new version, and marks the row taken; an unknown id is `404 not_found` before any row |
| `reconcile_take` | the night judge's batch: up to `limit` facts with their hints after `after` by queue place; leases nothing |
| `reconcile_done` | applies the judge's verdicts per fact: merges a duplicate into the earlier fact, applies a supersede by source rank or, for a later dated `raw` or `owner` fact, over an open-ended earlier one, records a contradiction for the digest; an unknown fact is `404 not_found` and a hint of another fact `400 invalid_request` before any item |
| `reconcile_review` | the judge's changes, newest first, by entity, relation and open contradictions only |
| `reconcile_undo` | reverses one change and keeps its pair from the judge |
| `merge_take` | the night's batch of entity pairs that may be one: up to `limit` pairs without a verdict, each side with its newest current non-secret facts; reads only |
| `merge_done` | applies the judge's verdict per pair: merges a pair of one kind judged `same` into the entity with more current facts and one of two kinds into the entity of its `into_kind`, first retracting clashing facts by the rank order of the judge's supersede rule, and records every verdict; an unknown entity is `404 not_found` and a pair of one entity, of two kinds without `into_kind`, or with an `into_kind` neither has or that would merge the owner's entity away `400 invalid_request` before any pair; a pair of two kinds is `refused`, with nothing retracted, while an attribute of another entity takes only the kind of the entity merged away or that entity is a place of the bed |
| `merge_review` | the entity merges, newest first, up to `limit` (at most 50) before `before`, each with both entities' names, the kind merged away and the survivor's when it is another, who asked, the judge, the reason and whether it is undone; reads only |
| `merge_undo` | reverses one merge as the owner and keeps its pair from the judge; an unknown merge is `404 not_found`, one already undone or whose surviving entity was merged away since `400 invalid_request` |
| `split` | moves up to 1000 current facts of an entity to `into`, an existing `entity` of the same kind or a new one by `name` and `aliases`; answers the split's id, the target, the new fact ids and the entities whose attributes name the entity split; its pair is not offered for a merge until the split is undone; an unknown entity or fact is `404 not_found`, a fact of another entity or no longer current, a target merged away or of another kind, a place of the places bed on either side, or an attribute both sides set (every pair named) `400 invalid_request` |
| `split_undo` | reverses one split as the owner: the facts still on the target go back, and a new entity left with nothing is `gone` from every answer; an unknown split is `404 not_found`, one already undone, with a side merged away since or whose fact clashes with one the entity got since `400 invalid_request` |
| `people` | a page of the live person entities, up to `limit` (at most 200) after `offset`, all or those whose name or an alias holds `q`: names, the count and last time of the facts the owner's readers see, `important`, `owner` and the `summary` that stands; important first, then by facts, last fact, name and id; at most 512 KiB; reads only |
| `dated` | the current facts that fall on the days `from` to `to` (at most 62): the dated events and the birthdays; reads only |
| `person` | one person's card: names, `owner`, `important`, the counts of the current, past and upcoming facts, the value each attribute has now with `stated_at`, `unconfirmed` and the other candidates, the open contradictions and the `summary` that stands; at most 512 KiB, a list that does not fit is cut under its `_cut` flag; an unknown entity is `404 not_found`, one that is not a person `400 invalid_request`; reads only |
| `person_facts` | a page of a person's `current`, `past` or `upcoming` facts, up to `limit` (at most 200) after `offset`, with the part's total: newest first, the upcoming ones soonest first; at most 512 KiB; refuses an entity as `person` does; reads only |
| `person_important` | sets or clears the owner's mark on a person, kept over merges and their undo; answers the live entity; an unknown entity is `404 not_found`, one that is not a person `400 invalid_request` |
| `summary_take` | the night stage's page of people due a summary, up to `limit` (at most 100) without those of `skip`: the owner, important people and those with `min_facts` or more facts to rest on, whose summary is missing or was written from another set of facts; each with names, `owner`, the facts and the `basis` of their set; at most 512 KiB, a person larger than a page is cut under `facts_cut`; reads only |
| `summary_done` | stores each summary of `items` in place of the person's previous one, or answers it `refused` with its `reason` and keeps that one; no items or a blank `model` or `prompt_version` is `400 invalid_request` before any item |
| `places_search` | places of the bed by status, distance from `near` or the profile's `home`, cuisine, rating and price, without the latest verdict -1 or a banned cuisine, ranked by verdict, vibe, quality with stale demotion, distance and id; each with its attributes' age and staleness, its marks and `maps_url`; `open_now` answers `open: unknown` until `hours` are read |
| `places_write` | a batch of places of the bed by `id` or `name` with their attributes' observations, one unit of work; answers per place and attribute what was written or the rule that refused it |
| `places_verdict` | one verdict of the owner on a place of the bed; a repeated `source_ref` answers its row `repeated` |
| `places_profile` | one row of the bed profile; a key other than `ban` keeps one row, and a row as stored answers `unchanged` |

`seedbed_done` decides each record in its own unit of work: a candidate without `valid_from`
starts at its `observed_at` when set, otherwise at the seed record's `written_at`. Every proposal
row names the record in `seed`, and an already processed record answers its stored outcome and
writes nothing (ADR-0055 section 5). A failed
item answers `500 store_failed` and leaves the items before it processed. The night gardener
`paseka-engine night` (ADR-0078), run by the user timer `paseka-night.timer`, calls these two
methods; until it processes them, `search` and `pointers` find the records as unprocessed.

`forget` takes `seed:<seq>`, `c8:<n>` and `c8:session:<id>` refs and refuses `archive:<id>`
(ADR-0051 section 5, ADR-0055 section 6). A seedbed record gets a row of `seed_marks` with the
time, reason and provenance, and is forgotten while one of its marks is not lifted: `search`,
`pointers` and `seedbed_take` leave it out and `seedbed_done` answers it `404 not_found`. `undo`
lifts the live mark, keeping it with the lift's time and provenance; marks are never deleted.
Every ref puts into `forget_queue` one row per current fact whose `source_ref` is the ref or,
for `seed:<seq>`, that an accepted proposal of that record wrote, with the mark's time and
reason; `undo` removes the rows of its refs the night has not taken. A `c8:` ref marks nothing
in the garden: the session journal holds its marks. Garden facts are never marked; the night
gardener `paseka-engine night` (ADR-0078), run by the user timer `paseka-night.timer`, takes
`forget_queue` with `forget_take` and clears it with `forget_done`, and `reconcile_queue` is a
different queue.

`forget_done` clears each row in its own unit of work. A row not taken closes its fact, when
still current, on the transaction axis at the call's time with no version replacing it, drops
the fact's re-check and is marked taken; `closed` is true only when this call closed the fact.
A row already taken answers `closed: false` and changes nothing. The closed version keeps its
pin, index row and vectors for `as_of`; it leaves the core profile, which the daemon renders
after a `forget_done` that closed a fact, and the resident matrix, whose worker it wakes. A
failed row answers `500 store_failed` and leaves the rows before it cleared.

```sh
curl -sS --unix-socket <runtime>/paseka/garden.sock -d '{}' http://localhost/v1/health
```

A `search` miss goes to the miss outbox and is published to the inbox as a C1 `garden_miss`
event signed with the producer key (ADR-0047 section 5, ADR-0049); a `search` with `no_miss`
queues none. The worker first asks the second level and writes what it finds into the seedbed
as `propose` does: a miss with a candidate stored as a record is not published, and an expired
fact's recheck with one is cleared, its new version written when the night processes the
record (ADR-0055 section 2).

## Binaries, budgets and CI

| Binary | Build | Held to |
|---|---|---|
| `paseka-garden` | static musl, without `onnx` | the `paseka-garden` section of `ci/budgets.sh` |
| `paseka-garden-embed` (package `paseka-garden-embed`) | static musl with `native`, released; glibc with `onnx`, not released | the `paseka-garden-embed` sections of `ci/budgets.sh` |
| `garden-eval` | any target; `onnx` for the real model | the CI job `garden-eval` |

The build commands are in the jobs `budgets-1` and `budgets-2` of
[`ci.yml`](../../.github/workflows/ci.yml); the limits and what each measures are ADR-0047 section 7 and the header of `ci/budgets.sh`. CI runs the
`budgets` job, `garden-eval` (recall@3 and warm p50 on the synthetic gold set, ADR-0045
section 5) and `garden-onnx` (the ONNX path and the daemon with its real helper on a tiny
model written at run time, ADR-0047 section 8); `release` ships both binaries and
`systemd-units` starts the unit without the model and checks `health` and a `search` (ADR-0075).
No model weights and no personal data enter
the repository, and no personal data enters CI; the jobs that need the real e5-small download it.

## The real gold set

Retrieval on the owner's corpus and gold set runs only outside the repository: the owner's
secretary agent follows [`docs/dev/runbooks/garden-gold.md`](../../docs/dev/runbooks/garden-gold.md) on
the owner's host after a merge and reports figures only. The procedure and the targets are
ADR-0050.

## Check

As the root [`AGENTS.md`](../../AGENTS.md#commands) says, with `-p paseka-garden`.
