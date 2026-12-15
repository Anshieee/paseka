# ADR-0025: Engine context compressor

Status: accepted
Date: 2026-11-18
Affects: crates/engine
Amended by: ADR-0110 (a route without `context_length` takes the default window of the model qb pins to it); the amendment of 2026-12-15 in section 4 (a session over the threshold is compacted while idle in `serve`; a turn compacts between its steps only from the emergency limit).
Amended by: ADR-0168 (the rough token estimate is calibrated on the engine's own requests and
charges thinking), ADR-0179 (old tail output is replaced by pointers, and the summary's template),
ADR-0098 (the pruning pass over old tool output before compaction).
Takes over: ADR-0098, ADR-0110, ADR-0168 (the last section).

## Context

The reference compacts a long session in `agent/context_compressor.py`
`ContextCompressor.compress`, triggered in `agent/conversation_loop.py` before an API call whose
prompt reached `threshold_tokens` and after a context-overflow error. Its default path (`tail_mode` `legacy`) prunes old tool output,
keeps a head and a token-budget tail, summarizes the middle with a structured template through
`_generate_summary`, updates an earlier summary on the next compaction, and falls back to
`_build_static_fallback_summary` when the summary call fails. The engine reaches models only
through qb (ADR-0009) and stores sessions in C8 (ADR-0014), whose `compact` replaces the live
set in place.

## Decision

`crates/engine/src/compress.rs` and `compress/text.rs` port that default path and the trigger
state (`_compute_threshold_tokens`, `update_from_response`, `should_compress` with the cooldown
and anti-thrash guards). `Compressor::compact` compresses the stored live set of a session and
stores the result with `Journal::compact`; `Compressor::compress` compresses messages in memory.
A `Compressor` holds the state of the session it is bound to (`bind`); binding another session
drops that state.

`crates/engine/src/agent.rs` ports the triggers of a turn:

- Before every step, the prompt tokens of the last step's C8 usage (input plus cache read and
  write) are compared with the turn's limit between steps (`Compaction::between_steps`): the
  emergency limit `Window::emergency_tokens`, halfway from the route's threshold to its context
  length, and the threshold itself once the turn writes a detached turn's background session
  (section 4). At or above it, and with no cooldown or anti-thrash guard holding, the turn's
  conversation is compacted and the step sends the compacted set. At the start of a turn the
  last stored step gives the usage, unless the live set ends in a compaction row written after
  it. Without a reading a rough count of the request is used; right after a compaction none.
- A step answered `context_too_long` compacts the conversation and, when the compaction dropped a
  message or cut 5 % of the rough tokens, waits 2 s and sends the step again under the next
  request id. A second `context_too_long` ends the turn with
  `Context length exceeded: max compression attempts (1) reached.`; a compaction without
  progress ends it with `Context length exceeded (N tokens). Cannot compress further.`
  (`Ended::ContextExhausted`, one stderr line and exit 1 from `ulei-engine run`).
- Both triggers share one compaction per turn (`MAX_COMPRESSION_ATTEMPTS`). The first step usage
  after a completed compaction whose prompt tokens are above 0 and under the turn's limit between
  steps in the window in use (the configured one, else the 256,000 overflow window) gives the
  turn its compaction back; a rough estimate never does. A retried step's own answer comes before any
  such usage, so one overflow still gets one retry. A compaction resets
  the empty-reply and dropped-call recovery of the turn. The turn context is kept out of the
  compressed messages and appended again to the input when the compacted set keeps it.

Between compactions a step after tool calls may prune old tool results without a model turn
(`prune_tool_results_only`, ADR-0098); a kept prune is stored as a compaction's set is.

A compaction inside a turn is stored by that turn's `Journal::append` in one transaction: the
live set, the turn's input and its messages before the compaction are archived
(`active=0, compacted=1`), and the compacted set and the later messages follow as the live set.
Every row and step carries the turn's number, so request ids keep their
`s<session>-t<turn>-<step>` numbers and `seq` stays contiguous; a compaction inside the first
turn needs no stored turn.

### 1. Message rows

The reference works on OpenAI-shaped rows where each tool result is its own `tool` message. A
C4G user message carrying `tool_result` blocks becomes one row per result, followed by a user
row with the message's other blocks, if any; the rows join back into C4G messages after the
compaction. Every count of the reference (`protect_first_n`, the tail floors, the turn-pair and
tool-group alignment) acts on these rows.

### 2. Settings

| Key | Default | Reference | Value source |
|---|---|---|---|
| `engine.compression.route` | `compact` | `call_llm(task="compression")` on the auxiliary model | port map R2 |
| `engine.compression.timeout` | 450 s | `auxiliary.compression.timeout` | profile value; the reference code resolves it from that key |
| `engine.compression.protect_last_n` | 20 | `protect_last_n=20` | code default, equal to the profile |
| `engine.compression.target_ratio` | 0.2, clamped to 0.10..0.80 | `summary_target_ratio=0.20` | code default, equal to the profile |
| none | 3 | `protect_first_n=3` | code default |
| `engine.compression.threshold` | 0.3 | `compression.threshold`; code default 0.50 | profile value |
| `engine.compression.threshold_tokens` | 300000; 0 sets no cap | `compression.threshold_tokens`; code default none | profile value |
| `engine.compression.proactive_prune_*` | 120000, 8000, 4096 | `compression.proactive_prune_*` of `prune_tool_results_only` | ADR-0098 |
| `engine.routes.<alias>.context_length` | none: no compaction before a step | `model.context_length`, else model metadata, else `DEFAULT_FALLBACK_CONTEXT` 256,000 | C4G routes report no window |
| `engine.routes.<alias>.max_tokens` | 16384, the engine's bound of one step | `model.max_tokens`, `None` reserving nothing | C4G requires `max_tokens`; the reserve is what the step requests |
| none | 64,000 floor, 0.85 of a window the floor fills, 0.75 below 512K | `MINIMUM_CONTEXT_LENGTH`, `_MIN_CTX_TRIGGER_RATIO`, `_SMALL_CTX_WINDOW_LIMIT`, `_SMALL_CTX_THRESHOLD_PERCENT` | code default |
| none | 300 s | `_ANTI_THRASH_RECOVERY_SECONDS` | code default |
| none | 1 | `max_compression_attempts=3` | DoD d1 of the sprint: one compaction and one retry |
| none | 2 s | `time.sleep(2)` before the overflow retry | code default |
| none | 256,000 | `DEFAULT_FALLBACK_CONTEXT` | code default; sizes an overflow compaction of a route with no window |

The keys are read from the required `ulei.toml` through `ulei_contracts::config` (ADR-0040).
A route's settings live in the section `[engine.routes.<alias>]`; the environment variable is
`ULEI_ENGINE_ROUTES_<ALIAS>_<FIELD>` with every character other than a letter or digit as `_`.
Each variable, `ULEI_ENGINE_COMPRESSION_*` included, wins over its key.

C4G requires `max_tokens`; the summary turn carries the engine's bound of one model turn, never
the summary budget, which stays prompt guidance (`Target ~N tokens`) as in the reference.

### 3. Differences from the reference

| Upstream function | Reference | Engine | Why |
|---|---|---|---|
| `_generate_summary` | `call_llm(task="compression")` on the auxiliary model, with `summary_model`, a retry on the main model (`_fallback_to_main_for_compression`) and provider resolution | one tool-less C4G turn on the configured alias, no system prompt, no session key | Models only through qb (ADR-0009, port map R1, R2); qb owns fallbacks. |
| `_generate_summary` | `aux_interrupt_protection` shields the summary call from an interrupt | the interrupt cancels the turn at qb; the compaction then changes nothing, as on `AuxiliaryExplicitCancellation` | Port map R4: an emergency cancel stops whatever runs. |
| `_generate_summary`, `_is_summary_access_or_quota_error`, `_is_connection_error` | a failed call is classified by the provider exception's type, HTTP status and text | the C4G end of the turn is mapped: `auth` is the access failure (abort, 60 s); `quota_exhausted` is the access or quota failure and, as its 429 is in `_is_timeout`, a timeout (abort, timeout ladder); `unavailable`, no vendor of the route answered, takes the generic path (fallback naming the error, 60 s); the 600 s rung of `_SUMMARY_FAILURE_COOLDOWN_SECONDS` is for a missing provider configuration, which no C4G class reports, so it has no producer and is not ported; `overloaded` is the rate limit (fallback, timeout ladder); the turn deadline is a timeout and a connection failure (abort, timeout ladder); a failed connection or a stream that ends without a terminal event is a connection failure (abort, 30 s); a malformed answer is the JSON error (fallback, 30 s); anything else falls back with 60 s. The error text is still read for the reference's timeout and connection markers | C4G reports a failure class instead of a vendor exception; qb's class is authoritative and its HTTP status informative. |
| `_generate_summary` | the empty-content error names `provider` and `model` | names `provider=qb` and the route alias | The engine knows only the alias. |
| `_summarize_tool_result` | branches for every reference tool | branches for the engine's tools and the generic line | Only the engine's tools exist. |
| `_prune_old_tool_results`, `_summarize_tool_result`, `_generate_summary`, `_build_static_fallback_summary` | ghost-skill defense: just-loaded `skill_view` results spared, `[SKILL_PRUNED: ...]` markers written and re-injected | not ported; the template keeps its `## Pruned Skills` section | Skill-view pruning markers are outside the ported default path of this module. |
| `_prune_old_tool_results` pass 1 | duplicates found by the first 12 hex digits of an MD5 | duplicates found by equal content | Same result without a hash dependency. |
| `_truncate_tool_call_args_json` | each string over 200 characters in the arguments of an old call over 500 becomes its first 200 characters and `...[truncated]` | each such string becomes `[argument elided by context compression: N characters]`, N its length, with none of its text; the call and its id stay | The placeholder carries no text of the original, so a call the model re-emits from the history cannot pass a cut string on; `hive_create` refuses both forms (ADR-0071 section 5). |
| `_estimate_msg_budget_tokens`, `estimate_messages_tokens_rough` | the content plus the Python `repr` of each tool call or of the message; reasoning fields charged | the content plus the JSON of each `tool_use` block, or the JSON of the C4G message; `thinking` blocks not charged | C4G messages have no OpenAI shape; `thinking` is an opaque vendor payload. `estimate_tokens_rough` and its CJK rule are ported as they are. |
| `_strip_historical_media`, the image branches of the prune, serialize and estimate helpers | image parts replaced or counted | not ported | No engine message carries an image. |
| `compress` | summary rows flagged with `_compressed_summary` and `_compressed_summary_has_user_turn` | no flags; summaries are recognized by their content and the provenance by the no-user sentinel | C8 stores C4G messages only, as the reference's session store drops the flags. |
| `_strip_summary_prefix` | also strips `_HISTORICAL_SUMMARY_PREFIXES` | strips the current and the legacy prefix | No journal holds a handoff of an older build. |
| `_is_synthetic_compression_user_turn` | knows the continuation texts, the step-limit request, the loop's nudges and the todo and background-process markers | knows the continuation texts, the step-limit request, the engine's two nudges and the background-process prefix | The other texts have no engine source. |
| `compress` phase 4 | appends a compaction note to a system message at index 0 | not reached | The system prompt is stored apart from the live set (ADR-0014), as on the reference's automatic path. |
| `compress` | the no-op branches return the pruned list and count an ineffective compaction | nothing is stored and the caller gets `Skip`; no counter | A skip changes no message; the anti-thrash guard counts the compactions whose next real prompt stayed over the threshold, as `update_from_response` does. |
| `compress` | feasibility skip after an ineffective compaction (`_FEASIBILITY_SKIP_MIDDLE_FRACTION`) | not ported | It reads the counter above. |
| `compress` | `_prune_stale_reasoning_replay` | not ported | No C4G block carries replayed reasoning items. |
| `_generate_summary` | the memory provider section | not ported | The engine has no memory provider; the reference default passes none. |
| `_record_compression_failure_cooldown`, `get_active_compression_failure_cooldown`, `_persist_ineffective_compression_count`, `_persist_fallback_compression_streak` | the cooldown and the anti-thrash counters persisted in the session store | kept in the `Compressor` of the session; `ulei-engine run` runs one turn per process, so they last one turn | C8 has no column for them. |
| `conversation_loop.py` context overflow | up to `max_compression_attempts` (3) compactions per turn, shared with the pre-API and post-tool gates and re-armed by `_should_rearm_compression_budget` when the first real prompt count after a completed compaction is under the threshold | one (`MAX_COMPRESSION_ATTEMPTS`), re-armed the same way, and the text names it: `Context length exceeded: max compression attempts (1) reached.` | DoD d1 of the sprint: `context_too_long` compacts once and retries once, a second one ends the turn with one line. |
| `conversation_loop.py` pre-API gate, post-tool gate, `turn_context.py` prologue preflight | the pre-API and prologue gates compare a rough request estimate, deferred to real usage by `should_defer_preflight_to_real_usage`; the post-tool gate compares `last_prompt_tokens` | one gate before every step on the last step's usage, a rough count of the request only without a reading | DoD d1 of the sprint: the threshold is read from the last step's C8 usage. |
| `conversation_loop.py` pre-API gate, post-tool gate | a turn compacts before an API call whose prompt reached the threshold | an attached turn compacts between its steps only from the emergency limit; `serve` compacts a session over the threshold while it is idle (section 4) | Owner direction: the owner's answer never waits for a compaction below an emergency. |
| `get_model_context_length` | an unknown window resolves to `DEFAULT_FALLBACK_CONTEXT` (256,000) and compacts at its threshold | a route without `context_length` runs no compaction before a step; an overflow compaction sizes its tail and summary by 256,000 | C4G routes report no window; a guessed one would compact a small route too late or a large one too early. |
| `conversation_loop.py` context overflow | `get_context_length_from_provider_error` lowers the window, `parse_available_output_tokens_from_error` and `is_output_cap_error` lower `max_tokens` or fail fast | not ported | `context_too_long` is a C4G class without the provider's text or limits. |
| `conversation_loop.py`, `conversation_compression.py` | the compression lock and its refunded attempts, `_should_skip_model_call_for_reference_handoff`, the status messages | not ported | One engine process runs one turn of a session; the engine has no status channel. |
| `_compress_context` | refuses a compressed transcript whose rough tokens grew, after `salvage_grown_transcript`, and counts an ineffective compaction | not ported | The growth it catches comes from the todo refresh and user-turn anchoring that run after `compress`; the engine adds nothing after it. |

### 4. Compaction of an idle session (amendment of 2026-12-15)

In `paseka-engine serve` an owner's answer never waits for a threshold compaction:

- An attached turn compacts between its steps only when the prompt reached the emergency limit,
  halfway from the threshold to the route's context length: strictly between the two, so a turn
  over the threshold answers without a summary turn and one about to overflow still compacts
  before the vendor refuses it. A `context_too_long` answer compacts and retries as above.
- A turn whose last step's prompt reached the threshold, on a route with a window, and that ended
  attached, hands its lane an idle compaction (`serve::IdleCompaction`). Once the session ran no
  turn and queued none for the delay of `compress::idle_compaction_delay`, the lane compacts the
  live set of the turn's journal session through `Runner::compact_idle` and stores it with
  `Journal::compact`. The delay is the prompt cache's lifetime of `engine.prompt_cache` (`auto`
  5 minutes, `auto_1h` 1 hour) less `compress::IDLE_COMPACTION_MARGIN`, 90 s, longer than the
  summary turn of a long session takes, so the summary finishes while the cache still holds the
  session and the owner's next turn starts on the short history; with `off` there is no cache to
  wait for and the compaction starts as the session goes idle.
- A turn that starts in the session meanwhile, an owner turn or an inbox turn alike, fires the
  compaction's interrupt and starts at once on the history as it was: the summary turn is
  cancelled at qb, and the compacted set is stored only under the lanes lock while the lane still
  holds that compaction, so no turn waits for it and two writers never touch one journal session.
  A drain abandons it the same way. One stderr line says whether it was stored, failed or was
  abandoned after its wait.
- A detached turn keeps compacting its background session between steps from the threshold, as
  before: no owner waits for its steps, and a background session has no idle lane of its own
  (ADR-0140, ADR-0149).
- `paseka-engine run` has no idle time: its turns compact between steps only from the emergency
  limit, and before the first step of the next turn when the last one ended at or above it.

## Consequences

- `ulei-engine run` compacts a long session on its own before a step and recovers one
  `context_too_long` per turn; a route needs `engine.routes.<alias>.context_length` for the
  first.
- The step's `max_tokens` is the route's `engine.routes.<alias>.max_tokens`, the reserve the
  threshold subtracts.
- A second compaction of a session that restarted in between finds the earlier summary in the
  live set and updates it, as one that never stopped does.

## Rules carried over from retired ADRs

The sections named below are those of the retired record, so an old reference still finds its rule.

### From ADR-0098: Engine proactive prune of old tool results

- Section 1, the prune between compactions: `Compressor::prune` ports `prune_tool_results_only`.
  The agent calls it before every step that did not compact, with or without a window, when the
  last message holds the results of the step's tool calls and the turn holds no prefill or nudge.
  It does nothing unless the prompt size the compaction gate reads is at least
  `proactive_prune_tokens` (0 never prunes), the conversation has more rows than `protect_last_n`
  plus the head and one, and the rough tokens of the rows reached the runway of the last prune.
- It runs the three passes of `_prune_old_tool_results` with a tail of `protect_last_n` rows by
  count, not by the token budget, and no pressure pass. It is kept only when a pass replaced a tool
  result (cut arguments alone do not count) and the rough tokens fell by at least
  `proactive_prune_min_reclaim_tokens`. A kept prune is stored with the turn as a compaction's set
  is, with the originals archived, and writes a `compaction` trace line with the trigger
  `proactive_prune`. It sends no model turn and resets none of the turn's recovery.
- Section 2, the runway: the rough tokens after the prune plus the most of the tokens it reclaimed,
  `proactive_prune_tokens` and `proactive_prune_min_reclaim_tokens`. A compaction clears it. It is
  stored as C8 `PruneRearm`, a row of the journal's `settings` table, in the transaction of the
  pruned set: `ulei-engine run` is one process per turn, and without a durable copy every turn
  would prune again and break the prompt cache from the oldest newly pruned message on.
- Section 3, the keys `engine.compression.proactive_prune_tokens` (120000),
  `proactive_prune_min_result_chars` (8000; at least 200, 0 is the default) and
  `proactive_prune_min_reclaim_tokens` (4096; 0 keeps any prune). The first is the owner's profile
  value, the other two the reference's defaults.
- Section 4, differences from the reference: no capability gate on the store and no kept original
  after a failed commit, since C8 stores the pruned set in the turn's transaction; no defence of
  just-loaded skill views, as in section 3 above; a switch of the model keeps the runway, which
  does not depend on the window; the prune comes before the next step, not after each tool batch,
  because the engine stores a turn once, at its end.

### From ADR-0110: The window of a route without a setting is the default of the model qb pins to it

- Decision 1, the window of a route (`crates/engine/src/window.rs`): the setting
  `engine.routes.<alias>.context_length`; else the default of the model the gateway pins to the
  alias, by the reference's static table and longest-key lookup; else no window, and the route
  compacts only after `context_too_long`.
- Decision 2: `serve` reads the routes once after it binds its socket and writes one stderr line
  with each alias, its window and the source of it. A turn reads them again only when that read
  failed; each C6 `set_route` replaces them with its own read. `run` reads them only for a route
  without the setting. A failed read never fails a turn: the setting alone decides.
- Decision 3: the table is the reference's at the pinned version without its nine keys that hold
  capitals, which a match against the lowercase id never reaches. A new model family gets a window
  when the table is ported again.
- Differences from the reference: no provider probes and no cache (models only through qb); an
  unmatched model gets no window instead of 256,000, since a guessed window compacts a small route
  too late or a large one too early; the model is the one qb pins, and a ladder route has none.
- A login whose vendor serves a smaller window than the table gives the model needs the setting on
  that host.

### From ADR-0168: The engine's rough token estimate is calibrated on its own requests and charges thinking

- Decision 1: `compress::estimate_tokens_rough` counts one token per CJK character, two per five
  ASCII characters and three per five other characters, rounded up, in place of the reference's one
  per four characters. Every caller (the tail walks, the rough request count without a reading, the
  no-progress check, the core's ceiling of ADR-0054 section 5) uses the same unit.
- Decision 2: the weight of a row in the tail walks is its content as the request escapes it, plus
  each `tool_use` and each `thinking` block as sent. A thinking block's JSON is its signature,
  about 0.4 tokens per character of it.
- Decision 3: the core's ceiling of ADR-0054 section 5 keeps its size, 1,536 ASCII characters,
  which is 615 tokens in this unit.
- Why this deviates from the reference: measured on 229 steps of real sessions, a token is 2.37
  ASCII characters and 1.70 of other scripts, and thinking blocks stay in every later request at
  their full size. With four characters a token the kept tail weighed twice its budget, and a
  session compacted again every seven minutes.
- The weights fit Claude's tokenizer on that mix; another vendor or plain English prose is
  overcounted by up to about a third, which only shortens the tail. Rejected: a real tokenizer (a
  model file and a dependency for a budget that tolerates 20 % error), and a lower `target_ratio`
  in a config, which hides the error for one mix and leaves thinking uncharged.
