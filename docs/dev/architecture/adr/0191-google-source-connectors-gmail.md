# ADR-0191: Connector rights per caller, enforced by the broker that holds the grant, and the Gmail source connector

Status: accepted
Date: 2026-12-17
Affects: crates/connector-google, crates/core, crates/https, crates/plugin-garmin, crates/stash,
  crates/channels, contract:C11, dep:paseka-contracts, dep:serde_json, dep:rustix, dep:listenfd,
  dep:paseka-https, dep:paseka-stash, dep:rustls, dep:webpki-roots, Cargo.toml, Cargo.lock,
  ci/budgets.sh, ci/connectors_run.py, .github/workflows/ci.yml
Relates to: ADR-0056 (C11, the runner, the broker of section 5.3 and the key of section 5.4),
ADR-0159 (the registry's `google` connector, sections 4 and 6), ADR-0160 (data connectors and
their `rights.secrets`), ADR-0189 (the core's goals, which read a connector's archive source,
section 10), ADR-0151 (the garmin plugin's HTTPS client over the broker), ADR-0072 (library
crates), ADR-0015 and ADR-0185 (rustls with aws-lc-rs and the bundled roots)

## Context

The core's goals read the owner's sources from the archive (ADR-0189 section 10), and Gmail is the
first source they need. The owner grants Google once on the dashboard (ADR-0159 section 6): the
stash holds the Web application client `GOOGLE_OAUTH_CLIENT` and the grant `GOOGLE_OAUTH_TOKEN`,
with the scope `gmail.modify` among others. That scope lets its holder read, label, draft, send,
trash and delete mail, and Google offers no narrower scope that keeps the assistant's own drafts
and labels.

The owner's decision:

> Connectors are universal. Rights are per caller, not per connector, and the broker that holds
> the secret enforces them.

So one connector serves every caller: a background run reads, the assistant later writes its own
data and asks the owner before it acts outside, a plugin gets what the owner approved for it. The
grant must never be in the hands of the code whose rights are limited.

## Decision

### 1. Operations and their tags

Every call to an external service is an operation, and every operation has one tag:

| Tag | Meaning | Examples |
|---|---|---|
| `read` | reads the owner's data | a message list, a message |
| `write_self` | writes data that stays the owner's own | a draft, a label, an own calendar event, a message's labels |
| `act_external` | reaches other people or cannot be undone | mail to people, a payment, trash, deletion |

The operations are declared in the core's registry entry of the connector
(`paseka_stash::connectors`, the `operations` of a `Service`), not in a manifest: the core is
compiled with them, so no connector, manifest or plugin can add, widen or retag one at run time. An
operation is a name, a tag, a method, a host and a path pattern whose `{id}` matches one segment of
`[A-Za-z0-9_-]+`. The `gmail` service of `google` declares:

| Operation | Tag | Method | Path on `gmail.googleapis.com` |
|---|---|---|---|
| `gmail.messages.list` | `read` | GET | `/gmail/v1/users/me/messages` |
| `gmail.messages.get` | `read` | GET | `/gmail/v1/users/me/messages/{id}` |
| `gmail.messages.modify` | `write_self` | POST | `/gmail/v1/users/me/messages/{id}/modify` |
| `gmail.drafts.create` | `write_self` | POST | `/gmail/v1/users/me/drafts` |
| `gmail.labels.create` | `write_self` | POST | `/gmail/v1/users/me/labels` |
| `gmail.messages.send` | `act_external` | POST | `/gmail/v1/users/me/messages/send` |
| `gmail.drafts.send` | `act_external` | POST | `/gmail/v1/users/me/drafts/send` |
| `gmail.messages.trash` | `act_external` | POST | `/gmail/v1/users/me/messages/{id}/trash` |
| `gmail.messages.delete` | `act_external` | DELETE | `/gmail/v1/users/me/messages/{id}` |
| `gmail.labels.delete` | `act_external` | DELETE | `/gmail/v1/users/me/labels/{id}` |

The write operations are declared so that the policy below covers them; no connector makes them
yet. The other services of the registry declare none, so every call to them is refused.

### 2. Callers and the one policy

A call has a caller, set by the code that starts the work, never by the connector:

- `background`: a scheduled source run, the goals run and the night gardener;
- `assistant`: the owner's assistant in a turn;
- `plugin`: a plugin, with the operations its manifest declares and the owner approved.

One function, `paseka_core::connectors::policy::decide(caller, operation)`, maps a caller and an
operation to `allow`, `refuse` or `gate`:

| Caller | `read` | `write_self` | `act_external` |
|---|---|---|---|
| background | allow | refuse | refuse |
| assistant | allow | allow | gate |
| plugin | allow if approved | allow if approved | allow if approved |

A plugin's verdict depends on the operation's name only: what it did not declare, or the owner did
not approve, is refused whatever its tag. `gate` is never `allow`: the call waits for the owner's
confirmation at the gate. Every call of the broker passes through `decide` before a byte is sent.
The scheduled runner (`paseka-connectors run` and `serve`) calls as `background`; the assistant's
and the plugins' call paths are built in their own changes.

### 3. The broker holds the grant

A connector whose manifest's `key` names a registry entry with an OAuth check (`google`) gets no
key file: `Request.key_file` is `null`, nothing is written into `run_dir`, and no secret is in the
unit, its environment, argv, stderr or the run record. The owner's `connectors.<name>.secrets`
names the grant's stash secrets as before; a `key_file` for such a key refuses the run with code
`owner_record`. Other connectors keep the key file of ADR-0056 section 5.4.

The runner reads the named secrets from the stash before the unit starts (a missing or unreadable
one refuses the run with `key_unreadable`) and gives them to the run's broker only. The broker
socket is fd 3 as before; besides `BrokerRequest` it now answers C11 `BrokerCall` lines:

1. The connector writes `{"method", "host", "path"}`, the path with its query, and no header or
   body: it never has a credential to add.
2. The broker matches the method, the host and the path without its query against the entry's
   operations. No match is `not_declared`, whoever calls, before anything is sent.
3. `decide` gives the caller's verdict: `refuse` answers `refused`, `gate` answers `gated`, both
   with the operation's name and tag.
4. An allowed call goes to the run's holder, `paseka-connectors-https`, which the broker starts
   at the first allowed call and stops when the run ends. The holder reads the grant's secrets
   once from its stdin, refreshes the access token at the entry's token endpoint with
   `paseka_stash::oauth::refresh_form` (one refresh serves every call of the run, which ends long
   before the token's hour), checks that the grant and the refreshed scope hold the service's
   scope, adds `Authorization: Bearer`, sends the request over TLS (`paseka-https`) and returns
   the status and the body.
5. The broker answers `{"status", "length"}` and the body's `length` bytes, at most 16 MiB, or
   `{"error", "message"}`.

The access token lives only in the holder's memory: it is never in a pipe to the connector, a
file, a log or the run record. The refresh token and the client secret pass once, from the runner
to the holder over a pipe.

A refusal answers one C11 `BrokerCallReply` line with a `BrokerCallError`:

| Error | When |
|---|---|
| `not_declared` | no declared operation matches, or the run has no grant |
| `refused` | the caller's policy refuses the operation |
| `gated` | the operation needs the owner's confirmation at the gate |
| `key_unreadable` | a secret of the grant is missing or is not a client or a grant |
| `auth_failed` | the token endpoint refused the grant, or the grant lacks the service's scope |
| `source_unavailable` | the refresh or the call failed in transport, HTTP 429 or a 5xx at the token endpoint |
| `too_large` | the response is over 16 MiB |
| `internal` | the holder cannot start or answers out of contract |

The message names the call (method, host and route without its query) or the missing secret's
name, never a secret or a token. The connector turns a refusal into its own C11 `error`, so a run
whose refresh is refused, whose grant lacks the scope or whose secret is missing ends in
`auth_failed` or `key_unreadable`, never in `ok`.

### 4. Why the TLS is in a separate binary

`paseka-connectors` keeps its 2,621,440 B budget (ADR-0056 section 8), and rustls with aws-lc-rs
and its roots is about 1.5 MB, as `paseka-web` shows (ADR-0185). So the matching and the policy
stay in `paseka-connectors`, and the grant, the refresh and the TLS are in its sibling
`paseka-connectors-https`, a binary of `paseka-core` that alone links `paseka-https`. The other
binaries of `paseka-core` link no TLS (ADR-0159 section 6); `ci/budgets.sh` checks that
`paseka-connectors` contains no rustls. `paseka-connectors-https` is at most 3,145,728 B and runs
only while a run with a grant runs; the engine links none of it.

### 5. The `gmail` manifest

```json
{
  "name": "gmail",
  "version": "0.0.1",
  "contract": "0.4.0",
  "transport": "stdio",
  "command": ["paseka-connector-gmail"],
  "schedule": {"every": 900},
  "source": {"addresses": []},
  "key": "google"
}
```

The owner's record: `[connectors.gmail] secrets = "GOOGLE_OAUTH_CLIENT,GOOGLE_OAUTH_TOKEN"`. The
connector opens no connection of its own, so `source.addresses` is empty and needs no `allow`.

### 6. The Gmail connector

The crate `crates/connector-google` (`paseka-connector-google`, class 2, contract C11) holds every
Google source connector: `broker` (the calls), `stdio` (the C11 lines), and the Gmail reader
`gmail` with its MIME reader `mime`. Its binary `paseka-connector-gmail` holds no key, refresh,
TLS or guard: every request is a `BrokerCall`. A run:

1. The `Request` line; a missing field or a `limit` of 0 is `bad_request`, an argument is
   `bad_request`.
2. The list, `gmail.messages.list`: `GET /gmail/v1/users/me/messages?maxResults=500&q=<search>
   [&pageToken=]`, newest first, page after page until the cursor's message or the last page.
   The search is `after:<cursor seconds - 1>`, or `newer_than:30d` on a first run.
3. Oldest first, at most `limit` of them, `gmail.messages.get` with `format=raw`, then the
   message's `item` line and a `checkpoint` at its cursor. The rest waits for the next run.
4. A message whose answer is over 16 MiB (`too_large` from the broker) is fetched again with
   `format=minimal` for its `internalDate`, and is a C11 `too_large` line with its id followed by
   a `checkpoint` at its cursor: the runner counts it as one `too_large` record, the run goes on,
   and the next run starts after it.
5. `done` with the last cursor, or without one when nothing was new.

A Gmail answer outside 2xx ends the run with `rate_limited` for HTTP 429 or Google's status
`RESOURCE_EXHAUSTED`, `auth_failed` for 401 and 403, `source_unavailable` otherwise; the message
names the call, the HTTP status and Google's status word only. A broker refusal keeps its code for
`auth_failed`, `key_unreadable` and `source_unavailable`, and is `internal` for `not_declared`,
`refused`, `gated` and `internal`, which a correct connector never meets. No error, stderr line or
run record carries a secret, the access token, Google's own message text or anything of a message.

The cursor is `<internalDate in ms>:<message id>` of the last message put or counted. A cut run
resumes after its last checkpoint: the next list stops at that message, so nothing is put twice,
and the archive's `(source, external_id)` drops a double if one comes. `after:` has a resolution of
a second, so the search starts a second early and the id comparison does the rest. A stored
cursor that is not `<ms>:<hex id>` is `bad_cursor`.

An item is:

| Field | Value |
|---|---|
| `external_id` | the message id |
| `at` | `internalDate` in seconds |
| `who` | the `From` header, its encoded words decoded |
| `kind` | `message/rfc822` |
| `text` | the subject, an empty line and the plain-text body: the first `text/plain` part that is not an attachment, quoted-printable or base64 decoded, UTF-8, US-ASCII or ISO-8859-1 to text; Gmail's `snippet` when the message has no such part |
| `bytes_b64` | the original message as Gmail's `raw` gives it |

### 7. C11 0.4.0

An additive minor: `BrokerCall`, `BrokerCallReply`, `BrokerCallError` and `OperationTag` for the
calls of section 3, and the `LineType` `too_large` with its `external_id` only, which the runner
maps to its existing `too_large` record. `contracts/CHANGELOG.md` lists them. Enums are plain
strings; no tagged union.

### 8. What is shared

- **The HTTPS client** is the library crate `crates/https` (`paseka-https`, class `lib`, users
  `paseka-core` and `paseka-plugin-garmin`): the `Https` trait, the `Client` over a `Dial` with
  its kept-alive connection, the request head and the response parser (`Content-Length` and
  chunked), and the rustls configuration. The library opens no socket (ADR-0072): the holder's
  `Dial` resolves the host on port 443, refuses a loopback, private or otherwise local address as
  the broker does (ADR-0056 section 5.3), connects and hands the socket to `paseka_https::tls`;
  the garmin plugin's `Dial` gets its socket from the plugin host's broker.
- **The token refresh** uses `paseka-stash`: the registry entry `google` (host, token path,
  service scopes and operations, secret names), `oauth::Client`, `oauth::Grant` and
  `oauth::refresh_form`, which `paseka-channels`' connector check builds with too.
- **Copied:** the `listenfd` take of fd 3 from `connector-test`, since modules never link each
  other; the C11 wire fixes its shape. The standard base64 is the crate's own short module.

### 9. The test switch

The feature `connectors-loopback-http` of `paseka-core`, off in every release build, makes
`paseka-connectors-https` read `PASEKA_CONNECTORS_HTTPS_LOOPBACK=127.0.0.1:PORT` and send every
call there as plain HTTP, so `ci/connectors_run.py` drives a real run against a fake Google. The
holder inherits it from the runner's environment, never from the connector's unit. The unit tests
run the holder's `serve` in process against the same loopback fake.

### 10. Budgets

`paseka-connector-gmail` and `paseka-connectors-https`, static musl release binaries, are each at
most 3,145,728 B (3 MiB); `paseka-connectors` keeps its limits. Section `paseka-connector-gmail` of
`ci/budgets.sh` measures both in job `budgets-1`. A run and its holder have no RSS or wake-up row:
neither is resident, and the unit's `MemoryMax` bounds the connector (ADR-0056 section 8).

### 11. Tests

- `crates/core/src/connectors/broker.rs` with a fake token server and a fake Google API on
  loopback: a background read reaches the API with the injected token and the connector's
  answers never hold it; background `write_self` and `act_external` calls are refused before the
  holder starts; the assistant's `write_self` passes and its `act_external` is `gated`; an
  undeclared call is refused for every caller; a refused refresh ends the call in `auth_failed`.
- `crates/core/src/connectors/policy.rs`: the table of section 2 for all three callers.
- `crates/core/src/connectors/holder.rs`: one refresh serves every call, an answer over the cap is
  `too_large` and the next call still answers, a grant without the scope or a missing secret and
  a refused refresh answer without a request.
- `crates/connector-google/tests/gmail.rs` drives the binary over C11 stdio against a fake Gmail
  behind a fake broker on fd 3: list pages, item fields, a rerun, the `limit` bound with a resumed
  run, a message over the cap followed by a normal one, broker refusals and Gmail statuses.
- `ci/connectors_run.py broker` (job `systemd-units (connectors)`) runs the binary under the
  runner in a real `systemd-run --user` unit with Landlock and a synthetic stash: the request's
  `key_file` is `null`, no key file is in `run_dir`, no secret is in the connector's request or
  environment, and each read reaches the fake Google with the access token.

### 12. Not in this change

The write operations themselves, the assistant's and the plugins' call paths, the Calendar
connector, and release and install wiring (`ci/release.sh` packing the binaries and the
manifest, `deploy/install.sh --connector gmail`) follow in their own changes. Connectors whose
key is not a grant of the registry keep the key file of ADR-0056 section 5.4.

## Consequences

- The owner turns Gmail on with `enabled` and `[connectors.gmail] secrets`, once the release
  carries the connector; no new consent and no new secret.
- No connector code, scheduled or not, holds the owner's Google credential; a defect in a
  connector can make at most the calls its caller may make.
- A new external call is a new operation in the registry, with its tag, reviewed in the core.
- Calendar adds a binary and its reader to `paseka-connector-google` and its operations to the
  registry, and reuses the broker, the holder and `paseka-https` unchanged.
