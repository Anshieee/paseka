# ADR-0194: The assistant's and the plugins' calls through the connector broker, and the owner's one-time gate

Status: accepted
Date: 2026-12-19
Affects: crates/core, crates/engine, crates/stash, crates/connector-google, crates/connector-custom,
  contract:C11, contract:C12
Amends: ADR-0191 (sections 2, 3, 12 and 13: the call paths of the callers `assistant` and
  `plugin`, a call's body, and the Calendar and Gmail writes told apart by it)
Relates to: ADR-0056 (the runner `paseka-connectors serve`), ADR-0151 (a plugin run's broker),
ADR-0177 (a plugin's rights), ADR-0128 (the owner's stash), ADR-0103 (`Origin::TopLevelOwner`)

## Context

ADR-0191 put the owner's Google grant in the broker and gave every call a caller: `background`
reads, `assistant` reads and writes the owner's own data and acts outside only through the
owner's gate, `plugin` makes what the owner approved for it. Only `background` had a call path, so
"send an email" or "find the bank's letter" through paseka did not work (issue #1019). The owner
decided on 2026-12-19 that the two missing paths ship in the hotfix release together with the
release wiring of the Gmail and Calendar connectors (#1016).

## Decision

### 1. A call has a body

A write needs one: a draft is `{"message": {"raw": ...}}`, an event is its JSON. C11 0.5.0 gives
`BrokerCall` the optional JSON object `body`. The broker passes it to the holder, which sends it as
`Content-Type: application/json`; a call without one is sent without a body, as before. A call
line, newline included, is at most 4,096 B on a run without a grant and 1 MiB on a broker with
one; the holder reads lines of the broker up to the same 1 MiB.

### 2. The broker tells writes apart by their body

ADR-0191 section 13 left the Calendar writes matched by route alone. Before `decide`, the broker
now matches:

- `calendar.events.insert` as `calendar.events.invite` (`act_external`) unless the body has no
  non-empty `attendees` and the query has `sendUpdates=none`;
- `calendar.events.patch` as `calendar.events.notify` (`act_external`) unless the body has no
  `attendees` key and the query has `sendUpdates=none`;
- `gmail.messages.modify` as `gmail.messages.trash` (`act_external`) when its body's
  `addLabelIds` holds `TRASH` or `SPAM`.

So `write_self` is only what stays the owner's own: an event nobody else sees or is told about,
a draft, a label. The rule is the broker's and applies to every caller; a plugin approved for
`calendar.events.insert` cannot invite anyone with it.

The registry gains one `read` operation the assistant's labels need, `gmail.labels.list`
(`GET /gmail/v1/users/me/labels`).

### 3. The assistant's path

`paseka-connectors serve` listens on `<connectors.run_dir>/assistant.sock`, mode 0600, beside the
runs' broker sockets, for as long as it runs. Every connection on it calls as `assistant`: the
socket, not the line, sets the caller, and only the engine connects to it. Each connection is
served on its own thread with the C11 `BrokerCall` lines of ADR-0191 section 3, against the
registry entry `google` whose operations match. Its grant is the entry's stash secrets, the
client `GOOGLE_OAUTH_CLIENT` and the grant `GOOGLE_OAUTH_TOKEN`, read when the connection opens;
a missing one is `key_unreadable` at its first allowed call. The connection's holder starts at
its first allowed call and stops when it closes, so the access token lives at most one tool call.

The engine's tools reach it only over the wire (hard rule 1) and hold no secret, token or
holder. They are thin: one tool call is one connection with one C11 `AssistantCall` line (the
tool, its arguments, the turn as `<session>:<turn number>` and an optional `confirm`) and one
`AssistantReply` (a `result`, `untrusted` when it holds mail or calendar content, or an `error`).
The runner does the work: it builds the requests of the table below and sends them as
`BrokerCall` lines with the call's `turn` over a socket pair to the same broker code of ADR-0191
section 3 and its gate. So the engine, about 24 KB under its 4 MiB budget (ADR-0010), gains only
the tools' definitions, while `paseka-connectors`, at 1.1 MB of its 2.5 MiB, takes the rest. The
engine registers the tools for an owner's turn when `connectors.run_dir` is set: the mail tools
when `connectors.enabled` lists `gmail`, the calendar tools when it lists `calendar`.

| Tool | Operations |
|---|---|
| `mail_search` | `gmail.messages.list`, then `gmail.messages.get` with `format=metadata` |
| `mail_read` | `gmail.messages.get` with `format=full`, its plain text decoded |
| `mail_draft` | `gmail.drafts.create` |
| `mail_label` | `gmail.labels.list`, `gmail.labels.create` for a new label, `gmail.messages.modify` |
| `mail_send` | `gmail.messages.send`, gated |
| `mail_trash` | `gmail.messages.trash`, gated |
| `calendar_events` | `calendar.events.list` |
| `calendar_add` | `calendar.events.insert` without attendees and with `sendUpdates=none` |
| `calendar_delete` | `calendar.events.delete`, gated |

The runner builds a message deterministically (no `Date`, no `Message-ID`; Gmail adds them), so
the same arguments make the same call. These tools are an owner-designed addition, not a port.

### 4. The owner's one-time gate

For `assistant`, `decide` answers `gate` for `act_external`. The broker of the assistant's calls
then answers `gated` with `confirm`, a token of 128 random bits, and keeps the pending call: its
method, host, path, body and `turn`. The engine shows the model that nothing was sent and that it
must show the owner exactly what would go out and ask. A later call with `confirm` is sent once,
when all of these hold, and else answered `gated` again with a fresh token:

1. the token is pending and was issued at most 15 minutes ago;
2. the call's method, host, path and body are the pending call's, byte for byte;
3. its `turn` is not the turn that was gated: the owner has written since;
4. the engine sent it from a turn of `Origin::TopLevelOwner` (ADR-0103), the owner's own message
   on the main channel; the engine's tool refuses `confirm` on any other turn before it connects.

A token is removed when it is used, so one confirmation sends one call. At most 16 tokens are
pending; a seventeenth removes the oldest. The tokens live in the runner's memory only and end
with it. The model cannot confirm by itself within a turn, nor from an event, a schedule or
another channel, nor send anything other than what was gated.

### 5. The plugins' path

C12 1.3.0 gives `[rights]` the optional `operations`: names of operations of a built-in grant of
the registry, such as `gmail.messages.list`. The host checks them when the manifest loads: each
must be an operation the registry declares, all of one entry. The owner approves them by enabling
the plugin, as `network` and `secrets` (ADR-0177). A run that is not a relayed call gets a broker
socket when the plugin declares `network` or `operations`; with `operations`, that broker holds
the grant as caller `plugin` with exactly those names, and the entry's stash secrets, which never
reach the program. `decide` allows the listed operations and refuses every other one whatever its
tag; section 2 applies first, so a listed `calendar.events.insert` with attendees is
`calendar.events.invite` and refused unless that too is listed. The holder is
`paseka-connectors-https` beside `paseka-plugins`.

### 6. Tests

- `crates/core/src/connectors/policy.rs`: `decide` for every operation of the registry and each
  caller, against a written table of the expected answers.
- `crates/core/src/connectors/broker.rs`, end to end on the fake Google with the real holder
  code, each call on its own connection as the engine makes them: the assistant lists and reads
  a message and creates a draft whose body reaches the fake; its send without confirmation is
  `gated` and nothing reaches Google; the token is refused in the turn that was gated and for
  another body, sends the same message once in a later turn, is refused when used again and
  after its 15 minutes; a background caller's draft is `refused`; the body and query tell an own
  event, an invite, a notice and a trash apart, and a plugin approved for an own event cannot
  invite with it; a plugin makes only its approved operations and never sees the grant.
- `crates/core/src/plugins/rights.rs`: a manifest's `operations` name one grant of the registry.
- `crates/core/src/connectors/`: the tools of section 3 end to end on the fake Google through the
  assistant's socket code, the deterministic message, and a send that waits for the owner.
- `crates/engine/tests/connectors.rs`: the thin tools over a fake assistant socket, the call line
  of each turn, the untrusted frame, `confirm` refused outside a top-level owner turn before
  anything connects, and the tools offered for each enabled connector.
- The engine's evals gain the cases "send an email to X" and "find the bank's letter"
  (`crates/engine/tests/mail_eval.rs`, a real `paseka-engine serve` with the model replayed).

## Consequences

- The secretary sends mail, drafts, labels, reads and adds events through paseka as soon as the
  owner enabled the Gmail or Calendar connector; nothing new to grant.
- Mail to people, trash and deletion never go out without the owner's message after the
  assistant showed them, and one confirmation sends one thing.
- A plugin reaches Google only with the operations the owner enabled it with, and never holds
  the credential.
