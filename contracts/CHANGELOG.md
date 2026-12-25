# Contracts changelog

Semantic versioning per contract (ADR-0005). A breaking change (removed field, definition,
enum value or operation; a field becoming required; a type or validation keyword changing;
`additionalProperties` becoming `false`; an `allOf`, `anyOf`, `oneOf`, `not`, `if`, `then`,
`else`, `dependentRequired` or `dependentSchemas` added or changed) needs a major bump (minor while `0.x`), an entry
here and an ADR with `Affects: contract:<id>`. `cargo xtask contracts --base <rev>` enforces it.

## C11 0.5.1
- Descriptions of `Item`, `RunRecord.conflict` and `RunRecord.conflict_ids`: the runner puts an item
  with `at` that C10 refuses `409 conflict` once more under `<external_id>#<at>`, so a later version
  of a record is stored beside the first, and `conflict` counts only the items of which no version
  could be stored (ADR-0056 section 3). Description only: no definition, field or validation keyword
  changes.

## C12 1.4.0
- A plugin's day names its goal (additive, ADR-0187). `DayCell` gains the optional `goal`, a
  `DayGoal`: the bounds `min` and `max`, at least one of them, in the layer's unit and rounded as
  the day's `value` is, and the `text` the owner reads (1 to 32 characters). It is the goal in
  force on that day, given on a day without data too and absent when none was in force. A plugin
  that sends it needs a host of 1.4.0: declare `contract = "1.4.0"`. The descriptions of
  `PluginClass`, `ComponentType`, `ViewKind` and `Tone` name the dashboard's one look and its page
  Plugins. No existing field changes meaning. Fixtures `Days.goals`, `DayGoal.range`,
  `DayGoal.no_bound`, `DayGoal.missing_text`, `DayGoal.empty_text`, `DayGoal.long_text` and
  `DayCell.goal_number`.
## C9 0.39.0
- `[night]` gains the optional integer `summary_min_facts` (additive, ADR-0078 section 2): the facts
  a person who is neither the owner nor marked important needs before the night's stage g writes a
  summary of them, 1 to 100, 5 when absent. `max_usd` and `weekly_share` bound stage g too, inside
  the same budget as stages a and c. Fixture `root.night_full`.

## C7 0.28.0
- New methods `summary_take` and `summary_done` (additive, ADR-0199 section 7). `SummaryTakeRequest`
  (`min_facts`, the optional `limit`, at most 100, and `skip`) is answered by `SummaryTakeResponse`:
  a page of `SummaryPerson` of at most 512 KiB (names, `owner`, the `facts` a summary may rest on,
  `facts_cut` and the opaque `basis`) and `more`. `SummaryDoneRequest` (`model`, `prompt_version`
  and 1 to 100 `items` of `SummaryWritten`: `entity`, `basis` and the `statements`, each a
  `SummaryStatement` of `text` and `facts`) is answered by `SummaryDoneResponse`: per item a
  `SummaryOutcome` and, when refused, the `SummaryRefusal`. Both are the owner's alone. `Person` and
  `PersonResponse` gain the optional `summary`, a `PersonSummary` (`statements`, `written_at`,
  `model`, `prompt_version`), absent while a fact it cites no longer stands. No existing field
  changes meaning. Fixtures `PersonResponse.summary`, `PeopleResponse.summary`,
  `SummaryTakeRequest.first`, `SummaryTakeRequest.skipping`, `SummaryTakeResponse.one`,
  `SummaryTakeResponse.none`, `SummaryDoneRequest.one`, `SummaryDoneRequest.refusable`,
  `SummaryDoneResponse.mixed`, `SummaryTakeRequest.missing_min_facts`,
  `SummaryTakeRequest.limit_over`, `SummaryTakeRequest.extra_view`, `SummaryPerson.missing_basis`,
  `SummaryDoneRequest.no_items`, `SummaryDoneRequest.missing_prompt_version`,
  `SummaryDoneRequest.extra_view`, `SummaryStatement.missing_facts`,
  `SummaryDoneItem.unknown_reason` and `PersonSummary.no_statements`.

## C7 0.27.0
- New methods `split` and `split_undo` (additive, ADR-0178 section 10). `SplitRequest` (`entity`,
  1 to 1000 `facts`, `into`, `asked_by`, the optional `reason`) moves facts of an entity to the one
  `SplitInto` names by exactly one of `entity` and `name` (with the optional `aliases`, a new entity
  of the same kind) and is answered by `SplitResponse`: `split_id`, `into`, the new ids `facts` and
  `referring`, the entities whose attributes name the entity split. `SplitUndoRequest` (`split_id`)
  is answered by `SplitUndoResponse`: `split_id`, `entity`, `into`, `gone` and the `facts` written
  back. Both are the owner's alone. No existing method or definition changes, but for the text of
  `ErrorCode`. Fixtures `SplitRequest.new_person`, `SplitRequest.existing`, `SplitResponse.referred`,
  `SplitUndoRequest.one`, `SplitUndoResponse.gone`, `SplitUndoResponse.kept`,
  `SplitRequest.no_facts`, `SplitRequest.missing_asked_by`, `SplitRequest.entity_and_name`,
  `SplitRequest.no_target`, `SplitRequest.extra_view`, `SplitResponse.missing_referring`,
  `SplitUndoRequest.missing_split` and `SplitUndoResponse.missing_gone`.

## C7 0.26.0
- New methods `person` and `person_facts` (additive, ADR-0199). `PersonRequest` (`entity`) is
  answered by `PersonResponse`: names, `owner`, `important`, the counts `current`, `past` and
  `upcoming`, one `PersonAttribute` for each attribute with a current fact (`fact`, `stated_at`,
  `unconfirmed`, the ids of the `others`) and the open `contradictions` as `DigestItem`, at most
  512 KiB, with a `_cut` flag for each list. `PersonFactsRequest` (`entity`, `part` of `FactsPart`,
  the optional `limit`, at most 200, and `offset`) is answered by `PersonFactsResponse`: a page of
  `Fact` of at most 512 KiB, the `total` of the part and `more`. Both are the owner's alone. No
  existing method or definition changes. Fixtures `PersonRequest.one`, `PersonResponse.owner`,
  `PersonResponse.bare`, `PersonFactsRequest.part`, `PersonFactsRequest.page`,
  `PersonFactsResponse.one`, `PersonFactsResponse.empty`, `PersonRequest.missing_entity`,
  `PersonRequest.extra_view`, `PersonFactsRequest.unknown_part`, `PersonFactsRequest.limit_over`,
  `PersonFactsRequest.extra_view`, `PersonAttribute.missing_stated_at` and
  `PersonResponse.negative_past`.

## C7 0.25.0
- `merge_done` merges a pair of two kinds (additive, ADR-0178 section 3). `MergeJudged` gains the
  optional `into_kind`, the `EntityKind` of the entity that stays: with it a pair of two kinds
  judged `same` merges into that entity; without it such a pair stays `invalid_request`, and so is
  an `into_kind` that neither entity has or that would merge the owner's entity away. A pair of two
  kinds the store cannot merge is `refused` with `why`. `MergeChange` gains the optional
  `into_kind`, the kind of the surviving entity when it is not `kind`. No existing field changes
  meaning. Fixtures `MergeDoneRequest.two_kinds`, `MergeReviewResponse.two_kinds` and
  `MergeJudged.unknown_into_kind`.

## C7 0.24.0
- New methods `people` and `person_important` (additive, ADR-0178 section 10). `PeopleRequest`
  (the optional `q`, `limit`, at most 200, and `offset`) is answered by `PeopleResponse`: a page of
  `Person` (`entity`, `name`, `aliases`, `facts`, the optional `last_fact_at`, `important`,
  `owner`) of at most 512 KiB, the `total` of matching people and `more`.
  `PersonImportantRequest` (`entity`, `important`) sets or clears the owner's mark and is answered
  by `PersonImportantResponse`, the live entity and its mark. Both are the owner's alone, like
  every method but `search` and `pointers`. No existing method or definition changes. Fixtures
  `PeopleRequest.empty`, `PeopleRequest.page`, `PeopleResponse.two`, `PeopleResponse.empty`,
  `PersonImportantRequest.set`, `PersonImportantResponse.cleared`, `PeopleRequest.limit_over`,
  `PeopleRequest.extra_view`, `Person.negative_facts` and
  `PersonImportantRequest.missing_important`.
## C4 0.4.1
- Transcribed again at the qb release pin pasekahq/quota-balancer@3aaedaf (qb 0.6.0). Descriptions
  only: `run_id` of `PickRequest` is at most 128 bytes, and an `ok` `ReportRequest` by `login` that
  names a `model` clears that model's `model_unavailable` mark. C4G 1.5.0 is the same bytes.

## C9 0.38.0
- `[night]` gains the optional `weekly_share` (integer or decimal text, additive, ADR-0078
  section 6): the share of the weekly limit of the route's subscriptions that stages a and c spend
  in one run without `max_usd`, above 0 and at most 1; default `"0.05"`. A `max_usd` that is set
  still wins; without it 1 USD is the budget only when no limit is known. The night also reads
  `api.qbd_socket` and `api.qbd_bearer_file`. Fixture `root.night_full`.
- The descriptions of `[night]` `max_usd`, `judge_max_usd`, `sources`, `separator`, `roles`,
  `concurrency` and `person_min_facts` and of `[api]` `qbd_socket` and `qbd_bearer_file` say what
  the keys do.

## C9 0.37.1
- The descriptions of `[night]` `aims_max_calls` and `aims_max_usd` name their new defaults, 60
  and `"3"`, so one run of `paseka-aims` catches up two weeks of the owner's dialogue (about
  13,000 items, the amendment of 2026-12-19 to ADR-0189). No key, type or meaning changes.

## C9 0.37.0
- `[night]` gains `aims_max_calls` (integer) and `aims_max_usd` (integer or decimal text), both
  optional (additive, the amendment of 2026-12-19 to ADR-0189): the most model requests and USD
  of one run of the goals' run `paseka-aims`, which reads its new items batch by batch until it
  has read them all or meets either limit; defaults 10 and `"0.5"`. No existing key changes
  meaning. Fixture `root.night_aims_limits`.
## C12 1.3.0
- `Rights` gains the optional `operations` (additive, ADR-0194): names of operations of a built-in
  grant of the registry (`gmail.messages.list`, ...) the plugin's program may call through its
  run's broker as caller `plugin`, with the owner's credential the broker holds. The owner approves
  them by enabling the plugin; every other operation is refused. Fixtures `Rights.operations` and
  `Rights.operation_url`.

## C11 0.5.0
- `BrokerCall` gains the optional `body` (a JSON object, sent as `application/json`), `turn` and
  `confirm`; `BrokerCallReply` gains the optional `confirm` (additive, ADR-0194). `turn` and
  `confirm` are used only by the assistant's calls: a `gated` answer carries a one-time token,
  and the same call with that token from a later owner turn is sent once.
- New `AssistantCall` (`tool`, `args`, `turn`, optional `confirm`) and `AssistantReply`
  (`result` with the optional `untrusted`, or `error`): the engine's mail and calendar tools on
  the runner's socket `<connectors.run_dir>/assistant.sock`, one call per connection, which the
  runner makes as caller `assistant`. No existing message changes meaning. Fixtures
  `BrokerCall.draft_body`, `BrokerCall.confirmed_send`, `BrokerCallReply.gated_confirm`,
  `AssistantCall.send`, `AssistantReply.awaiting`, `AssistantReply.search`,
  `BrokerCall.short_confirm`, `BrokerCall.body_string`, `AssistantCall.no_turn` and
  `AssistantReply.empty`.

## C11 0.4.0
- Calls through the broker with the owner's credential (ADR-0191). A connector whose manifest's
  `key` names a grant of the registry (`google`) writes `BrokerCall` lines (`method`, `host`,
  `path` with its query, no credential, no body) on the broker socket; the broker answers each
  with a `BrokerCallReply`: `status` and `length`, followed by `length` bytes of the response
  body, or `error` (`BrokerCallError`: `not_declared`, `refused`, `gated`, `key_unreadable`,
  `auth_failed`, `source_unavailable`, `too_large`, `internal`) with `message`, and for `refused`
  and `gated` the `operation` and its `tag` (`OperationTag`: `read`, `write_self`,
  `act_external`). The registry declares the operations; the manifest is unchanged.
- `LineType` gains `too_large`, a line with `external_id` only (a new `allOf` branch of `Line`,
  which makes this a minor bump): an item the connector cannot deliver whole, which the runner
  counts `too_large` as an item over the line's cap. No existing message changes meaning.
  Fixtures `BrokerCall.list`, `BrokerCallReply.ok`, `BrokerCallReply.refused`, `Line.too_large`,
  `BrokerCall.extra_headers`, `BrokerCall.relative_path`, `BrokerCallReply.unknown_error` and
  `Line.too_large_with_text`.

## C9 0.36.0
- `[connectors.<name>]` gains the optional string `secrets` (additive, ADR-0056 section 5.4):
  comma-separated stash secret names that make up the key the manifest's `key` names, instead
  of `key_file`. The runner writes them into a key env-file of each run, mode 0600, one line
  `NAME=` plus the value as a JSON string, passes its path as C11 `Request.key_file` and removes
  it when the run ends; a secret the stash lacks or cannot open refuses the run with code
  `key_unreadable`. Setting both keys refuses the run. No existing key changes meaning.
  Fixtures `root.connectors_secrets` and `root.connectors_secrets_list`.

## C11 0.3.1
- Description of `Manifest.key`: the owner's `connectors.<name>.secrets` can make up the key
  instead of `key_file` (ADR-0056 section 5.4). Description only: no definition, field or
  validation keyword changes.
## C7 0.23.0
- New method `dated` (additive, ADR-0190): `DatedRequest` (`from` and `to`, days `YYYY-MM-DD`,
  at most 62) answered by `DatedResponse` (`items`, at most 500, and the optional `truncated`).
  A `DatedItem` is one current fact on one day: `day`, `kind` (`DatedKind`: `event`, a fact of an
  `event` entity whose `valid_from` is a date its source gave ahead of the day, after it was
  observed; `birthday`, each anniversary of a
  person's `birthday` given as a date), `entity`, `name`, `fact`, `text` (cut to 240 characters) and, of a birthday, the
  `year` of its date. Reads only; the owner's alone, like every method but `search` and
  `pointers`. No existing method or definition changes. Fixtures `DatedRequest.week`,
  `DatedResponse.two`, `DatedResponse.empty`, `DatedRequest.missing_to`,
  `DatedRequest.extra_view`, `DatedRequest.bad_day` and `DatedItem.unknown_kind`.

## C12 1.2.0
- A plugin's days for the dashboard's calendar (additive, ADR-0187). `Manifest` gains the
  optional `[days]` (`DaysDecl`, the `tool` of a `read` tool). The host calls it with `from`,
  `to` and `today` (at most 42 days) and passes its `Days` answer unchanged: `from`, `to` and up
  to 8 `DayLayer`s, each an `id` (`food`, `steps`, `sleep`, `weight`, `money`, `goals`,
  `important` or the plugin's own), `label`, `unit`, one `DayCell` per day (`day`, `state`, the
  optional `value`, `text` and up to 3 `lines`) and the optional `total` of the finished days
  (`DayTotal`: `sum`, `average`, their `_text`, `met` and `judged`). `DayState` is `met`,
  `missed`, `no_data` or `open` (recorded but not judged). A plugin declaring `[days]` needs a
  host of 1.2.0: declare `contract = "1.2.0"`. No existing field changes meaning. Fixtures
  `DaysDecl.food`, `Days.week`, `Days.empty`, `DayCell.bad_state`, `DayCell.four_lines` and
  `DayLayer.bad_id`.

## C6 0.25.0
- New method `day_summary` (additive, ADR-0188): `DaySummaryRequest` (`day`, a `Day`
  `YYYY-MM-DD`, and `generate`) answered by `DaySummaryAnswer` (`day`, `state` a
  `DaySummaryState` of `ready`, `pending`, `missing` or `failed`, the optional `summary` and
  `reason`). A `DaySummary` is the prose `text` (at most 1,200 characters), up to 12 `events`
  (`DayEvent`: an optional `time` `HH:MM`, `text` and a `DayEventSource` of a `DaySourceKind`,
  `mail`, `chat`, `plugin` or `other`, with an optional `label`), up to 8 `people`
  (`DayPerson`: `name` and an optional `note`), the `sources` it was written from, `generated_at`
  and the optional `model`. No existing method or definition changes. Fixtures
  `DaySummaryRequest.generate`, `DaySummaryAnswer.ready`, `DaySummaryAnswer.pending`,
  `DaySummaryAnswer.failed`, `DaySummary.empty_day`, `DaySummaryRequest.missing_generate`,
  `DaySummaryRequest.bad_day`, `DaySummaryAnswer.unknown_state`, `DayEvent.bad_time`,
  `DayEventSource.unknown_kind` and `DaySummary.too_many_people`.

## C9 0.35.0
- `[night]` gains the optional integer `person_min_facts` (additive, ADR-0186 section 8): the
  facts about a person stage c holds when `sources` is `*` before the person gets a card in the
  garden, unless a fact marks the person close to the owner; 1 to 100, default 3. No existing
  key changes meaning.

## C9 0.34.0
- `[night]` gains the optional integer `concurrency` (additive, ADR-0186 section 7): the
  extraction calls stage c keeps in flight at once when `sources` is `*`, each on a group of its
  own, all spending from the one `max_usd`; 1 to 16, default 4. No existing key changes meaning.

## C10 0.8.0
- The archive names its sources and the length of each entry's text (additive, ADR-0186, the
  night's queue): new operation `sources` (`SourcesRequest`, no
  arguments, answered by `SourcesResponse` with a `SourceStats` per source: `source`, `entries`,
  `last_seq`), so the night finds every source of the archive rather than a configured list; and
  `ListRequest.lengths`, which has each `Listed` of the page carry `text_len`, the characters of
  its item's whole text, so an inventory weighs an entry without reading it whole. Fixtures
  `ListRequest.lengths`, `ListResponse.lengths`, `SourcesRequest.empty`,
  `SourcesResponse.two`, `SourcesRequest.extra_source`, `SourceStats.missing_last_seq`,
  `Listed.negative_text_len` and `ListRequest.lengths_not_boolean`.
The entries go back to the versions v0.1.0-alpha.9 shipped, the compatibility baseline (ADR-0173).
Older ones: `git show v0.1.0-alpha.9:contracts/CHANGELOG.md`.

## C4G 1.5.0
- Vendored again byte for byte at the release pin pasekahq/quota-balancer@bfd6c17 (qb 0.5.0)
  with qb's version (ADR-0038). Additive: a `stop` `StreamEvent` may carry the optional
  `refusal_category`, the vendor's category of a `refusal` (an open set), and `model`, the model
  the vendor says answered, possibly a dated snapshot; `maxProperties` rises from 2 to 4, a
  `stop` allows only `type`, `reason` and those two, and every other event keeps at most 2
  properties. The engine takes both into C6 `ProviderSignals`. Fixtures
  `StreamEvent.stop_refusal_category_model` and `StreamEvent.model_on_text_delta`. C4 0.4.0 is
  unchanged but for the commit it names: `crates/qb-proto/src/lib.rs` is the same at both
  commits.

## C6 0.24.0
- `TurnReport` and the `end` `TurnEvent` gain the optional `signals`, a `ProviderSignals`
  (additive, ADR-0031 section 3): what the model provider did instead of a normal answer, as data
  for the channel to render. `refusal` (`Refusal`, an optional vendor `category`) when the turn's
  last step stopped with reason `refusal`, its `outcome` unchanged; `model_switch` (`ModelSwitch`:
  `requested`, the model the gateway lists for the route alias, and `answered`, the model that
  answered the last step) when the two differ after removing a trailing `-YYYYMMDD` from either;
  a route without a listed model never has one. A turn without a signal has no `signals` and
  serializes as before. Fixtures `TurnReport.refusal`, `TurnEvent.end_model_switch`,
  `ProviderSignals.refusal_and_switch`, `ProviderSignals.empty`, `ProviderSignals.extra_reason`,
  `ModelSwitch.without_answered` and `Refusal.empty_category`.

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

## C9 0.33.1
- Description of `engine.detach_after`: the default is 90 s, not 30 (ADR-0140 section 1), so a
  turn that ends within a minute answers inline. Description only: the key and its type are
  unchanged.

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

## C12 0.4.2
- Additive (ADR-0129, amendment of 2026-12-06): `PluginEntry` gains the optional `declined`, true
  when the owner turned the plugin off or declined the agent's offer to turn it on. A `toggle`
  with `enabled` false from any client records it, the agent's `plugin_disable` among them, also
  for a plugin that is already off; a `toggle` with `enabled` true clears it. The agent does not
  offer a declined plugin again.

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
## C8 0.13.0
- `Detached` (additive, ADR-0140 sections 3 and 9): the record of one detached turn, written with
  its background session at the detach (`turn`, `session`, `parent_turn`, `card`, `since`), given
  the end of its last run (`ended`, `outcome`, `answer`, `line`, `step`, `last_tool`) and cleared of
  it when the turn runs again. A record without an `outcome` when the engine starts ends `lost`: its
  background session gets the turn's request and the fixed lost text as one turn. The journal keeps
  it in table `detached` of schema version 12; a version 11 journal migrates with no record.

## C1 1.9.0
- `Kind` gains `goal_nudge` (additive, ADR-0143 section 8): the core's lone evening goal nudge,
  off by default (core setting `goal_nudges_lone_message`). The plugin host publishes it at most
  once a logical day, three hours before the quiet window, only when the owner wrote nothing since
  the window ended, no nudge was used that day, nudges are not paused, a gap passes the filters of
  section 3 and the evening summary is not within 90 minutes; id `core:goals:<day>`, payload a JSON
  object with `source` `core`, the logical `day`, `lang` and `items` as in a C12 `GoalOffer`, and
  no `tone` (ADR-0143, amendment of the tone). The inbox gives it a policy of its own: one short
  message in the agent's usual voice, or `NO_REPLY_DONE`.

## C4 0.4.0
- Transcribed again at the qb release pin pasekahq/quota-balancer@9147270 (qb 0.3.0, additive):
  `AdminLoginsReset` gains the optional `quota`, which also clears the `exhausted`,
  `rate_limited` and dead-model marks and the window readings of the logins;
  `LoginReset.cleared` is described to match. Fixture `AdminLoginsReset.quota`.

## C4G 1.0.0 at pasekahq/quota-balancer@9147270 (qb 0.3.0)
- Vendored again byte for byte at the release pin; qb keeps the version 1.0.0 (ADR-0038).
  Additive: the same optional `quota` of `AdminLoginsReset` and the description of
  `LoginReset.cleared`. The engine calls neither.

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

## C3 0.1.1
## C5 0.1.1
## C7 0.14.1
## C10 0.7.0
## C11 0.3.0
- The core is named `paseka` (ADR-0113). Every schema id is `https://paseka.invalid/contracts/<file>`;
  C9 is the file `c9-paseka-toml.schema.json`, its title `paseka.toml`, and it describes
  `paseka.toml` with the example `docs/paseka.example.toml`; the vendoring marker of C4 and C5 is
  `x-paseka-vendored`; the MCP tool of a C11 connector is `paseka_pull`; the media type of the
  archive's dialogue items in C10 is `application/vnd.paseka.c4g-message+json`; descriptions name
  the binaries `paseka-*` and the CLI `paseka`. No definition, field or validation keyword changes.
