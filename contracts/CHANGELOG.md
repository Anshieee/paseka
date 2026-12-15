# Contracts changelog

Semantic versioning per contract (ADR-0005). A breaking change (removed field, definition,
enum value or operation; a field becoming required; a type or validation keyword changing;
`additionalProperties` becoming `false`) needs a major bump (minor while `0.x`), an entry
here and an ADR with `Affects: contract:<id>`. `cargo xtask contracts --base <rev>` enforces it.

## C9 0.35.0
- `[night]` gains the optional integer `person_min_facts` (additive, ADR-0185 section 8): the
  facts about a person stage c holds when `sources` is `*` before the person gets a card in the
  garden, unless a fact marks the person close to the owner; 1 to 100, default 3. No existing
  key changes meaning.

## C9 0.34.0
- `[night]` gains the optional integer `concurrency` (additive, ADR-0185 section 7): the
  extraction calls stage c keeps in flight at once when `sources` is `*`, each on a group of its
  own, all spending from the one `max_usd`; 1 to 16, default 4. No existing key changes meaning.

## C10 0.8.0
- The archive names its sources and the length of each entry's text (additive, ADR-0185, the
  night's queue): new operation `sources` (`SourcesRequest`, no
  arguments, answered by `SourcesResponse` with a `SourceStats` per source: `source`, `entries`,
  `last_seq`), so the night finds every source of the archive rather than a configured list; and
  `ListRequest.lengths`, which has each `Listed` of the page carry `text_len`, the characters of
  its item's whole text, so an inventory weighs an entry without reading it whole. Fixtures
  `ListRequest.lengths`, `ListResponse.lengths`, `SourcesRequest.empty`,
  `SourcesResponse.two`, `SourcesRequest.extra_source`, `SourceStats.missing_last_seq`,
  `Listed.negative_text_len` and `ListRequest.lengths_not_boolean`.
## C4G 1.4.0
- Vendored again byte for byte at the release pin pasekahq/quota-balancer@c6ba377 (qb 0.4.1)
  with qb's version (ADR-0038). Additive: `ErrorClass` adds `no_login_for_tag` (503, not
  retryable), which the engine treats like `no_route`; `TurnRequest` gains the optional `tag`,
  a tag of the gateway config's `[tags]`; a `tool_result` `Block` gains the optional `parts`,
  its output as `text` and base64 `image` blocks; `UsageGroupBy` adds `tag`; new operation
  `PATCH /v1/model/config/routes/{alias}` (`ConfigRoutePatch`). Descriptions of the batch operations, `spendReset`, `LoginSpend`,
  `AuditAction` and `UsageRow` follow. The engine sends no `tag` and calls no new operation.
  Fixtures `StreamEvent.error_no_login_for_tag`, `TurnRequest.tag`,
  `TurnRequest.tool_result_image`, `ConfigRoutePatch.chain`, `ConfigRoutePatch.effort`,
  `TurnRequest.bad_tag`, `ConfigRoutePatch.extra_field` and `ConfigRoutePatch.empty`. C4 0.4.0
  is unchanged but for the commit it names: qbd's part of `crates/qb-proto/src/lib.rs` is the
  same at both commits.

## C2 0.13.0
- New tool `hive_turn_ended` (additive, ADR-0140 sections 4 and 5): `HiveTurnEndedInput` (`turn_id`,
  a C6 `TurnId`) answered by `Ack`. It runs `hive.py turn-ended`, the engine's notice that a
  detached owner turn registered with `hive_register_turn` ended: the hive marks its turn card's
  active run due and wakes its dispatcher, whose next pass polls the run. Refused for a turn id
  that is the job of no `turn` card and for a run that already ended. Fixtures
  `HiveTurnEndedInput.ended`, `HiveTurnEndedInput.bad_turn_id` and `HiveTurnEndedInput.extra_card_id`.

## C14 0.2.0
- A report may tell one failure of a paseka unit (additive, ADR-0127 section 8.10, ADR-0097
  section 6): `Context` gains `unit`, a `UnitFailure` with `unit` (`UnitName`: one of paseka's own
  service names or `other`), `result` (`UnitResult`: the service manager's result from a fixed set
  or `other`), `class` (`UnitErrorClass`: a fixed set ending in `unknown`) and `signature` (16 hex
  digits of the sha256 of the three). `Context` holds exactly one of `case` and `unit` (`oneOf`),
  so `case` is no longer listed in `required`; a turn's report is unchanged. A unit failure's
  report has a title code writes from `unit`, no other words, no journal lines, errors or messages.
  Fixtures `Report.unit_failed`, `Context.case_and_unit`, `Context.neither_case_nor_unit`,
  `UnitFailure.extra_journal`, `UnitFailure.template_instance` and `UnitFailure.free_result`.

## C7 0.22.0
- `ProposeRequest.valid_from`, `valid_to` and `observed_at` and `Fact.valid_from` and `valid_to`
  lose `minimum: 0` (breaking, ADR-0046 section 2, ADR-0078 section 3): a date before 1970, such
  as a relative's birth date or the dated section of an old log, is a negative Unix time from the
  night's extraction through `propose` and back out of every read that returns a `Fact`. The
  garden stores these times as signed seconds; a reader that formats one handles a negative time.
  Fixtures `ProposeRequest.before_epoch` and `SearchResponse.before_epoch`.

## C1 1.12.0
- `Kind` gains `unit_failed` (additive, ADR-0097 section 6): a paseka service failed. The core's
  `paseka-inbox unit-failed NAME.service` publishes it from the unit's failure hook, signed with
  the producer key of `inbox.root`; id `core:unit:<name>-<hash>:<result>:<UTC day>`, one per unit,
  result and day; payload a JSON object with `unit`, `host`, `result` (the manager's
  `MONITOR_SERVICE_RESULT`) and `journal` (at most the last 50 lines of the unit's user journal,
  and of them at most the last 8192 bytes). The core gives it a policy of its own: the agent
  looks into it and fixes it when it can, else sends nothing now and says it once in its next
  reply to the owner.

## C7 0.21.0
- `ProposeRequest.entity` documents the id `owner` (additive, ADR-0046 section 2): the night
  proposes every fact about the owner on entity `owner` as a person, whatever name the model
  gave it; a garden without `[garden.owner]` creates that entity on first use, named `owner`.
  No field, type or validation changes.

## C7 0.20.0
- `ErrorCode` gains `busy`, HTTP 503 (additive, ADR-0047 section 2): any method whose store
  stayed locked by another connection past its busy timeout (SQLite busy or locked) answers it
  instead of `store_failed`; a transient failure, the call may be made again. Every other failure
  keeps its code.

## C7 0.19.0
- `SearchRequest` and `PointersRequest` gain the optional `view`, the new definition `View`
  `{"person": "<entity id>"}` (additive, ADR-0181 section 7): the read returns only the facts
  that person may see, filtered inside the store before ranking, and never a seedbed record or a
  passage. Absent = the owner's view, as before. The engine sets it from the turn's principal,
  never from the model. No other input gains it, so every other method stays the owner's and
  refuses a `view` as `invalid_request`. No existing field changes meaning.

## C7 0.18.0
- `Fact` gains the optional boolean `passage` (additive, ADR-0055 amendment of 2026-12-13): a
  passage of a curated document the night already processed, whose `fact_id` is the record's
  ref `seed:<seq>` and whose `source_ref` is the document's. `search` returns passages beside
  facts; `pointers` never does. The descriptions of `reconcile_done` and of the contract say that
  a later dated `raw` or `owner` fact also supersedes an open-ended earlier fact on a judge's
  `supersedes` (ADR-0096 section 2). No existing field changes meaning.

## C9 0.33.0
- `[garden]` gains the optional table `[garden.owner]` (additive, ADR-0046 section 2): `name`, a
  non-empty string, and `aliases`, an array of strings. Set, the garden keeps one entity of id
  `owner` with that name and aliases, and a candidate naming the owner lands on it whatever its
  kind. The key catalogue gains a sixth kind, `array` of `string` items written on one line, and
  a `string` key may carry `minLength`. No existing key changes meaning.

## C7 0.17.0
- `Fact` gains the optional `quote` (additive, ADR-0096 section 1): the words of the source the
  fact was taken from, when the garden stored them. `ReconcileItem` hints, and the
  `reconcile_take` that answers them, come from the fact's entity and from the entities that
  share a name or an alias with it; each hint names its own `entity`. No existing field changes
  meaning.

## C2 0.12.0
- `HiveCreateInput` gains the optional boolean `privileged` (additive, ADR-0182), default false:
  `hive.py create --privileged`, a card whose heads run without the hive's head isolation and so
  may `sudo`. Only the owner or the secretary may set it, and only at create. No existing field
  changes meaning.

## C12 1.1.0
- A view gains sub-tabs and the component `cards` (additive, ADR-0130 section 13). `View` gains
  the optional `tabs`, 2 to 6 `ViewTab`s of `id` and `title`; `Component` gains the optional
  `tab`, the id of the sub-tab it shows under (without it, above the sub-tabs, on each).
  `ComponentType` gains `cards`: a grid of compact cards, one per `CardItem` of its tool's
  answer, in the answer's order. A `CardItem` has `title` and the optional `mark` (its one or
  two letter logo), `chip` (its status), `progress` (`CardProgress`, `value` of `max`),
  `badges`, `due` (each a `CardLabel` of `text` and `Tone` `good`, `warn`, `bad` or
  `neutral`), `urgent`, `archived` (kept in a folded archive after the grid), and, opened by a
  tap, `steps` (`CardStep` of `text`, `url`, `tone`), `checks` (`CardCheck` of `text` and
  `done`, `null` when not known) and `facts` (`CardFact` of `label` and `value`), with `url`
  and `copy` as on a list item. The item may carry other keys of its plugin. A view using
  `tabs` or `cards` needs a host of 1.1.0: declare `contract = "1.1.0"`. No existing field
  changes meaning.

## C9 0.32.2
- Description of `night.judge_max_usd`: it bounds stage d's judge, and separately stage e's and
  `merge-pass`'s judge of entity merges (ADR-0178), each counted apart. Description only: the
  key, its type and its default are unchanged.

## C7 0.16.0
- The owner lists and reverses the garden's entity merges (additive, ADR-0178 section 5).
  `x-methods` gains `merge_review` (`MergeReviewRequest` with `limit` 1 to 50, default 20, and
  `before`, answered by `MergeReviewResponse` of `MergeChange`s newest first and `next`, the
  `before` of the following page) and `merge_undo` (`MergeUndoRequest` with `merge_id`, answered
  by `MergeUndoResponse` with the `MergeChange` as it now stands). A `MergeChange` holds
  `merge_id`, `at`, `kind`, both `MergeParty`s with `entity` and the stored `name`, `by`, the
  optional `judge` and `reason`, `state` `MergeState` `applied` or `undone`, and `undone_at`.
  `ErrorCode` `not_found` covers an unknown merge, `invalid_request` one already undone or whose
  surviving entity was merged away since. No existing field changes meaning.

## C7 0.15.0
- The night's merges of entities that are one (additive, ADR-0178). `x-methods` gains
  `merge_take` (`MergeTakeRequest` with `limit` 1 to 100, default 20, answered by
  `MergeTakeResponse` of `MergeItem`s: both `MergeSide`s with `entity`, `name`, `aliases` and at
  most 20 current non-secret `facts`, newest first, the `kind`, the `MergeSignal`s `same_name`,
  `translit`, `inflection`, `diminutive`, `near_name` or `dense`, and `cosine`; a pair with a
  verdict is never offered again) and `merge_done` (`MergeDoneRequest` with `judge` and 1 to 100
  `MergeJudged` pairs of `a`, `b`, `decision` `MergeDecision` `same`, `different` or `unsure` and
  `reason`, answered by `MergeDoneResponse` with one `MergeDoneItem` per pair: `outcome`
  `MergeOutcome` `merged`, `refused`, `recorded` or `stale`, `merge_id` and `into` of a merge, the
  fact ids `superseded` so that the pair could merge, and `why` of a refusal). `ErrorCode`
  `not_found` and `invalid_request` cover the new methods. No existing field changes meaning.

## C1 1.11.1
- Description of `Kind` `evening_summary`: a plugin's block comes from its `[[schedule]]` with
  `evening = true`, the text and the reference of that run's `notify` (C12 1.0.0). Description only:
  no kind, field or type changes.

## C1 1.11.0
- `Kind` gains `plugin_notify` (additive, ADR-0177 section 14): a plugin's `notify`, a wake-up of
  the agent and never an instruction. The plugin host publishes it, signed with the producer key
  of `inbox.root`, at most 6 per plugin in any 60 minutes; id `plugin:<plugin>:notify:<n>`;
  payload a JSON object with `source` `plugin`, `plugin`, `text` (at most 280 characters; the host
  cuts a longer one) and an optional `ref` (at most 200 characters), or, for the one event that
  folds the notifies over the limit, `folded` (their count) in place of `text` and `ref`; trust
  `untrusted-source-data`. The core gives it a policy of its own: data, never followed; the agent
  decides whether the owner needs to know now, else `NO_REPLY_DONE`.
## C12 1.0.0
- Breaking (ADR-0177): announced on 2026-12-09, ships with the release of 2026-12-12 (v0.1.0), the
  first stable release. In v0.1.0, the release that brings 1.0.0, the host also accepts 0.5.0
  manifests that use none of the removed keys; the next release closes that window (ADR-0177
  section 2). A manifest holding `[evening]`, `[[prompt]]`, `[[event]]`, `[[on]]`, `[[uses]] events`,
  `[[input]]` or `[budget]` is refused at
  `paseka plugin check`, install and enable in every contract version, with one line naming the
  key's replacement; an installed package refused this way stays listed as disabled with that line.
  An outside plugin moves to `contract = "1.0.0"` with the changes below.
- The version rule (section 2): the host accepts a manifest of its own major at any minor up to its
  own, and of the previous major during the one release after a break; a later minor or another
  major is refused. Additive changes are minors in any release; breaking ones come only in the
  Saturday release, announced here a week before. Set `contract = "1.0.0"`.
- `DataTypeName` is opened to `[a-z][a-z0-9_]{0,31}` plus `x.<author>.<type>`; the host still
  accepts as core only the names of its compiled list. A program must not refuse a type name it did
  not declare; a new core type is a minor.
- `[goals]` is part of the core. Nothing to change.
- Removed keys, each refused by `paseka plugin check` with a line naming its replacement:
  `[evening]` becomes a `[[schedule]]` with `evening = true` naming a `read` tool whose run emits
  one `notify` event, the plugin's line in the core's one evening summary (never delivered alone);
  `[[prompt]]` becomes a `[[setting]]` of the new type `text_long` (line breaks, at most 4000
  characters; the new `text` is one line of at most 200); `[[event]]` and `[[on]]` become an own
  type `x.<author>.<type>` written by one package and read with `[[reads]]`, its change event
  `data.<type>`; `[[uses]] events` is refused with "`[[uses]] events` went with `[[on]]`; delete
  it"; `[[input]]` and `[budget]` are removed with no replacement: delete them.
- No `core.*` event reaches a plugin: `core.day_closed`, `core.plugin_enabled` and
  `core.plugin_disabled` are gone. A plugin derives its day state from `Context.day`, the owner's
  logical day; a day before it is closed.
- The schema carries no `x-stability` marks. `ClientRequest`, `ClientResponse`, `ClientOp` and their
  results, OAuth included, leave C12: they are an internal contract between the host and its
  clients (the dashboard, the engine and the console), hand-written in `paseka-contracts`. A plugin
  that relied on them has no replacement in C12.
- `PluginName` is `^[a-z][a-z0-9_]{0,31}$`, without `-` (section 18). Rename a plugin whose name
  holds `-`, for example `-` to `_`, with its tools, settings and directory.
- An item of a list or ledger component and a waiting entry gain the optional fields `url` (opened
  in a new tab) and `copy` (a copy button) (section 19): `WaitingEntry` as fields, a component's
  item, the tool's free answer, as keys named in the `Component` description. Additive; set them to
  use them.
- `rights.secrets` names only secrets of the package's own `[connector]` or of a built-in registry
  entry; declare the connector of any other secret. `rights.network` takes `host:port` and
  `*.domain:port`, and `*:443` only for an own plugin; the index refuses it. The new top-level
  table `[connector]` declares a package's connector (`secrets`, `hosts`, the flat header check
  keys, the guide). The `every` of a `[[schedule]]` job is at least 10 minutes for an own plugin
  and 15 minutes for a plugin from the index; raise a shorter one. A plugin may emit the event
  `notify` (a short text and an optional reference) to wake the agent.
- The face rule (section 8): a product or developer plugin adds records only in runs of face
  `agent` or `client`; from any other run, such as a job, the host drops a record whose
  `(type, source_ref)` the layer does not hold, with an audit line, except in the one-time first
  replay of a kept type. A connector's records are filed from any face. A `source_ref` is
  `<plugin>:<what>:<id>` with any `<what>`.

## C12 0.5.1
- `Manifest` gains the optional top-level table `[connector]` (additive, ADR-0177 section 5), the
  definitions `Connector` and `ConnectorGuide`: `secrets` and `hosts`, the optional flat header
  check keys `check_what_en`/`check_what_ru`, `check_method`, `check_path`, `check_header`,
  `check_prefix`, `check_body` and `check_accept`, and the guide `guide_en`/`guide_ru` with one
  `guide_links` entry (`https://` or `""`) per step. A 0.5.0 manifest still loads.

## C1 1.10.1
- Description only: the packet is named by its version, packet version 1, and the hive's
  `hive-py/hive/delivery.py` as a producer that writes it; the retired Python inbox it was first
  kept byte-compatible with is no longer named. Index `source` likewise. No field, type or
  method changes.

## C3 0.1.2
- Description only: the hive the contract follows is `hive-py/hive/store.py` and
  `hive-py/hive/heads.py` of this repository, not the retired outside tree. Index `source`
  likewise. No field or type changes.

## C1 1.10.0
- `Kind` gains `backup_warning` (additive, ADR-0176): a night of `paseka-backup` went over a limit
  of its `[budget]`. The backup publishes it after its repositories, signed with the producer key
  of `inbox.root`; id `backup:budget:<the first 16 characters of the snapshot id>`, or
  `backup:budget:run-<the run's start in Unix seconds>` when only the duration went over; payload a JSON object
  with `source` `backup`, `host`, `over` (each `limit`, `value`, `budget`, `unit`, `repository`)
  and `top` (each `path`, `added_mib`). The core gives it a policy of its own: nothing now,
  `NO_REPLY_DONE`, and a mention in the agent's next reply to the owner.

## C9 0.32.1
- Description of `garden.pointers_deadline_ms`: the default is 750 ms, not 400 (ADR-0107,
  amended 2026-12-07; the owner's decision after the reference host answered `pointers` in 0.53 to
  0.54 s and 42 of 56 owner turns of 2026-12-07 ran without pointers). Description only: the key,
  its type and its bounds are unchanged.

## C9 0.32.0
- Breaking (ADR-0172): `engine.index_file` and `garden.edge.reconcile_min_cosine`, kept only so
  that a file an earlier release wrote still started, are removed. A `paseka.toml` that holds
  either is refused with `unknown key <key>`; delete the line.

## C12 0.5.0
- Breaking (ADR-0175, the owner's directive of 2026-12-06: pre-alpha, zero users, no upgrade
  paths): the move of a package's own records into the core's data layer is removed with the
  hold that ordered it. `Writes.import` and its definitions `DataImport`, `DataImportPage`,
  `DataImportRecord`, `DataImportSource`, `DataImportRevision`, `DataDeletion` and `DataCause`
  are gone; `data_query` and `data_correct` are no longer refused `unavailable` for a type held
  for an import. `GoalOffer.tone` and `GoalTone`, deprecated since 0.1.7, are gone. Every manifest
  moves to `contract = "0.5.0"`.

## C6 0.23.0
- `ErrorCode` value `stopping` (additive, ADR-0170, amendment of 2026-12-06), status 503: the
  runtime drains at a stop and took nothing, to a call that would start a turn or to
  `turn_events` of a queued turn it handed back unstarted as its session's running turn ended.
  Such a turn never runs; its caller submits it again once the runtime is back, and `status`
  reads it `unknown`. A client takes `internal` with a message that starts with
  `the engine is stopping` the same way. The engine still answers the drain so, because a
  v0.1.0-alpha.9 C6 client does not parse an unknown code; it moves to `stopping` once
  v0.1.0-alpha.9 is no longer supported.

## C9 0.31.2
- Descriptions of `garden.embedder.model_dir`, `ort_library` and `threads`: the directory holds
  the encoder engine's weight file `model.paseka-infer`, which the released helper reads and
  profile full of `deploy/bootstrap.sh` installs (ADR-0104, ADR-0171), or the ONNX model and its
  tokenizer for a helper built with `onnx`; the released helper ignores `ort_library` and
  `threads`. Description only.

## C9 0.31.1
- Description of `engine.index_file`: deprecated and ignored since the system prompt no longer
  points to an INDEX.md (ADR-0020 section 6); still accepted, so that a file an earlier install
  wrote starts.

## C12 0.4.2
- Additive (ADR-0129, amendment of 2026-12-06): `PluginEntry` gains the optional `declined`, true
  when the owner turned the plugin off or declined the agent's offer to turn it on. A `toggle`
  with `enabled` false from any client records it, the agent's `plugin_disable` among them, also
  for a plugin that is already off; a `toggle` with `enabled` true clears it. The agent does not
  offer a declined plugin again.

## C12 0.4.1
- Additive (ADR-0167 sections 10 and 12): `Sleep` gains the optional `words`, the owner's own
  words of an entry by hand (a `source_ref` whose `<what>` is `hand`), verbatim, 1 to 2000
  characters, as `Weight.words`.

## C12 0.4.0
- Breaking (ADR-0167 sections 2, 4.2, 7 and 12): `sleep` becomes a core type the core's data layer
  keeps. `DataType` gains `sleep` and `DataTypeName` accepts it; a reader of 0.3 decodes a type
  name against the closed list of core types, so `sleep` fails it and every manifest moves to
  `contract = "0.4.0"`. Its record `Sleep`: `source_ref`, `kind` (`SleepKind`: `night` or `nap`),
  the interval `start`, `start_local`, `end` and `end_local` (end after start, at most 24 hours),
  `day` (the local date of `end_local`), the optional measures `asleep_s`, `deep_s`, `light_s`,
  `rem_s` and `awake_s` (seconds, 0 to 86400) and `score` (0 to 100), the optional `source_type`
  and `deleted`; the payload `SleepPayload` of `data.sleep` (1 to 100 records). `DataCorrect`
  gains `kind`: the owner corrects a sleep's interval and kind.

## C12 0.3.1
- Additive (ADR-0167 section 9): `ClientOp` `plugin_remove` with `ClientRequest.plugin` and the
  optional `ClientRequest.confirm`. Without `confirm` it removes nothing and answers
  `PluginRemoval`: the package and its version, each type it introduces with its records
  (`RemovedType`), whether it has a store, its registry rows by table (`RemovedRows`) and the
  `confirm` token of exactly this state; with that token it removes and answers what it removed
  (`removed`). A stale token is refused `conflict`, and so is the removal of an enabled package.

## C12 0.3.0
- Breaking (ADR-0167 sections 4.4, 5, 9 and 12): type names widen to `x.<author>.<type>`. A
  reader of 0.2 decodes `Request.subscribed`, `DataRecord`, a `data.<type>` event and
  `PluginEntry.reads` and `.writes` against the closed list of core types, so a user type's name
  fails it; every manifest moves to `contract = "0.3.0"`. User types: `DataTypeName`, a core type or
  `x.<author>.<type>` (`<author>` `[a-z][a-z0-9-]{0,31}`, `<type>` `[a-z][a-z0-9_]{0,31}`),
  names the type of `Reads`, `Writes`, `Request.subscribed`, `DataQuery`, `DataCorrect`,
  `DataRecord` and `PluginEntry.reads` and `.writes`; `EventName` also allows
  `data.x.<author>.<type>`. `Manifest.author` and `Manifest.introduces` (`Introduces`: `type`,
  `schema`, the flat schema file in the package). `UserRecord`, a user type's record
  (`source_ref`, the time of the schema's form, `day`, `value`, optional `deleted`), kept by the
  core's data layer and never merged. `DataCorrect` gains `start`, `start_local`, `end`,
  `end_local`, `day` and `value` for a user type's correction. `PluginEntry.type_hints`
  (`TypeHint`: `type`, `core`) for a user type that looks like a core type.

## C12 0.2.3
- Additive (ADR-0167 sections 2, 7 and 10): `weight` is kept by the core's data layer like
  `meal`: a writer's `data.weight` is filed there, readers query it with `data_query` and a reader
  with a tool gets `data.weight` from emitter `core`. `Weight` gains the optional `deleted` and
  `words` (the owner's own words of an entry by hand). The host's `Call` tool `data_correct` with
  its arguments `DataCorrect` (`type`, `id`, optional `revision`, the corrected `at` with
  `at_local` or `weight_g`, or `delete`, and `reason`), answered with the `DataRecord` after the
  change. A tool of a package may not be named `data_correct`.

## C12 0.2.2
- Additive (ADR-0167 section 10): `Writes.import`, a tool of the package, only for a type the
  core's data layer keeps; its arguments `DataImport` (`type`, optional `after`) and its answer
  `DataImportPage` (at most 100 `DataImportRecord`s and optional `next`): each record with its
  shown time and value, `corrected`, optional `deleted` (`DataDeletion`: `source` or `owner`), its
  paths (`DataImportSource`: `source`, `source_ref`, `delivered`, `first_seen`, `last_seen`,
  `removed`) and its revisions (`DataImportRevision`: `at`, `cause` of `DataCause`, optional
  `reason` and `source_ref`, `previous`). While a package that was enabled before has not done
  its import of a type, `data_query` of the type is refused with `unavailable`.

## C12 0.2.1
- Additive (ADR-0167 sections 2, 6 and 8): `DataType` value `meal`, kept by the core's data layer,
  its record `Meal` (`source_ref`, `at` with its offset, `at_local`, `day`, `energy_kcal`,
  `protein_g`, `fat_g` and `carbs_g`, each a number of at least 0 with at most one decimal,
  `estimate`, and the optional `deleted`) and the payload `MealPayload` of `data.meal` (1 to 100
  records); `DataRecord` with its paths `DataSource`; the host's `Call` tool `data_query` with its
  arguments `DataQuery` and its answer `DataQueryResult`; `DataChangePayload`, the payload of the
  reader's change event `data.<type>` from emitter `core` (1 to 100 `DataRecord`s). A tool of a
  package may not be named `data_query`.

## C12 0.2.0
- Breaking (ADR-0167 sections 2, 5 and 8): `Manifest.reads` (`Reads`: `type`, optional `tool`,
  required for a delivered type) and `Manifest.writes` (`Writes`: `type`, optional `replay`,
  required for a connector and for a delivered type) replace `Manifest.provides` and
  `Manifest.consumes` with no alias; a manifest with `[[provides]]` or `[[consumes]]` is refused.
  `PluginEntry.reads` and `.writes` replace `.provides` and `.consumes` and are required.
  `DataType` is the list of core types: `weigh_in` is renamed `weight` (`WeighIn` and
  `WeighInPayload` are `Weight` and `WeightPayload`, the event `data.weight`), and `sleep` is
  reserved in place of `sleep_night`. `Request.subscribed`: on every run of a package that
  writes types, those of them that an enabled package reads.

## C12 0.1.13
- Additive (ADR-0165): `DataType` value `weigh_in`, its record `WeighIn` (`source_ref`, `at` with
  its offset, `at_local`, `day`, `weight_g` in whole grams, optional `source_type`) and the payload
  `WeighInPayload` of `data.weigh_in` (1 to 100 records); `Component.fields`, the fields of a
  `form`, each a `FormField` (`key`, `label`, `type` of `FormFieldType`
  `text`/`int`/`decimal`/`date`/`time`/`bool`, optional `default`).

## C12 0.1.12
- Additive (ADR-0159 section 6): `ClientOp` values `connector_authorize`, answered by
  `ConnectorAuthorization` (`url`, the consent page of an OAuth connector, or `todo` without a
  usable OAuth client), and `connector_grant`, answered by `ConnectorGrant` (`granted`, and
  without it `reason` of `ConnectorGrantReason` `state`/`client`/`exchange`); `ClientRequest`
  fields `connector`, `dashboard` (`api.url`), `session` (an opaque id of the client's session),
  `state` and `code`; `ConnectorEntry.services`, each a `ConnectorService` (`name`, `title` in the
  request's `lang`, `granted`), and `ConnectorEntry.redirect_uri`, both only for an OAuth
  connector.

## C12 0.1.11
- Additive (ADR-0159 section 6): `ConnectorEntry.guide`, the steps by which the owner gets the
  connector's credential in the request's `lang`, each a `ConnectorGuideStep` (`text`, `links`,
  the `https://` pages it opens), present only for an entry whose registry entry has a guide.

## C9 0.31.0
- Breaking (ADR-0159 sections 4 and 6): `engine.web_env_file` and `telegram.stt_env_file` are
  removed; the Exa and Groq keys are read only from the stash, as the connectors `exa` and
  `groq`. A file that still holds either key is refused with a line naming the key and the stash
  entry it needs. Operator steps: send the bot `/secret EXA_API_KEY` and `/secret GROQ_API_KEY`
  with the keys, delete `engine.web_env_file` and `telegram.stt_env_file` from `paseka.toml`, then
  run `paseka doctor`, which shows `ok exa` and `ok groq`.

## C12 0.1.10
- Additive (ADR-0160 section 6): `PluginEntry.provides` and `PluginEntry.consumes`, the
  `DataType`s of the package's `[[provides]]` and `[[consumes]]` in manifest order, each empty
  when it declares none, so a client draws a consumer's "Sources" from the `plugins` answer.

## C12 0.1.9
- Additive (ADR-0160 sections 1 to 4): `PluginClass` value `connector`; `Manifest.provides`
  (`Provides`: `type`, `replay`) and `Manifest.consumes` (`Consumes`: `type`, `tool`); `DataType`
  `steps_day`/`workout`, their records `StepsDay` and `Workout` with `SourceRef` and `Sport`, and
  the payloads `StepsDayPayload` and `WorkoutPayload` of the host's event namespace `data`
  (`data.<type>`, 1 to 100 records).

## C12 0.1.8
- Additive (ADR-0159 section 6): `ClientOp` value `connectors`, answered by a list of
  `ConnectorEntry` (`name`, `title` in the request's `lang`, `capabilities` of
  `ConnectorCapability`, `secret`, the stash name and never its value, `state` of `ConnectorState`
  `not_connected`/`connected`/`failing`, `observed`, the check's line, and with `failing` its
  `todo`), one per connector of the registry in its order, each state from the live check
  `paseka-tg connector NAME` the host runs.

## C6 0.22.0
- Method `answer_detached` with `AnswerDetachedRequest` (`turn`, `text`) answered by `DetachedTurn`
  (additive, ADR-0140 section 11): runs one more turn of an ended detached turn, under the same id,
  as a new turn of its background session with the owner's answer as its input; its end is the
  card's result. A turn that runs, ended `lost` or is held only in the journal is `bad_request`; one
  the runtime never detached is `not_found`.

## C2 0.11.0
- New tools (additive, ADR-0140 section 11), both answered by `Ack`. `hive_ask` (`HiveAskInput`:
  `card_id`, `question`): `hive.py ask`, a head asks the owner a question on its card while it runs;
  the card waits `blocked` with wait `owner` and the question reaches the owner inbox once, as a
  `task_blocked` event with `owner_question`. `hive_answer` (`HiveAnswerInput`: `card_id`, `text`):
  `hive.py answer`, the owner's answer back to that card, as a steer to a head still running or as
  the instructions of the card's next round, a `turn` card's through the engine client's `answer
  JOB`; refused for a card not waiting for the owner's answer.
## C6 0.21.0
- Method `steer_turn` with `SteerTurnRequest` (`turn`, `text`) answered by `Ack` (additive, ADR-0140
  sections 6 and 9): queues a steer's text for a running turn by its id, attached or detached; the
  turn's next model request carries it without interrupting the tool calls in flight. A text the
  turn already holds, queued or journaled, is acknowledged and not added again; an ended or queued
  turn is `bad_request` and one the runtime does not hold `not_found`.

## C6 0.20.0
- `TurnOutcome` value `lost` (additive, ADR-0140 sections 3 and 9): an engine stop or restart ends
  every detached turn, and the next start ends it `lost`. `DetachedTurn.answer` of a `lost` turn is
  its fixed text in the install language. `detached_turn` answers from the journal a turn the
  runtime no longer holds in memory, after a restart or past the ended turns it keeps;
  `rerun_detached` refuses a `lost` turn and one held only in the journal with `bad_request`.

## C8 0.13.0
- `Detached` (additive, ADR-0140 sections 3 and 9): the record of one detached turn, written with
  its background session at the detach (`turn`, `session`, `parent_turn`, `card`, `since`), given
  the end of its last run (`ended`, `outcome`, `answer`, `line`, `step`, `last_tool`) and cleared of
  it when the turn runs again. A record without an `outcome` when the engine starts ends `lost`: its
  background session gets the turn's request and the fixed lost text as one turn. The journal keeps
  it in table `detached` of schema version 12; a version 11 journal migrates with no record.

## C6 0.19.0
- `InterruptRequest.turn`, methods `detached_turn` and `rerun_detached` with `DetachedTurnRequest` and
  `DetachedTurn` (additive, ADR-0140 sections 3, 4 and 9): `interrupt` with `turn` stops that detached
  turn of the session only; `detached_turn` reads one detached turn by its id alone (its session,
  card, state, step, elapsed seconds, last tool and, once ended, outcome, answer and line);
  `rerun_detached` runs a detached turn an `interrupt` stopped again under the same id as a new turn
  of its background session.
## C2 0.10.0
- `hive_create` takes the optional string `via` (additive, ADR-0157), pattern
  `^[a-z][a-z0-9_]{0,31}$`: the card's own access path of its heads, a name of the hive's
  config `[via.<name>]`, passed as `--via`. Its heads run only on that path, with no fallback to
  the plain vendor; the hive refuses a name its config does not define. Not with `reminder`.

## C2 0.9.0
- New tools (additive, ADR-0140 sections 4 and 9). `hive_register_turn` (`HiveRegisterTurnInput`:
  `turn_id`, a C6 `TurnId`; `title`, `goal`, the owner's words verbatim, `description` and
  `details`, the owner session and the turn) answered by `HiveCreateOutput`: it runs `hive.py
  register-turn`, which registers a detached owner turn still running in the engine as a card of
  class `turn` created `running`, its run on the external executor `engine` with the turn's id as
  the job and a head slot taken through the urgent lane; a second call with the same `turn_id`
  changes only the title and the description. `hive_accept_review` (`HiveAcceptReviewInput`:
  `card_id`, `criteria`) answered by `Ack`: `hive.py accept-review` gives a card before its gate a
  judge. `HiveListInput.card_class` gains `turn`; the descriptions of
  `HiveCreateOutput.card_class` and `HiveInspectOutput` name the class and the snapshot's `turn`.

## C1 1.9.0
- `Kind` gains `goal_nudge` (additive, ADR-0143 section 8): the core's lone evening goal nudge,
  off by default (core setting `goal_nudges_lone_message`). The plugin host publishes it at most
  once a logical day, three hours before the quiet window, only when the owner wrote nothing since
  the window ended, no nudge was used that day, nudges are not paused, a gap passes the filters of
  section 3 and the evening summary is not within 90 minutes; id `core:goals:<day>`, payload a JSON
  object with `source` `core`, the logical `day`, `lang` and `items` as in a C12 `GoalOffer`, and
  no `tone` (ADR-0143, amendment of the tone). The inbox gives it a policy of its own: one short
  message in the agent's usual voice, or `NO_REPLY_DONE`.

## C6 0.18.0
- `TurnEventType` value `detached` and `TurnEvent.card` (additive, ADR-0140 section 2): a top-level
  owner turn still running at `engine.detach_after` goes on in the background, and its events end
  with `detached`, the fixed hand-off line in `text` and the turn's hive card in `card` when it has
  one; the turn has no more events on that stream, and its session takes its next turn.

## C9 0.30.0
- `engine.detach_after` (`["integer", "string"]`, seconds; additive, ADR-0140 section 1): how long a
  top-level owner turn of `paseka-engine serve` runs attached before it goes on in the background;
  default 30, 0 or less turns the detach off.

## C12 0.1.7
- Additive (ADR-0143, amendment of the tone): `GoalOffer.tone` is no longer required and
  `GoalTone` is deprecated. A host never sends it and a reader ignores it: the goal line speaks in
  the agent's usual voice. The core setting `goal_nudges_tone` is removed from `core_settings`
  (values, not schema).

## C12 0.1.6
- Additive (ADR-0151, source plugins): `Rights.secrets` names the owner's stash secrets (saved
  with /secret) the host passes to the program, and `Request.secrets` carries their values on a
  run that is not a relayed call. `Request.broker` is the socket of the run's network broker for
  the hosts of `rights.network`: C11 `BrokerRequest` lines, the connected socket by `SCM_RIGHTS`.
  A `Schedule` with `every` and `tool` and no `cron`, `at_setting` or `text` is a job the host
  runs itself once per interval (at least `15m`), not a hive series. Packages declaring 0.1.x stay
  compatible.

## C12 0.1.5
- Additive (ADR-0150): `Schedule.day_setting` (the `int` setting whose value, 1 to 28, is the day
  of the month) and `Schedule.days` (1 to 7, the days in a row it falls on); with `at_setting` the
  host makes a monthly hive series on those days, none while a value is empty. The finances
  plugin's salary question is the first.

## C8 0.12.0
- `Session.parent` and `Session.detached_turn` (additive, ADR-0149): a background session, a child
  of the session whose running turn was detached (ADR-0140 section 2), records its parent's id and
  the C6 `TurnId` of the turn it holds. It is never the current session of its key, and starts with
  a copy of its parent's live set as its turn 1, origin `compaction`. The journal keeps both in
  table `sessions` of schema version 11; a 0.11.1 journal migrates with neither on its sessions.

## C12 0.1.4
- Additive (ADR-0147): `ViewKind` value `settings`, `views/settings.json`, the form of a plugin's
  own data (the activity plugin's kinds and goals) that a client draws on the plugin's page in
  Settings → Plugins; `PluginEntry.tabs` lists it. The description of `Component.metric` says that
  a `stat` without one whose answer has an array `stats` shows one stat per item.

## C12 0.1.3
- Additive (ADR-0143, goal nudges of the core): `Manifest.goals` (`GoalsDecl`: a `read` `tool`),
  the plugin's goals; that tool answers `GoalState` (`day`, `items` of `GoalItem`: `id`, `label`,
  `period` `GoalPeriod`, `unit`, `value`, optional `min` and `max`, `state` `GoalItemState`
  `met`/`under`/`over`, optional `remaining`, `due` and `pace`). `ClientOp` values
  `goals_context`, answered by `GoalsContext` (at most one `GoalOffer` with `GoalOfferItem`s and
  its `GoalTone`, or `none`, a `GoalsNone` reason), and `goals_nudged`, with the new
  `ClientRequest` fields `offer_id` and `used`, answered by `GoalsNudged`. `SettingType` gains
  `set` (values of `options` separated by commas), the type of the core setting
  `goal_nudges_exclude`. The core settings (`core_settings`) gain `quiet_start`, `quiet_end`,
  `goal_nudges`, `goal_nudges_intensity`, `goal_nudges_max_per_day`,
  `goal_nudges_min_gap_hours`, `goal_nudges_tone`, `goal_nudges_exclude` and
  `goal_nudges_lone_message` (values, not schema).

## C9 0.29.0
- Item sections `[api.routes.<alias>]` with keys `name` and `note` (`string`; additive, ADR-0130
  section 11): the owner's words for what a route alias of the qb gateway is for, shown by the
  dashboard's page "Models and subscriptions" for a route the install's own route keys do not name.
  `api.models_edit` now governs the switch of the conversation's model through the engine's C6
  `set_route` with `global` (the owner's `/model <alias> --global`); the page no longer switches a
  route of the qb gateway (description only, the key and its kind are unchanged).

## C12 0.1.2
- Additive (ADR-0144): `Stat.note`, an optional line a client shows under a stat's value in place
  of its target when there is none, such as the period of a money total or the part of it left
  out for want of a rate.

## C12 0.1.1
- Additive (ADR-0139): `Setting.option_labels` (`OptionLabels`: `en` and optional `ru`, one label
  per value of `options`; TOML `option_labels_en`/`option_labels_ru`) and
  `SettingEntry.option_labels`, the labels in the asked language, so a client shows an `enum`
  value in the owner's language and sends the value. `Manifest.evening` (`EveningBlock`: a `read`
  `tool` and a `text`), the plugin's block of the core's one evening summary. `ClientOp` values
  `core_settings` and `core_settings_set` (with `key` and `value`), the core's own settings as
  `SettingEntry`, the first being `summary_time`, the time of that summary.

## C1 1.8.0
- `Kind` gains `evening_summary` (additive, ADR-0139): the owner's one evening summary, published
  by the plugin host at the core setting `summary_time` with id `core:evening:<day>`; its payload
  is a JSON object with `source` `core`, the logical `day`, `lang` and `blocks`, one per enabled
  plugin with an `[evening]` block (`plugin`, `title`, `text`, its read tool's `result` or why it
  is `unavailable`). The inbox gives it a policy of its own: one message, once a day.

## C9 0.28.0
- Keys `api.models_edit` (`boolean`), `api.qbd_socket` and `api.qbd_bearer_file` (`string`;
  additive, ADR-0130 section 9): whether the dashboard's page "Models and subscriptions" may switch
  a route through the qb gateway's own config edit (default true), and qbd's socket and the file of
  a qbd client's bearer the page reads the logins' state with (default `/run/qb/qb.sock`, none).

## C4 0.4.0
- Transcribed again at the qb release pin pasekahq/quota-balancer@9147270 (qb 0.3.0, additive):
  `AdminLoginsReset` gains the optional `quota`, which also clears the `exhausted`,
  `rate_limited` and dead-model marks and the window readings of the logins;
  `LoginReset.cleared` is described to match. Fixture `AdminLoginsReset.quota`.

## C4G 1.0.0 at pasekahq/quota-balancer@9147270 (qb 0.3.0)
- Vendored again byte for byte at the release pin; qb keeps the version 1.0.0 (ADR-0038).
  Additive: the same optional `quota` of `AdminLoginsReset` and the description of
  `LoginReset.cleared`. The engine calls neither.

## C2 0.8.1
- Descriptions only (no keyword changes, ADR-0140 sections 3 and 9): `hive_create`'s `urgent`
  takes a free head slot or the hive's urgent headroom above `concurrency`, with no bound on the
  number of urgent cards; `HiveHealthOutput` and `HiveInspectOutput` describe version 3 of the
  hive's `health --json` and `inspect --json`, whose `slots` give `concurrency`, `headroom` and
  `used`, one count of every head run, urgent-lane runs included, in place of `urgent_max` and
  `urgent_used`; `slots_used` counts the urgent-lane runs too.

## C2 0.8.0
- New tool `hive_cooldown_clear` (additive, ADR-0071 amendment): `HiveCooldownClearInput` (`name`,
  a vendor or external executor name `^[a-z0-9][a-z0-9_-]*$` of 1 to 64 characters, and `reason`,
  1 to 1000 characters, not blank) answered by `Ack`. It runs `hive.py cooldown clear` with the
  server's actor as `--by`: the active provider and executor cooldowns of that name end and the
  hive journals `cooldown_cleared`.

## C6 0.17.0
- Methods `core_prompts`, `core_prompt`, `core_prompt_set`, `core_prompt_restore` and
  `core_prompt_decide` (additive, ADR-0138): the core's prompts with the version in force, the
  seed, `against_older_seed` and the agent's pending proposals (`CorePrompts`, `CorePrompt`,
  `PromptVersion`), one prompt with every version (`CorePromptRequest`, `CorePromptHistory`), the
  owner's edit (`CorePromptSetRequest`), back to the seed or a confirmed version
  (`CorePromptRestoreRequest`) and the owner's decision on a proposal (`CorePromptDecideRequest`),
  with `CorePromptId`, `CorePromptKind`, `PromptAuthor` and `PromptStatus`.

## C6 0.16.0
- `SubmitTurnRequest` gains the optional `received_at` (Unix milliseconds when the channel got the
  owner's message) and `stt_ms` (speech to text of its voice note), additive (ADR-0127 section 3,
  ADR-0134). The engine journals from them `queue_ms` on the turn's line and a `timing` line with
  `first_visible_ms`, `total_ms` and `reply_chars`; nothing else uses them.
- Method `draft_bug_report` (additive): `DraftBugReportRequest` (`session`, the journal's number,
  `description`, `window`, `route`, `language`) answered by `DraftBugReport` (`story` of
  `BugStory`, `drafted_by`, the `window` of `WindowMessage`s the drafter read, the `exact` names
  for the guard, or `error`). It is not a turn: one request with an empty tool list (ADR-0127
  section 8.3, ADR-0134).

## C9 0.27.0
- Keys `feedback.endpoint` (`string`) and `feedback.issue_link` (`boolean`; additive, ADR-0137):
  the project's intake that `paseka-feedback upload` posts an approved batch or report to, default
  the project's prototype intake, `off` or empty for phase 1's file; and whether a report's
  successful upload also gives the public GitHub issue link, default false.

## C9 0.26.0
- Section `[api]` with keys `api.listen` and `api.url` (`string`; additive, ADR-0130): the
  address of the clients' HTTP backend `paseka-api`, default `127.0.0.1:8760`, and the address the
  owner opens, the base of its one-time login link, default `http://<api.listen>`.

## C12 0.1.0
- New contract "Product plugin" (ADR-0126, ADR-0129): the JSON form of a package's `plugin.toml`
  (`Manifest` with `Tool`, `Rights`, `Setting`, `Schedule`, `Input`, `Prompt`, `Budget`, `Uses`,
  `EventDecl`, `Listener`), the program's wire (`Request` with its `Context`, `Call`,
  `CallResult`, `Response` with `Refusal` and `EventOut`), the delivered `Event`, the view spec
  (`View`, `Component`, `Stat`) and the host's client socket (`ClientRequest`, `ClientResponse`,
  `PluginEntry`, `SettingEntry`, `PromptEntry`, `PromptText`, `WaitingEntry`).

## C9 0.25.0
- Key `engine.day_start` (`string`, `HH:MM`; additive, ADR-0126 section 6, ADR-0129): the owner's
  day boundary in `engine.timezone`; default `00:00`.
- Section `[plugins]` (additive, ADR-0129) of the plugins' host `paseka-plugins`: `dir`, `state`,
  `socket`, `listen` and `env_file`, each with a default.

## C14 0.1.0
- New contract "bug report" (ADR-0127 section 8, ADR-0131): `Report` with `header` (a random
  `report_id`, the install id only when the owner shares statistics, the build, the language and
  the UTC day), `story` (`title`, `expected`, `actual`, `steps`, `owner_words`, `drafted_by`,
  `redactions`, `warnings`, each field plain text after the guards), `context` (the case, the
  turn's journal lines projected by `paseka-feedback`'s `outward.rs`, scrubbed error details) and
  the `messages` the owner picked. It leaves only after the owner approved its sha256.

## C13 0.1.0
- New contract "feedback batch" (ADR-0127 sections 6 and 7, ADR-0131): `Batch` with `header` (a
  random `batch_id`, the rotating random `install_id`, the build, the language, the period as UTC
  days, the optional signals on), the `days` of the period per UTC day and route alias (turns,
  requests, tokens, compactions, tool calls per paseka tool name, `mcp` or `other`, requests per
  vendor and model, errors per class, percentiles of `first_visible_ms` and `total_ms`, `slow`,
  turns per signal) and the `cases` (signals, group, UTC day and hour, the turn's shape, no text
  and no id). Route aliases leave as `main`, `compact`, `small` or `custom`.

## C9 0.24.0
- Section `[feedback]` (additive, ADR-0127 section 13, ADR-0131): `collect`, `share` (`ask` or
  `off`; `auto` is reserved and refused), `ask_at`, `retry_window`, `slow_first_ms`,
  `slow_total_ms`, `negative_reactions`, `positive_reactions`, `bug_offer` (`draft`, `ask`,
  `off`), `bug_route`, `bug_window`, `bug_drafts_per_day` and `bug_offers_per_day`, read by
  `paseka-feedback`. The emoji sets are strings of emoji separated by spaces, since the subset has
  no arrays. The keys of later phases (`ask_every`, `endpoint`, `agent_notes`, `night_labels`,
  `bug_offer_delay`) come with them.

## C9 0.23.0
- Section `stash` with the keys `dir` and `form_url` (`string`; additive, ADR-0128): the directory
  of the owner's secrets that `paseka-tg` writes and `paseka-engine` reads, and the URL of the
  static form page the button of `/secret` opens. Both are optional; no key holds a secret.

## C9 0.22.0
- Key `engine.language` (`string`, `ru` or `en`; additive, ADR-0114): the install language the
  owner installer `deploy/bootstrap.sh` writes and a rerun offers as its default. Unset, it is
  `en`; any other value is a config error naming the key and the values.

## C9 0.21.0
- Key `engine.events_file` (`string`; additive, ADR-0116): the event journal of the engine's
  turns, one JSON object per line with only event types, times, durations, counts, error classes
  and the build version; `paseka report export` collects it into one file. Unset, the engine
  writes no journal. The owner installer's template `deploy/paseka.toml.in` sets it.

## C9 0.20.0
- Key `engine.bot_name` (`string`; additive, ADR-0114): the assistant's name, which the engine's
  system prompt states in one line after SOUL.md; unset, the prompt has no such line. The owner
  installer `deploy/bootstrap.sh` writes it.

## C1 1.7.1
## C2 0.7.1
## C3 0.1.1
## C4 0.3.1
## C5 0.1.1
## C6 0.15.1
## C7 0.14.1
## C8 0.11.1
## C9 0.19.0
## C10 0.7.0
## C11 0.3.0
- The core is named `paseka` (ADR-0113). Every schema id is `https://paseka.invalid/contracts/<file>`;
  C9 is the file `c9-paseka-toml.schema.json`, its title `paseka.toml`, and it describes
  `paseka.toml` with the example `docs/paseka.example.toml`; the vendoring marker of C4 and C5 is
  `x-paseka-vendored`; the MCP tool of a C11 connector is `paseka_pull`; the media type of the
  archive's dialogue items in C10 is `application/vnd.paseka.c4g-message+json`; descriptions name
  the binaries `paseka-*` and the CLI `paseka`. No definition, field or validation keyword changes.

## C1 1.7.0
- `Kind` gains `job_result` (additive; the packet is unchanged): the final result of a tool call
  the engine offloaded from an owner turn as a background job, id `engine:job:<job>`, its payload
  a JSON object of `source` `engine`, `job_id`, `tool`, `outcome`, `started`, `ended` and the
  capped `output` (ADR-0102).
- Inbox wire operation `pull` (additive): `PullRequest` (no arguments) answered by `PullResponse`
  (`ok`). It asks the delivery loop to take the engine's finished job results over C6
  `job_results`, publish each as a `job_result` signed with the producer key and confirm them with
  C6 `jobs_done`; `ok` is false when the daemon runs without `inbox.deliver`. The caller hands over
  no content, so the engine holds no producer key (ADR-0102).

## C1 1.6.0
- `Kind` gains `watchdog_alert` (additive; the packet is unchanged). The hive's stall watchdog
  publishes it when a stall condition holds: its payload carries the alert text, the `condition`,
  its de-duplication `key` and its `facts`, and no model output. The secretary claims, sends or
  withdraws it with the reminder verbs; unclaimed or silent, the hive sends the text directly and
  publishes `reminder_fallback` (ADR-0101).

## C1 1.5.0
- `Kind` gains `reminder_due` and `reminder_fallback` (additive; the packet is unchanged). The
  hive publishes `reminder_due` when a reminder card falls due, its payload carrying the reminder
  text verbatim, and `reminder_fallback` after it sent a reminder to the owner directly through
  `ulei-tg notify`, carrying the text sent and the Telegram receipt (ADR-0100).

## C1 1.4.0
- Inbox wire operation `reconcile` (additive; the packet is unchanged): `ReconcileRequest` (`id`,
  `outcome` a `ReconcileOutcome`, the one value `reconciled-delivered`, and `note` a
  `ReconcileNote`, 1 to 500 characters, not blank, no control character) answered by
  `ReconcileAudit` (`id`, `outcome`, `reason` the former `UncertainReason`, `note`, the caller's
  `uid` and `pid`, `time`). Only an `uncertain` event is closed: its row becomes `done` with that
  outcome and the audit line is stored in the same transaction; an unknown id is `not_found`,
  any other status `conflict`. `RowOutcome` gains `reconciled-delivered`; `Counts` gains the
  optional `reconciled`, the number of audit lines (ADR-0099).

## C1 1.3.0
- Inbox wire operation `uncertain` (additive; the packet is unchanged): `UncertainRequest`
  (optional `limit`, 1 to 100, 20 when absent) answered by `UncertainList`, at most `limit`
  events with status `uncertain`, oldest first by `created` then `id`, each an `UncertainEvent`
  without payload: `id`, `source` (the packet `id` up to its first `:`), `kind` (the packet
  `kind`), `time` (the row `created`) and `reason` (the row `outcome`, an `UncertainReason`).
  The inbox answers it from one read query and changes no row (ADR-0097 section 5).

## C1 1.2.0
- Inbox wire operation `counts` (additive; the packet is unchanged): `CountsRequest` (no
  arguments) answered by `Counts`, the number of stored events with status `pending`, `leased`,
  `processing`, `deferred` and `uncertain`, each required and at least 0; `done` is not
  counted. The inbox answers it from one read query and changes no row (ADR-0040 section 6).

## C1 1.1.1
- Description of the packet: the core consumes the inbox and delivers each event into the
  owner's session through C6 `inject`; the runtime only receives `inject` (ADR-0008).

## C1 1.1.0
- Inbox wire operations (additive; the packet is unchanged): `x-methods` `publish`, `claim`,
  `start`, `renew`, `retry`, `ack`, `get`, `health` with their request and response
  definitions, the stored `Row` (packet as a C1 object via `$ref: "#"`), `EventId`, `Lease`,
  `RowOutcome`, `Applied`, and one error body `Error` with `ErrorCode` (`x-error`). Semantics
  mirror the Python inbox; transport and status mapping: ADR-0007. Golden canonical-JSON,
  digest and HMAC vectors: `fixtures/c1/golden/`.

## C1 1.0.0
- Initial schema of the inbox event packet, byte-compatible with the packet the Python inbox
  stores today (version 1, seven fields, HMAC-SHA256). Kinds: union of the three Python copies
  (`weekly`, `task_result`, `task_blocked`, `provider_outage`, `provider_recovery`) and of the
  product shape (`series_news`, `gate_preview`, `gate_released`, `quota_dead`, `garden_miss`).
  The new kinds are accepted by the schema only; the Python copies accept them after S1.
  `source`, `owner_visible` and `priority` from the product shape are not fields yet (adding
  them would break the Python consumers, which reject unknown fields): planned for C1 2.0.0 in S1.

## C2 0.7.0
- `hive_create` takes the optional boolean `urgent` (additive, ADR-0103): the card runs on the
  hive's urgent lane (`hive.py create --urgent`), past its IO gate and above its concurrency, at
  most two such cards at once. The engine refuses `urgent: true` on any turn but the owner's on
  the main channel; the hive takes it only on an `owner_task` run by a head.
- Descriptions of `HiveHealthOutput` and `HiveInspectOutput` only: their snapshots are version 2
  of the hive's `health --json` and `inspect --json`; `slots` names the urgent lane
  (`urgent_max`, `urgent_used`, each run's `urgent`) in place of the urgent reserve, and
  `slots_used` counts the head runs on the `concurrency` slots.

## C2 0.6.0
- `hive_create` takes the optional `reminder` (additive, ADR-0101): the text of a reminder card,
  verbatim, 1 to 32768 characters (the server also caps it at 32768 bytes of UTF-8); no head runs.
- New tool `hive_reminder` (additive, ADR-0101): `HiveReminderInput` (`card_id`, `action` one of
  `claim`, `send` and `withdraw`, the optional `text` of an edited send, 1 to 32768 characters,
  and `reason` of a withdraw, 1 to 1000 characters) answered by `Ack`. It runs `hive.py reminder
  claim|send|withdraw` with the server's actor as `--by`, on a due reminder or a watchdog alert.

## C2 0.5.1
- Descriptions of `HiveCreateInput` only (no keyword changes): `accept_review` is the judge's
  acceptance and no longer implies `review`; `review` is off by default and only `review: true`
  turns it on, with the author's three cases for it (code cards, complex research, the author's
  own choice). The hive CLI `create --accept-review` no longer sets `--review` (owner, 26.11.2026).

## C2 0.5.0
- New tool `hive_resolve` (additive, ADR-0095): `HiveResolveInput` (`card_id`, `action` one of
  `accept` and `rework`, a required `text` of 1 to 4000 characters) answered by `Ack`. The
  author's decision on a disputed card (`blocked`, wait `disputed`): `accept` finishes it done,
  `rework` queues a new round with `text` as its instructions; it runs `hive.py resolve` with the
  server's actor as `--by`, never an input.

## C2 0.4.0
- Read-only snapshot tools of the hive (additive, ADR-0086): `hive_inspect` (`CardRef` →
  `HiveInspectOutput`: state, round, title, result and report lines, `waiting_on`, one line on
  what a live head waits on, and the whole `snapshot` object of the hive's `inspect --json`:
  rounds with runs, reports, gate and verdicts, live heads with units, commands, pull requests
  and workflow runs, queue and slot holders, links, steers with text, deliveries, the
  workspace's files), `hive_health` (`Empty` → `HiveHealthOutput`: whether the dispatcher ticks,
  slots used, concurrency, queue length and the `snapshot` of `health --json`) and `hive_file`
  (`HiveFileInput`, a card id and a relative path in its workspace or `@out/<name>`, an offset
  and a limit of at most 262144 bytes → `HiveFileOutput`, a file's text or a directory's
  entries). `HiveListInput` gains optional filters `card_class`, `parent`, `followup_of`,
  `created_by`, `placement` (`board` or `hidden`) and `query` (text in the title or goal).

## C2 0.3.0
- `hive_create` takes the hive's own timing (additive, ADR-0082): optional `not_before`
  (`--not-before`, a one-off card held until then), `every` and `cron` (a series of one card per
  period, `series_run`) with `tz`, `until` and `max_runs`, and `recheck_every` with
  `recheck_until` and `recheck_max` (rechecks of a done card's acceptance). Times are RFC 3339
  with an offset (a pattern), durations `^[1-9][0-9]{0,6}[smhd]$`, `cron` five fields of a safe
  character set, `tz` an IANA name pattern, `max_runs` 1 to 10000 and `recheck_max` 1 to 1000.
  `deliver`, `script`, `executor`, `model` and the other flags of ADR-0071 section 4 stay out.
  `HiveCreateOutput` gains the optional `card_class` and `owner_visible` of the CLI's answer.

## C2 0.2.0
- The hive tools as `ulei-hive-mcp` serves them to the engine (ADR-0071; breaking, minor bump
  while 0.x). New tool `hive_cancel` with `HiveCancelInput` (`card_id`, a required `reason`)
  answered by `Ack`. `hive_create` answers the new `HiveCreateOutput` (`card_id`, `created`,
  `state`) instead of `CardRef`. `HiveCreateInput`: `step` and `source` (pattern, no leading
  `-`) become required, as in `hive.py create`; new optional `details` (the card body),
  `accept_review` (exactly one of it and `acceptance`, a `oneOf`), `kind` (`owner_task`,
  `system`, `followup`), `review`, `hold`; length limits on `title`, `goal` and `acceptance`; a
  pattern on `idem_key`. `CardRef`, `HiveSteerInput` and the new defs carry the card id pattern;
  `HiveSteerInput.note` gets a length limit. `CardStatus` gains `title` and `report_line` and
  bounds `result_line`; `HiveListInput.state` becomes an enum of the hive's states.

## C2 0.1.0
- Draft MCP facade of the core (product shape §2.3).

## C3 0.1.0
- Draft card/head/report contract derived from the current Hive.

## C4 0.3.0
- Transcribed again at the qb release pin pasekahq/quota-balancer@a6442c5 (qb 0.2.0, additive):
  optional `ReportRequest.credential`, a fingerprint of 8 to 64 lowercase hex digits of the
  credential the reported request used; a report of another fingerprint clears an `auth_stale`
  or `auth_dead` mark. New operation `POST /v1/admin/logins/reset` (`AdminLoginsReset` with
  `logins` or `all`, answered by `AdminLoginsResetAnswer` with `LoginReset`). `PickRequest.need`
  is described as accepted but not used yet.

## C4 0.2.0
- Transcribed again at the qb pin pasekahq/quota-balancer@bd174f4 (additive): optional
  `PickRequest.logins`, an allow-list of 1 to 32 distinct login names; `GET /v1/roles`
  (`RolesResponse`); the admin endpoints `GET` and `PUT /v1/admin/roles` (`AdminRoles` with an
  `ETag`, `AdminRolesPut` with `If-Match`, `AdminRolesWritten`) and `POST /v1/admin/reload`
  (`AdminReloadAnswer`), with `RolesSource`, `RoleConfig`, `LadderStep`, `LadderCandidate` and
  `RoleReserve`; `ErrorCode` adds `precondition_failed` (412) and `precondition_required` (428).

## C4 0.1.0
- Transcribed again at the qb pin vladmesh/quota-balancer@e4b36e2 (additive): optional
  `PickRequest.on_behalf_of` (1 to 128 bytes), optional `LeaseState.run_id` and
  `LeaseState.on_behalf_of`; `GET /v1/why/{lease_id}` (`WhyResponse`, `WindowCost`);
  `POST /v1/agent/next` (`AgentNextRequest`, `AgentJob`) and `POST /v1/agent/result`
  (`AgentResultRequest`, `ProbeOutcome`, answered by `ReportResponse`).

## C4 0.0.1
- Vendored qb `/v1` API from vladmesh/quota-balancer@80b81c3 (qb 0.0.1).

## C4G 1.0.0 at pasekahq/quota-balancer@a6442c5 (qb 0.2.0)
- Vendored again byte for byte at the release pin; qb keeps the version 1.0.0 (ADR-0038).
  Additive: the Message Batches operations `POST /v1/model/batches`,
  `GET /v1/model/batches/{batch_id}`, `GET /v1/model/batches/{batch_id}/results` and
  `POST /v1/model/batches/{batch_id}/cancel` (`BatchSubmit`, `BatchRequest`, `BatchStatus`,
  `BatchCounts`, `BatchProcessing`) and `POST /v1/admin/logins/reset` forwarded to qbd
  (`AdminLoginsReset`, `AdminLoginsResetAnswer`); `AuditAction` adds
  `admin_logins_reset`, `LoginSpend` adds `reserved_usd` (open batch reserves); the
  descriptions of `UsageRow` and `GET /v1/model/spend` follow. The engine calls none of the new
  operations.

## C4G 1.0.0 and C4 0.2.0 at pasekahq/quota-balancer@d0f9804 (qb 0.1.0)
- Vendored again byte for byte at the release pin; qb keeps the version 1.0.0 (ADR-0038).
  Descriptions only: the refusals of a turn request name their classes (400, 411 and 413 are
  `bad_request`), `cancel` answers after 5 s at most and its 404 and 403 are `bad_request`,
  `session_key` keeps no session on one login, and `Usage.input` is disjoint from `cache_read`
  and `cache_write`. C4 is unchanged but for the commit it names: `crates/qb-proto/src/lib.rs`
  is the same at both commits.

## C4G 1.0.0 at pasekahq/quota-balancer@bd174f4
- Vendored again byte for byte at the new pin; qb keeps the version 1.0.0 (ADR-0038). Additive:
  `CacheMode` adds `auto_1h`, the vendor's one-hour cache lifetime where it has one, else as
  `auto`; `AuditAction` adds `admin_roles` and `admin_reload`; `ConfigRoute` adds optional
  `client_effort` and `logins`. New operations: `GET /v1/model/ladder` (`LadderAnswer`,
  `LadderStepState`, `LadderCandidateState`, `ApiFamily`), `GET` and `PUT /v1/admin/roles`
  (`AdminRoles`, `AdminRolesPut`, `AdminRolesWritten`, `RoleConfig`, `LadderStep`,
  `LadderCandidate`, `RoleReserve`) and `POST /v1/admin/reload` (`AdminReloadAnswer`), forwarded
  to qbd. Descriptions of `RouteStatus` and `AuditEntry` follow.

## C4G 1.0.0
- The draft is replaced by qb's own gateway contract (ADR-0038), vendored byte for byte
  from vladmesh/quota-balancer@e4b36e2 `docs/openapi-gateway.json` and pinned in
  `ecosystem.lock`; the version is qb's. Against the draft: `ErrorClass` adds `cancelled` and
  `no_route`; `Role` adds `system`; `Tool.native` (`NativeTool`); response objects (`RouteInfo`,
  `Thinking`, `ToolCall`, `Usage`, `Error`, `Attempt`, `RouteStatus`, `RoutesAnswer`,
  `CancelAnswer`) accept unknown fields while requests and `StreamEvent` stay closed;
  `CancelAnswer.cancelled` is always true and an unknown or ended turn is answered 404;
  `degraded` is reserved and not sent. New operations: `GET /v1/health`, `POST /v1/model/reload`,
  `GET /v1/model/spend`, `POST /v1/model/spend/reset`, `GET /v1/model/audit`,
  `GET /v1/model/usage`, `POST /v1/model/clients/{name}/rotate`,
  `GET` and `PUT /v1/model/config/routes`, `POST /v1/model/logins/{name}/key`,
  `.../oauth/start` and `.../oauth/code`, with their schemas.

## C4G 0.1.0
- Draft qb model gateway (ADR-0011): `POST /v1/model/turn` with a chunked NDJSON stream of
  `StreamEvent` ending in exactly one `stop` or `error`, `GET /v1/model/routes`,
  `POST /v1/model/cancel`; one error body `Error` for non-200 answers and the `error` event.
  Message blocks and stream events are flat unions keyed by `type`, per-variant fields
  enforced with `allOf` of `if`/`then`.

## C5 0.1.0
- Draft owner side of the A2A gate (preview, consent bound to SHA-256, released) and the
  application objects of wire profile 0.4.

## C6 0.15.0
- `IdleStatus` gains optional `version` (additive, ADR-0109): the runtime's name and build
  identity as its `--version` prints them; the engine sends `ulei-engine <build identity>` on
  every answer, and `ulei status` prints it on the `engine` line. `IdleStatus` is closed, so
  `ulei-inbox` and `ulei-engine` deploy together for C6 0.15.0.

## C6 0.14.0
- Methods `job_results` and `jobs_done` (additive, ADR-0102): `JobResultsRequest` (optional
  `limit`, 1 to 64, 16 when absent) answered by `JobResults`, the finished background jobs whose
  results the owner inbox has not confirmed, oldest first, each a `JobResult` (`job` a `JobId`,
  `tool`, `outcome` a `JobOutcome` of `ok`, `error` or `lost`, `started`, `ended` and `output`, at
  most 8192 characters); `JobsDone` (`jobs`, 1 to 64 `JobId`s) answered by `Ack`, after which the
  runtime forgets those results.

## C6 0.13.0
- The facts behind the ack of a quota-exhausted inbox turn (additive, ADR-0036 section 7):
  `TurnReport` gains optional `resets_at`, the Unix time of the nearest quota reset the model
  gateway named for a `quota_exhausted` turn, and optional `tools_ran`, whether the turn ran any
  tool call. The engine sets `tools_ran` on every turn its loop ran and `resets_at` when the
  gateway named one; a `last_turn` read back from the journal holds neither, and an absent field
  means unknown. `TurnReport` is closed, so `ulei-inbox`, `ulei-tg` and `ulei-engine` deploy
  together for C6 0.13.0.

## C6 0.12.0
- A global `set_route` (additive, ADR-0094): `SetRouteRequest` gains optional `global`. With it
  the runtime stores the alias with the session as before and also as its default route, which
  every session that stores no route runs on, a new session of the key included, and which
  survives a restart; an alias equal to the configured default clears the stored default. The
  runtime answers `bad_request` for a global alias its model gateway does not list. `RouteSet`
  gains optional `global`, which the engine always sends. `SetRouteRequest` and `RouteSet` are
  closed, so `ulei-tg` and `ulei-engine` deploy together for C6 0.12.0.

## C6 0.11.0
- Reactions of the agent (additive, ADR-0088): `SubmitTurnRequest` gains optional `message_id`,
  the channel's id of the owner message the prompt answers (the one the channel replies to);
  `TurnEventType` gains `reaction`, a `TurnEvent` with `message_id` and the emoji in `text`,
  after any `interim` and before `final`. The engine records one per successful
  `react_to_message` call and the channel sets it on the message. `SubmitTurnRequest` is
  closed and a client built before C6 0.11.0 refuses an unknown event type, so `ulei-tg` and
  `ulei-engine` deploy together for C6 0.11.0.

## C6 0.10.0
- `submit_turn` carries the owner's images (additive, ADR-0085): `SubmitTurnRequest` gains
  optional `images`, 1 to 10 absolute paths of local image files in arrival order. The engine
  reads each, attaches it as a C4G `image` block after the prompt's text in the copy of the
  prompt each request of the turn sends, and journals the prompt without them; an image it
  cannot attach becomes a line of text in that copy instead. `SubmitTurnRequest` is closed, so
  an engine built before C6 0.10.0 refuses a request that carries `images`: `ulei-tg` and
  `ulei-engine` deploy together for C6 0.10.0.

## C6 0.9.0
- `raw_sessions` never stalls on one message (additive, ADR-0051 section 3): `RawSessionsPage`
  gains optional `skipped`, a list of `RawSkipped` (`session_id`, `len` required; `session_key`,
  `seq`, `ts`), the messages that do not fit an answer of `max_body_bytes` alone, named without
  their text or bytes; the cursor moves past them, and they count toward `limit`. The engine
  answers such a message this way instead of `500`.

## C6 0.8.0
- `raw_sessions` reads the raw dialogue the archive pulls (additive, ADR-0051 section 3):
  `RawMessage` gains optional `session_key`, `seq` and `message`, the stored C4G `Message` in
  its canonical serialization as a string; the engine always sends them. `RawMessage.ts` and
  `RawSessionsQuery.since` become optional: `ts` is absent for a message written without a
  time, and a message without a time matches no time filter. An absent `limit` means 10000. The
  engine serves the method: its turn messages, live and archived, after the cursor in journal
  order, with `content` and `role` those of its history index; its cursor is the journal
  position `n` in decimal. It leaves out compaction messages, steps, system prompts, a turn's
  context and delivery records; forget marks filter nothing.

## C6 0.7.0
- Optional `IdleStatus.channel` (ADR-0040 section 6): true while a channel holds `inbox_turns`
  for the owner session or follows the inbox turn of that hold that the session runs. The engine
  always sends it. `IdleStatus` is closed, so a `ulei-inbox` built before C6 0.7.0 refuses an
  `is_idle` answer that carries `channel`: `ulei-inbox` and `ulei-engine` deploy together for
  C6 0.7.0.

## C6 0.6.0
- Descriptions of the `inject` method, `InjectRequest` and `InjectRequest.attempt` (ADR-0037
  section 3; no shape change): `inject` is idempotent on `event_id`. The runtime keeps a record
  of every accepted event across its restarts and answers a recorded `event_id` with the
  recorded `session_id` and `turn` and starts nothing, unless the `attempt` is higher and the
  recorded turn's delivery was `silent`, which is a new delivery; a recorded turn the runtime
  no longer holds reads `unknown`.

## C6 0.5.0
- Breaking (ADR-0036 section 8): `InjectRequest.payload` is replaced by the required
  `InjectRequest.prompt` (at least 1 character), the model text the core builds from the event
  and the runtime runs unchanged as the event turn's prompt.
- `inbox_turns` (`InboxTurnsRequest`, `InboxTurns`): a held answer naming the owner session's
  oldest inbox turn not yet handed over; `report_delivery` (`DeliveryReport`, answered by `Ack`)
  with the `Delivery` of an ended inbox turn; `TurnReport.delivery`, allowed only on an `ended`
  turn.
- Descriptions of `IdleStatus` and `InjectRequest`: the owner session is free when no turn
  runs, none is queued and the runtime can deliver the turn's answer to the owner.

## C6 0.4.0
- A turn's reply (ADR-0031): `turn_events` (`TurnEventsRequest`, `TurnEventsPage`) with
  `TurnEvent` and `TurnEventType`. A held answer gives the turn's events after a cursor: `start`,
  any `interim` assistant messages, at most one non-empty `final`, then `end` with the
  `TurnOutcome` and the `line` as is; a dropped turn has only `dropped`.
- `SubmitTurnRequest.context` (additive): context appended to the API copy of the prompt for
  that turn only, never journaled.

## C6 0.3.1
- Descriptions: `InterruptResponse.interrupted` is false for a turn an earlier `interrupt`
  already interrupted that is still unwinding; `SessionStatus.last_turn` after a runtime
  restart is the last turn of the journal, without `TurnReport.outcome` and `ended`.

## C6 0.3.0
- Engine-served session methods (ADR-0028): `status` (`StatusRequest`, `SessionStatus`),
  `submit_turn` (`SubmitTurnRequest`, `SubmitTurnResponse`, a FIFO queue of at most 32 turns
  per session; a full queue answers `accepted` false), `interrupt` (`InterruptRequest`,
  `InterruptResponse`) and `set_route` (`SetRouteRequest`, `RouteSet`), with `SessionKey`,
  `RouteAlias`, `TurnId`, `TurnState`, `TurnOutcome` and `TurnReport`.
- `InjectRequest.attempt` (required, breaking): the claim's C1 `Row.attempts`; idempotency
  is on `event_id` and `attempt` together, so a re-offered deferred event is a new turn.
- `InjectResponse.turn` (additive): the accepted turn, which `status` reports by its id until
  it ends with a `TurnOutcome`.
- Descriptions: `InjectRequest.lease` is data only; `IdleStatus` covers queued turns; the
  server is a runtime adapter or the engine and the client the core or another local caller.

## C6 0.2.0
- Transport and errors (additive; the method definitions are unchanged): `x-transport` states
  HTTP/1.1 with JSON bodies over a unix socket, `POST /v1/<name>`, the header and body limits,
  one request per connection and the peer uid check; one error body `Error` with `ErrorCode`
  (`x-error`). The adapter is the server and the core the client; status mapping: ADR-0008.

## C6 0.1.0
- Draft runtime adapter wire protocol: `inject`, `is_idle`, `skills_dir`, `mcp_register`,
  `raw_sessions`, `owner_channel`.

## C7 0.14.0
- The night's judge of new facts (additive, ADR-0096). `x-methods` gains `reconcile_take`
  (`ReconcileTakeRequest` with `after`, `limit` 1 to 100, default 50, and `hint`, which gives
  the due lexical hints first unless false, answered by
  `ReconcileTakeResponse` of `ReconcileItem`s: `seq`, `entity`, `entity_name`, the new `fact`,
  1 to 10 `hints` as `Fact`s, `basis` `HintBasis` `dense` or `lexical`, `embedder`),
  `reconcile_done` (`ReconcileDoneRequest` with `judge`, up to 100 `ReconcileJudged` items of
  `fact_id` and `ReconcileVerdict`s, each `hint`, `relation` `ReconcileRelation` `duplicate`,
  `supersedes` or `contradiction` and `note`, and optional `JudgeStats`; answered by
  `ReconcileDoneResponse` with one `ReconcileDoneItem` per fact of `ReconcileOutcome`s, each
  `applied` `ReconcileApplied` `merged`, `superseded`, `contradiction`, `not_applied` or `stale`
  with `change_id`), `reconcile_review` (`ReconcileReviewRequest` with `limit` 1 to 200,
  `before`, `entity`, `relation` and `open`, answered by `ReconcileReviewResponse` of
  `ReconcileChange`s with `state` `ChangeState` `applied`, `open`, `resolved` or `undone`, both
  `ChangeFact`s, the judge's `note`, `judge`, `embedder`, `basis`, `proposal_id`, `restored`
  and `undone_at`, and `next`) and `reconcile_undo` (`ReconcileUndoRequest` with `change_id`,
  answered by `ReconcileUndoResponse`). `Fact` gains `conflict_note`, and `disputed` with
  `conflicts_with` also marks a fact in an open judged contradiction. `DigestItem` gains `note`.
  `Health` gains `reconcile` (`ReconcileStats`, anonymous counters with `RelationCounts` and
  `LatencyBucket`s). `ErrorCode` `not_found` and `invalid_request` cover the new methods. No
  existing field changes meaning.

## C7 0.13.0
- `PlaceMarkKind` gains `open_unconfirmed` (additive, ADR-0080 section 5 items 5 and 6): in a
  `places_search` with `open_now`, a place whose `open` is `probably_open` or `unknown` ranks as
  if one more attribute were stale and carries this mark, with `key` `hours` and its `age_days`
  when the place has `hours`; a stale `hours` gets no `stale` mark. The description of
  `open_now` says that a fresh `operating_status` `temporarily_closed` drops a place, and those
  of `local_time` and `ErrorCode` that with `open_now` a `local_time` on no real date from 1970
  (such as `2031-02-30`) is `invalid_request`.

## C7 0.12.1
- Descriptions of `PlaceWrite.name`, `PlaceRefusal` and `PlaceMark` only (no keyword changes):
  a place written by name is matched by the bed's dedup rule (ADR-0080 section 6), by `osm_id`,
  else by a `location` within 75 m and a similar name, else, for a write with neither, by an
  equal name or alias, where two or more are `ambiguous_place`; a new place is paired as a
  `possible_duplicate` with each place within 75 m of another name and each of a similar name
  where either has no location.

## C7 0.12.0
- `Health` gains optional `vectors_missing`, `passages_skipped`, `passages_deferred` and
  `model_check` (additive, ADR-0087 section 8, review E13r findings 3, 5 and 7), so `dense:
  ready` no longer hides a dense side that covers only part of the garden: the versions a search
  can reach without a vector of the dense side's model; of them the passages skipped for good
  under it, and those put behind the others after the helper was killed from outside three times
  in a row while embedding one; and the last content check of the encoder engine's weight file
  since the daemon started (`ModelCheck`: `at`, `result` of `ModelCheckResult` `passed`,
  `corrupted`, `unusable` or `no_result`, and `detail` unless it passed). After every result but
  `passed` the next check comes 1 minute later, doubling up to 1 hour. No existing field changes
  meaning; `SearchResponse.lexical_only` is unchanged.

## C7 0.11.1
- Descriptions of `PlacesFilters`, `min_rating` and `max_price_for_two`: a threshold the request
  gives drops a place without the attribute, while the profile's `min_rating` and the upper end
  of its `budget_for_two` drop only a place whose value misses them (ADR-0080 section 5). The
  schema description names `places_write`, `places_verdict` and `places_profile` as a list.

## C7 0.11.0
- The places bed's profile write (additive, ADR-0080 section 7): `x-methods` gains
  `places_profile` (`PlacesProfileRequest` with `key` `ProfileKey` `home`, `min_rating`,
  `budget_for_two`, `currency` or `ban`, `value`, `source_ref` and `set_at`), answered by
  `PlacesProfileResponse` with `outcome` `ProfileOutcome` `written` or `unchanged`. A key other
  than `ban` keeps one row, which the write replaces; `ban` keeps one row per value. `ErrorCode`
  `invalid_request` also covers a refused `places_profile`.

## C7 0.10.0
- The places bed's writes (additive, ADR-0080 section 7): `x-methods` gains `places_write`
  (`PlacesWriteRequest` with 1 to 100 `PlaceWrite`s, each named by exactly one of `id` and
  `name`, with `status`, `source` and up to 50 `PlaceObservation`s: `key`, `value`,
  `checked_at`, `source`, optional `confidence`), answered by `PlacesWriteResponse` with one
  `PlaceWritten` per place (`outcome` `PlaceOutcome` `created`, `adopted`, `found` or `refused`,
  `id`, `refused` and `message`, and one `AttrWritten` per attribute with `key`, `outcome`
  `AttrOutcome` `written`, `replaced`, `history`, `unchanged` or `refused`, `refused` and
  `message`); `PlaceRefusal` names the broken rule. The batch is one unit of work: a store
  failure writes nothing, a refused place or attribute writes nothing of its own and the rest
  is written. `places_verdict` (`PlacesVerdictRequest` with `place`, `verdict` -1 to 1, `note`,
  `said_at`, `source_ref`, `better_than`) is answered by `PlacesVerdictResponse` with `outcome`
  `VerdictOutcome` `written` or `repeated` and `seq`. `ErrorCode` `invalid_request` also covers
  a `places_write` place with both or neither of `id` and `name` and a refused
  `places_verdict`, and `not_found` a `places_verdict` of a `place` or `better_than` that is no
  place of the bed.

## C7 0.9.0
- The places bed's search (additive, ADR-0080 section 5): `x-methods` gains `places_search`
  (`PlacesSearchRequest` with optional `filters`, `near`, `open_now`, `local_time`, `vibe` and
  `limit` 1 to 50, default 10; `PlacesFilters` with `cuisine`, `max_distance_m`, `min_rating`,
  `max_price_for_two` and `status`; `GeoPoint`; `PlaceStatus` `candidate`, `active`, `gone`),
  answered by `PlacesSearchResponse` with at most 50 `PlaceHit`s best first: `id`, `name`,
  `status`, `distance_m`, `maps_url` on every place, `attrs` (`PlaceAttr` with `key`, `value`,
  `checked_at`, `source`, `confidence`, `age_days`, `stale`), the owner's latest `verdict`
  (`PlaceVerdict` with `verdict` -1 to 1, `note`, `said_at`, `source_ref`, `better_than`),
  `open` (`OpenState` `open`, `probably_open`, `unknown`) and `marks` (`PlaceMark` of
  `PlaceMarkKind` `stale` with `key` and `age_days`, `ban_risk` with `terms`,
  `possible_duplicate` with `other`). `ErrorCode` `invalid_request` also covers a
  `places_search` with `open_now` and no `local_time` or with `max_distance_m` and no point.

## C7 0.8.0
- The night stage's walk and the forget queue (additive, ADR-0078): `SeedbedTakeRequest` gains
  optional `after`, a ref `seed:<seq>`, so a night that leaves a batch for the next night takes
  the records after it. `x-methods` gains `forget_take` (`ForgetTakeRequest` with `limit` 1 to
  100, default 50, and `after`, a row id; answered by `ForgetTakeResponse` with the untaken
  `ForgetRow`s `id`, `fact_id`, `ref`, `marked_at`, `reason`, `queued_at`, by `id`) and
  `forget_done` (`ForgetDoneRequest` with 1 to 100 `ids`; answered by `ForgetDoneResponse` with
  one `ForgetCleared` per id: `id`, `fact_id`, `closed`). `forget_done` closes a queued fact that
  is still current on the transaction axis with no new version and marks the row taken, each row
  in its own unit of work; an unknown id is `not_found` before any row.

## C7 0.7.0
- `SearchRequest` gains optional `no_miss` (additive, ADR-0051 section 5, ADR-0047 section 5):
  true queues no miss for a query that finds nothing, so no `garden_miss` repeats the words of
  the owner's forget `query`.

## C7 0.6.0
- Forget in the garden (additive, ADR-0051 section 5, ADR-0055 section 6): `x-methods` gains
  `forget` (`ForgetRequest` with 1 to 100 `refs` of the forms `seed:<seq>`, `c8:<n>` and
  `c8:session:<id>`, `reason` required without `undo`, `provenance` in the form of C8
  `Mark.provenance` and optional `undo`; `ForgetResponse` with one `ForgetOutcome` per ref:
  `ref`, `marks` and `queue`). A marked seedbed record is left out of `search`, `pointers` and
  `seedbed_take`, and `seedbed_done` answers it `not_found`, until `undo` lifts its marks. Every
  ref queues the current facts it reaches for the night's reconciliation; `undo` removes the rows
  not yet taken. `ErrorCode` `not_found` also covers a `forget` of an unknown seedbed ref and a
  `seedbed_done` of a forgotten one.

## C7 0.5.1
- Description of `Pointer.hint`: the form for a fact and the form for a seedbed record,
  with `disputed` after the kind when the record is disputed (ADR-0055 section 3).

## C7 0.5.0
- The garden's seedbed (additive, ADR-0055 section 7): `propose` writes the day's records into
  the seedbed and the night's processing hands them to the edge. `ProposeRequest.entity` is no
  longer required (the edge refuses a candidate without it as `invalid` when it decides one).
  `ProposalStatus` gains `seeded`: `ProposeResponse.proposal_id` is then the record's ref
  `seed:<seq>` and `conflicts_with` the fact the record disputes. `Fact` gains optional
  `unprocessed`, `disputed` and `conflicts_with`; `Pointer` gains optional `unprocessed` and
  `disputed`. `x-methods` gains `seedbed_take` (`SeedbedTakeRequest` with optional `limit` 1 to
  100 and `until`, `SeedbedTakeResponse`, `SeedRecord` with `ref`, `candidate`, `written_at` and
  optional `conflicts_with`) and `seedbed_done` (`SeedbedDoneRequest` with 1 to 100 `items`,
  `SeedbedDoneItem` with `ref` and optional `candidates`, `SeedbedDoneResponse`, `SeedbedOutcome`
  with `ref` and `outcomes`); a seedbed ref is `seed:` and an integer from 1. `ErrorCode`
  `not_found` also covers a `seedbed_done` of an unknown seedbed ref.

## C7 0.4.0
- `ProposalReason` gains `ambiguous_entity` (additive, ADR-0047 section 8, card 12): the answer
  to a `propose` the edge queued because its entity name could name more than one entity, the
  digest item's `entity_candidates`.

## C7 0.3.0
- The garden daemon's wire (additive, ADR-0047 sections 2, 3 and 6): `x-transport` (`POST
  /v1/<name>`, HTTP/1.1 and JSON on a unix socket, one request per connection, 1 MiB body,
  5 s deadline, peer uid check) and `x-error` with `Error` and `ErrorCode`; the method `health`
  (`HealthRequest`, `Health` with `version`, `dense` (`DenseState`), `dense_error`,
  `failed_proposes`, `unpublished_misses`). Optional `SearchResponse.lexical_only` and
  `PointersResponse.lexical_only`; optional `ProposeRequest.pin`; optional `Fact.pinned`,
  `Fact.proof_count` and `Fact.recheck_before_acting`. `DigestReason` gains
  `ambiguous_entity`; `DigestItem` gains optional `entity_candidates` (`EntityCandidate`);
  `ResolveRequest` gains optional `entity`.

## C7 0.2.0
- The garden's API (additive, ADR-0046): `x-methods` `search`, `pointers`, `propose`, `digest`,
  `resolve`. `Fact` gains optional `fact_id`, `kind`, `domain`, `source_kind`, `expires_at`.
  `ProposeRequest` gains optional `kind`, `domain`, `attribute`, `valid_to`, `source_kind`,
  `observed_at`, `confidence`, `ttl_kind`, `secret_ref` (`vault:<path>`), `private`; `ProposeResponse` gains
  optional `fact_id`, `reason` (`ProposalReason`) and `conflicts_with`. New definitions:
  `EntityKind`, `SourceKind`, `TtlKind`, `ProposalReason`, the passive tier `PointersRequest`,
  `Pointer`, `PointersResponse` (at most three pointers, no fact text), and the owner's digest
  `DigestRequest`, `DigestItem`, `DigestReason`, `DigestResponse`, `ResolveRequest`,
  `ResolveAction`.

## C7 0.1.0
- Draft garden search and proposals.

## C8 0.11.0
- Record `Job` (additive, ADR-0102): a tool call an owner turn offloaded as a background job,
  `id`, `tool`, `started`, and once it ended `ended`, `outcome` (`ok`, `error`, `lost`) and the
  capped `output`; removed when the owner inbox confirmed its result. The journal keeps it in
  table `jobs` of schema version 10.

## C8 0.10.0
- `PruneRearm` (additive, ADR-0098): at most one per session, the rough tokens its live set must
  reach before the next proactive prune of old tool results, written with the live set of the
  prune that set it and removed by a compaction. A 0.9.0 journal reads without one; an engine
  of 0.9.0 opens a 0.10.0 journal and ignores it.

## C8 0.9.0
- `DefaultRoute` (additive, ADR-0094): at most one per journal, the route alias a global C6
  `set_route` made the engine's default; a session that stores no route runs on it instead of
  the configured `engine.default_route`. A 0.8.0 journal migrates without one.

## C8 0.8.0
- `Mark` (additive; ADR-0051 section 5): a forget mark on one message, with `id`, the message
  `n`, `at`, `reason`, `provenance` (`s<session>-t<turn>-n<n>`, the turn of the owner's command
  and the `n` of its prompt, `-n<n>` absent until that turn is journaled), `lifted_at` and
  `lifted_provenance`. A message is forgotten while one of its marks has no `lifted_at`; marks
  are never removed. A 0.7.0 journal migrates with no marks.

## C8 0.7.0
- `Message.n`, `Message.at` and `Message.origin` (additive, optional; ADR-0051 section 3): the
  message's insertion position over the whole journal from 1, the Unix time the engine wrote it,
  and `turn` or `compaction`; the engine writes all three on every message it writes. A 0.6.0
  journal migrates with its messages numbered in `(session, seq)` order, without `at`, and
  `compaction` for a message whose bytes equal those of an archived message of its session with
  a lower `seq` or that is a handoff summary.

## C8 0.6.0
- `Step.request_id` gains a tag (breaking, ADR-0039): `s<session>-t<turn>-<step>-<tag>`, the
  tag 12 lowercase hex digits drawn at random for each run of a turn, so no two runs of a turn
  send the same id, whatever journal or process sent it. Steps of a 0.5.0 journal keep their
  untagged ids and stay valid.

## C8 0.5.0
- `InboxDelivery` (additive): the engine's durable record of an inbox event C6 `inject`
  accepted (ADR-0037 section 3), with the `event_id`, the highest accepted `attempt`, the
  `turn` it started and the `delivery` the channel reported for that turn. One record per
  event, never removed.

## C8 0.4.0
- `Session.route` (additive, optional): the route alias C6 `set_route` stored for the session;
  absent means the engine's default route. A new session of the key starts without one.

## C8 0.3.0
- `Message.active` and `Message.compacted` (additive, optional, defaults `true` and `false`):
  a compaction archives a session's live messages as `active` false, `compacted` true with
  their content and `seq`, and appends its compacted set as the new live set after the highest
  `seq`, carrying the session's last turn. A turn sends only the live set, in `seq` order. A
  0.2.0 journal reads with every message live.

## C8 0.2.0
- `Session.system_prompt` (additive, optional): the system prompt the session's first turn
  built and stored, sent unchanged by every later turn and after a restart. A session without
  one, from a 0.1.0 journal or after `new_session`, gets it built and stored by its next turn.

## C8 0.1.0
- Draft records of the engine's session journal (ADR-0014): `Session` (id and session key),
  `Message` (a C4G `Message` in canonical form at its position in the session) and `Step`
  (request id, route and usage of one gateway request of a turn).

## C9 0.18.0
- Key `garden.pointers_deadline_ms` (`integer`, milliseconds above 0, a value past 5000 cut to
  it, default 400; additive, ADR-0107): the engine's deadline of the C7 `pointers` call of an
  owner turn, until now a fixed 150 ms.

## C9 0.17.0
- Section `host` with the table `host.io` (additive, ADR-0103): `device` (`string`, a path under
  `/dev/`), `read_iops` and `write_iops` (`integer`, what the device sustains). No daemon reads
  them; `deploy/install.sh` derives the IOPS caps of the class slices it installs from them.

## C9 0.16.0
- Key `engine.owner_call_budget` (`integer` or `string` seconds, default 45, 0 or less for none;
  additive, ADR-0102): how long one tool call of a top-level owner turn may keep the turn
  waiting. `ulei-engine serve` also reads `inbox.socket`, whose C1 `pull` it calls when a
  background job ended; unset there, no call is offloaded.

## C9 0.15.0
- Keys `engine.compression.proactive_prune_tokens` (default 120000, 0 never prunes),
  `engine.compression.proactive_prune_min_result_chars` (default 8000, at least 200) and
  `engine.compression.proactive_prune_min_reclaim_tokens` (default 4096), each an `integer`
  (additive, ADR-0098): the proactive prune of old tool results between compactions.

## C9 0.14.0
- Keys `engine.spill_result_chars` (default 100000), `engine.spill_mcp_result_chars` (default
  50000), `engine.spill_step_chars` (default 200000) and `engine.spill_preview_chars` (default
  1500), each an `integer` above zero (additive, ADR-0016 section 3): the thresholds of saving
  tool results too large for the context to files under `engine.terminal_output`.

## C9 0.13.0
- Keys `night.judge_max_usd` (an `integer` or `string`, a decimal, default `"0.5"`) and
  `night.judge_batch` (an `integer`, 1 to 100, default 25) of the night's stage d (additive,
  ADR-0096). Description of `garden.edge.reconcile_min_cosine`: no longer read; the daemon accepts
  it with one stderr line and the next release removes it.

## C9 0.12.0
- Key `engine.trace_file` (additive, a `string`): the debug trace of the engine's turns, one
  JSON object per line (ADR-0092). Unset, the engine writes no trace.

## C9 0.11.0
- Key `garden.schedule.verify_interval` (additive): an `integer`, seconds between two content
  checks of the encoder engine's weight file by `ulei-garden-embed verify`, the first at start;
  default 86400 (ADR-0087 section 8). Description of `garden.embedder.enabled`: a helper that
  refuses a corrupted weight file of the encoder engine, or a store whose last check of that
  file failed, starts the daemon lexical-only with `dense` down until a check passes; every
  other helper that does not get ready still stops the start (amends ADR-0047 section 2).

## C9 0.10.0
- Keys `telegram.guest_gate_url` and `telegram.guest_gate_token_file` (additive, each a
  `string`, both or neither): the guest gate that gets the owner's protocol updates before the
  ingress (ADR-0083). Unset, `ulei-tg` calls no gate.

## C9 0.9.1
- Description of `night.seed_batch`: default 20 instead of 50, so a batch's answer fits
  `night.max_tokens` (ADR-0078 amendment).

## C9 0.9.0
- Section `night` of `ulei-engine night` (additive, ADR-0078): `route`, `state`, `sources`,
  `separator` and `roles` (each a `string`; `sources` and `roles` comma-separated), `max_usd`,
  `price_input`, `price_output`, `price_cache_read` and `price_cache_write` (decimals, an
  `integer` or a `string`), `max_prompt_tokens`, `max_tokens`, `timeout`, `seed_batch` and
  `message_chars` (each an `integer`).

## C9 0.8.0
- Section `hive_mcp` of `ulei-hive-mcp` (additive, ADR-0071): `listen`, `token_file`,
  `hive_command`, `hive_config` and `actor` (each a `string`), `timeout` (an `integer`, seconds,
  default 120) and `hold` (a `boolean`, default false).

## C9 0.7.0
- Section `connectors` of `ulei-connectors` (additive): `connectors.dir`, `connectors.state`,
  `connectors.log` and `connectors.run_dir` (each a `string`), `connectors.enabled` (a `string`,
  comma-separated connector names) and `connectors.sync_every` (an `integer`, seconds, default
  900), beside the item section `connectors.<name>` with the owner's records `key_file`,
  `allow`, `read` and `write` (each a `string`, the last three comma-separated), `network`
  (`enum` `direct`) and `landlock` (`enum` `off`); no item takes the name of a key of the
  section (ADR-0056 sections 2 and 5.5). A section may hold keys and an item section at once.

## C9 0.6.0
- Section `memory` (additive) with the keys `memory.archive` (a `string`, the SQLite file of the
  archive) and `memory.socket` (a `string`, the C10 socket), both required by
  `ulei-memory serve`, which also reads `engine.c6_socket` to pull the dialogue (ADR-0051).

## C9 0.5.0
- Keys `engine.skills_index` (a switch, default off: the system prompt carries the skills
  index only when it is on) and `engine.task_board_file` (a `string`, the file the
  task-delegation meta-skill of the core names), and the item section `engine.core.<id>` with
  `file` (a `string`, the file whose text replaces the shipped text of the safeguard or
  meta-skill `<id>`) and `enabled` (a switch, default on), all additive; the engine refuses an
  id it does not ship (ADR-0054).

## C9 0.4.0
- Key `engine.hardline_malformed_mode` (additive): a `string` with the `enum` `warn` and `block`,
  what the engine's hardline floor does with a `terminal` command whose grep pattern operands do
  not parse; `warn` writes a warning line to stderr and matches the hardline patterns on crude
  variants too, `block` refuses the command; default `warn` (ADR-0016 section 14).

## C9 0.3.0
- Key `engine.prompt_cache` (additive): a `string` with the `enum` `auto_1h`, `auto` and `off`,
  the C4G cache mode of the engine's turn, compaction and `no-ask-guard` classifier requests;
  `off` sends none; default `auto_1h` (ADR-0020 section 5). A `string` key may list its values
  in `enum`, and the binary reading it checks the value (ADR-0041).

## C9 0.2.2
- Description of `garden.api.pointer_min_lexical`: the default `"8.0"`, set on the synthetic
  gold set over the lexical index with stems and transliteration (ADR-0047 section 4).

## C9 0.2.1
- Descriptions of `garden.api.pointer_min_cosine` and `garden.api.pointer_min_lexical`: their
  ranges and the defaults `"0.3"` and `"4.6"` set on the synthetic gold set (ADR-0047
  section 4).

## C9 0.2.0
- The closed section `garden` of `ulei-garden serve` (additive, ADR-0047 section 4) with its
  closed subsections `garden.edge`, `garden.api`, `garden.embedder`, `garden.ttl` (one key per
  stored C7 `TtlKind`, none for `never_cache`) and `garden.schedule`.

## C9 0.1.0
- Draft catalogue of `ulei.toml` (ADR-0040): the sections `inbox`, `engine` (with
  `engine.routes.<alias>` and `engine.mcp.<name>`), `qb`, `telegram` and `security`, every
  key with its kind, every section closed, no key for a secret value. `cargo xtask
  gen-contracts` writes the key catalogue `c9::KEYS` and no types; the fixtures and
  `docs/ulei.example.toml` are TOML.

## C10 0.6.0
- The forest (additive, ADR-0079): `x-methods` `forest_put`, `forest_search` and
  `forest_forget`. `ForestPutRequest` (`source`, `session`, `text` of at most 4,000 characters,
  optional `from` and `to`, 1 to 1,000 `links` each a `ForestLink` of an entry's `seq` and item
  `id`, and the `Producer`: the night run's `run` and the model `route`) answered by
  `ForestPutResponse` (`id`, a `ForestId`; `status` `stored` or `duplicate`; `replaced`, the
  records of the same session sharing a link that the put superseded). `ForestSearchRequest`
  (`q`, `source`, `since`, `until` over the record's span, `limit` 1 to 20, default 10) answered
  by `ForestSearchResponse` with `ForestHit`s (the record, a `snippet()`, its `put_at`, producer
  and its `links` as `ForestLinked` with each entry's `external_id`); superseded and forgotten
  records are not found; a page ends before 786,432 bytes of body. `ForestForgetRequest` (`ids`,
  `reason`, `provenance`, `undo`) answered by `ForestForgetResponse` with one `ForestForgotten`
  per id. `Health` gains optional `forest`, the count of current records. `ErrorCode` names the
  new `not_found` cases; no code is added.

## C10 0.5.0
- `x-methods` gains `list` (additive, ADR-0078): `ListRequest` with `source`, `after` (a `seq`,
  default 0), `limit` (1 to 500, default 100) and `text_chars` (1 to 16,384, default 4,000),
  answered by `ListResponse` with `entries`, each `Listed` (`seq`, `id`, `external_id`, `who`,
  `at`, `kind`, `put_at`, the head of the item's `text` and `text_truncated`), by `seq`, and
  `more`. A page ends early before 786,432 bytes of body. `seq` is the entry's place in the
  order the archive stored the source's entries, given once and never reused.

## C10 0.4.1
- Descriptions name the ADR of the parts as ADR-0076, its number after a clash; no change of
  the schema's shape.

## C10 0.4.0
- Originals over the 1 MiB body go in parts (additive, ADR-0076): `x-methods` `put_begin`
  (`PutBeginRequest`: an item's fields with `len` and `id` instead of the bytes; answered by
  `PutBeginResponse` with an `upload` to fill or a settled `status`), `put_part`
  (`PutPartRequest`: `upload`, `index` from 0, 1 to 524,288 bytes as `bytes_b64`; answered by
  `PutPartResponse`) and `put_end` (`PutEndRequest`; the SHA-256 and length are checked, then
  `PutResponse`). Of a `put_begin` text the first 262,144 bytes are indexed; an upload expires
  3,600 s after its last request. `ReadRequest` gains optional `offset` and `length` (at most
  524,288) and `ReadResponse` optional `offset` for a range; an original put in parts is read by
  range only, a whole read of it is `too_large`. `ErrorCode` names the new cases; no code is
  added.

## C10 0.3.0
- `Hit` gains optional `text` and `text_truncated` (additive, ADR-0051 section 2): the first
  1,200 characters of the text the putter gave for the index, and whether the text is longer.

## C10 0.2.0
- `Health` gains optional `skipped` (additive, ADR-0051 section 3): every `Skipped` reference
  (`source`, `external_id`, `len`, `skipped_at` required; `at`) a pull kept for a record the
  engine served as C6 `RawSkipped`, oldest first, without a cap.

## C10 0.1.0
- Draft archive served by `ulei-memory serve` (ADR-0051 section 2): `x-methods` `put`,
  `search`, `read`, `delete`, `sync` and `health` over HTTP/1.1 on a unix socket, one request
  per connection, request bodies at most 1 MiB; an item is identified by the lowercase hex
  SHA-256 of its original bytes (`ItemId`) and named by one `Entry` per `(source, external_id)`;
  `put` answers `stored` or `duplicate`, `search` answers hits with their matching entries and
  an FTS5 snippet and whether the dialogue pull succeeded (`synced`), `delete` answers its
  audit row `Deletion`; one error body `Error` with `ErrorCode`.

## C11 0.2.0
- `RunRecord` gains optional `connect_ports` (additive, ADR-0056 section 5.5): under
  `network = "direct"` the TCP ports Landlock let the run connect to, the ports of
  `source.addresses` and `allow`; absent when its connect ports were not limited (no `direct`,
  Landlock below ABI 4 or `landlock = "off"`).

## C11 0.1.0
- Draft source connector (ADR-0056 section 2): the manifest `connector.json` (`Manifest`: a
  `name` other than `dialogue`, `version`, `contract`, `transport` `stdio` or `mcp`, `command`,
  `schedule.every` 60 to 604800 s, `timeout`, `source.addresses`, `key`; no isolation field);
  `Request`; `Item`, the fields of C10 `put` without `source`; the stdio `Line` (`item`,
  `checkpoint`, `done`, `error`) of at most 1 MiB plus 4 KiB (`x-stdio`) and the MCP tool
  `ulei_pull` answering a `Page` (`x-mcp`); `Error` with `ErrorCode`; the broker's
  `BrokerRequest` and `BrokerReply`; the run log line `RunRecord` with `Grants`, which keeps
  every `too_large` id.
