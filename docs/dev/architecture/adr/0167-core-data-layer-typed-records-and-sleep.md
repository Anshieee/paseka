# ADR-0167: The core data layer of typed records with sources and revisions, and sleep as its type

Status: accepted
Date: 2026-12-05
Affects: contract:C12, crates/core, crates/plugin-activity, plugins/activity, crates/plugin-garmin, plugins/garmin, crates/plugin-nutrition, plugins/nutrition, crates/api
Takes over: ADR-0165 (the last section).
Amends: ADR-0160 (section 1, the manifest keys of a connector; section 2, the table of standard data types; section 3, delivery, for the stored types; section 5, for weight; the Consequences' "no new store"; the Alternatives "a typed store in the core" and "merging two sources in the host"), ADR-0165 (section 1, the type's name and kind; section 2, where weigh-ins are kept and merged; section 4, what makes Garmin read weigh-ins)
Amended by: ADR-0175 (sections 5, 8, 10 and 12: the import and the hold are removed, C12 0.5.0); ADR-0177 (section 2: the core types grow only by addition, `DataTypeName` opened; section 9: the limits of a user type, `paseka plugin types` and the similarity check)
Relates to: ADR-0129 (C12 and the host), ADR-0154 (plugin distribution), ADR-0126 (product plugins), ADR-0118 (the backup's scan of SQLite files), ADR-0072 (library crates), ADR-0151 (garmin)

## Context

The owner's decisions, 2026-12-04, are the only ones this record takes from outside; everything
else below is this record's own decision, with its alternatives at the end.

Data layer (msgs 16477-16481):

- Data is tied to plugins today: weight lives in activity's store and nutrition cannot see it, and
  sleep has no home. Activity and nutrition are not merged; data becomes a layer of its own.
- The core keeps typed records (weight, sleep, meal first, later steps, heart rate, workouts) with
  their time, their sources and the history of their revisions. Duplicates of one fact from several
  sources are merged by the layer, once, not by each plugin.
- Connectors (Garmin, manual entry, others) write into the layer, not into plugins. A manifest
  declares the types a package reads, writes and introduces. A connector fetches only the types
  someone subscribes to; a new subscriber triggers a backfill of the history on demand.
- A plugin's own input model (nutrition's catalogue, dishes and portions) stays in the plugin; its
  result (a meal's kcal, protein, ...) is published to the layer.
- Core types have no prefix and are written and deduplicated in this repository. User types are
  `x.<author>.<type>`, live only in the user's install, never become or pollute core types, and go
  away with the extension that brought them; the install hints when a user type looks like a core
  type. A third-party connector's `x.ivan.glucose` is read by any plugin that declares it.
- First consumers: weight, shared by activity and nutrition; sleep.

Sleep (msgs 16472, 16474):

- The source of truth for sleep is the record in Paseka; Garmin is one raw source among many.
- Night sleep and naps are separate records, each with its sources. The same night from several
  sources is one record with all its sources, as weigh-ins are.
- Inputs: any connector (Garmin first, from the Personal API's daily sleep data) and the owner's
  own words in the chat or on the web:

> «лёг в 1:30, встал в 9» (went to bed at 1:30, got up at 9)

What is built (main at 26a2952e):

- ADR-0160: a connector sends records of a C12 `DataType` as the event `data.<type>`; the host
  (`crates/core/src/plugins/host/data.rs`) checks each record and delivers it through its outbox to
  every package whose `[[consumes]]` takes the type; a consumer keeps what it needs and merges
  duplicates itself; a connector's `replay` tool re-sends its stored records.
- ADR-0165: `weigh_in` from Garmin and by hand is kept and merged in activity's store
  (`plugins/activity/schema/0007-weight.sql`: `weigh_in`, `weigh_in_source`, `weigh_in_revision`;
  `crates/plugin-activity/src/weight.rs`).
- The plugin host `paseka-plugins` (module `plugins` of `paseka-core`) is the one writer of
  `<plugins.state>/host.sqlite` and already links `rusqlite`, `serde_json` and `paseka-civil`.

## Decision

### 1. Where the layer lives

- The layer is the module `plugins::layer` of `paseka-core`, run inside the plugin host
  `paseka-plugins`, the process that already takes every `data.<type>` event, checks its records
  and holds `host.lock`. Its store is its own file `<plugins.state>/data.sqlite`, opened only by the
  process holding `host.lock`, with the registry's pragmas (`journal_mode=DELETE`,
  `synchronous=FULL`, `foreign_keys=ON`), schema version in `PRAGMA user_version`, migrations
  compiled into the host. The backup's scan finds it by its SQLite header (ADR-0118) with no change.
- A file apart from `host.sqlite`: the registry is the host's working state (outbox, flags,
  settings) and the layer is the owner's data, which grows for years, is migrated on its own and is
  restored or exported on its own.
- No new crate and no new process: a library crate linked only by `paseka-core` separates nothing
  (ADR-0072 libraries exist to be shared), and a daemon of its own would need a socket, a contract,
  budgets and a second hop for every record the host has already checked. The layer uses only the
  dependencies `paseka-core` has, so no implementing card needs an ADR for a crate or a dependency;
  `paseka-plugins` stays within its ADR-0001 budgets.
- Plugins never open `data.sqlite`; they reach the layer only over C12 (sections 6 and 7).

### 2. Core types: stored and delivered

C12 keeps one list of core types. Each is either stored (kept, merged and revised by the layer) or
delivered (routed to its readers as ADR-0160 section 3 does, nothing kept by the core).

| Type | Kind | Time | Value (`?` optional) | Same fact (section 4) | Owner's correction |
|---|---|---|---|---|---|
| `weight` | stored | instant | `weight_g` (integer grams, at least 1), `source_type?` | ADR-0165, unchanged | in the layer |
| `sleep` | stored | interval | `kind` (`night` or `nap`), `asleep_s?`, `deep_s?`, `light_s?`, `rem_s?`, `awake_s?`, `score?` (0 to 100), `source_type?` | section 4.2 | in the layer (interval and kind) |
| `meal` | stored | instant | `energy_kcal`, `protein_g`, `fat_g`, `carbs_g` (each a number at least 0, one decimal), `estimate` (some value is a best guess) | never merged | in nutrition |
| `steps_day` | delivered | day | ADR-0160 section 2 | in activity (ADR-0160 section 5) | in activity |
| `workout` | delivered | interval | ADR-0160 section 2 | in activity (ADR-0160 section 5) | in activity |
| `x.<author>.<type>` | stored | declared (section 9) | declared (section 9) | never merged | in the layer |

- `weigh_in` is renamed `weight`; its record is ADR-0165 section 1's, unchanged otherwise. The
  reservation of `sleep_night` is replaced by `sleep`; `heart_rate_day` and `kcal_burned_day` stay
  reserved.
- Every record a writer sends keeps ADR-0160's `source_ref` (`<writer>:<what>:<native id>`, the
  first part the emitting package) and may carry `deleted: true`, which says the source no longer
  has it (section 3).
- Time is ADR-0160's form: an instant is `at` (RFC 3339 with its offset) and `at_local`
  (`YYYY-MM-DD HH:MM`); an interval is `start`, `start_local`, `end`, `end_local` in the same forms,
  `end` after `start` and at most 24 hours later. Every record has `day`. The layer derives the
  record's own `day`: the logical day (`engine.day_start`) of `at_local` for an instant, the local
  calendar date of `end_local` for a sleep (a night belongs to the morning it ends in, as Garmin's
  calendar date does).

### 3. The record model

The store holds three tables for every stored type, and a table `mark` of the one-time steps of
sections 8 and 10:

- `record`: one fact as the layer shows it: `id`, `type`, the time (`at`, its offset in seconds and
  `at_local`, or `start` and `end` each with its offset and local time), `day`, `value` (the type's
  value as JSON), `corrected` (the owner corrected it), `revision`, `deleted` (by its sources or by
  the owner), `created_at`.
- `source`: every path a record came by, never dropped: `type` and `source_ref` (together the
  primary key, so a redelivery or a replay finds its path, and one writer's hand entries of two
  types, each `<writer>:hand:<id>` from its own ids, are two paths), `record_id`, `writer` (the
  package that wrote it), `source` (the connector's name, or `hand` for the owner's own entry: a
  `source_ref` whose `<what>` is `hand`), the record exactly as delivered (JSON) with its parsed
  time and value, `first_seen`, `last_seen` and `removed`.
- `revision`: the previous shown version of a record before each change of its shown time or value
  or its deletion: `record_id`, `revision`, `at`, `cause`, the `source_ref` that caused it when a
  source did, the owner's `reason` when the owner did, and `previous` (JSON).

A revision's `cause` is one of `source_added` (a new path joined and changed what is shown),
`source_changed` (a path was delivered again with other values), `source_removed` (a path's source
sent `deleted`), `primary_changed`, `owner_corrected`, `owner_deleted` and `imported` (section 10).

- A path's redelivery with the same values changes nothing; with other values it updates the path
  in place and recomputes the shown value (`source_changed` when it changes).
- A source's `deleted` marks its path `removed` (kept); the shown value is recomputed from the
  live paths; a record with no live path and no correction is deleted (`source_removed`). A removed
  path delivered again without `deleted` is live again, and a record that `source_removed` deleted
  is live again with it (`source_changed`); a record the owner deleted never is.
- The owner's correction (section 7) changes the shown time or value with a reason; the record is
  `corrected` and no later delivery changes what the owner set. The owner's deletion marks the
  record deleted with a reason; its paths stay with it, and a redelivery of one of them never
  revives it.
- Paths only join live records, so a record deleted by the owner is never the target of a merge.

### 4. Merge in one place

Each stored core type has one rule, in the layer, for when a new path joins an existing record
and for which path the record shows. A new path never joins a record that already has a live path
of the same `source` (two paths of one connector, or two entries by hand, are two facts).

#### 4.1 Weight

ADR-0165 section 2's rule, unchanged: a path joins the live `weight` record nearest in time when
their times are at most 3 hours and their weights at most 0.5 kg apart. The record shows the
owner's correction; else the primary source's path; else another connector's, the first linked;
else the hand entry. The day's weight is the day's last record.

The primary source of a stored type is the core setting `primary_source` (a connector name), else
the first connector a record of the type was filed from. The "Sources" section's "Primary"
(ADR-0160 section 6) sets it, and also sets activity's setting `primary_source` while steps and
workouts are merged in activity. Changing it recomputes the type's records (`primary_changed`).

#### 4.2 Sleep

- Night and nap are separate records: a path joins only a record of the same `kind`; a nap never
  joins a night, whatever their overlap, and the reverse.
- A path joins the live record of its kind whose interval overlaps it most, when the overlap is at
  least half of the shorter of the two intervals. The owner's night by hand from 1:30 to 9:00 and
  Garmin's night from 1:47 to 8:52 are one record with two paths; a nap from 14:00 to 14:40 beside
  that night is a record of its own.
- What the record shows, by groups of fields:
  - the interval and `kind`: the owner's correction; else the hand entry's; else the primary
    source's; else the first linked connector's (the hand entry before the device is this
    record's own choice, put to the owner; the owner's answer replaces it by an amendment);
  - the measures (`asleep_s`, the four stages, `score`, `source_type`), as one group from one path:
    the primary source's; else the first linked connector's that has them; never the hand entry's,
    which has none, and never mixed from two paths.
- "The Paseka record is the source of truth" means: the shown sleep is the layer's record, derived
  by this rule; no source writes it directly; Garmin's changes (a night it scores again) are
  revisions of Garmin's path and reach the shown value only through the rule; the owner's words
  set the interval over any device's guess, and the owner's correction is never overridden;
  deleting a night in Garmin removes Garmin's path, not the night. Nothing is written back to
  Garmin.

#### 4.3 Meal

Nutrition publishes one `meal` record per stored meal: `source_ref` `nutrition:meal:<meal id>`,
`at` and `at_local` of the meal, `day`, and the meal's totals of `energy_kcal`, `protein_g`,
`fat_g` and `carbs_g` over its items, each rounded to one decimal with an unknown value counted as
0, and `estimate` when any of the four is a best guess (ADR-0133) or incomplete (an item missing
it). A meal is never merged: one writer, and two meals at one time are two meals. A meal
corrected in nutrition is sent again (`source_changed`); a meal deleted there is sent with
`deleted` (`source_removed`). The owner corrects a meal in nutrition, never in the layer, because
its numbers come from nutrition's items.

#### 4.4 Delivered types and user types

`steps_day` and `workout` keep ADR-0160 section 5's rules inside activity (section 11). A user type
is never merged: each `source_ref` is its own record.

Redelivery and replay of any stored type are idempotent on the type's `source_ref`: the path is
found and updated, never doubled.

### 5. Manifests: `[[reads]]`, `[[writes]]`, `[[introduces]]`

`[[provides]]` and `[[consumes]]` are removed from C12 `Manifest` with no alias; every manifest of
this repository moves in the same change.

```toml
[[reads]]                 # a type the package reads
type = "weight"
tool = "activity_data"    # called on changes; optional for a stored type, required for a delivered one

[[writes]]                # a type the package writes
type = "weight"
replay = "garmin_replay"  # its tool that sends its stored records of the type again
import = "activity_weight_export"  # optional, section 10

[[introduces]]            # a user type the package brings (section 9)
type = "x.ivan.glucose"
schema = "schema/types/glucose.json"
```

- `[[writes]]` replaces `[[provides]]` and `[[reads]]` replaces `[[consumes]]`; a delivered type's
  reader names the tool its records go to, as `[[consumes]]` did.
- Any class may write; a `connector` writes at least one type, reads none and keeps the rest of
  ADR-0160 section 1. `replay` is required for a connector and for a delivered type, optional
  for a product plugin's stored type.
- A package may read and write one type (activity reads and writes `weight`).
- Validation, at install and at every enable, one line naming what is wrong: each type is a core
  type of C12's list or a well-formed user type (section 9); a type at most once per table; every
  `tool`, `replay` and `import` is a tool of the package; `tool` present for a delivered type;
  `[[introduces]]` only of the manifest's own `author` and not introduced by another installed
  package, its schema file valid; no `[[event]]` or `[[on]]` in the namespace `data`.
- C12 `PluginEntry.provides` and `.consumes` become `.writes` and `.reads`; the dashboard's
  "Sources" section (ADR-0160 section 6) uses them unchanged otherwise.

### 6. Writing, reading and learning of changes

- Writing is ADR-0160's event `data.<type>` with `{"records": [...]}`, at most 100 records, from a
  package that writes the type, after the run committed its store; the host checks each record as
  `host/data.rs` does. A delivered type goes through the outbox to its readers' tools as before.
  A stored type's event also goes into the outbox, in the same `host.sqlite` transaction in which
  the host takes the run's events, with one delivery to the layer (listener `core`); the delivery
  loop files it into `data.sqlite` in one layer transaction and then marks the delivery done. The
  outbox is the durable queue: a crash after the layer's commit and before the mark files the event
  again, which is idempotent on `source_ref`, and a crash before the layer's commit loses nothing.
  An owner's entry by hand is the writer's record with `<what>` `hand` (`activity:hand:<id>`).
- Reading is a C12 `Call` to the host's tool `data_query`, open to a package that reads the type,
  in any run that may call: `type`, a range of days `from` and `to` (by the record's `day`) or
  `ids`, `deleted` (false by default), `after` and `limit` (at most 500). The host answers from
  the layer, running no program: `records` (each a `DataRecord`: `id`, `type`, `revision`, its
  time, `day`, `value`, `corrected`, `deleted`, and `sources`, each with `source`, `writer`,
  `source_ref`, the record as delivered, `last_seen` and `removed`) and `next` while more follow.
  The name `data_query` is the host's: a package with a tool of that name is refused at install
  and at every enable.
- Learning of changes: a reader whose `[[reads]]` names a `tool` gets, through the outbox, the
  event `data.<type>` from emitter `core` with the `DataRecord`s that changed (created, revised,
  deleted, or a path added or removed), at most 100 per event. A reader without `tool` queries
  when it needs to.

### 7. The owner's correction

The host's tool `data_correct`, by `Call`, is open to a package that writes the type, in a run of
face `agent` or `client` (the owner acting), for `weight`, `sleep` and user types: `type`, `id`, the
`revision` the owner saw (optional; when given and not current, refused as stale), the corrected
time or value fields, and `reason` (required); or `delete` with `reason`. It answers the record
after the change. Activity's `activity_weight_correct` keeps its name and arguments and calls it.

### 8. Subscription and backfill

- A type is subscribed while an enabled package reads it.
- C12 `Request.subscribed`: on every run of a package that writes types, the host lists those of
  them that are subscribed. A connector fetches only those: Garmin reads weigh-ins only while
  `weight` is subscribed and its own setting `weight` is on, and sleep only while `sleep` is.
  The connector's store keeps the raw native records it fetched (as Garmin's already does), so a
  replay needs no new request.
- When a stored type becomes subscribed, the host calls each enabled writer's `replay` with
  `{type}`. A writer that stores the type's history re-sends it; a connector that never fetched
  the type reads its history once on its next sync (as ADR-0165 section 4's `sync.weight_history`
  does) and sends it. The layer files it idempotently. A later reader of a stored type needs no
  backfill: it queries the layer.
- A delivered type keeps ADR-0160 section 3: each newly enabled reader gets the writers' replay.
- When a package first runs with a `[[writes]]` of a stored type (marked per package and type in
  the layer), the host calls its `replay` once, so a writer's records from before (nutrition's
  meals) reach the layer without a subscriber.
- When a type loses its last reader, connectors stop fetching it; the layer keeps its records.
  When it gains a reader again, a connector that fetched it before reads it from the last day it
  fetched to today on its next sync, so the gap is filled, and sends it.
- Replays of a type held for its import (section 10) are called only after the import is done.

### 9. User types

- Grammar: `x.<author>.<type>`, `<author>` `[a-z][a-z0-9-]{0,31}` and `<type>`
  `[a-z][a-z0-9_]{0,31}`. A core type has no dot, so no user type can be a core type and no core
  name can be taken by a user: the host accepts a dotless name only from C12's compiled list, and
  refuses any other name not of this grammar.
- A package that introduces a type declares the top-level key `author`, and may introduce only
  `x.<its author>.*`. Until ADR-0154's index binds authors to repositories, `author` is the
  package's claim, shown at install.
- Schema: the introducing package's `schema` file, a flat form the host checks with its own code
  (no schema validator dependency): `time` (`instant`, `interval` or `day`) and `fields`, each
  `type` (`integer`, `decimal`, `text` or `bool`), `required`, and optional `unit`, `min` and `max`
  (text at most 200 characters). A record of the type is `source_ref`, the time of its form, `day`
  and `value`; the layer refuses a record that does not fit.
- Any package that declares `[[reads]]` or `[[writes]]` of the type reads or writes it as a core
  type's: a third-party connector introducing and writing `x.ivan.glucose` is read by any plugin
  that declares it, through `data_query` and its changes. A reader or writer of a type no
  installed package introduces is accepted; it reads nothing, and its writes are dropped with an
  audit line.
- The type and its records live only in the install's `data.sqlite`; nothing of a user type is in
  this repository. Turning the extension off keeps them. Removing it (the C12 client operation
  `plugin_remove`, which first answers what it would remove and then removes on the owner's
  confirmation) deletes its package, its store, its registry rows, every type it introduced and
  every record of those types, whoever wrote them.
- The install-time hint: the host compares `<type>` with each core type name and its reserved names,
  and with the list of other names C12 keeps per core type (`weight`: `body_weight`, `weigh_in`,
  `mass`; `sleep`: `nap`, `night`, `sleep_night`, `bedtime`; `meal`: `food`, `food_log`,
  `nutrition`, `intake`). It hints when, after removing `_` and a final `s`, `<type>` equals one of
  them, or differs from one of at least 5 letters by at most 2 edits. The hint (C12
  `PluginEntry.type_hints`, each `type` and `core`) says that readers of the core type do not see
  the user type; it never refuses. Promoting a user type to a core type is its own ADR with a
  migration from `x.*`.

### 10. First consumers and the move of weight

- Weight leaves activity's store for the layer. Activity 0.4.0 declares `[[reads]]` and
  `[[writes]] type = "weight"` with `import = "activity_weight_export"`. `activity_weight_log`
  sends the hand entry as a `data.weight` record (`activity:hand:<id>`, the owner's words in it)
  after checking the duplicate within the hour by `data_query`; `activity_weight_correct` calls
  `data_correct`; `activity_weight` reads with `data_query`. `activity_weight_log` answers with the
  entry it sent (`logged`, its `id` null until the core files it, no `joined`); the other answers
  keep their shape.
- The import runs inside the package's enable, right after its migration and before the package
  is marked enabled with its new version (ADR-0129 section 9; an upgrade of an enabled package is
  that enable again). An enable whose import fails is refused like a failed migration, with its
  audit line. A package that was never enabled has nothing to import: its mark is set without a
  call. An installed package that is off and was enabled before holds the type (below) until it is
  turned on or removed.
- One rule orders the move, enforced in one place, the layer's delivery in the host's delivery
  loop: while an installed package declares an `import` of a stored type whose mark is not set,
  the type is held. Held means: no record of the type is filed (every writer's `data.<type>` event
  stays in the outbox with its layer delivery not yet due; a held delivery is not an attempt and
  never expires), no replay of the type is called, and `data_query` and `data_correct` of the type
  are refused with `unavailable` ("being moved"). The import's own pages are the only records
  filed while the type is held. When the import's last page sets the mark, the held deliveries
  become due in their outbox order and the replays due for the type are called. So on an upgrade,
  Garmin's weigh-ins sent by its hourly job or its replay before activity's enable wait in the
  outbox, and after the import they arrive as redeliveries of the paths the import brought: the
  same values change nothing, other values are `source_changed` and never override a correction.
  `activity_weight_log` cannot run before the import: until activity's enable finishes, activity
  refuses every call because its store is not migrated, and after it the mark is set.
- The move: the host calls the `import` tool with face `host` and `after`, page by page, until a
  page has no `next`. A page (C12 `DataImportPage`) carries records in the layer's own form: each
  weigh-in of `weigh_in` with its time, shown weight, `corrected`, `deleted`, every
  `weigh_in_source` row as a path (its `source`, `source_ref`, grams and time as delivered,
  `source_type`, words, `seen_at`), and every `weigh_in_revision` row with its time, previous
  version, reason and cause (the export maps its reasons: a second source or the owner's hand entry
  `source_added`, a path sent again changed `source_changed`, the primary source changed
  `primary_changed`, others `owner_corrected` or `owner_deleted`). Hand refs `hand:<id>` become
  `activity:hand:<id>`. Each page is one layer transaction. Because nothing else of the type is
  filed before the mark, a path the layer holds during the import came from an earlier page of the
  same import, so a record whose paths the layer already holds is one that page filed whole, and
  skipping it resumes after a crash without doubles. One more revision per record, cause `imported`,
  marks the move. The host sets `primary_source` from activity's setting of the same name once.
- Activity 0.4.0's migration keeps the three tables untouched; activity reads and writes weight only
  through the layer. A later activity version drops them and the export tool, once a deployment has
  confirmed the move.
- The deployment backs up programs, packages, `host.sqlite` and every store; after the upgrade it
  counts imported refs only, since new weigh-ins may be filed after the mark: the records with an
  `imported` revision are as many as activity's `weigh_in` rows, live and deleted; each
  `source_ref` of `weigh_in_source` (hand refs rewritten) is in the layer once; each imported
  record has its `weigh_in_revision` rows plus one `imported`; and `activity_weight` answers for
  the days before the upgrade what it answered before. The rollback restores all of them and
  removes `data.sqlite`.
- The synthetic proof: a test of `crates/core/tests/plugins.rs` with the real activity program
  builds a store with activity's migrations up to `0007-weight.sql` and synthetic weigh-ins (by hand
  only, Garmin only, Garmin and hand joined, two Garmin weigh-ins of one morning, one corrected, one
  deleted, revisions of every cause, `primary_source` set) and puts activity 0.4.0's package in
  place. Before activity's enable, a writer package named `garmin` (the scripted fake plugin)
  sends `data.weight` records and a replay of them with `garmin:weight:*` refs that overlap the
  fixture's, among them the path of a corrected Garmin-only weigh-in (with Garmin's raw grams) and
  the Garmin path of a Garmin and hand joined weigh-in; the test checks that the layer holds no
  `weight` record and `data_query` of `weight` is refused. It then enables activity 0.4.0 and
  checks against the fixture's rows: every weigh-in, path and revision of the 0.3.0 tables is in
  the layer with its values; the deleted one deleted; the corrected one corrected and still
  showing the owner's weight after Garmin's held records are filed; the joined one has both its
  Garmin and its hand path, the hand path with its words; no `source_ref` is doubled; and a second
  import files nothing.
- Activity and nutrition both read `weight`; nutrition declares `[[reads]] type = "weight"` without
  a tool. Nutrition shows the day's weight, the last live weigh-in by time whose `day` is on or
  before that day, in `nutrition_day`'s answer (`weight`) and on its tab, and computes nothing from
  it. It reads with `data_query` the 30 days up to the day and, only when they hold none, the days
  from `0000-01-01` to the 31st day before, each paged with `next`. With no weigh-in, in a run that
  may not call, or while `weight` is held (`unavailable`), the answer has no `weight` and does not
  fail; another refusal fails the tool. Nutrition writes no weight; weigh-ins are entered in
  activity and its connectors.
- Nutrition 0.2.0 declares `[[writes]] type = "meal"` with `replay = "nutrition_replay"`, which
  sends every stored meal (section 8); it sends a meal after each write that changes it. Its
  catalogue, dishes, portions and items stay in its store; only meals are published.
- Garmin writes `weight` (renamed) and `sleep` nights only, fetched only while `sleep` is
  subscribed: `GET /wellness-service/wellness/dailySleep?date=YYYY-MM-DD`, one request per date
  (a history read is one request per day), answers one flat night object. Its record:
  `source_ref` `garmin:sleep:<calendarDate>`, `kind` `night`, the interval from
  `sleepStartTimestampGMT` and `sleepEndTimestampGMT` (epoch milliseconds) with each offset from
  the matching `...Local` value, `asleep_s` from `sleepTimeSeconds`, the four stages from
  `deep/light/rem/awakeSleepSeconds`, and `score` from `sleepScores` when present.
- Garmin writes no nap record: the path has no nap list and no nap times. `napTimeSeconds`, a total
  without an interval, is dropped. Naps come from the owner's hand entries, and later from
  connectors that deliver them as intervals.
- Activity takes the owner's sleep by hand and shows sleep on its tab beside weight. Activity 0.5.0
  declares `[[reads]]` and `[[writes]] type = "sleep"` (no tool, no import, no replay).
  `activity_sleep_log` sends a night or a nap as a `data.sleep` record (`activity:hand:<id>`, the
  owner's words in `words`) after checking by `data_query` that no hand record of the same kind
  overlaps it; `activity_sleep_correct` calls `data_correct`; `activity_sleep` reads with
  `data_query`. Whether a hand night joins a connector's is section 4.2's rule in the layer.

### 11. `steps_day` and `workout` stay delivered

They stay on ADR-0160's delivery in this sprint. Activity is their only reader, and their merge
(ADR-0160 section 5) builds the owner's journal entries of the owner's kinds from device records
through the per-sport answers; moving them means splitting activity's entries from the device
records and moving 1619 records with their links, for no second reader. They become stored
types, with their merge moved into the layer, by their own ADR when a second reader needs them
(nutrition's kcal burned, or a training plugin).

### 12. C12 versions

Each implementing card bumps C12 once; the versions below assume the cards land in this order. A
card that finds its version taken uses the next free one and records it in this table.

| Version | Change |
|---|---|
| C12 0.2.0 | Breaking. `Manifest.reads` (`Reads`: `type`, `tool?`) and `Manifest.writes` (`Writes`: `type`, `replay?`) replace `provides` and `consumes`; `PluginEntry.reads` and `.writes`, both required, replace `.provides` and `.consumes`; `DataType` becomes the list of core types with their kind (`weigh_in` renamed `weight`, `WeighIn` renamed `Weight`, `sleep` reserved in place of `sleep_night`); `Request.subscribed`. |
| C12 0.2.1 | Additive. The layer's API and `meal`: `meal` as a stored type with `Meal` and `MealPayload`, `DataRecord` with its paths (`DataSource`), the host's `Call` tool `data_query` with its arguments (`DataQuery`) and answer (`DataQueryResult`), the reader's change event `data.<type>` from `core` (`DataChangePayload`), the optional `deleted` of a `Meal`. |
| C12 0.2.2 | Additive. The import that orders the move: `Writes.import` with its arguments `DataImport` (`type`, `after?`) and its answer `DataImportPage` (records in the layer's form with their paths and revisions, `next?`). |
| C12 0.2.3 | Additive. The move of weight into the layer: the host's `Call` tool `data_correct` with its arguments and answer, the optional `deleted` of a `Weight`. |
| C12 0.3.0 | Breaking. User types: `DataTypeName` (core or `x.<author>.<type>`) in place of the closed `DataType` wherever a type is named, `EventName` allowing `data.x.<author>.<type>`, `Manifest.author`, `Manifest.introduces` (`Introduces`: `type`, `schema`), `UserRecord`, a user type's time and value fields in `DataCorrect`, `PluginEntry.type_hints` (`TypeHint`). A reader of 0.2 refuses a user type's name, so every manifest moves to `contract = "0.3.0"`. |
| C12 0.3.1 | Additive. Removing an extension: `ClientOp` `plugin_remove` with `ClientRequest.confirm?`, its answer `PluginRemoval` (`RemovedType`, `RemovedRows`). |
| C12 0.4.0 | Breaking. `sleep`: `Sleep` and `SleepPayload`, `DataCorrect.kind`. Adding `sleep` to `DataTypeName`'s pattern breaks a reader of 0.3, which refuses the name, so every manifest moves to `contract = "0.4.0"`. |
| C12 0.4.1 | Additive. `Sleep.words`: the owner's own words of an entry by hand, verbatim, as `Weight.words`. |

### 13. What still holds of ADR-0160 and ADR-0165

- ADR-0160: section 1 (the connector class) holds with `[[writes]]` for `[[provides]]` and no
  `[[reads]]` for no `[[consumes]]`; section 2 is replaced by section 2 here; section 3 holds for
  delivered types and for replay, and is replaced by sections 6 and 8 for stored types; section 4
  holds; section 5 holds for steps and workouts and is replaced for weight by section 4.1;
  sections 6 to 9 hold. Its Consequence "no new store" and its rejection of a typed store and of
  merging in the host are reversed by the owner's design.
- ADR-0165: section 1's record holds under the name `weight`; section 2's rule, precedence, hand
  logging and correction tools hold, with the weigh-ins kept and merged in the layer instead of
  activity's store; section 3 holds; section 4 holds, with the fetch also conditional on the
  subscription.

## Consequences

- A fact from several sources is merged once, in the core; a plugin reads the shown record and its
  paths and holds no copy.
- A new core type is a C12 version, a row of section 2 and its rule in `plugins::layer`; a user
  type needs no change here.
- The plugin host gains a store and two host tools; plugins gain a read path by `Call`. A plugin
  turned off loses nothing of the shared data, because it no longer holds it.
- Two notions of "primary source" live side by side while steps and workouts stay in activity; the
  "Sources" section sets both.

## Alternatives considered

- A crate `paseka-data` with its own daemon: a socket, a contract and budgets of its own, and a
  second hop for every record the host already checked; rejected while the host is the only
  party that writes and reads records.
- The layer's tables inside `host.sqlite`: one file, but the owner's data would share the
  registry's migrations, restore and export; rejected.
- Writes and corrections by `Call` only: a write by `Call` lands before the writer's own store
  commits, so a failed run could leave a meal the plugin never kept; writes stay events taken
  from a committed run, and only the owner's correction, which touches no plugin store, is a
  `Call`.
- The device's interval over the owner's for sleep, as the scale's grams beat the typed ones for
  weight: a scale measures the number the owner read off it, but a watch guesses when sleep
  began; the owner's "went to bed at 1:30" is the owner's own account. The device's measures still
  win, since the owner has none.
- Merging a nap into an overlapping night: the owner decided they are separate; a nap inside a
  night's window is exactly the case where one is lost.
- Moving steps and workouts now: section 11.
- Fetching every type and parsing only subscribed ones: Garmin's Personal API serves each type
  from its own endpoint, so an unsubscribed type would cost requests for nothing; the connector's
  store already keeps what it fetched.
- A JSON Schema validator for user types: a new dependency and an open grammar; the flat form
  of section 9 is enough for measures and is checked with the host's code.
- Refusing a user type that looks like a core type: the owner asked for a hint; a user may
  mean a different thing by a similar name.

## Amendment of 2026-12-08: the data mechanism in the stable core (ADR-0177)

- The data mechanism (`[[reads]]`, `[[writes]]`, `[[introduces]]`, `data_query`, `data_correct`,
  user types) is part of C12's stable core; the list of core types grows only by addition, and
  `DataTypeName` is opened to the grammar so that a new core type is a minor version (ADR-0177
  section 1).
- Section 9: a user type's fields are a number, a text of at most 200 characters or a bool; its
  time an instant, an interval of at most 24 hours or a day; never merged. `paseka plugin types`
  lists the types, and the check and the install compare a new type with the others by time form
  and normalized fields, units and synonyms: a warning and a yellow line at consent, never a
  refusal; a duplicate later moves into the core type (ADR-0177 sections 9 and 11).

## Rules carried over from retired ADRs

The sections named below are those of the retired record, so an old reference still finds its rule.

### From ADR-0165: Weight in "Sport and movement": weigh-ins by hand and the standard data type `weigh_in`

The whole record is in `archive/`; what holds of it:
- Section 1: the record of a weigh-in is the type `weight` of section 2 above. The host checks it
  as the others and drops a bad one with its audit line.
- Section 2, by hand: `activity_weight_log` takes the weight in kg as the owner said it, as decimal
  text, never through a float. The same weight by hand within the hour is refused as a duplicate
  unless forced. `activity_weight_correct` keeps the previous version; a corrected value is the
  owner's, and no later record overrides it. A correction's bare `HH:MM` is a time of the
  weigh-in's own date, never of today.
- Section 2, the merge rule is section 4.1 above: at most 3 hours and at most 0.5 kg apart, never
  two paths of one source. The 3-hour window keeps a morning and an evening weigh-in apart, which a
  merge by day would not. Of two paths the device's grams win over the typed ones, since a hand
  entry is usually the scale's number read off later; the record names both, and the owner's
  correction overrides both.
- Section 3: a day without a weigh-in is `null` in the series, never 0, and the bars start at
  `floor`, the whole kilogram under the period's lowest weight.
- Section 4: garmin's setting `weight` is on by default; a failed request for weigh-ins stops
  nothing else of the sync; turning it off keeps what is stored.
- Weight is not a kind of activity (ADR-0152): it has no sum over a day and no goal of "at least",
  so it is outside the day's sums, the week's matrix, goals and nudges. Rejected with it: a
  separate "Body" plugin for one measure.
