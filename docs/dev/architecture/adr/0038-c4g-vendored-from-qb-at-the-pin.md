# ADR-0038: C4G vendored from qb at the pin, C4 at the same pin (C4G 1.5.0, C4 0.4.0)

Status: accepted
Date: 2026-11-21
Affects: contract:C4G, contract:C4, lock:qb, crates/engine
Takes over: ADR-0003, ADR-0011, ADR-0039 (the last section).

## Context

ADR-0011 drafted C4G, the qb model gateway, until qb publishes the gateway contract, and its
section 3 says how the draft is replaced. qb now publishes it as `docs/openapi-gateway.json`,
with its prose contract in `docs/api.md`. ADR-0003 pins qb in `ecosystem.lock` and vendors its
`/v1` API as C4; one change bumps the pin together with every contract vendored from it.

Reference: there is no reference. The gateway contract is qb's own and is not ported from the
reference agent (`THIRD_PARTY_NOTICES.md#ref-agent`); the port map
(kept outside this repository) has no entry for it.

## Decision

### 1. Pin

`ecosystem.lock` `[products.qb]` pins `repo = "https://github.com/pasekahq/quota-balancer"` at
`commit = "bfd6c1752b1ed2493467986baf16e354441f701f"`, the commit of qb's release tag `v0.5.0`
(`version = "0.5.0"`). The vendored sources at that commit:

| File at the pin | Vendored as | sha256 |
|---|---|---|
| `docs/openapi-gateway.json` | C4G, byte for byte | `ba648cf34cbcb3069f5255ae04989d71a3f0208f2a238450311bd84360aee0a1` |
| `docs/api.md` | prose contract of C4G and C4 | `ce6de71fa4698a72be83f3da4d07000ba90f793c33c544456a6941f306d0ccb3` |
| `crates/qb-proto/src/lib.rs` | C4, transcribed | `2ee883723a00a8a468be40070f4500580cde501e49cdbf7bb56ae7208359a39e` |

The entry lists both contracts it vendors: `contracts = ["C4", "C4G"]` and `vendored` with
their two files. `artifact` is the release's static `qb-x86_64-unknown-linux-musl` and `sha256`
its line of the release's `SHA256SUMS`
(`806051ffbf5d60e63128daede941774a34af7eb3a0d6f81e5c3f6a5cc3a1855a`): the job of section 6
tests that binary, and a host installs only it, after `sha256sum -c`, and never a version below
the one it runs (`docs/dev/runbooks/engine-live-smoke.md` step 2). A pin without an artifact (a
commit between releases) is built from source by the job.

### 2. C4G

- The id stays `C4G` and the generated module stays `ulei_contracts::generated::c4g`. qb titles
  the document "qb model gateway (C4)", but ulei's `C4` is qbd's `/v1` API, so the gateway keeps
  its own id.
- `contracts/c4g-qb-gateway.openapi.json` is qb's `docs/openapi-gateway.json` at the pin, byte
  for byte; the draft's content is gone. `contracts/index.json` marks it `vendored`, with qb's
  version `1.5.0` and the pin as `source`.
- The fixtures in `contracts/fixtures/c4g` follow the vendored form. Draft-only content is
  rewritten: route states that send `degraded` or name a vendor for a ladder route, a
  `quota_exhausted` end that is not retryable, an image by `path` (part of the shape, refused by
  qb), and vendor names that are not qb vendor names. They add the classes `no_route` and
  `cancelled`, `system` messages, a `native` tool, a nullable `backup`, and responses with a field
  the contract does not declare.
- The changes against the draft are the rows "take qb" of the reconciliation of C4G 0.1.0 with
  qb (board issue `issue:82473f499a25815f897f`). The engine effects N7, N13 and I2 of that
  reconciliation are not part of this change.

### 3. Codegen

- A generated struct denies unknown fields exactly where its schema says
  `additionalProperties: false`. The vendored C4G closes its requests (`TurnRequest`,
  `Message`, `Block`, `Tool`, `NativeTool`, `CancelRequest` and the admin requests) and
  `StreamEvent`, and leaves its responses open, so `RouteInfo`, `Thinking`, `ToolCall`,
  `Usage`, `Error`, `Attempt`, `RouteStatus`, `RoutesAnswer` and `CancelAnswer` parse with a
  field qb adds later. The codegen adds no rule of its own over a vendored file.
- A required property typed `[<type>, "null"]` becomes `Option<type>` that serializes `null`;
  an optional nullable property is a generation error.
- A fixture case named `extra_*` carries a field its definition does not declare. The
  generated fixture test parses a valid one and checks that it serializes back without that
  field and with every other, and checks that an invalid one is refused by its type.

### 4. C4 at the pin

qb publishes no OpenAPI file for qbd's `/v1` API, so C4 stays a transcription of
`crates/qb-proto/src/lib.rs` and `docs/api.md` at the pin. Its version is ulei's: each new
transcription raises it under the rules of ADR-0005, and C4 0.4.0 is the transcription at the
pin of section 1.

### 5. Engine

- Every `ErrorClass` of the vendored contract parses. A `no_route` or `no_login_for_tag` end,
  as an `error` event or as a non-200 body, ends the turn `failed` with a line naming the class
  and is never sent again. The engine sends no `tag`.
- A `stop` event's non-empty `refusal_category`, cut to the 128 characters of C6, becomes the
  `Refusal.category` of a turn that ended on a `refusal`, and its non-empty `model` is the model
  that answered the step, else the `route` event's model (`provider_signals`). The client
  refuses either field on another event type as a wrong payload.
- The compaction maps every class explicitly: `auth`, `quota_exhausted` and `overloaded` keep
  their causes, and `unavailable`, `bad_request`, `context_too_long`, `cancelled`, `no_route`
  and `no_login_for_tag` are "other", so a new class of a later pin fails the build until it is
  mapped.
- Every fake gateway of the Rust tests answers in the vendored form only, from the generated
  types: `cancel` answers `{"cancelled": true}` for a running turn, whose held-open stream then
  ends with a `cancelled` error event, and 404 `bad_request` otherwise, an unknown path 404
  `bad_request`. The engine's fake builds an error of a class with qb's `retryable` for it:
  true for `quota_exhausted`, `overloaded` and `unavailable`.

### 6. Contract test against the pinned qb

- The CI job `qb-contract` reads `[products.qb]` from `ecosystem.lock`. With an `artifact` it
  downloads that release binary and checks its `sha256`, and builds nothing. Without one it
  fetches `commit` from GitHub and builds `qb` as qb's acceptance lane does: its own release
  profile, static for `x86_64-unknown-linux-musl`. The binary is cached under the key
  `qb-<commit>-x86_64-unknown-linux-musl`, so a run on an unchanged pin neither fetches nor
  builds qb. The job runs on every pull request and push, beside the other jobs.
- `crates/engine/tests/qb_contract.rs` starts `qbd` and `qb gateway` of the binary named by
  `ULEI_QB_BIN` on sockets in a fresh temporary directory, with synthetic logins, keys and
  paths. qbd has `login-1` of `vendor-a` and `login-2` of `vendor-b`; the gateway holds both as
  Anthropic API keys with `base_url = "http://127.0.0.1:443"`, sets `max_request_bytes` to
  65536, and serves `chat`, a pin of `vendor-a`, and `chain`, a chain of one step on
  `vendor-b`. A fake vendor on 127.0.0.1:443 answers in the Messages API wire form: event
  streams, error bodies and rate-limit headers. Port 443 is the only one the gateway's sandbox
  connects to, so the job sets `net.ipv4.ip_unprivileged_port_start=443`.
- The qb cases are ignored in the ordinary test run; the job runs them with `--ignored`. A
  missing binary, or one that does not start, fails them.
- The cases drive the engine's `gateway::Client` and assert what it yields. A text turn and a
  tool-call turn: the events, the `route` of `login-1`, the usage, the stop reason, and tool ids
  and input unchanged in both directions. A cancel through `CancelHandle::cancel`: the stream
  ends `Cancelled`, qb answers `cancelled: true` or 404 within `CANCEL_TIMEOUT`, and the vendor
  sees its request closed. A second turn while `max_turns = 1` runs one: it waits in qb's queue
  without reaching the vendor and streams to its `stop` once the first is cancelled. And these
  failures, each with qb's class, `retryable`,
  `retry_after` and `resets_at`:

| Class | Induced by | The engine sees |
|---|---|---|
| `quota_exhausted` | the vendor's 429 with unified status `rejected` and a reset | `error` event, retryable, `resets_at` the reset |
| `auth` | the vendor's 401 `authentication_error` | `error` event, not retryable |
| `no_route` | the next turn, with the only login of the route dead | `error` event, not retryable |
| `context_too_long` | the vendor's 400 "prompt is too long" | `error` event, not retryable |
| `overloaded` | the vendor's 529 with `retry-after: 5` on `chat` | `error` event, retryable, no `retry_after`: the re-pick that avoids the vendor finds none |
| `overloaded` | the same on `chain` | `error` event, retryable, `retry_after` 5 |
| `unavailable` | the vendor's 500 with an HTML body | `error` event, retryable |
| `cancelled` | `POST /v1/model/cancel` from outside the engine's client | `error` event after the turn's content, not retryable |
| `bad_request` | an unknown route alias | 400, not retryable |
| `no_login_for_tag` | a `tag` the gateway config does not declare | 503, not retryable |
| `bad_request` | a body of 8 MiB, refused from its head while the engine still writes | 413, not retryable |

- Two classes qb gives are not induced. A caller that is not allowed gets a 401 `auth`
  rejection, and the test runs as the gateway's own uid. A turn that waited 300 s in qb's queue
  gets 503 `overloaded`, retryable, `retry_after` 1, with the message `qb gateway busy, not the
  vendor`; the fake gateway's case holds that answer.
- The same file runs each of those failures through the engine's fake gateway and expects the
  same classification.

### 7. Versions of a vendored contract

- A vendored contract is identified by its pin, not by a ulei-side version: its index `version`
  and `info.version` are qb's, and its index `source` names the pin.
- `cargo xtask contracts --base` accepts a changed document whose version did not increase only
  when its index entry is `vendored` at the head and its `source` changed. Everything else holds
  for a vendored contract as for any other: `info.version` equals the index version, a breaking
  change needs the major bump of ADR-0005 and an ADR, and a removal needs an ADR.

## Consequences

- A later pin bumps `commit`, copies qb's gateway file again, keeps qb's version, names the new
  pin in `source` of C4G and C4, and records the sha256 of every vendored file in section 1;
  `cargo xtask contracts --base` judges the change against the previous pin.
- Fields qb adds to its responses reach the engine as ignored fields, not as malformed answers.

## Rules carried over from retired ADRs

The sections named below are those of the retired record, so an old reference still finds its rule.

### From ADR-0003: qb stays a separate repository, pinned in ecosystem.lock

- qb is a class-1 product: its own repository with its own cargo workspace, licence (`Apache-2.0 OR
  MIT`), releases and CI. This repository pins it in `ecosystem.lock` and vendors its API; the pin,
  its `artifact` and `sha256` are section 1 above, the test against the pinned binary section 6.
- Rejected: qb as a crate of this workspace. Its one advantage, one atomic pull request for a
  contract change, is covered by vendoring at a pin plus a consumer test here, and by the
  breaking-change check in qb.
- What maps qb onto the ecosystem's contracts (a C4 client, a dead login as C1 `quota_dead`)
  belongs to `crates/glue`, an empty shell today. qb never learns about the ecosystem.

### From ADR-0011: C4G, the contract of the qb model gateway

- Section 1: the gateway contract is an index entry of its own, `C4G`, beside `C4`, qbd's `/v1` API
  (pick, report, status). The engine declares `C4G`: it talks to the gateway, never to qb's pick
  and report API.
- Section 2, flat unions: the codegen subset has no `oneOf` and no `anyOf`. `Block` (message
  blocks) and `StreamEvent` are each one object with a `type` enum and optional per-variant fields.
  The schema enforces the fields a variant requires with `allOf` of `if`/`then`; the generated
  types ignore those keywords, so producers and consumers check the variant fields themselves. A
  `StreamEvent` carries `type` and exactly one payload field; its `error` payload is the same
  `Error` object that every non-200 answer has as its body.
- Section 3, the replacement of the draft by qb's file, is done: section 2 above. Until qb
  published it, the draft was ulei's proposal to qb.

### From ADR-0039: request ids of the engine tagged per run of a turn (C8 0.6.0)

- Why: qb refuses a turn whose `request_id` is already running (400 `bad_request`), and `POST
  /v1/model/cancel` names a running turn by that id. Ids built from journal state alone repeat: two
  engines with separate journals send the same first id, and a turn killed before its append is run
  again under the same numbers while qb may still run the killed one.
- Step `n` of turn `t` of session `s` sends `s<s>-t<t>-<n>-<tag>`. The tag is 12 lowercase hex
  digits, 6 bytes of `/dev/urandom` drawn once per run of a turn (`Turn::request_ids`): the steps
  of one run differ by their number, two runs by their tag, in one process or two, with one journal
  or two. The id fits the 64 bytes of C4G for any step below 10^9; the numbers stay first and
  readable in qb's logs.
- A failure of the random source ends the run with an error before any request; there is no
  untagged fallback.
- C8 `Step.request_id` takes the tag, optional, so untagged steps of an older journal stay valid.
  The side turns keep random ids of their own (`compact-<16 hex>`, `ask-<16 hex>`).
- An overloaded retry of a step sends its id again: qb has ended the rejected attempt first. Tests
  compare request bodies with the tag cut.
- There is no reference for this: the reference agent has no client of qb's gateway.
