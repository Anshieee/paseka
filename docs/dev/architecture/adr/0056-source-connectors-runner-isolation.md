# ADR-0056: Source connectors: the contract C11 0.1.0, the scheduled runner `ulei-connectors`, Linux isolation of a run, release, the test connector and the MCP wrapper example, and their cards

Status: accepted
Date: 2026-11-22
Affects: crates/core, crates/contracts, crates/connector-test, crates/connector-custom, contract:C11, contract:C9, dep:landlock, dep:ulei-contracts, dep:serde, dep:serde_json, dep:rustix, deploy/systemd, deploy/install.sh, ci/release.sh, ci/install_run.py, ci/budgets.sh, .github/workflows/ci.yml
Takes over: ADR-0059, ADR-0061, ADR-0063, ADR-0064, ADR-0065, ADR-0067 (the last section).
Amended by: the amendment of 2026-12-17 in section 5.4 (the owner's `secrets` make up a run's key from the stash, written into a key file of that run only; C9 0.36.0, C11 0.3.1); the amendment of 2026-12-24 in section 3 (a `put` the archive does not answer is sent again for 30 s, so a restart of the archive does not end the run `archive`); ADR-0191 (section 10: a connector binary that links TLS has a size row; section 5.3: the broker answers `BrokerCall`s with the grant it holds, checked against the registry's operations and the caller's policy; section 5.4: a key that is a grant of the registry reaches only the broker, never a key file; section 6, by its amendment of 2026-12-19: the release carries the connectors `gmail` and `calendar` and the custom connector wrapper); ADR-0193 (section 7 and "From ADR-0067": the MCP wrapper example is the custom connector wrapper `crates/connector-custom`, mapped by a recipe and read-only by code).

## Context

Sprint item d9 (issue:0276511448bf4134a435) carries three owner decisions of 2026-11-21, cited
below by their time:

- 11:24 to 12:00: source connectors are plugin modules. The core holds only the contract "put raw
  material into the archive" and the schedule. A connector is a separate crate and binary, or any
  program or MCP server, over MCP or stdin/stdout; released as separate files, a server gets only
  the connected ones. When none fits, the agent writes one to the contract or wraps an MCP server.
- 12:01: the owner's own connectors live on the owner's server in a connectors directory under a
  local git; GitHub is not needed.
- 12:36: no sandbox product: a connector run gets the standard Linux isolation (Landlock, seccomp,
  systemd network limits) and sees only its own archive directory, its own key and its source's
  address; wider access only by the owner's permission. Scheduled runs only; the agent's one-off
  scripts stay under the terminal rules.

Scope: (1) the contract (manifest, protocol to the archive, cursor, error codes); (2) the runner
(schedule, one process per run, timeout, log, only connected connectors); (3) isolation of a run,
refusal or an owner opt-out on a kernel without Landlock or seccomp; (4) connector binaries as
separate release files; (5) a stdio test connector and an MCP wrapper example. Out of scope: real
connectors, a shared catalogue, publishing.

Constraints this record builds on: C10 `put` (ADR-0051 sections 2, 3 and 8) takes an item with
the original as `bytes_b64`, a body of at most 1 MiB, answers `stored` or `duplicate`, refuses a
changed `(source, external_id)` with `409 conflict`; `source` is `^[a-z][a-z0-9_-]{0,63}$`, with
`dialogue` reserved for C8; nothing in the archive wakes on a timer. Daemons are hardened user
units (ADR-0042 sections 8 and 9); Ubuntu 24.04's `kernel.apparmor_restrict_unprivileged_userns=1`
drops their namespace options. One `ulei.toml` is checked against C9 (ADR-0040, ADR-0041);
secrets are passed by path (ADR-0015 section 6). The engine's MCP
client is Streamable HTTP only (ADR-0026); a module crate links no other (ADR-0001 section 3).
`rustix` 1.1.6 has no Landlock calls and cannot install a seccomp filter (`thread/prctl.rs`); the
workspace denies `unsafe`. Reference: none; the port map has no source connectors (the reference
`cronjob` tool, `THIRD_PARTY_NOTICES.md#ref-agent`, schedules prompts and is not ported).

## Decision

### 1. Places and names

| Part | Where | Traces to |
|---|---|---|
| Contract C11 "Source connector" 0.1.0 | `contracts/c11-connector.schema.json`, fixtures, generated types in `ulei-contracts` | scope 1, 11:24 ("the core holds the contract") |
| Runner | binary `ulei-connectors` of `ulei-core` (`src/bin/ulei_connectors.rs`, module `src/connectors/`): `serve` (the schedule), `run <name>` (one run now, same isolation), `list`, `reset <name>` (drops the cursor), and `exec`, the launcher inside a run's unit (section 5) | scope 2, 11:24 ("the schedule in the core") |
| Its unit | `deploy/systemd/ulei-connectors.service`, in the layout of ADR-0042 | scope 2 |
| Test connector | crate `crates/connector-test`, `ulei-connector-test`, binary `ulei-connector-test`, transport stdio | scope 5 |
| MCP wrapper (ADR-0193) | crate `crates/connector-custom`, `paseka-connector-custom`, transport MCP | scope 5 |
| Connectors on a server | `connectors.dir` of `ulei.toml`: one subdirectory per connector holding `connector.json` and its program; may be a git work tree | 12:01 |

A connector crate is class 2: `crates/connector-<name>`, named `ulei-connector-<name>`, depending
only on `ulei-contracts` among workspace crates; its `[package.metadata.ulei]` role is "source
connector" and its contracts `["C11"]`.
The runner is a core binary beside `ulei-inbox` (same daemon shape), keeping `ulei` and
`ulei-inbox` free of its code and budget. Not in `ulei-engine` (a run is no agent turn, and the
engine's unit is wide, ADR-0042 section 3), not in the archive (no timers there, ADR-0051 section
3), not as linked libraries (any program must be a connector, and a fault would share the
runner's address space).

### 2. The contract C11 0.1.0

C11 is a JSON Schema 2020-12 file with `$defs` per message; `cargo xtask gen-contracts` writes
the Rust types; fixtures `valid/` and `invalid/` per type; MCP and stdio share the fixtures of
`Request`, `Item` and `Error`. The manifest is JSON so the runner reads it with the generated
types and `serde_json` (no second TOML reader).

Manifest `connector.json` in the connector's directory:

| Field | Meaning |
|---|---|
| `name` | `^[a-z][a-z0-9_-]{0,63}$`, equal to the directory name; the C10 `source` of its items; `dialogue` is refused |
| `version` | the connector's own semver |
| `contract` | the C11 version it speaks; the runner refuses another major |
| `transport` | `stdio` or `mcp` |
| `command` | argv; the first element is a path relative to the connector's directory or an absolute path under `/usr` |
| `schedule` | `{"every": <seconds>}`, 60 to 604800 |
| `timeout` | seconds, 1 to 3600, default 300 |
| `source` | `{"addresses": ["host:port", ...]}`, at most 8; empty for a source that needs no network |
| `key` | optional; the name of the key it needs, `^[a-z][a-z0-9_-]{0,63}$` |

Example: `{"name": "notes", "version": "0.1.0", "contract": "0.1.0", "transport": "stdio",
"command": ["bin/notes"], "schedule": {"every": 900}, "source": {"addresses":
["notes.example.org:443"]}, "key": "notes"}`. A period, not cron, is the schedule.

`Request`, written once per run: `contract`, `cursor` (string up to 4,096 bytes, or null on the
first run), `limit` (items per page, default 100), `key_file` (absolute path or null, section
5.4), `data_dir` (the connector's writable directory).

`Item`: `external_id` (at most 512 bytes), `who` (optional), `at` (optional Unix time), `kind`
(media type), `text` (what the archive indexes), `bytes_b64` (the original): C10 `put`'s fields
without `source`, which only the runner sets.

stdio transport: the runner writes the `Request` as one JSON line on stdin and closes it. The
connector writes `Line`s on stdout, one JSON object per line with `type`: `item`, `checkpoint`
(`cursor`: every item before it may be considered stored), `done` (optional `cursor`; last line)
or `error` (an `Error`; last line). stderr is free text for the log.

MCP transport (stdio, not Streamable HTTP, which would listen inside the sandbox): the connector
is an MCP server over stdio (newline-delimited JSON-RPC 2.0) in the same unit and isolation. The
runner sends `initialize` with ADR-0026's version and client info (`2025-11-25`, empty
capabilities, client `mcp` `0.1.0`), accepts an answer naming one of ADR-0026's handshake
versions, sends `notifications/initialized`, then calls tool `ulei_pull` with the `Request`; the
result's `structuredContent` is a `Page` (`items`, `cursor`, `more`), called again with the
page's `cursor` while `more` is true. An `isError` result carries an `Error` as
`structuredContent`, handled as a stdio `error` line. Each page maps to its items plus a
checkpoint with its cursor, so one driver serves both transports. The runner hands each item on
as it is parsed, never holding a page: an item over the stdio line's cap is `too_large` by its
`external_id` (section 3), and the result's `content` is skipped unread. Blank lines are skipped,
server notifications ignored, a server request answered with JSON-RPC error `-32601`. The run
ends `protocol`, its stderr line naming the fault, on: a message not JSON-RPC 2.0 or not the
response to the pending id, a JSON-RPC `error`, a number over 1,024 bytes, a result whose
`structuredContent` is missing or not a `Page`, an item holding a field twice, an `initialize`
version outside ADR-0026's, or `more: true` with the cursor the page was called with. A server
whose stdout ends before an answer it owes ends the run `protocol` when it exits 0 and `exit`
otherwise, the reason naming that answer (`initialize` or `ulei_pull page <n>`). After the last
page or an `isError` result the runner closes the server's stdin; a server still running 3 s
later is stopped through its unit, and the run keeps the outcome its pages decided. The
manifest's `timeout` bounds the whole session.

A page holds at most `limit` items (a `Page`'s `items`; on stdio the items before a `checkpoint`
or the last line); the first item past it is not delivered and ends the run `protocol`.

`Error.code` (with `message`, and `retry_after` seconds for `rate_limited`):

| Code | Meaning | Runner's answer |
|---|---|---|
| `auth_failed` | the source refused the key | logged; next run on schedule |
| `key_unreadable` | the key file is missing or malformed | logged; next run on schedule |
| `source_unavailable` | network or source failure | logged; next run on schedule |
| `rate_limited` | the source asked to wait | next run not before `retry_after` |
| `bad_cursor` | the stored cursor is not accepted | logged on every run until the owner runs `reset` |
| `bad_request` | the `Request` is not understood | logged |
| `internal` | anything else | logged |

`BrokerRequest` and `BrokerReply` are the broker's messages (section 5.3); `RunRecord` is a line
of the run log (section 4).

Owner records in `ulei.toml`, C9 next minor: `connectors.dir`, `connectors.state` (runner state
and connector data), `connectors.log`, `connectors.run_dir` (the brokers' sockets),
`connectors.enabled` (the connected names), `connectors.sync_every` (seconds, default 900), and
per connector `[connectors.<name>]` with `key_file` or `secrets` (section 5.4), `allow`, `read`,
`write`, `network` and `landlock` (section 5.5).

### 3. Delivery into the archive (the C10 boundary)

- The runner is the only C10 client: for every `Item` it sends `put` with `source` = the
  manifest's `name`, in order, one request per connection as C10 requires. A connector never
  reaches C10 (it could put under any source and call `delete`) and cannot name another source.
- 1 MiB cap: an item whose `put` body would exceed 1,048,576 bytes is not sent; the runner reads
  at most 1 MiB plus 4 KiB of a stdout line and discards the rest. The item counts `too_large`,
  its `external_id` goes into the run record, the run continues (ADR-0051 leaves larger items
  undecided; refusing the run would stop the source for good).
- A cut line keeps its id: the runner scans the whole line, the discarded rest included, for its
  top-level `type` and `external_id`, holding at most 3,072 raw bytes of the id's JSON string
  (512 bytes, each at most a six-byte `\u` escape). A cut line with `type` `item` and an
  `external_id` string of 1 to 512 bytes, wherever they stand, is `too_large`; any other cut line,
  an item without a readable `external_id` included, ends the run `protocol`, its stderr line
  naming the unreadable field. An item of an MCP page counts against the same cap from its opening
  brace; past it each of its strings keeps at most 3,072 raw bytes, and it is `too_large` by an
  `external_id` read whole, else `protocol`.
- Answers: `stored` and `duplicate` are counted; any failure but `409 conflict`, or C10 not
  answering, ends the run `archive` with the cursor unchanged.
- Versions: the archive keeps a record's first bytes (ADR-0051 section 2), so an item refused `409
  conflict` that has a time is put once more under `<external_id>#<at>`, `at` in seconds since 1970
  as the shortest decimal. The first version keeps the bare id, whichever arrives first, and a
  replay finds each version under the id it has. The item counts once, by the last answer. It
  counts `conflict`, its own `external_id` logged, and the run continues when no version can be
  stored: it has no `at`, the longer id would pass 512 bytes, or that id is stored with other bytes
  too. A `#` starts no path segment and no file extension, so a reader takes a version for the same
  kind of record as its first.
- The archive's restart (amendment of 2026-12-24, issue #1034): a `put` the archive does not
  answer (the connect fails, the 10 s bound passes, or the connection ends before the whole
  answer) is sent again 1 s later while a new try starts within 30 s of the first; only then does
  the run end `archive`, its reason naming the last failure and the number of tries. An install
  restarts `paseka-memory` while the runner's first runs go, and the new archive accepts only after
  its start's pull of the dialogue (about 14 s seen). A `put` is idempotent (C10 dedup), so one
  stored without an answer comes back `duplicate`; any answer, an error included, ends the wait.
  Rejected: ordering the units (`After=paseka-memory.service`), since bootstrap starts the runner
  and restarts the archive in two calls and the archive's `Type=exec` is started before it
  accepts; and holding the first runs until the archive answers once, which the old archive, still
  up for a moment, passes.
- Cursor: kept by the runner (never by the connector or in C10) in
  `<connectors.state>/<name>/runner.json` (written through a rename) with the last start and
  `not_before` (section 4), outside the data directory. It moves to a `checkpoint`'s or `done`'s
  cursor only after every item before it was answered, so a crash repeats at most the items since
  the stored cursor, which C10 answers `duplicate`.
- `sync`: `serve` calls C10 `sync` at start and every `connectors.sync_every` seconds on a thread
  of its own, no process. A failed `sync`, or `synced: false`, is one stderr line; the next stays
  on schedule, and one in flight is not doubled.

ADR-0051 needs no change: `put` under the manifest name, `sync` on the runner's schedule, the
1 MiB body, the archive's `cursors` table kept for its own dialogue pull.

### 4. The runner

- `ulei-connectors serve` reads `ulei.toml` at start (a change takes a restart), lists the
  subdirectories of `connectors.dir` holding a `connector.json` and runs only those in
  `connectors.enabled`; a listed name without a valid manifest is one stderr line, not scheduled.
  It never runs git; `.git` holds no manifest. Once scheduled it writes `ulei-connectors: ready:
  <n> connectors, sync every <s> s` on stderr.
- Schedule: due at `max(last start + every, not_before)`; never run or overdue after downtime is
  due at once and runs once, not once per missed period. The daemon sleeps until the nearest due
  time (connectors and `sync`) or the end of a run: no wake-up while nothing is due (ADR-0001).
  Each run is a thread of `serve`. Not systemd timers (the schedule would leave the core) and no
  long-running connectors (isolation is applied per start, 12:36).
- State: each started run writes its start into `runner.json` and clears `not_before`; a run
  ending `error` with `rate_limited` and `retry_after` sets `not_before` to its end plus
  `retry_after`; any other code, and `rate_limited` without `retry_after`, keeps the schedule.
  `serve` reads both at start and keeps them in memory.
- One process per run: a transient service of the user manager, `systemd-run --user --wait --pipe
  --collect --unit=ulei-connector-<name>-<unix time>` with section 5.1's properties (a `--scope`
  carries no seccomp or `OpenFile=`); its stdio are the runner's pipes.
- One run per connector at a time, across processes: a run holds an exclusive `flock` of
  `<connectors.state>/<name>/lock` from before it reads the state until it ends; a second run is
  recorded `busy` (a `RunRecord` without `unit`, no state written). In `serve` a connector due
  while its run still runs is `busy` once and next due a period later. `reset <name>` takes the
  same lock and refuses while a run is in flight.
- At most four runs at once: a due run without a free slot starts, not `busy`, when one frees,
  earliest due first.
- Shutdown: on SIGTERM or SIGINT `serve` starts nothing more, stops its runs' units with
  `systemctl --user stop` (a unit not yet started is stopped once `systemd-run` reports it
  running), writes their records (the stopped unit's outcome, a stderr line saying it was stopped
  at shutdown) and exits 0; a `sync` in flight is not waited for.
- On the shared stderr pipe the runner reads `systemd-run`'s `Running as unit:` line and its last
  `Finished with result:` line (the unit's `Result=`), the launcher's first line (its refusal, or
  `landlock abi <n>` or `landlock off`) and, only as the line right after it, an `exec_failed`
  refusal when `execve` fails (outcome `refused`, code `exec_failed`); the rest is the
  connector's, so a connector cannot pass for a `landlock` or `seccomp` refusal. A `systemd-run`
  that did not start the unit is `refused`, code `unit_start_failed`, its last line the reason. A
  run the runner gives up on (`protocol`, `archive`) is stopped with `systemctl --user stop`.
- Timeout: the manifest's `timeout` as `RuntimeMaxSec=`, SIGKILL after `TimeoutStopSec=10s`;
  outcome `timeout`; stored cursors stay.
- `run <name>` starts one run now, same unit and isolation, `busy` while another runs; it moves
  `runner.json` but not a running `serve`'s schedule. The agent's one-off scripts are not
  connector runs (12:36).
- Log: one `RunRecord` JSON line per run in `connectors.log` (0600): `at`, `connector`, `unit`,
  `outcome` (`ok`, `error`, `timeout`, `refused`, `exit`, `protocol`, `archive`, `busy`), `code`,
  counts `stored`, `duplicate`, `conflict`, `too_large`, the id of every `too_large` item with none
  dropped, the first 16 `conflict` ids, whether the cursor moved, the Landlock ABI, the owner
  grants in effect, `duration_ms` and the last 2 KiB of the connector's stderr; plus one stderr
  line per run for the journal. No key value and no item content.
- Exit: non-zero without an `error` line is `exit`; a line that is not a valid `Line` is
  `protocol`.

### 5. Isolation of a scheduled run

Traces to scope 3 and the decision of 12:36.

| Mechanism | Enforces | Needs | Applied by |
|---|---|---|---|
| seccomp (systemd) | no socket of any family; the `@system-service` call set; no namespaces, personality, realtime or set-uid | `CONFIG_SECCOMP_FILTER`, NoNewPrivs; systemd 253 or later for `OpenFile=` | the transient unit's properties |
| Landlock | reads only system files, its own program, its key file and its data; writes, truncates and creates only in its data directory | Linux 6.2 or later (ABI 3) with `landlock` in the LSM list | the launcher `ulei-connectors exec` before it executes the connector |
| Network broker | TCP only to the `host:port` entries of its manifest and the owner's `allow` | nothing beyond the above | the runner, over a socket the unit receives |

#### 5.1 seccomp through the transient unit

Properties: `NoNewPrivileges=yes`, `SystemCallFilter=@system-service` plus
`landlock_create_ruleset landlock_add_rule landlock_restrict_self`, `SystemCallErrorNumber=EPERM`,
`SystemCallArchitectures=native`, `RestrictAddressFamilies=` with an empty value,
`OpenFile=<connectors.run_dir>/<unit>.sock:broker`, `RestrictNamespaces=yes`,
`LockPersonality=yes`, `RestrictRealtime=yes`, `RestrictSUIDSGID=yes`, `UMask=0077`,
`MemoryMax=256M`, `TasksMax=64`, `TimeoutStopSec=10s` and `RuntimeMaxSec=`. `systemd-run` sends
the empty `RestrictAddressFamilies=` as an empty allow list (kept as `none`); the word `none`
itself it passes as a family name, which the manager refuses, so the runner never sends it. The
empty list denies every `socket(2)`, `AF_UNIX` included (no daemon socket, archive or user bus);
passed-in sockets and `socketpair()` are unaffected (systemd.exec(5)), which is how the broker
socket arrives. 256M and 64 tasks cover an interpreter runtime and its threads.

The launcher reads `/proc/self/status` first and refuses unless `NoNewPrivs: 1` and `Seccomp: 2`.
It then clears the environment, sets `HOME` and `TMPDIR` to the data directory,
`PATH=/usr/bin:/bin`, `LANG=C.UTF-8`, and keeps `LISTEN_FDS`, `LISTEN_FDNAMES` and `LISTEN_PID`
(valid since `execve` keeps the pid).

#### 5.2 Landlock in the launcher

The launcher gets the run's paths in argv (no secret: `exec NAME DATA_DIR DIR [--key FILE]
[--read PATH]... [--write PATH]... [--landlock-off] -- PROGRAM [ARG...]`), builds a ruleset
handling every filesystem right of the running ABI at the `landlock` crate's hard-requirement
level (best effort would run unconfined on an old kernel silently), and restricts itself before
executing the connector; children inherit the domain. A required path that does not exist
refuses the run with code `landlock`. A file gets only the rights a file can have.

| Path | Rights |
|---|---|
| `/usr`, `/etc`, and `/lib`, `/lib64`, `/bin`, `/sbin` where present | read, execute |
| `/proc`, `/dev/null`, `/dev/zero`, `/dev/urandom`, `/dev/random` | read (`/dev/null` also write) |
| the connector's directory in `connectors.dir` | read, execute |
| its key file (section 5.4) | read, that file only |
| `<connectors.state>/<name>/data` | read, write, create, remove, truncate, refer |
| the owner's `read` grants; its `write` grants | read; as its data directory |

- Minimum ABI 3: before it truncation is always allowed (kernel docs, "File truncation (ABI <
  3)"), so a connector could truncate the archive.
- ABI 6 or later also sets `LANDLOCK_SCOPE_SIGNAL` and `LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET`; on
  ABI 3 to 5 a connector can signal the account's processes; the run record names the ABI.
- Landlock's ptrace rule keeps `/proc/<pid>/mem` and `environ` of the daemons closed although
  `/proc` is readable.
- The home, `ulei.toml`, other connectors' directories and keys, the archive, the journal and
  every socket path stay unreadable and unwritable. This is "sees only its own directory"
  (12:36).

#### 5.3 Network: the broker

The runner listens on `<connectors.run_dir>/<unit>.sock` (0600; `run_dir` 0700) for one
connection before it starts the unit; systemd makes it through `OpenFile=` and hands it to the
connector as fd 3 named `broker` (sd_listen_fds(3)); the runner then unlinks the path. The path
holds no colon (`OpenFile=`'s separator) and at most 107 bytes (`sun_path`); a path breaking
either, or a socket that cannot be bound, refuses the run (`run_dir`, `broker`). The connector
sends `BrokerRequest` lines (`{"connect": "host:port"}`); the runner answers a `BrokerReply` line
(`{"ok": "ip:port"}` with the connected TCP socket as `SCM_RIGHTS` in the same message, or
`{"error": code}` with `not_allowed`, `resolve_failed`, `connect_failed` or `limit`).

- Allowed: exactly the `host:port` strings of `source.addresses` and the owner's `allow`,
  resolved at every request through the system resolver, each address tried with a 10 s connect
  timeout, so a source whose addresses change keeps working.
- A name resolving to a loopback, private (RFC 1918, `fc00::/7`), link-local, unspecified or
  multicast address is refused unless that `host:port` is in `allow`; one such address among the
  answers refuses it. These classes also hold `100.64.0.0/10`, `0.0.0.0/8`, `240.0.0.0/4` with
  `255.255.255.255`, and `64:ff9b:1::/48`; an IPv6 address embedding an IPv4 one (IPv4-mapped,
  IPv4-compatible, NAT64 `64:ff9b::/96`, 6to4 `2002::/16`) takes the embedded address's class.
- At most 32 connections per run; the 33rd is `limit`. The runner never reads the stream: TLS
  and its host name belong to the connector.
- A line that is not a `BrokerRequest`, or longer than 4 KiB, ends the broker without a reply.
- The broker ends with its run on every outcome, a connect in flight included (at once, not after
  its 10 s), and leaves no socket file in `run_dir`.
- `rustix::net` (`sendmsg` with `SendAncillaryMessage::ScmRights`) passes the socket; the
  connector receives it with `recvmsg`.
- A run whose key is a grant of the registry (section 5.4) also gets calls on the same socket: a
  C11 `BrokerCall` line (`{"method", "host", "path"}`, no header or body) is matched against the
  operations the registry declares for that grant, decided by the caller's policy, and sent with
  the grant's token by the broker's holder `paseka-connectors-https`; the answer is a
  `BrokerCallReply` line and the response body, or a `BrokerCallError` (ADR-0191 section 3).

Why a broker: the systemd address filter `IPAddressAllow=` is a cgroup BPF program installed only
as root ("not running as root", `src/core/bpf-firewall.c`) and has no effect under the user
manager (systemd.resource-control(5)); the limit that applies, the empty
`RestrictAddressFamilies=`, takes every socket, and the broker gives back exactly the source's.
Not used: `PrivateNetwork=` (needs unprivileged user namespaces, restricted on Ubuntu 24.04,
ADR-0042 section 8); Landlock TCP rules (ports, not addresses); seccomp on `connect(2)` (BPF
cannot dereference the address); an `HTTPS_PROXY` with `AF_INET` open (a connector may ignore
it).

#### 5.4 The key by pointer

The manifest's `key` names the key; the owner's `connectors.<name>.key_file` names an env-file
(one per connector: Landlock grants whole files). The runner checks it exists before the run
(`refused`, `key_not_configured` otherwise), never reads it, and passes its path as
`Request.key_file`; Landlock grants read on that one file. The value is never in argv, the
environment or the log (ADR-0015 section 6). A connector without `key` gets `key_file: null` and
reads no key file.

##### The key from the stash (amendment of 2026-12-17)

A key that names a registry entry with an OAuth check, such as `google`, is not written into a key
file: its secrets go only to the run's broker, `Request.key_file` is `null`, and a `key_file` for
it refuses the run with `owner_record` (ADR-0191 section 3). The rest of this section holds for
every other key.

The owner's `connectors.<name>.secrets` (C9 0.36.0) makes up the key the manifest's `key` names
from secrets of the stash (ADR-0159 section 4: credentials live only there), instead of
`key_file`: comma-separated stash secret names, as a plugin's `rights.secrets` names them. Setting
both refuses the run with `owner_record`. The manifest is unchanged; C11 0.3.1 only says so in the
description of `key`. The connector names no path: the runner chooses the file.

For each run, before its unit starts, the runner reads every named secret through `paseka-stash`,
from `stash.dir` or its default, as the plugin host does (ADR-0151 section 3). A secret the stash
does not hold or cannot open refuses the run with `key_unreadable`, naming the secret, never a
value, and writes no file. Holding the run's lock, it creates `<connectors.run_dir>/<unit>.key`
beside the broker socket: a new file, mode 0600, in the 0700 `run_dir`, one line per secret, its
name, `=` and its value as a JSON string (so a multi-line or JSON value stays on its line). Its
path is `Request.key_file` and the launcher's `--key`. The runner removes it when the run ends,
on every outcome (`refused` before the unit, `unit_start_failed`, `timeout`, `protocol` and a run
`serve` stopped on SIGTERM included). Values never reach argv, the environment,
`connectors.log`, stderr or the run record; no lasting env-file of stash secrets is written, and
the manifest names no secrets.

#### 5.5 Owner grants

Every widening is a record in `[connectors.<name>]` of `ulei.toml` (12:36), listed in each run
record:

| Key | Grants |
|---|---|
| `allow` | more `host:port` entries for the broker, and private addresses for those entries |
| `read`, `write` | more paths for Landlock |
| `network = "direct"` | `RestrictAddressFamilies=AF_INET AF_INET6` instead of the empty list, so `AF_UNIX` stays closed, with Landlock TCP connect (`LANDLOCK_ACCESS_NET_CONNECT_TCP`) limited to the ports of `source.addresses` and `allow` where the ABI is 4 or later; the run record's `connect_ports` names those ports, and is absent below ABI 4 or under `landlock = "off"`, where the ports are not limited; the broker socket is still passed. Landlock limits TCP connect only: UDP, DNS included, is not limited. It is the grant for a wrapped MCP server with its own network stack. |
| `landlock = "off"` | the opt-out of section 5.6 |

#### 5.6 Kernels without Landlock or seccomp

A run is refused with outcome `refused` and one stderr and log line naming the mechanism, the
errno or value seen and the requirement:

- Landlock: `landlock_create_ruleset(NULL, 0, LANDLOCK_CREATE_RULESET_VERSION)` answering
  `ENOSYS` (not in the kernel), `EOPNOTSUPP` (disabled at boot) or an ABI below 3.
- seccomp: `NoNewPrivs` or `Seccomp: 2` missing in the launcher's `/proc/self/status`.
- The user manager: `systemd-run` failing to start the unit, `unit_start_failed` with its last
  line. Before systemd 253 (no `OpenFile=`) `systemd-run` answers `Unknown assignment:
  OpenFile=<path>:broker`, or the manager `Cannot set property OpenFile, or unknown property.`,
  and no run starts.

Example launcher line, kept in the record's `stderr`: `ulei-connectors: exec refused landlock:
landlock unavailable (ENOSYS); Linux 6.2 or later with landlock in the LSM list is required, or
set connectors.notes.landlock = "off"`. The runner's journal line: `ulei-connectors: notes
refused landlock: stored 0, duplicate 0, conflict 0, too_large 0, cursor unchanged, <n> ms; `
followed by the same reason.

The owner may opt out of Landlock alone, per connector, with `landlock = "off"`; the run proceeds
with seccomp and the broker, every record saying `landlock: off`. There is no opt-out of seccomp
or the broker: without Landlock a connector still has no socket and no network beyond its source
(reading the account's files is a grantable widening), while without seccomp it could open any
socket, which no owner record narrows again.

#### 5.7 How CI proves the refusals

Job `systemd-units` (its user manager with lingering, ADR-0042 section 9) runs a stdlib driver
`ci/connectors_run.py` with the test connector, a fake C10 socket and synthetic paths; each check
reports its measured value or the reason in an annotation:

| Refusal | Proven by |
|---|---|
| read outside its paths, another connector's key file, `ulei.toml` | the test connector's probes answer `EACCES` |
| write, create or truncate outside its data directory, truncating the fake archive file | probes answer `EACCES`; the file's bytes and size unchanged |
| `socket(AF_INET)`, `socket(AF_UNIX)` toward the fake C10 socket | probes answer `EAFNOSUPPORT` or `EPERM` |
| a broker request for an unlisted `host:port`; a listed name resolving to loopback without `allow`; the 33rd connection of a run | `not_allowed`, `limit`; with an owner `allow` on a loopback fake source the connection works and its first line arrives; no broker socket stays in `run_dir` |
| `socket(AF_UNIX)` and connect ports under `network = "direct"` | `socket(AF_INET)` succeeds, `socket(AF_UNIX)` answers `EAFNOSUPPORT` or `EPERM`; on ABI 4 or later a connect to an unlisted port answers `EACCES` and the listed port connects |
| a kernel without Landlock | the launcher in a test unit with `SystemCallFilter=~landlock_create_ruleset` and `SystemCallErrorNumber=ENOSYS`, then `EOPNOTSUPP`, is refused with its line; with `landlock = "off"` it runs and logs it |
| no seccomp filter | the launcher started outside any unit is refused before it executes anything |

The checks run as groups, one CI step each (`sandbox`, `outcomes`, `broker`, and `schedule` for
section 4's `serve`). GitHub keeps at most 10 notices per step and 50 annotations per job, so each
group folds its passed checks into two to four notices (one line per check with its measured
value) and writes each failed check as its own error annotation. Each step first reads `uname
-r`, `/sys/kernel/security/lsm` and the Landlock ABI into its first notice and fails if Landlock
is absent or below ABI 3. A kernel without Landlock cannot be booted on the runner; the injected
`ENOSYS` and `EOPNOTSUPP` are the values such a kernel returns.

### 6. Release and install

- `ci/release.sh` adds `ulei-connectors` to the core binaries and a tree `connectors/<name>/` per
  released connector with its `connector.json` and binary (not linked into the runner, so a server
  carries only what it installs); the one `SHA256SUMS` lists every file by relative path. The
  released connector is `test` (`ulei-connector-test`), so the owner can check isolation on a
  host; the custom connector wrapper (ADR-0193) is not released yet. Its manifest is the
  checked-in `deploy/connectors/test/connector.json`, which the released `ulei-connectors list`
  must accept; the static check of every binary is one notice of the `release` job.
- `deploy/install.sh RELEASE_DIR` verifies the whole `SHA256SUMS` before any copy and installs the
  core binaries and units only. `deploy/install.sh --connector NAME --dir DIR RELEASE_DIR`
  installs that one connector into `DIR/NAME/` the same way (rename, mode 0755 for the binary and
  0644 for the manifest, an identical file left as it is). It never edits `ulei.toml`; connecting
  stays the owner's `connectors.enabled`. The release path stays POSIX sh (ADR-0042 section 10).

### 7. The test connector and the MCP wrapper example

- `ulei-connector-test` (stdio, Rust: an interpreter's own reads would widen the Landlock paths
  the test proves): emits synthetic items numbered from its cursor (`limit` per run, a checkpoint
  after each), reads its key file when given one and puts a hash of it into an item, connects to
  its source through the broker when its manifest has one, and runs section 5.7's probes when its
  argv names them. It is the conformance subject of every runner test.
- `paseka-connector-custom` (MCP), the custom connector wrapper of ADR-0193, which holds its
  argv, recipe, read-only rule and error codes: an MCP server over stdio serving `paseka_pull`
  that runs the owner's MCP server or CLI program as a child and maps its entries to `Item`s by
  the connector's `recipe.json`. The child gets a cleared environment of only `PATH`, `HOME`,
  `TMPDIR` and `LANG`, and the wrapper closes its broker fd before starting it, so neither the fd
  nor the `LISTEN_*` variables pass on. Its tests wrap the crate's synthetic stdio MCP server; the
  same synthetic records through the wrapper and through the test connector produce
  byte-identical C10 `put` bodies.

### 8. Budgets

`ulei-connectors serve` is a daemon under ADR-0001's row but for its static size: static musl
binary at most 1,572,864 B, VmHWM at most 4,096 kB after 100 runs of the test connector and after
one MCP page of ten items of about 1 MiB and one over the cap, median spawn to its ready line at
most 10,000 us, 0 voluntary context switches in 10 s with nothing due, wchar per run at most
16,384 B (its log line and cursor file). `ci/budgets.sh` with the stdlib driver
`ci/connectors_budget.py` measures it. The per-run lines run in job `systemd-units` on the musl
release build (amendment 2026-12-06: that job's faster `ci/release.sh` build, LTO off and 16
codegen units via `CARGO_PROFILE_RELEASE_LTO=false` and `CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16`
(ADR-0042 section 9), so `serve` is measured on bytes that differ from the shipped ones; the
other lines run on the release profile in job `budgets-1`, and job `release` checks the shipped
bytes): 100 enabled test connectors, never run, so all due at start, run four at a time against a
fake C10, then VmHWM of `serve` and its wchar (holding the writes of its reaped `systemd-run`
children) over the 100 runs; then VmHWM of a second `serve` after that MCP page. Connector
binaries have no RSS or wake-up row (not resident; `MemoryMax` bounds a run); one that links TLS
has a size row of its own (ADR-0191 section 10).

### 9. Implementation cards, in order

Each card merged alone with the workspace green, synthetic data only, rewriting every document
it changed; a card adding a crate, dependency or contract version carried the short ADR the gate
needs. Cards 1 to 11, about 60 min each, built and checked what sections 2 to 8 and 5.7 state:
(1) C11 0.1.0 and the `[connectors]` keys (C9 next minor, `docs/ulei.example.toml`); (2) the test
connector (`ulei-contracts`, `serde_json`, `rustix`); (3) the runner core (after ADR-0051 card 6:
discovery, `enabled`, stdio driver, `put` client, cursor, run record, `reset`); (4) the transient
unit and seccomp (`ci/connectors_run.py` in `systemd-units`); (5) Landlock (dependency
`landlock`); (6) the broker and `network = "direct"`; (7) the schedule (periods of 60 s: once per
period, an overdue one once at start, no wake-up between due times); (8) the unit and the budget
(`deploy/systemd`, `ci/units_run.py`, `ci/budgets.sh`); (9) the runner's MCP transport; (10) the
MCP wrapper example (`connector-mcp-example`, now `connector-custom`, ADR-0193: identical `put`
bodies with the test connector); (11) release and install (`ci/release.sh`, `deploy/install.sh`,
`ci/install_run.py`: a second run changes nothing, a corrupted file is refused before any copy).

12. End to end with the archive (about 45 min; after ADR-0051 card 8), in `systemd-units`: the
    scheduled test connector's items are found by C10 `search` with `source` `test`, a repeated
    run adds nothing, and `sync` is answered by the real daemon.

### 10. External facts checked

Checked on 2026-11-22.

| Fact | Source |
|---|---|
| Landlock ABI 1 Linux 5.13, 2 Linux 5.19, 3 Linux 6.2, 4 Linux 6.7, 5 Linux 6.10, 6 Linux 6.12, 7 Linux 6.15; the docs list ABIs up to 12 | docs.kernel.org/userspace-api/landlock.html; the ABI table of the `landlock` crate's `compat.rs` (docs.rs/crate/landlock/0.4.5/source/src/compat.rs) |
| ABI 3 adds truncation control ("always allowed" before); ABI 4 TCP bind and connect by port only; ABI 6 signal and abstract socket scopes; ABI 9 pathname Unix socket connect; ABI 10 UDP | docs.kernel.org/userspace-api/landlock.html, "Previous limitations" and "Network rules" |
| `landlock_restrict_self` needs no_new_privs or `CAP_SYS_ADMIN`; `landlock_create_ruleset(..., VERSION)` gives the ABI, `ENOSYS` without Landlock, `EOPNOTSUPP` when disabled at boot; a sandboxed process may ptrace only processes in its domain | docs.kernel.org/userspace-api/landlock.html |
| `landlock` 0.4.8, released 2026-11-20, MIT OR Apache-2.0 (in `deny.toml`'s allow list), depends on `enumflags2`, `libc` (locked, 0.2.191) and `thiserror`; compatibility levels `BestEffort`, `SoftRequirement`, `HardRequirement` | crates.io/api/v1/crates/landlock, docs.rs/landlock/0.4.8 `CompatLevel` |
| `rustix` 1.1.6 (locked) has `set_no_new_privs` and reads the seccomp mode but has no Landlock calls and cannot install a filter | its source, `src/thread/prctl.rs` |
| `seccompiler` 0.5.0, 2025-03-07, Apache-2.0 OR BSD-3-Clause, pure Rust on `libc`; not needed, since the transient unit installs the filter | crates.io/api/v1/crates/seccompiler |
| A seccomp filter needs no_new_privs or `CAP_SYS_ADMIN`; "BPF programs may not dereference pointers" | docs.kernel.org/userspace-api/seccomp_filter.html |
| An empty `RestrictAddressFamilies=` allow list (`none`) denies all families; sockets passed in and `socketpair()` are unaffected; `systemd-run` sends an empty assignment as that empty allow list, and the word `none` as a family name, which the manager refuses | systemd.exec(5), systemd 255; job `systemd-units` on systemd 255.4 |
| `OpenFile=` opens a file or connects an `AF_UNIX` socket and passes the fd as in sd_listen_fds(3); added in systemd 253 | systemd.service(5), systemd 255 |
| `PrivateNetwork=` in a user manager implies `PrivateUsers=` and needs unprivileged user namespaces | systemd.exec(5), freedesktop.org, systemd 262 |
| `IPAddressAllow=`/`IPAddressDeny=` take addresses, prefixes and `any`, `localhost`, `link-local`, `multicast`; "no effect" where unsupported | systemd.resource-control(5), freedesktop.org, systemd 262 |
| The BPF firewall is skipped with "not running as root" when the manager is not root | github.com/systemd/systemd `src/core/bpf-firewall.c`, `emit_bpf_firewall_warning` |
| Ubuntu 24.04 restricts unprivileged user namespaces by default (`kernel.apparmor_restrict_unprivileged_userns=1`) | Launchpad bug 2046477; ubuntu.com/blog/ubuntu-23-10-restricted-unprivileged-user-namespaces |
| Ubuntu kernels set `CONFIG_LSM="landlock,lockdown,yama,integrity,apparmor"` | Launchpad bug 1953192 (Fix Released); `/boot/config-6.8.0-147-generic` of an Ubuntu 24.04 host |
| GitHub `ubuntu-24.04` runner image 20261116: Ubuntu 24.04.5, kernel 7.0.0-1017-azure, systemd 255.4 | github.com/actions/runner-images `images/ubuntu/Ubuntu2404-Readme.md` |

On the runner kernel 7.0 has Landlock ABI 3 and later and seccomp filters, systemd 255 has
`OpenFile=`, and `systemd-units` already sees a seccomp filter on its units' processes; the first
step of section 5.7 checks the LSM list holds `landlock` on every run.

## Consequences

- A connected connector runs only as a transient user unit with seccomp, Landlock and the broker,
  or not at all; without Landlock only under the owner's `landlock = "off"`. On ABI 3 to 5 it can
  still signal the account's processes.
- A connector cannot open sockets; a wrapped server with its own network stack needs the owner's
  `network = "direct"`, which is not pinned to an address.
- The agent writes a connector into `connectors.dir` only when the owner adds that directory to
  the engine unit's ReadWritePaths in a drop-in (ADR-0042 section 3); connecting stays an owner
  edit of `connectors.enabled`.
- `connectors.log` grows one line per run and is not rotated by ulei. Not decided: real
  connectors, a shared catalogue, log rotation, `ulei status` lines for the runner.

## Rules carried over from retired ADRs

The sections named below are those of the retired record, so an old reference still finds its rule.

### From ADR-0059: The connector contract C11 0.1.0 and the `[connectors]` keys of C9

- Decision 1: C11 is `contracts/c11-connector.schema.json`; where this ADR leaves a shape open, it
  takes the smallest one that fits. `Manifest` is closed and carries no isolation field: `network`,
  `landlock`, `allow`, `read` and `write` exist only as the owner's keys. `name` refuses
  `dialogue`; the program, `command[0]`, is relative without a `..` segment, or under `/usr/`.
  Every `too_large` id of a run is kept in its record, with no cap.
- Decision 2: the lists of `connectors.<name>` (`allow`, `read`, `write`) are comma-separated
  strings, so a path in `read` or `write` cannot contain a comma. `network` and `landlock` take one
  value each, `direct` and `off`.
- Decision 3: a C9 section may hold keys and an item section at once. Its item pattern leaves out
  the names of the keys beside it, which `cargo xtask gen-contracts` requires, and the decoder
  takes no section header that names a key. So a connector cannot be named like a key of
  `connectors`, such as `log` or `enabled`.

### From ADR-0061: The crate `connector-test`, the stdio test connector of C11

- `crates/connector-test` is class 2 with the role "source connector" and the contract C11. The
  pattern a connector writer copies stays small: the SHA-256 of the key file is written in the
  crate on purpose, with no hash crate.

### From ADR-0063: `rustix` in `connector-test` for the socket probes

- The socket probes of the test connector use `rustix` (`net`). They run only when the connector's
  argv names them (`--probe-inet`, `--probe-unix PATH`), and each puts one item with the call's
  answer before the numbered items.

### From ADR-0064: `landlock` in `core` for the connector launcher

- `crates/core` uses the crate `landlock` without default features for the launcher of section 5.2:
  the workspace denies `unsafe`, and `rustix` has no Landlock calls. A domain-less `RestrictSelf`
  reads the kernel's status and tells `ENOSYS`, `EOPNOTSUPP` and the ABI apart, so a refusal names
  the value seen (section 5.6).
- The ruleset handles `AccessFs::from_all` of the kernel's ABI at `CompatLevel::HardRequirement`,
  adds the scopes `Signal` and `AbstractUnixSocket` from ABI 6, and restricts the launcher before
  it executes the connector.
- A kernel with a newer ABI than the crate knows is restricted with the crate's latest; an update
  of the crate extends the handled rights.

### From ADR-0065: `listenfd` in `connector-test` for the broker's fd

- `listenfd` takes the broker's fd (section 5.3) in the test connector and in the custom wrapper.
  Neither std nor `rustix` owns an inherited fd by its number without `unsafe`: opening
  `/proc/self/fd/3` fails with `ENXIO` on a socket, and `pidfd_getfd` is outside the unit's
  `@system-service` filter.
- The connector checks that `LISTEN_PID` names its own process (`listenfd` also accepts a missing
  one), finds `broker` in `LISTEN_FDNAMES` and takes that fd as an `AF_UNIX` stream socket, marked
  close-on-exec. The runner and the launcher only pass the fd on.

### From ADR-0067: The crate `connector-mcp-example`, the MCP wrapper example of C11

- `crates/connector-custom` (ADR-0193) holds the wrapper and `paseka-connector-mcp-synthetic`,
  the stdio MCP server its tests and CI wrap. It is not released yet (section 6).
- It shares no JSON-RPC types with the runner on purpose: the runner's MCP client stays in
  `crates/core`, and `crates/contracts` holds no logic. It closes the broker's fd before it starts
  the wrapped server, which would inherit it, and clears the child's environment.
