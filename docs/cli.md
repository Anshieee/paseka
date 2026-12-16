# `paseka status`

```sh
paseka status [--config PATH]
```

It reads `inbox.socket`, `engine.c6_socket`, `engine.owner_session` and `qb.socket` from
`paseka.toml` (the file from `--config`, else `PASEKA_CONFIG`, else `$XDG_CONFIG_HOME/paseka/paseka.toml`,
else `~/.config/paseka/paseka.toml`), probes the inbox, the engine and the qb gateway at once over
their sockets and prints one line per item within 10 s. It opens no database and writes
nothing. The engine's `PASEKA_*` variables are not read, so a unit that sets them can serve other
sockets than the file names.

```text
inbox: up /run/paseka/inbox.sock (paseka-inbox v0.1.0-0-g0123abc)
queue: pending 0, leased 0, processing 0, deferred 0, uncertain 0, reconciled 0
engine: up /run/paseka/engine.sock (paseka-engine v0.1.0-0-g0123abc)
channel: up
session: owner-session idle since 2026-01-01T09:00:00Z, queue 0, route main
last turn: turn-1 completed at 2026-01-01T09:00:00Z
qb: up /run/qb/gateway.sock (1.0.0)
route main: ready vendor-a/model-a
hive-mcp: up 127.0.0.1:8740 (paseka-hive-mcp v0.1.0-0-g0123abc)
```

The last line is `paseka-hive-mcp` (ADR-0074): an unauthenticated request to `hive_mcp.listen`,
else to the engine's `engine.mcp.hive.url` (then ` (engine.mcp.hive.url)` follows the address),
answered `401`; `hive-mcp: not configured` when the file has neither. It never changes the exit
status.

A daemon that is down is its line with the reason, such as `inbox: down <socket>: connect:
Connection refused` or `engine: down <socket>: no answer within 5 s`; the other daemons are still
reported. Every line, its down forms and reasons are in ADR-0040 section 5. Exit 0 when `inbox`,
`engine`, `channel` and `qb` read `up`; 1 when one of them reads `down` or `unknown`; 2 for a
usage error or a config without one of the four keys, with nothing probed.

## `paseka inbox reconcile`

```sh
paseka inbox reconcile ID --outcome reconciled-delivered --note TEXT [--config PATH]
```

The owner closes an owner-inbox event that is `uncertain` although a later turn delivered its
message (ADR-0099). It reads `inbox.socket` from `paseka.toml` (found as for `paseka status`) and asks
the running `paseka-inbox serve` through C1 `reconcile`; it opens no database. Only an `uncertain`
row closes: it becomes `done` with outcome `reconciled-delivered`, and the daemon stores one audit
line (event, outcome, former reason, note, the caller's uid and pid, time) in the same
transaction. The note is 1 to 500 characters, not blank, on one line; it is visible in the
process list, so it never holds a secret. The assistant's own check of that event, if it is
`uncertain` or still waiting, is closed with it and gets an audit line of its own. The
`uncertain` count of `paseka status` drops by the closed events and its `queue` line counts the
audit lines as `reconciled <n>`.

```text
reconciled hive:card-1:done: done, reconciled-delivered (was expired-processing), by uid 1000 pid 4242 at 2026-01-01T09:00:00Z
```

Exit 0 with that line; 1 with one stderr line when the inbox refused (`404 not_found: event not
found`, `409 conflict: event is pending, not uncertain`, a row already reconciled reads `done
(reconciled-delivered)`) or could not be reached; 2 with one stderr line, nothing sent, for
another outcome, a missing, blank, multi-line or longer note, or an unusable config.

## `paseka inbox unit-failed`

```sh
paseka inbox unit-failed NAME.service [--system] [--config PATH]
```

A failed paseka service reports itself to the agent (ADR-0097 section 6). The service manager
runs it through `paseka-alert@.service`, the failure hook of every paseka user service, or, with
`--system`, through `paseka-system-alert@.service`, the hook of the system units, which runs as
the paseka account; both set `MONITOR_SERVICE_RESULT`, and a start without that variable is
refused. It reads `inbox.root` and `inbox.socket` from `paseka.toml` (found as for `paseka
status`), the last 50 lines (at most 8192 bytes of them) of the unit's user journal, or with
`--system` of the system journal as far as the account may read it, and the host name, and
publishes one owner-inbox event `unit_failed` signed with the producer key. A journal that
cannot be read does not stop it: the event's journal is then one line, `the journal could not be
read: <reason>`.
The agent looks into the failure and fixes it when it can; otherwise it mentions the unit, the
result and what it found once in its next reply. The same unit failing with the same result on
the same UTC day publishes no second event.

```text
core:unit:paseka-backup-0123abcd:exit-code:2026-01-01
```

Exit 0 with the event id; 1 with one stderr line when the host name cannot be read or the inbox
refused or could not be reached; 2 with one stderr line, nothing sent, without
`MONITOR_SERVICE_RESULT`, for a unit that is not `NAME.service`, or an unusable config.
