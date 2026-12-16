# ADR-0022: Engine turn origin and the turn-reminder policy

Status: accepted
Date: 2026-11-18
Affects: crates/engine

## Context

The owner's profile plugin `turn-reminder` returns a fixed text from its `pre_llm_call` hook
on the turns of the main platform in a session without a parent. The reference core
(`THIRD_PARTY_NOTICES.md#ref-agent`, pinned 76f6ba3) appends the contexts of that hook to the
API copy of the current user message (`agent/turn_context.py` `build_turn_context`,
`compose_user_api_content`); the stored message and the system prompt stay as they are. The
engine ports this behaviour. Policies that act only on a top-level owner turn of the main
channel need to know where a turn's input comes from, before the C6 server exists.

## Decision

### 1. Turn origin

- `ulei-engine run` takes `--channel NAME`, the channel the prompt came on, and `--event`, which
  marks the prompt as an event (a schedule, a system notice, another agent) instead of the
  owner's message. Without `--event` the prompt is the owner's; without `--channel` it has no
  channel.
- The setting `engine.main_channel` (`ULEI_ENGINE_MAIN_CHANNEL`) names the main channel. Unset,
  no turn qualifies. This and `engine.turn_reminder_file` are keys of the required `ulei.toml`,
  read through `ulei_contracts::config` (ADR-0040); each variable wins over its key.
- A turn is a top-level owner turn (`policy::Origin::TopLevelOwner`) when the owner's prompt
  comes on the main channel in a session without a parent. Sessions have no parent until
  session lineage exists, so every current session is top-level; the parent check joins
  `Origin::of` with lineage. An event or a sub-session never qualifies.
- The loop takes the origin as `Agent::origin` and hands it to the policy chain. The C6 server
  maps its turn request onto the same `Sender` and channel inputs of `Origin::of`.

### 2. turn-reminder

- `engine.turn_reminder_file` (`ULEI_ENGINE_TURN_REMINDER_FILE`) names a UTF-8 file. Set, the
  policy is on and the file is read once when the turn is built, before the journal opens; its
  bytes are the text for the whole turn, as the plugin's text is a constant of its loaded
  module. A missing or unreadable file fails the turn with an error naming the setting.
  Unset, the default (ADR-0054 section 4), the policy is off and no file is read. An empty file is off, as an empty text is in the
  plugin. The engine carries no text of its own.
- `Policy::turn_context` is the `pre_llm_call` context. When the turn's input is a user
  message, the chain asks every policy once before the first step, skips empty contexts and
  joins the others in chain order with `\n\n`, as `build_turn_context` joins the hook results.
  `TurnReminder` gives its text on a `TopLevelOwner` turn and nothing otherwise.
- The joined context is the tail of every request of the turn, the summary request and the
  requests after an `on_stop` continue included: one user message of one text block after the
  request's last message, byte for byte the same on every step. An empty context sends no
  tail. The input, tool results, images and steers stay in the messages before it. qb's
  breakpoint on the user message before the last one (ADR-0020) then sits on the last block
  before the tail, so each request reuses the cached prefix of the previous one and only the
  tail is written again. The journal row of the input and the stored system prompt are the
  bytes of a run with the policy off, and no later request carries an earlier turn's context.
- A step whose request does not end in a user message is not sent: the turn ends `failed`
  with one line naming the step, never with the context placed elsewhere.
- With the debug trace on (ADR-0092), each request's messages before the tail are compared
  with those of the session's previous request in the process by their SHA-256. When they do
  not start with them, one `prefix_break` line names the `request_id`, the `cause`
  (`compaction` or `prune` that replaced the history since, `model_switch` for another route,
  `context` for a previous turn whose input carried images the journal does not keep, `other`),
  `expected` (true for `compaction` and `prune`) and both message counts. Without a trace the
  check does nothing.

### 3. Differences from the reference

| Behaviour | Upstream | Why |
|---|---|---|
| The context is appended to the API copy of the current user message, and that composed copy is persisted as the `api_content` sidecar of the user row and replayed on later turns | `agent/turn_context.py` `compose_user_api_content`, `substitute_api_content`; `agent/conversation_loop.py` | The context is a tail message of its own, never stored or replayed, so the journal does not change with the policy on and the history every later request replays is the one the earlier requests sent before their tail. The provider prompt-cache prefix grows with the conversation; only the tail, about 120 tokens, is sent uncached on each request. |
| Memory-provider prefetch and the gateway's per-turn notes ride the same append | `agent/turn_context.py` `compose_user_api_content`, `consume_gateway_turn_context_notes` | The engine has no external memory provider and no gateway notes; the policies' contexts are the only source. |
| An oversized hook context is spilled to a file | `agent/turn_context.py` `build_turn_context`, `tools/hook_output_spill.py` | The only context is the owner's configured text; a spill would hide it from the model. |
| The scope is a platform constant of the plugin and the agent's parent session id; the plugin is switched off by disabling it or by an empty constant | profile plugin `turn-reminder` `on_pre_llm_call`, `register` | The scope is the origin rule of section 1; the switch is the setting, and the text comes from the configured file. |
| A failing hook is logged and skipped | `agent/turn_context.py` `build_turn_context` | The text is read when the turn starts, so a missing or unreadable file fails the turn naming the setting, never a silent off; the engine has no log. |

## Consequences

- The no-ask-guard policy scopes on the same `Origin` and needs no further run input.
- The C6 server builds `Origin::of` from its own fields; the CLI flags stay for the one-turn run.
- With the policy on, each request pays the uncached tokens of the tail and nothing more.
