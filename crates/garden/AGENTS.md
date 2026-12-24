# AGENTS.md — `paseka-garden`

The garden: typed facts about the owner's life with two time axes and provenance, the edge
(intake queue) in front of it, and hybrid retrieval over it (C7). ADR-0043; as a live module,
ADR-0047. What it is and how to run it: `README.md`.

The model sees the garden through `paseka-engine` (ADR-0077): the core profile file in the
prompt, the text of the facts C7 `search` finds for an owner turn's message (its recall,
ADR-0156; the engine no longer calls `pointers`), and C7 `search` and `propose` behind the tools
`garden_search` and `garden_propose`. The second-level providers over the wire are not built
(ADR-0047 section 9): `garden.second_level` accepts only `none`. The daemon and its embedder
helper, the binary of the package `paseka-garden-embed` (`crates/garden-embed`, ADR-0104), are
released, installed and run by `deploy/systemd/paseka-garden.service` (ADR-0075). Of the other modules,
the engine calls the daemon: its turns, and the night gardener `paseka-engine night`
(ADR-0078), run by the user timer `paseka-night.timer`, which calls `seedbed_take`,
`seedbed_done`, `forget_take`, `forget_done`, `reconcile_take`, `reconcile_done`, `merge_take` and
`merge_done`; until it processes them, seedbed records do not become facts and the digest receives
nothing new from them. The engine's tool `garden_review` reads `reconcile_review` and `merge_review`.
The plugin host `paseka-plugins` reads only `dated` (`dated.rs`), the facts that fall on the days
of a range, for the calendar's important days (ADR-0190): an event's fact whose `valid_from` is a
UTC midnight after its `observed_at` (a day named ahead), a person's `birthday` given as a date on
each anniversary; it writes nothing.

Read the root `AGENTS.md` first. Rules specific to this crate:

- `model` is the shared vocabulary of the crate; storage, retrieval, the edge and the C7 API
  build on it and do not redefine its types.
- The garden screens no text for secrets (ADR-0156 section 0.1, the owner's decision): no
  refusal on input (edge, store, places bed) and no filter on output (search, recall, the miss
  outbox). A phone number, a code or a key in a fact is stored and returned as text. A fact the
  proposer marks with `secret_ref` (a `vault:` reference) is a secret pointer
  (`Sensitivity::Secret`) and stays out of the index and of search.
- Facts are never deleted or edited in place: a change closes the old row on the transaction
  axis and writes a new one, so every past answer can be reproduced (`as_of`).
- Keep the daemon small (ADR-0027 section 2): sort through `crate::sort`, not the slice sorts or a
  collected `BTreeSet`, except where `sort.rs` says otherwise, and parse JSON text with
  `serde_json::from_slice(text.as_bytes())`, not `from_str`. Each slice sort and each type read
  both ways links its own copy of the code.
- `store` owns the SQLite schema (ADR-0044): `SCHEMA`, the one v0.1.0-alpha.9 writes at version
  17 (`tests/fixtures/store-v0.1.0-alpha.9.schema` pins it), then `SCHEMA_18` (the index on
  `facts(superseded_by)`, which `edge::PROOFS` joins by, and the merge journal and verdicts),
  `SCHEMA_19` (sources, membership intervals and grants, ADR-0181), `SCHEMA_20` (the decision
  journal, ADR-0178 section 10), `SCHEMA_21` (the links of facts of different visibility,
  ADR-0181 section 6), `SCHEMA_22` (the marks of important people and the journal's wider
  `kind` check), `SCHEMA_23` (`edge_proposal.said_at`, ADR-0199), `SCHEMA_24` (the journal of
  splits, ADR-0178 section 10) and `SCHEMA_25` (the summaries of people, ADR-0199 section 7),
  created whole in an empty database in one transaction;
  `SCHEMA_VERSION` is 25. A store of version 17 to 24 is upgraded at open, in one immediate
  transaction, by the same `SCHEMA_18` to `SCHEMA_25`, so it ends with the schema a fresh store gets; an
  older or newer store is refused. Stores of alpha.9 must keep opening: a
  later schema change bumps the version and upgrades stores of 17 and every later version the
  same way. Secret facts never reach `fact_fts` or `fact_vectors`.
- `decision_journal` (`decisions`, ADR-0178 section 10) is append-only: one row per owner
  decision, written in the decision's unit of work by `Store::merge_entities` (owner-asked or
  owner-judged only), `Store::merge_across_kinds` (every merge of two kinds, with its judge and
  reason, since no rebuild derives one again), `Store::unmerge`, `Store::split` and
  `Store::unsplit` (whoever judged), `places::Bed::verdict` (a new verdict only),
  `Store::forget`, `Store::unforget` (`undo`) and `people::set_important` (a change of the mark
  only). Its payload names entities by kind, name and
  normalised aliases, places by that key with `osm_id` and `location`, and a `seed:` ref by its
  record's `source_ref` and text, never by a row or entity id, and a moved fact of a split by its
  text and the keys of its sources; a decision whose key cannot be
  built is refused. `Store::export_decisions` (`paseka-garden decisions export STORE`) writes
  the entries of the owner decisions a store holds without them, once.
  `Store::apply_decisions` (`paseka-garden decisions apply --from OLD NEW`) exports `OLD`, then
  performs each of its entries again in `NEW` through the same owner functions; an entry whose
  effect holds is `present`, so it is idempotent.
- `people` answers C7 `people` by one SQL statement over the live person entities, counting the
  facts that hold now, are judged and are not secret, adds `summary::shown` per person and cuts
  the page at `MAX_PAGE_BYTES`. The owner's mark `important` is a row of `important_people` on the
  entity it was set on; a person is important when they or an entity merged into them has one, so
  merges and unmerges never touch the table. A clear removes the rows of the person and of
  everything merged into them.
- `person` answers C7 `person` and `person_facts` (ADR-0199). The value of an attribute is chosen
  at the read and nothing is written. `edge::stated_at` is the one time a value was last said: the
  sources of the fact and `edge_proposal.said_at` of its duplicates, over the versions it carries
  on. Whoever writes a `duplicate` row sets `said_at`. Which attributes last is `paseka-lasting`'s
  alone.
- `summary` answers C7 `summary_take` and `summary_done` and keeps `person_summaries` (ADR-0199
  section 7). `summary::grounds` is the one rule of which facts a summary may rest on: the take
  offers them, their set is the `basis` the done checks, and `summary::shown`, the one read behind
  `people` and `person`, hides a summary that cites a fact outside them. `store::merges::move_facts`
  drops the summaries of both entities, so a new way to move facts between entities goes through
  it. A summary is derived: nothing else reads the table, and `decisions apply` does not carry it.
- `Store::merge_entities` never merges the owner's entity (`store::OWNER`) away: asked as
  `from`, the other entity merges into it, and the night's survivor choice keeps it too.
- `Store::merge_across_kinds` is the one way to merge two entities of two kinds, used by
  `merge_done`, the owner's namesakes and `decisions apply`; `Store::merge_entities` refuses them.
  The survivor keeps its kind and the entity merged away its own. It is refused, before any
  write, when it would end the owner's entity, when the entity merged away is a place of the bed or
  has one merged into it, or when an attribute (`store::entities::refs`) names it that takes its
  kind and not the survivor's.
- Every fact version has at least one row of `fact_sources`, its own `source_ref` among them,
  written in the unit of work that writes the fact; a copy (a slice, a merge, a restore) takes
  the sources of its original. A source has a space (channel, chat, posted time) only when its
  writer resolved one; `Store::insert_fact` writes none. `Store::visible` is the one visibility
  check of ADR-0181 sections 5 and 8: nobody sees a fact waiting in `reconcile_queue`
  (ADR-0096 section 1); of the others the owner sees every one; a person sees a public fact
  whose every source was posted in a space during one of their membership intervals there
  (`Store::join_space`, `Store::leave_space`), or one an owner's `Store::grant` names, by
  itself or by its entity. C7 `search` and `pointers` with a `view` read for its person: the
  rule's SQL (`store::visibility::view`, the one copy of the predicate) sits inside every candidate query,
  lexical and stored vectors, and the resident matrix scores only `Store::visible_facts`, so a
  fact outside the view is never a candidate and the top `k` are taken among visible facts; no
  seedbed record or passage reaches a person. Without a view they read for the owner. Every
  other C7 method is the owner's: its closed input refuses a `view`.
- Facts of different visibility are never joined into one (ADR-0181 section 6):
  `Store::same_visibility` is the one check (one sensitivity, and the same people among those
  with a membership or a grant see both, by `SEEN_BY`). Where it fails, a `fact_links` row (an
  unordered pair, `Store::links`) is written instead: the judge's `duplicate` and `supersedes`
  retract nothing and are `not_applied` with the note `judge::LINKED` and a `change_id`, which
  `reconcile_undo` reverses by removing the link; a proposal that duplicates a current fact
  without an attribute is written as its own fact, not queued for the judge, instead of a proof
  (the edge writes it on trial and rolls it back when the visibility is the same);
  `Store::merge_entities` moves a clashing pair and links it instead of refusing. A judge's
  merged duplicate adds the new fact's sources to the kept one. A link changes no visibility
  and no C7 read returns it.
- Every `Store::merge_entities` writes a row of `merge_journal` in its unit of work, with what
  `Store::unmerge` needs to reverse it. An unmerge is one unit of work: refused for an unknown,
  undone merge or one whose `into` was merged away since; it makes `from` live with its names,
  re-points the entities the merge re-pointed, writes each copy that still stands on `into`
  (`store::merges::standing_copies` follows it over later moves and their undos) back on `from` as
  a new version (a copy closed since and facts added to `into` since stay on `into`), points
  the attrs the merge rewrote at `from`, reindexes both, sets `undone_at` and records the
  verdict `different` of the judge `owner` on the pair. `merge_verdicts` keeps every verdict on
  a pair, never replaced; `Store::judged_pairs` gives `merge::candidates` its `exclude`: these
  pairs and those of the splits not undone.
- `Store::split` (C7 `split`, ADR-0178 section 10) moves listed facts of an entity to another and
  `Store::unsplit` (C7 `split_undo`) reverses it by the row of `split_journal`; both move facts by
  `store::merges::move_facts`, as merges and unmerges do, which refuses a clash naming every pair.
  A split changes no names, no attributes and no mark. A target a split created that is left with
  nothing (`store::splits::left_empty`) is merged into the entity by the undo; a table that later
  refers to an entity joins that check, unless the move empties it as it does `person_summaries`. Both methods render the core profile and wake the worker.
- A seedbed record (ADR-0055 section 1) is never deleted; its only change is setting
  `processed_at` and `outcome` once. A non-secret record is the row `-seq` of `fact_fts`, so
  `Store::lexical` ranks records among facts and filters them by both time axes (written to
  processed), expiry and sensitivity; its expiry is `TtlTable::expiry` of the edge's
  `ttl_kind`. After its processing a record whose `source_ref` names a curated document
  (`store::seedbed::document_record`, the one place of that rule) stays in `Store::lexical` as a
  passage at any valid time. A record never gets a vector. While a record waits, and while it
  is a passage, its index row follows its resolved entity's name, aliases and merge, as the
  facts' rows do; any other processed record keeps its names.
- With `[garden.owner]` set, `serve::open` keeps the owner's entity (`Store::keep_owner`): id
  `store::OWNER`, kind person, the configured name and every alias it was ever given, written
  by `Store::upsert_entity_unresolved`. `Edge::name` checks it first: a candidate naming the
  owner by name or alias (equal after `norm`, by `translit::key`, or one edit apart) lands on
  it whatever its kind; other names resolve per kind (ADR-0046 section 2). Without the table
  `Store::owner` is `None`.
- `propose` is the seedbed write, `Edge::seed`, one unit of work (ADR-0055 sections 2 and 4):
  the edge's refusal screen runs, and a candidate it refuses or one already past its expiry is
  `rejected` with only its proposal row. A candidate equal to the one of a stored record not
  yet expired (the text after `edge::normalise`, every other field exactly) writes nothing and
  answers that record. Otherwise one record is written; for a candidate with `entity` and
  `attribute` and without `secret_ref` its entity is the one `Edge::name`, called read only,
  finds, and it disputes the first by `recorded_at` of that entity's versions of the attribute
  believed and valid at the write with another normalised text. The write creates no fact,
  entity, digest item, proposal row or C1 event. The worker's second-level answers and
  rechecks are written by `Edge::seed` too, in process. `Edge::propose` decides a candidate at
  once in a unit of work of its own; the daemon never calls it, and `Edge::process_seed` makes
  the same decision inside the record's unit of work.
- `forget` (ADR-0051 section 5, ADR-0055 section 6) is one unit of work of the store
  (`Store::forget`, `Store::unforget`). A seedbed record is forgotten while one of its rows of
  `seed_marks` is not lifted; a mark is never deleted and a forgotten record gets no second live
  mark. `Store::lexical` and `Store::unprocessed_seeds` leave a forgotten record out, so
  `search`, `pointers` and `seedbed_take` do, and `seedbed_done` answers it `not_found`. Every
  ref queues in `forget_queue`, apart from `reconcile_queue`, the current facts whose
  `source_ref` is the ref or, for `seed:<seq>`, that an `accepted` proposal row naming the
  record in `seed` wrote; a row waiting under the same ref is not queued again, and `undo`
  removes only rows without `taken_at`. `c8:` refs only queue; `archive:` refs are refused.
  Garden facts are never marked: the night clears them through `forget_take` and
  `forget_done`.
- `forget_take` only reads: the rows without `taken_at` after `after` by `id`. `forget_done`
  checks every id before it clears any, then runs `Store::clear_forgotten` per row, one unit
  of work each: a row already taken changes nothing and answers `closed: false`; otherwise its
  fact, when still current, is closed on the transaction axis with no new version (a
  retraction; its pin, index row and vectors stay for `as_of`), its re-check is dropped and the
  row gets `taken_at`. A failed row leaves the rows before it cleared and is answered, counted
  and logged as a failed `seedbed_done` item (`garden: forget_done failed: <class>`); a call
  that closed a fact renders the core profile and wakes the worker, which drops the closed
  versions from the resident matrix and from `reconcile_queue`.
- `seedbed_take` only reads, the records after `after` by `seq` when given. `seedbed_done`
  checks every ref before it processes any, then runs `Edge::process_seed` per record, one
  unit of work each: the edge decides the given candidates, else the record's own, a candidate
  without `valid_from` starting at its `observed_at`, else the record's `written_at`; every
  `edge_proposal` row it writes names the record in `seed`; the record is marked processed
  with the answers, and a processed record answers them again and writes nothing (ADR-0055
  section 5). A failed item
  leaves the items before it processed: the daemon answers `store_failed`, counts it in
  `health.failed_proposes` with one stderr line `garden: seedbed_done failed: <class>`, and
  still renders the core profile and wakes the worker for the facts the processed items wrote.
- The places bed (ADR-0080) is written only through `places::Bed`, one unit of work per call; a
  refusal is a `places::Refusal` and writes nothing. Its tables are the store's; a type is its
  `attr_policy` rows, and a key without a row of the place's type is refused. A place written by
  name is found by the dedup rule, stated once in ADR-0080 section 6 and implemented once in
  `places::Bed::place`: the same `osm_id`, else within `places::SAME_PLACE_M` with a similar
  name, else, for a write with neither `osm_id` nor `location`, the one equal name or alias (two
  or more refused). Without a match it is the one place entity `Edge::name` finds when it has no
  bed row, otherwise a new entity, with a `bed_dup_pair` row for each near place of another name
  and each similar name where either side has no location; the garden never settles a pair.
  A found place keeps its status on a `candidate` write and takes `active` or `gone`. A
  `bed_attr` row is the current value of its key with its own `checked_at`, `source` and
  `confidence`; `num` is the number of a `number` or `count` and the low end of a `range`, and
  `due_at` is `checked_at` plus `ttl_days` days, null without a TTL. A newer observation moves
  the row it replaces into `bed_attr_history` with `replaced_at`, an older one goes into the
  history only, and one already stored writes nothing. `bed_entity`'s `lat` and `lon` and the
  entity's `PlaceAttrs` follow the current `location` and `osm_id`. `bed_verdict` is append-only
  with one row per place and `source_ref`; the latest by `said_at`, then `seq`, is the place's
  verdict. `bed_profile` keeps one row per key apart from `ban`. A value of a free form (`list`,
  `hours`, `url`, `text`), a verdict's note, a free-form profile value, a name, `source` and
  `source_ref` are not screened for secrets (ADR-0156 section 0.1). A C7 `places_write` batch
  is one unit of work in which each place and observation is a nested one, so a refusal skips
  only its own write. Bed rows never enter facts, `fact_fts`, vectors, the seedbed, pointers,
  the core profile or a C1 event.
- `places_search` (`places_search::search`) only reads the bed: one SQL query applies the status,
  the bounding box, the rating and price thresholds and the latest verdict, and Rust applies the
  haversine distance, cuisine and bans and the order of ADR-0080 section 5.
- The bed's grooming is `places::groom`, run by the worker inside its recheck pass only
  with a `places::Recheck` source (`Worker::with_recheck`); `paseka-garden serve` has the source
  `none`, so it writes no `bed_recheck` row and adds no deadline (ADR-0080 section 6). A pass
  queues every attribute of a place not `gone` with `due_at` before now and drops every other
  row, hands the places with an `osm_id` of the oldest due rows, at most `recheck_batch`, to the
  source outside any unit of work, and writes each place's answer through `Bed::observe` in one
  unit: a row is cleared when its attribute is current after it, a closing date before now
  writes `operating_status` `permanently_closed` and sets the place `gone` with its rows
  cleared. A handed key still queued and every key of a failed call back off from
  `places::RECHECK_FIRST_RETRY` doubling up to `places::RECHECK_MAX_RETRY`; a failed call is one
  stderr line `garden: places recheck: <class>`. The worker's deadline adds the first second
  after the earliest `due_at` not queued and the earliest `next_attempt` of a place with an
  `osm_id`, never before the next recheck pass. Grooming never writes `bed_verdict` or
  `bed_profile`; tests use an in-process fake source only.
- `paseka-garden places import` (`places_import`) is a client of the daemon's socket, never a
  second opener of the live store: it checks a file by the syntax of ADR-0080 section 4 and by
  rehearsing its C7 writes on a `Store::open_in_memory` garden, and writes only a file without a
  refused line, through `places_write`, `places_verdict` and `places_profile` (`client::post`).
  `paseka-garden places search|add-candidate|verdict` (`places_cli`) are clients of the socket
  too; the importer and they share `places_wire`, its `Socket` and its `Rehearsal`. A write of
  `add-candidate`, and the place and verdict of `verdict --name`, run on a `Rehearsal` first and
  only a write without a refusal is sent, so a refused command writes nothing; `verdict --name`
  looks up `--better-than` with a candidate `places_write` by id before it writes the place.
- The integration tests that run the helper take it from beside `paseka-garden` in the target
  directory (`tests/helper_bin`), where a workspace test run builds it; a run of this crate's
  tests alone builds it first with `cargo build -p paseka-garden-embed` and the same profile,
  target and features.
- Embedding models sit behind a trait and are optional at run time; tests use a deterministic
  fake embedder, in process or as `paseka-garden-embed --embedder fake` over synthetic artifact
  files, or the `native` backend on a tiny checkpoint converted at run time
  (`tests/tiny_bert`), and never download models. No model weights in the repository. The ONNX path runs in
  the CI job `garden-onnx` on the tiny model `ci/garden_onnx.py` writes at run time, with the
  ONNX Runtime library of the package pinned there by version and SHA-256 (ADR-0047 section
  10): the ignored tests of `tests/onnx_tiny.rs` with `PASEKA_GARDEN_TINY_MODEL_DIR` and
  `PASEKA_GARDEN_ORT_LIB` set, then the musl daemon with the real helper.
  `tests/tokenizer_golden.rs` needs the real bge-m3 `tokenizer.json` and stays ignored. The
  real model on the owner's corpus and gold set runs only outside the repository, by
  `docs/dev/runbooks/garden-gold.md` against the targets of ADR-0050.
- The daemon `paseka-garden serve` is the only process that opens the live store; other modules
  reach the garden over C7 on its socket (ADR-0047 sections 1 and 2). A store, edge or search
  failure of class `sqlite_busy` answers `503 busy`, any other failure of the garden
  `500 store_failed`. Its settings come from the `[garden]` keys of `paseka.toml` through
  `paseka_contracts::config`; a new key is a C9 change.
- The daemon is a static musl binary and links no ONNX Runtime, built without `onnx` at the
  release profile's `"s"` by `cargo build --release --locked -p paseka-garden --bin paseka-garden
  --target x86_64-unknown-linux-musl` and held to the `paseka-garden` section of `ci/budgets.sh`;
  the model runs only in the helper `paseka-garden-embed`, whose `main.rs` is in its own package
  `crates/garden-embed` (ADR-0104) and whose backends are this crate's `embed` modules. Its
  backend `onnx` (feature `onnx`) is a glibc build, `cargo build --release --locked -p
  paseka-garden-embed --features onnx --target x86_64-unknown-linux-gnu`, not released, held to
  `PASEKA_GARDEN_EMBED_MAX_BINARY_BYTES` and to `ldd` listing only libc, libm, ld-linux and
  libgcc_s. Its backend `native` (feature `native`, ADR-0087 E6) runs the encoder engine of the library crate `paseka-infer` (feature `bert`), the
  one library this crate links (ADR-0072), on the weight file `embed::ENGINE_FILE` in the
  model directory, with the tokenizer, pooling and query and passage prefixes of its header,
  with one engine activation workspace (`bert::Workspace`) for passages and one for queries over
  the one mapped encoder, each kept from call to call and released after a call that left it
  above `embed::native::KEEP_BYTES` (passages) or `embed::native::QUERY_KEEP_BYTES` (queries),
  the idle row of ADR-0087 section 6; built with `native` alone it is a static musl binary, `cargo build --release --locked -p
  paseka-garden-embed --features native --target x86_64-unknown-linux-musl`, the released helper,
  held to the same size row and checked to be static. The helper picks its backend by the model
  file in the model directory (`--embedder auto`, the default; a directory with both files is
  refused), so the daemon's command line is the same for both. `embed::pipe` is the one
  protocol between daemon and helper. The `native` and `fake` helpers announce two lanes in
  their ready line (`"lanes": 2`, ADR-0087 section 9): requests carry an `id` that their answer
  repeats, a query runs on the helper's main thread and a passage on its indexing thread, which
  raises its own nice value by `pipe::INDEX_NICE` (10, at most to 19; `rustix` `setpriority`, per thread on Linux),
  so a query is answered while a passage is in flight; the daemon sends at most one request per
  lane and keeps the old exchange, one call at a time with a waiting query first, for a helper
  without lanes (the `onnx` backend, `pipe::serve`). The helper's ready line names the model and the SHA-256
  of both artifacts (for `native`, twice the content digest sealed in the weight file, which
  holds the tokenizer; ADR-0087 E6c), which enter the model id of the stored vectors. The
  `native` start reads no blob of the weight file: it checks the preamble, the file's length
  and the header and refuses a file that fails them as "model file corrupted" (`embed::digest`).
  The helper's subcommand `convert` (ADR-0087 section 2) writes the engine's int8 weight file
  from an fp32 `safetensors` checkpoint and seals its content digest; `verify` hashes a
  weight file again against that digest. Both are one-shot file commands, not part of the
  pipe. With the embedder enabled, a helper that does not get ready stops
  the start, except one that refuses a corrupted weight file (refusal class `corrupted`,
  `pipe::StartError::Corrupt`) or a store whose last content check failed: then the daemon
  starts lexical-only with `dense: down` (ADR-0087 section 8). With the `native` backend the
  worker runs `paseka-garden-embed verify` (`embed::check`, exit 3 = corrupted) at its first tick
  and every `garden.schedule.verify_interval`, deciding at every run from the model directory as
  it is then (no check while it holds the ONNX model and no engine file, which also ends a hold
  of an earlier verdict); a corrupted verdict holds the helper down
  without restarts and drops, in one unit of work, the vectors computed since the last passed
  check (`fact_vectors.computed_at`, `model_checks`), and puts the facts whose dense hints
  were computed since back to waiting for their hints (ADR-0096 section 6); a passed one
  brings it back. After a check that does not pass (corrupted, unusable or without a result) the
  next one comes `worker::CHECK_RETRY` seconds later, doubling up to `worker::CHECK_RETRY_MAX`
  and never past the interval; `health` shows the last check (`model_check`) and the versions
  without a vector of the dense side's model (`vectors_missing`, `passages_skipped`,
  `passages_deferred`). A passage is never skipped for a SIGKILL from outside while it is in
  flight, but after `worker::DEFER_KILLS` such kills in a row it goes behind the other passages
  for `worker::DEFER_FIRST` seconds, twice its last wait after each later kill, at most
  `worker::DEFER_MAX` (in memory, `passages_deferred`). The worker compares the file (device, inode, length)
  at the model path before and after every check, and with the file the helper mapped at its
  start (`pipe::Helper::file`): a change during a check gives no result, a passed check restarts
  a ready helper that maps another file, and a helper restarted onto a file other than the last
  one verified is held down until a check passes on it. After the start `embed::supervisor` holds it ready or down: a call that breaks the
  pipe or misses `pipe::CALL_DEADLINE` (a passage on the indexing lane:
  `pipe::PASSAGE_DEADLINE`) kills and reaps it, failing a call in flight on the other lane too, the worker restarts it after a pause
  of 1 s doubling up to 60 s, back to 1 s only for a helper that fell `supervisor::STEADY`
  seconds or more after its restart, and while it is down `search` and `pointers` answer
  lexical with `lexical_only: true`, never `store_failed` for the helper (ADR-0047 sections 1
  and 2).
- `api::Garden` retrieves through `api::Hybrid`, the search of `search` behind `api::Retriever`.
  A reranker reorders the fused hits behind `rerank::Reranker` before the cut to `k` or to
  pointers and cannot add or drop one; this build has only `none`. A pointer needs the evidence
  of `PointerGate`, whose thresholds come from `garden.api.pointer_min_cosine` and
  `garden.api.pointer_min_lexical` (ADR-0045 section 3, ADR-0047 section 4).
- Hits and pointers of `search` are `store::Indexed`: a record enters RRF through the lexical
  ranking alone and passes the same `PointerGate`. `api` answers a record as a C7 `Fact` or
  `Pointer` with `fact_id` its ref and `unprocessed`, a passage (`SeedRecord::settled_by` the
  request's time) as a `Fact` with `passage` and as no pointer, never with `pinned`,
  `proof_count` or `recheck_before_acting`; a record pointer is about its resolved entity as it stands after a
  merge, else its name as written, trimmed and keyed after `edge::normalise`, and a record with
  neither gets none (ADR-0055 section 3). `search::pointers` resolves the entity, name and kind
  of every pointer, for facts and records alike; `api` only formats them.
- A request embeds only its own query, cut by `search::dense_query`, on a scoped thread of its
  own while the store's lexical side runs on the request's thread (only the embedder crosses,
  so `embed::Embedder` is `Sync`), and never calls the second level or waits for the inbox;
  everything else, helper restarts and the passages of facts without a vector of the helper's
  model and the hints of new facts without an attribute (`Edge::hint`) included, runs on the
  daemon's worker thread (`worker`), which sleeps until its nearest deadline. The worker and
  the request path write through the daemon's one `store::Writer`, each holding it for one
  write, and read through read-only connections of their own (ADR-0108). The worker embeds
  current versions first, then hints, then embeds the closed versions an `as_of` search can
  reach.
  It sends one passage or gives one fact its dense hints per tick, only with the helper ready; with a
  helper of two lanes at once, as a query does not wait for the passage in flight, with one of
  a single lane after `worker::QUIET` seconds without a `search` or `pointers`, but never later
  than `worker::QUIET_CAP` seconds after that work was first held back, and a waiting query
  takes the pipe before a waiting passage (ADR-0087 E12a, F7). The worker thread runs at the
  helper's indexing priority (`pipe::lower_this_thread`, a refusal is one stderr line), and the
  supervisor starts the helper on its own thread `garden-start`, made at the daemon's priority,
  so a restart from the worker does not pass the lowered priority on to the helper or the
  daemon's pipe threads (`docs/dev/architecture/encoder/assurance.md` section 10.1). A passage that failed `store::PASSAGE_TRIES` times under the
  helper's model is skipped, one stderr line without its text, and a failed one goes behind
  the others. The worker and the request path read time only through `worker::Clock`
  (ADR-0047 section 6).
- A fact the edge accepts without `attribute` and `secret_ref` waits in `reconcile_queue`
  (ADR-0096), unless it only restates a judged text with another end or pin, and is in the
  garden for no reader until it leaves the queue. `store::rows::JUDGED` is the one predicate:
  every query that answers a reader adds it beside `HOLDS` (lexical and stored vectors, the
  matrix's rows, `visible_facts`, `dated`, `people`, `person`, `summary`, the pins), and nothing else does, since
  the edge, the hints, the judge, `forget`, merges and expiry work on waiting facts. A copy that
  `Store::write_copy` makes of a waiting fact waits too. Meanwhile the seedbed records that wrote
  it or were answered as its duplicate, unless their evidence is a history item, stay findable as
  `unprocessed` (`store::rows::SEED_WAITS`). An `as_of` search reads the queue as it is now.
  `Edge::hint` gives it once its hints, the `edge::HINTS` (5) current facts nearest to it by `search::nearest` among those of its entity and of its siblings (the live entities
  `Store::find_entities` finds by its name or an alias), other than facts of its own entity
  queued after it and pairs an undo kept: by cosine of the stored vectors of the helper's model
  when the fact has one, with no threshold and no lexical fusion (the worker, after the
  passage), else by the lexical ranking over those entities, at once without an embedder and `edge::HINT_WAIT` after the
  fact's recording while no helper is ready or its passage is skipped, computed by
  `reconcile_take` (`judge::hint_lexically`), never in the background, so a garden without an
  embedder idles as before. The retrieval reads outside any unit of work; one unit then
  re-checks that the row still waits and the fact is current, and only then the hints go into
  `reconcile_hint`, the row becomes `hinted`, and a fact with no such other fact leaves the queue.
  The worker never decides anything and never writes a digest item; there is no cosine
  threshold of any model. The selection eval `tests/reconcile_eval.rs` runs the frozen
  synthetic set of `tests/fixtures/reconcile-eval/` (`ci/reconcile_eval/gen.py` writes and
  `--check`s it).
- The night's judge (ADR-0096) runs in `paseka-engine night`, never here: `judge` is the
  garden's side. `reconcile_take` hints again the facts whose hints are all closed
  (`judge::hint_again`), gives the due lexical hints, then reads the `hinted` facts
  with their current hints.
  `reconcile_done` checks every item before it applies any (`judge::check`: a fact that neither
  waits with hints nor was judged is `not_found`, a verdict on a fact not among its hints
  `invalid_request`), adds the judge's `stats` to the counters, then runs `judge::apply` per
  fact, one unit of work each: every contradiction becomes an open `contradiction` digest item
  with `fact_id` the new fact, `conflicts_with` the hint and the note in its
  `reconcile_judgement` row; only without one are supersedes applied by `edge::source_rank`
  (`Edge::retract` of the hint, kept outside the new fact's interval), one the rank forbids
  becoming a contradiction; only without either is the first duplicate applied, the new fact
  retracted in favour of the hint with a `duplicate` proof row; a verdict on a hint or fact no
  longer current is `stale`, others `not_applied`. Every verdict is a `reconcile_judgement` row
  (the audit: both ids, entity, relation, what was applied, note, judge, basis, embedder,
  time), the fact a `reconcile_judged` row, and it leaves the queue; a fact judged before
  answers its stored outcomes. Nothing is pushed: no C1 event, no message. `search` marks a
  fact in an open judged contradiction `disputed` with `conflicts_with` and `conflict_note`
  (`judge::open_conflict`). `reconcile_review` only reads; `reconcile_undo` reverses one change
  in one unit of work (`Store::restore` writes the retracted fact back as a new current copy, on
  the entity its entity was merged into since, if any;
  a merge's proof row becomes `undone`; a supersede's kept slices are closed; a contradiction's
  open item is `withdrawn`) and keeps the pair in `reconcile_kept`. `health.reconcile` holds the
  anonymous counters of `reconcile_stats` (no text, no ids) and nothing leaves the host. A
  `reconcile_take` that hints, a `reconcile_done` with items and every undo render the core
  profile and wake the worker.
- The dense side of the daemon scans `matrix::Matrix`, the resident f32 rows of the helper's
  model that only the worker writes: it rebuilds them, deleting the vectors of every other
  model, when the helper's model changes and syncs them with the store after every tick that
  changed it, so a fact enters it once it left `reconcile_queue`. A search
  known before the last sync, an `as_of` in the past, reads the vectors from SQLite (ADR-0047 section 3c).
- The edge resolves a candidate's entity name only among people, places and items (all three
  for a candidate without a kind): an equal normalised name, else an equal `translit::key`,
  else a key one edit away when both have five characters or more. Two or more entities on the
  first level that finds any make an `ambiguous_entity` digest item the owner settles with
  `resolve` and `entity`; the edge never picks one (ADR-0046 section 2). `translit` is the
  crate's only transliteration.
- `fact_fts` holds for every non-secret version its text, its entity's name and aliases (for a
  record: the name as written and the resolved entity's name and aliases), the
  stems of their Russian tokens and their `translit::key`; a query meets each column with the
  same form of its tokens. `morph`, a port of the Snowball Russian stemmer, is the crate's only
  stemmer, without a dictionary. The bm25 column weights and the default of
  `garden.api.pointer_min_lexical` are set together on the synthetic eval: a change of one
  retunes the other (ADR-0047 sections 4 and 8).
- `merge::candidates` only reads: the pairs of entities not merged away and of one kind that
  may be one entity, at most `limit`, kinds in the given order (people, places, items by
  default), outside `exclude`. A pair matches every token of the shorter of two of their names
  or aliases to a distinct token of the other (equal, equal `translit`, equal Russian stem, one
  full given name of `src/given_names.txt`, or the edge's one-edit rule), or is among the
  `dense_k` nearest of one by the mean of its current facts' vectors of `model`, for a kind of
  at most `dense_max_entities`. Name pairs come before dense-only ones, then more current facts
  of both, then ids. `merge_take` is its only caller in the daemon.
- `merge_take` and `merge_done` (ADR-0178) are the garden's side of the night's entity merges;
  the judge runs in the engine. `merge_take` only reads: `merge::candidates` outside
  `Store::judged_pairs`, dense with the ready helper's model only, each side with at most
  `merge::MAX_SIDE_FACTS` current non-secret facts, newest first. Its answer stays under the night
  client's body limit of 1 MiB: a pair over `api::MAX_MERGE_ITEM_BYTES` of JSON loses the oldest
  facts of its larger side until it fits and is left out when it does not fit without facts, and
  the page ends before the pair that would take it over `api::MAX_MERGE_TAKE_BYTES`. Each entity's
  side is read once per call. `merge_done` checks every pair
  before it applies any (`merge::check`), then runs `merge::apply` per pair, one unit of work
  each: a pair with an entity merged away is `stale` and records nothing; every other verdict is
  a `merge_verdicts` row; `same` merges into the entity with more current facts, on a tie the
  smaller id, and a pair of two kinds into the entity of `into_kind`, without which it is
  `invalid_request`. A merge the kinds of the two refuse is `refused` with nothing retracted; one
  refused for clashing current facts (`merge::merge_settled`) first retracts each loser by
  `judge::outranks`, the rank order of stage d's rule, through `judge::supersede_for_merge` (a
  `reconcile_judgement` row that `reconcile_review` lists and `reconcile_undo` reverses), then
  is tried once more; a second refusal is `refused` and keeps the retractions. A call that
  merged or retracted renders the core profile and wakes the worker.
- `merge_review` and `merge_undo` (ADR-0178 section 5) are the owner's view of the merge
  journal: `merge::review` pages `Store::merges` newest first with both entities' stored names,
  and the survivor's kind when it differs, and only reads; `merge::undo` runs `Store::unmerge`
  with `by` `owner`, maps the store's refusal
  to `invalid_request` and an unknown merge to `not_found`, and, like `reconcile_undo`, renders
  the core profile and wakes the worker.
- The outermost unit of work of the store starts with `BEGIN IMMEDIATE`: a new writing store
  method opens its transaction through the store's unit, never a deferred one.
- A `search` miss is a row of the miss outbox (`miss`), which holds the query's HMAC under
  the producer key (never an unkeyed hash) and the query only until the worker hands it to the
  second level (`second::Source`); no query is screened for secrets. A row with a candidate of
  the second level stored as a seedbed record is removed unpublished, so the record answers
  the same question the same day; the worker signs every other row
  as a C1 `garden_miss` with the producer key and publishes it to the inbox itself, retrying
  until the inbox stores it. `pointers` and a `search` with `no_miss` queue no miss (ADR-0047
  section 5).
- An expired fact waits in `rechecks` until a candidate the worker's second level finds for it
  is stored as a seedbed record, as a new version of the same entity and attribute; that clears
  it in the same unit of work, a refused candidate clears nothing, and the version is written
  when the night processes the record (ADR-0047 section 6).
- The pinned core profile is `profile::Profile`: the request path renders it after every
  `resolve` and `seedbed_done`, every `forget_done` that closed a fact and the judge's calls
  above, and the worker after every tick, both under its one lock, to
  `garden.core_file` through a 0600 temporary file renamed over it. The store keeps the pins in `pins`, one row per pinned version; every copy of
  a pinned version is pinned with it, and a closed version keeps its pin for `as_of`. Only the
  owner pins, and a secret pointer is never pinned or rendered (ADR-0047 section 3a).
- The garden reaches the forest, the internet and language models only over the wire: no TLS
  stack and no client of a model gateway or vendor in this crate; the embedder is the only
  model it runs, in its helper.
- Talk to other modules only through `paseka-contracts` and the wire; a new dependency needs an ADR.
  The current ones: `rusqlite` and `serde_json` (ADR-0044), `rustix` (ADR-0048), `hmac` and
  `sha2` (ADR-0049), `ort` and `spm_precompiled` behind `onnx` (ADR-0045), the library crate
  `paseka-infer` (ADR-0087, ADR-0072) and the library crate `paseka-lasting` (ADR-0199).
- Check: as the root `AGENTS.md`, "Commands", says.
