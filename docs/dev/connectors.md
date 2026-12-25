# The connectors' runner: internals

What [`docs/connectors.md`](../connectors.md) leaves out for the owner: how `paseka-connectors`
schedules, isolates and records a run, how custom connectors are registered and explored, and how
the `google` consent works on the wire. The decisions: ADR-0056 (the runner, contract C11),
ADR-0159 (the registry), ADR-0191 (the grant holder and Gmail and Calendar), ADR-0193 (custom
connectors), ADR-0194 (the secretary's mail and calendar tools).

```sh
paseka-connectors serve [--config PATH]
paseka-connectors list [--config PATH]
paseka-connectors run NAME [--config PATH]
paseka-connectors reset NAME [--config PATH]
paseka-connectors exec NAME DATA_DIR DIR [--key FILE] [--read PATH]... [--write PATH]...
                     [--landlock-off] [--direct [--port N]...] -- PROGRAM [ARG...]
```

## The runner

The runner of the source connectors (ADR-0056, contract C11). It reads `connectors.dir`,
`connectors.enabled`, `connectors.state`, `connectors.log`, `connectors.run_dir`,
`connectors.sync_every`, `memory.socket` and the owner's `[connectors.<name>]` from `paseka.toml`.
`serve` reads them once at start, writes its ready line `paseka-connectors: ready: <n> connectors,
sync every <s> s` on stderr once its schedule is set, and runs each connected connector on its
schedule: due at `max(last start + every, not_before)`, at once for one never run or overdue after
downtime, and then once per period, never once per missed period. It calls C10 `sync` at start and
every `sync_every` seconds (default 900); a failed `sync` is one stderr line. Between due times it
sleeps without a wake-up. At most four runs are in flight; a due run without a free slot starts when
one frees. A connector due while its run is in flight, in `serve` or in a `run` of another process,
is recorded with outcome `busy` and no unit: a run holds the `flock` of
`<connectors.state>/<name>/lock`. A connector's `error` with `rate_limited` and `retry_after` puts
its next run off to the end of that run plus `retry_after`; `runner.json` keeps the last start and
that `not_before`, so a restart keeps the schedule. On SIGTERM or SIGINT `serve` stops the units of
its runs with `systemctl --user stop`, writes their records and exits 0; it exits 2 for a config
without its keys. The connected connectors are the names of `connectors.enabled` (optional) and,
after them, every registered custom connector of `connectors.dir` (see "Custom connectors" below).
Each such name without a valid manifest is one stderr line and is not scheduled. `serve` reads the
directory once at start, so a connector registered later runs after its restart. `list` prints
`name transport every Ns` for each connected name whose directory holds a valid
`connector.json`, and one stderr line for each that does not (exit 1 then). `run`
starts one run of a connector now as a transient service of the user manager, `systemd-run --user
--wait --pipe --collect --unit=paseka-connector-<name>-<unix time>`, with the seccomp and limit
properties of ADR-0056 section 5.1 (no socket of any family, `MemoryMax=256M`, `TasksMax=64`,
`RuntimeMaxSec=` the manifest's `timeout`); the unit's stdio are the runner's pipes. Before it
starts the unit, the runner listens on its network broker `<connectors.run_dir>/<unit>.sock` (mode
0600, `run_dir` created 0700, at most 107 bytes and no colon) for one connection, which the manager
makes through `OpenFile=` and hands to the connector as fd 3 named `broker`; once connected the
runner unlinks the path. On it each C11 `BrokerRequest` line gets one `BrokerReply` line (ADR-0056
section 5.3): `{"ok": "ip:port"}` with the connected TCP socket attached by `SCM_RIGHTS`, or
`{"error": code}`. Only the `host:port` entries of the manifest's `source.addresses` and the owner's
`allow` are connected, resolved at each request and tried with a 10 s connect timeout per address;
an entry that resolves to a loopback, private, shared (`100.64.0.0/10`), link-local, unspecified
(`0.0.0.0/8`, `::`), multicast, broadcast, reserved (`240.0.0.0/4`) or local NAT64
(`64:ff9b:1::/48`) address, or to an IPv6 address embedding such an IPv4 one (mapped, compatible,
`64:ff9b::/96`, 6to4 `2002::/16`), is `not_allowed` unless the owner's `allow` names it; the 33rd
connection of a run is `limit`; a line that is not a `BrokerRequest`, or longer than 4 KiB, ends the
broker. The broker ends with its run on every outcome, a connect in flight included, and leaves no
file in `run_dir`. Under the owner's `network = "direct"` the unit gets
`RestrictAddressFamilies=AF_INET AF_INET6` instead, and the launcher its `--direct` ports, the ports
of `source.addresses` and `allow`; the broker is still passed. The run hands the connector its C11
`Request`: a `stdio` connector gets it as one stdin line and answers C11 `Line`s; an `mcp` connector
is an MCP server on the same pipes, which the runner initializes (protocol `2025-11-25`, client
`mcp` `0.1.0`, an answered version among ADR-0026's) and calls `tools/call` `paseka_pull` with the
`Request` as arguments, again with each page's `cursor` while `more` is true. An `isError` result is
the connector's `Error`; a server request is answered with JSON-RPC error `-32601`, a notification
ignored. A message that is not JSON-RPC 2.0 or not the answer to the pending id, a JSON-RPC error
answer, a result without a C11 `Page` (or with `isError` an `Error`) as `structuredContent`, another
protocol version or `more: true` with the cursor of the call ends the run `protocol`. After the last
page or an error the runner closes the server's stdin and stops its unit if it still runs 3 s later;
the run keeps its outcome. The run puts every item into the archive as C10 `put` with `source` = the
connector's name, as it reads it, puts an item the archive refuses `conflict` once more as a version
under `<external_id>#<at>` (ADR-0056 section 3), sends a `put` the archive does not answer again
every second for up to 30 s (the archive restarting at an install) before it ends the run `archive`,
stores the cursor in `<connectors.state>/<name>/runner.json` once
every item before it was answered, appends one C11 `RunRecord` line naming the unit, the Landlock
ABI and, under `direct`, the connect ports Landlock limited (`connect_ports`) to `connectors.log`
(mode 0600) and prints one stderr line ending in `landlock abi <n>` or `landlock off`, and under
`direct` in `direct connect ports [<ports>]` or `direct connect ports not limited`. A run whose unit
`systemd-run` reports with result `timeout` ends `timeout` with the cursors it stored kept; a
`systemd-run` that cannot start the unit ends the run `refused` with code `unit_start_failed`, and a
broker socket that cannot be bound with code `broker`; a run the runner ends early (`protocol`,
`archive`) has its unit stopped through `systemctl --user stop`. A stdout line or an item of an MCP
page over 1 MiB plus 4 KiB is not kept: an item whose top-level `external_id` is readable anywhere
in it counts as `too_large` with that id, and any other such line or item ends the run `protocol`;
an MCP result's `content` is skipped unread. The owner's `read`, `write` and `landlock = "off"` of
`[connectors.<name>]` reach the launcher in its argv; `read` and `write` must be absolute. The key
a manifest's `key` names comes from the owner's `key_file`, an absolute path of an existing file
the runner never reads, or from `secrets`, comma-separated names of stash secrets (`stash.dir`,
else the stash's default): the runner reads them before the unit starts and writes them into
`<connectors.run_dir>/<unit>.key`, mode 0600, one line per secret, its name, `=` and its value as a
JSON string, and removes that file when the run ends, on every outcome. Either path is the
`Request.key_file` and the launcher's `--key`. A secret the stash does not hold or cannot open
ends the run `refused` with code `key_unreadable` naming it, before the unit starts and with no
file written; a `key_file` that is not set or not a file with `key_not_configured`; both keys set
with `owner_record`. A key that names a registry entry with an OAuth grant, such as `google`, is
never a file: `secrets` must name it, `key_file` for it is `owner_record`, `Request.key_file` is
null, and the run's broker holds the grant. The connector then sends each request as a C11
`BrokerCall` without credentials; the broker sends only the operations the registry declares for
the grant that a scheduled run may make (`read`), through its sibling `paseka-connectors-https`,
which refreshes the token and adds it (ADR-0191). No value reaches `connectors.log` or stderr. Exit 0
for outcome `ok`, 1 for any other, 2 for a usage error, a config without its keys or a connector
that is not connected or has no valid manifest. `reset` clears the stored cursor, so the next run
starts from the beginning of the source; it refuses, exit 1, while a run of the connector is in
flight.

`exec` is the launcher the unit runs, not a command for the owner. It refuses unless
`/proc/self/status` shows `NoNewPrivs: 1` and `Seccomp: 2` and `/proc/self/cgroup` ends in the unit
`paseka-connector-<NAME>-<unix time>.service`. Unless `--landlock-off`, it then restricts itself with
Landlock (ADR-0056 section 5.2): read and execute on `/usr`, `/etc`, `/lib`, `/lib64`, `/bin`,
`/sbin` and `DIR`, read on `/proc`, the random and zero devices and `--read` paths, read and write
on `/dev/null`, read on the `--key` file alone, and every right but execute on `DATA_DIR` and the
`--write` paths; it needs ABI 3 or later and sets the signal and abstract socket scopes from ABI 6.
With `--direct` on ABI 4 or later it also limits TCP connect to the `--port` values
(`LANDLOCK_ACCESS_NET_CONNECT_TCP`); UDP, DNS included, is not limited. A kernel without Landlock or
below ABI 3 refuses with code `landlock` and a reason naming `ENOSYS`, `EOPNOTSUPP` or the ABI seen.
It then writes `paseka-connectors: exec landlock abi <n>`, followed by ` connect <ports>`
(comma-separated, or `none`) when it limits connect ports, or `paseka-connectors: exec landlock off`
on stderr, clears the environment, sets `HOME` and `TMPDIR` to `DATA_DIR`, `PATH=/usr/bin:/bin` and
`LANG=C.UTF-8`, keeps `LISTEN_FDS`, `LISTEN_FDNAMES` and `LISTEN_PID`, and executes the connector in
`DATA_DIR`. A refusal is one stderr line `paseka-connectors: exec refused <code>: <reason>` and exit
125, which the run records as outcome `refused` with that code. A program that is missing, or a link
in `DIR` to one outside the execute paths, fails `execve` after the Landlock line; that refusal has
code `exec_failed`, and the run takes it only as the line right after the Landlock line.


## Custom connectors


The owner's own source runs as a connector of one of three kinds (ADR-0193): `mcp`, an MCP server
over stdio, `cli`, a program that prints one JSON document, or `api`, an HTTPS source read with an
API key from the stash. The plugin host's client operation
`connector_custom_add {connector, kind, command}` registers an `mcp` or `cli` one: it writes
`<connectors.dir>/<name>/connector.json`, whose command is the wrapper `bin/paseka-connector-custom`
(copied from the install's binaries) with `--kind`, `--recipe <dir>/recipe.json` and the owner's
command after `--`, runs it every hour and lists no source addresses, then the empty marker file
`custom`. The name must be a connector name that is neither in the connector registry below nor an
existing directory. `connector_custom_remove {connector}` deletes that directory and the
connector's state, and refuses one without the marker. A marked directory is connected without an
edit of `connectors.enabled`, and only while its command starts with the wrapper. The goals run
reads the same directory, so the connector's items reach it as an archive source.

The wrapper maps the source's answer by the connector's `recipe.json`. Until one is written the
connector is unexplored: each run explores it read-only and writes what the source offers to
`<connectors.state>/<name>/listing.json` (mode 0600, at most 256 KiB): an MCP server's tools with
their descriptions, input schemas, annotations and whether the read-only rule allows them, and one
small sample of each allowed tool's answer, a `cli` program's first 32 KiB, or an `api` source's
status and first 32 KiB of one `GET` of its explore path. The run then ends `error` with code
`internal` and "unexplored: listing stored, no recipe", and stores no item. The next goals run
(`paseka-aims`) writes the recipe: for at most three such connectors a run, it asks the model once
each, with no tools and the listing as data, drops a recipe whose MCP tool the listing does not
show allowed or whose `api` path leaves the registered host, and has the plugin host write it with
`connector_custom_recipe {connector, args}`, which the connector's wrapper checks first. That
operation refuses a connector `connector_custom_add` did not register and never replaces an
existing `recipe.json`, so a recipe the owner wrote stays. The wrapper runs nothing
that may change the source: an MCP tool runs only while the server's live `tools/list` annotates it
`readOnlyHint: true` and not `destructiveHint: true`, checked on every run, and a `cli` connector
runs only while the owner's `[connectors.<name>]` grants no `network`, `write`, `allow` or
`landlock`, so the program has no socket and writes only its temporary directory. A refusal ends the
run `error` with code `internal` and names the tool or the command.

An `api` source is registered with `connector_custom_add {connector, kind: "api", args}`, whose
`args` are `host` (a lowercase DNS name reached at 443; an IP literal, `localhost`, a port or a path
is `invalid`), `header` (default `Authorization`), `prefix` (default `Bearer `), `secret`, the name
of the stash secret that holds the key, and `explore`, the absolute path an unexplored source's run
reads (default `/`; a space or a control character is `invalid`). The add writes `api.json` with
them beside the manifest, whose command runs the wrapper with `--kind api` and no program. Its
recipe names a `path` (`/PATH` with a fixed query, or an `https://` URL of the same host) in place
of a tool, and `after` and `limit` name query parameters; each page is one `GET`. The runner reads
the secret before the unit starts (a missing one ends the run `refused` with code `key_unreadable`)
and hands it only to the broker's `paseka-connectors-https`, which adds `<header>: <prefix><key>` to
each call; the connector never sees the key. Only `GET` and `HEAD` to the registered host are sent:
the wrapper refuses anything else, and the broker answers any other call `not_declared`. HTTP 401
and 403 end the run `error` with code `auth_failed`, 429 and 5xx with `source_unavailable`.

## The `google` consent

The consent goes through the dashboard: `POST /api/connectors/google/authorize` answers the consent
page, which asks every service's scope at once with offline access, the scopes granted before
included and the consent screen forced, and a `state` of 256 random bits that the plugin host keeps
for ten minutes for that session and spends once; without a usable client it answers what to send
instead. Google sends the browser to the callback `<api.url>/api/connectors/google/callback`, which
needs the session and its own `state`, and the plugin host has `paseka-tg connector-grant google`
exchange the code at `oauth2.googleapis.com/token` and store `GOOGLE_OAUTH_TOKEN`, the refresh token
and the granted scopes. Every outcome redirects to
`#/settings/connectors?connector=google&outcome=granted`, or `outcome=refused&reason=` `denied`
(Google's `error`), `state` (unknown, spent, expired or another session's), `client`, `exchange`,
`session` or `unavailable`, and stores nothing unless granted; no code, token or secret is in a
URL, a log line or an answer. Each check's refresh keeps the scopes Google names as granted; a 400
or 401 `invalid_grant` fails it with "consent again", which also covers a revoked grant. The
connectors' answer gives `google` its `services` with `granted` from the stored scopes and its
`redirect_uri`.

On the Settings, Connectors page a box follows `granted`; pressing one changes no box and opens the
guide, which sends one `POST /api/connectors/google/authorize`. The authorize answer's `url` gives
the guide's button "Continue to Google", which opens the consent page in the same tab; its `todo`
shows in the button's place, and a failure is a line inside the guide.

## The registry's checks

The registry is `paseka_stash::connectors`. `paseka doctor` and the Settings, Connectors page both
run an entry's check through `paseka-tg connector NAME`, which sends the key only in the check's
request and never prints it. The processes read a key from the stash of their config at each call:
`paseka-web` reads only `EXA_API_KEY`, `paseka-tg` only `GROQ_API_KEY`; `engine.web_base_url`,
`telegram.stt_base_url` and `telegram.stt_model` choose the endpoints. The secretary's mail and
calendar tools reach Google through `paseka-connectors serve` over its socket
`<connectors.run_dir>/assistant.sock`, which holds the grant.
