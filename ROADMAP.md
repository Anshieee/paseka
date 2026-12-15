# paseka roadmap: alpha → beta

This is the public roadmap for outside contributors. It shows the stages from today's
alpha to a beta, the open issues that move each stage forward and the larger steps that are
not done yet.

All issues below have the `help wanted` label unless marked *needs decision*. Each issue says
where to start, how to check your change locally and when it is done. To take one, see
[Contribute](README.md#contribute).

## Where we are: alpha

The MVP slice is built and piloted: the agent loop (`paseka-engine`) against qb's model
gateway, the Telegram channel (`paseka-channels`) and the owner inbox delivery (`paseka-core`).
The first stable release, `v0.1.0`, is out since 2026-12-12; stable releases and nightly
pre-releases are published from CI on the
[releases page](https://github.com/pasekahq/paseka/releases). Pre-releases are for testers, not for
general use. [Release and install](docs/install.md) says how to install either. Stage 1 below is not
done until all of its criteria are met.

## Stage 1: alpha (first pre-release, `v0.1.0-alpha`)

Goal: a CI you can trust and docs that match the code, so that a newcomer can build, test and
change paseka without asking anyone.

Done when:

- the MVP pilot and cutover are finished (maintainers);
- the first musl pre-release is published from CI (done: `v0.1.0-alpha`);
- CI on `main` is green without reruns for two weeks, and a full run takes about 8 minutes;
- the contract tooling (`xtask contracts`, `xtask arch`) catches the known gaps;
- the README and ADRs agree with the code.

Open issues:

**Flaky tests**
- [#337](https://github.com/pasekahq/paseka/issues/337) garden restart race on the dense check (*needs decision*)
- [#339](https://github.com/pasekahq/paseka/issues/339) inject a clock into `deliver::Consumer`

**CI speed**
- [#342](https://github.com/pasekahq/paseka/issues/342) split the serial budgets job into parallel parts
- [#343](https://github.com/pasekahq/paseka/issues/343) re-measure a noisy budget inside `ci/budgets.sh`

**Contract and architecture tooling**
- [#354](https://github.com/pasekahq/paseka/issues/354) `xtask contracts compat` misses an added `allOf` / `if-then`
- [#356](https://github.com/pasekahq/paseka/issues/356) refuse inline tables in C9 TOML instances

## Stage 2: beta

Goal: the assistant on paseka does everything the reference implementation does, the code has
no duplicated plumbing, and the storage holds up under load.

Done when:

- the remaining behaviour of the reference implementation is ported;
- shared wire, HTTP and query helpers live in one place;
- SQLite hot paths have no full scans and the garden night run is within its budget;
- the first beta release is published.

Open issues:

**Parity with the reference implementation**
- [#345](https://github.com/pasekahq/paseka/issues/345) `paseka-engine`: continue a reply cut by the output limit, port the repetition guard
- [#346](https://github.com/pasekahq/paseka/issues/346) `paseka-engine` web tools: non-UTF-8 settings paths, result cap for `web_extract`

**Refactoring**
- [#349](https://github.com/pasekahq/paseka/issues/349) move the duplicated UDS HTTP/1.1 framing and base64 into `paseka-contracts`

**Storage and performance**
- [#358](https://github.com/pasekahq/paseka/issues/358) SQLite IO profile: WAL, batch commits, `EXPLAIN` tests for hot queries
- [#359](https://github.com/pasekahq/paseka/issues/359) `paseka-garden`: one read-write SQLite connection per process
- [#365](https://github.com/pasekahq/paseka/issues/365) garden night is 4.2x slower on a crowded entity; `budgets.sh` passes a missing key

**Features**
- [#366](https://github.com/pasekahq/paseka/issues/366) hive ladder: name a model family, resolve it to the newest model at launch
- [#367](https://github.com/pasekahq/paseka/issues/367) STT vocabulary that grows with the user's consent

## Larger steps not done yet

What is left of the maintainers' plan for after the MVP. None of these has a date.

- **P1, the tools of C2 over MCP:** done for the hive (`paseka-hive-mcp`). The inbox and gate tools of
  C2 have no server yet; the garden's are tools of the engine itself.
- **P3, memory files rendered from the garden:** done for the core profile (`garden.core_file`).
  `MEMORY.md` and `USER.md` are still files the engine's `memory` tool writes.
- **P4, approval buttons in the channel:** not started. The engine has no approval prompts (ADR-0016,
  section 14).
- **P5, the Python inbox code removed:** not finished. Producers speak C1 to the daemon, but the hive
  keeps its `drop` adapter over the old Python library beside the C1 client an install uses.
- **G, the gate:** it has its own repository, [paseka-gate](https://github.com/pasekahq/paseka-gate).
  The glue to it is not started: `crates/glue` is an empty shell, and `paseka-tg` passes the owner's
  gate buttons and commands on itself (ADR-0083).
- **P6, the task hive in Rust:** not started. `crates/hive` is an empty shell, and the hive that runs
  is the Python one in `hive-py/` (ADR-0068).

## Related repositories

- [pasekahq/quota-balancer](https://github.com/pasekahq/quota-balancer) (qb): the model gateway paseka talks to. [Open issues](https://github.com/pasekahq/quota-balancer/issues?q=is%3Aissue+is%3Aopen+label%3A%22help+wanted%22).
- [pasekahq/ummanu](https://github.com/pasekahq/ummanu): the task board and sprints. [Open issues](https://github.com/pasekahq/ummanu/issues?q=is%3Aissue+is%3Aopen+label%3A%22help+wanted%22).
- All `help wanted` issues across pasekahq: [search](https://github.com/issues?q=is%3Aopen+is%3Aissue+org%3Apasekahq+label%3A%22help+wanted%22).
