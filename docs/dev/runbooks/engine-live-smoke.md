# Runbook: end-to-end live smoke of `paseka-tg`, `paseka-engine` and `qb gateway`

A manual procedure, never run in CI: CI and tests reach only fakes (`crates/engine/AGENTS.md`,
ADR-0042 section 9). The owner runs it on the deployment host. One scenario, in order: qb from
the release that `ecosystem.lock` pins (never downgraded), the paseka release installed with
`deploy/install.sh`, one `paseka.toml`, the three user units, then turns through Telegram on a
route with a subscription login and an API-key login, and inbox events. Every step names its command, what Telegram,
`paseka status`, the engine journal and qb show, how to tell pass from fail, and how to roll the
step back. A step that fails stops the run: record the command, its output and exit code, the
`paseka status` lines, the journal rows of the turn and `journalctl --user -u <unit> -n 50` of each
paseka unit, then roll back from that step upwards.

Placeholders. Fill them on the host only; never write a value into this repository.

| Placeholder | Meaning |
|---|---|
| `<PASEKA_USER>`, `<PASEKA_UID>` | The account that runs the paseka units, and its uid. |
| `<QB_USER>`, `<QB_UID>` | The account that owns the qb credentials and runs `qb gateway`, and its uid. |
| `<QB_GROUP>` | A group of `<QB_USER>` that `<PASEKA_USER>` joins to reach the gateway socket. |
| `<QB_SOCKET_DIR>` | A directory for the gateway socket, owned by `<QB_USER>` and `<QB_GROUP>`, mode 2750, outside `<QB_USER>`'s runtime directory (which is 0700) and outside `/tmp` and `/var/tmp`, which PrivateTmp hides from the engine unit. Its setgid bit gives the socket the group `<QB_GROUP>`, which need not be `<QB_USER>`'s primary group. |
| `<QB_GATEWAY_SOCKET>` | `<QB_SOCKET_DIR>/gateway.sock`. |
| `<QBD_SOCKET>`, `<QBD_CONFIG>` | Socket and config file of the system `qbd` (qb's defaults: `docs/config.md` and `README.md` at the pin). |
| `<QB_REPO>`, `<QB_COMMIT>`, `<QB_VERSION>`, `<QB_ARTIFACT>`, `<QB_SHA256>` | `repo`, `commit`, `version`, `artifact` and `sha256` of `[products.qb]` in `ecosystem.lock`. |
| `<QB_DOWNLOAD>` | An empty directory for the qb release binary. |
| `<QB_CHECKOUT>` | An empty directory for a checkout of the pin (unit files and docs; nothing is built). |
| `<QB_CREDENTIALS_DIR>` | Directory of the gateway's credential files, mode 0700, owned by `<QB_USER>`. |
| `<QB_LOGIN_SUB>` | The qbd and gateway login of the subscription (an OAuth login). |
| `<QB_LOGIN_KEY>` | The qbd and gateway login of the API key. |
| `<VENDOR_SUB>`, `<VENDOR_KEY>` | qbd vendors of these two logins, one each. |
| `<SUB_WINDOWS>` | The quota windows of `<VENDOR_SUB>` in qbd's `[[vendors]]` form. |
| `<MODEL_SUB>`, `<MODEL_KEY>` | Model ids each vendor serves. |
| `<QB_ROLE>` | The qbd role of the gateway's routes. |
| `<ROUTE_MAIN>` | Route alias: the ladder of `<QB_ROLE>`, subscription first, key last. |
| `<ROUTE_KEY>` | Route alias: a pin of `<VENDOR_KEY>` and `<MODEL_KEY>`. |
| `<KEY_ENV_FILE>`, `<KEY_VAR>` | An env-file holding the API key, and the name of its line. |
| `<COMMIT>` | The paseka commit under test. |
| `<PASEKA_CHECKOUT>` | A checkout of `<COMMIT>`. |
| `<RELEASE_DIR>` | An empty directory for the release files of `<COMMIT>`. |
| `<CONFIG_HOME>`, `<STATE_HOME>`, `<RUNTIME_DIR>` | `$XDG_CONFIG_HOME` (default `$HOME/.config`), `$XDG_STATE_HOME` (default `$HOME/.local/state`) and `$XDG_RUNTIME_DIR` of `<PASEKA_USER>`, written out as absolute paths. |
| `<BOT_TOKEN_FILE>` | File holding the token of a Telegram bot that no other process polls, mode 0600, owned by `<PASEKA_USER>`. |
| `<OWNER_CHAT_ID>` | The owner's Telegram user id, which is also the id of the owner's direct chat with the bot. |
| `<HERMES_HOME>/profiles/<PROFILE>` | The reference agent's profile whose `SOUL.md` the smoke copies, read only. |
| `<SMOKE_DIR>` | A fresh directory of `<PASEKA_USER>` for the `paseka-engine run` checks. |
| `<BACKUP_DIR>` | A fresh directory of `<PASEKA_USER>` for a copy of an earlier paseka deployment (step 6). |
| `<EVENT_ID_IDLE>`, `<EVENT_ID_BUSY>` | Two event ids not used before on this inbox, matching `^[a-zA-Z0-9:_-]{1,96}$`. |
| `<MCP_URL>`, `<MCP_TOOL>` | A loopback `http://` URL of a Streamable HTTP MCP server run for the smoke, and a tool of it that has no side effects. |

Shell helpers, as `<PASEKA_USER>`, used from step 7 on: (the journal runs WAL, ADR-0108, so a `sqlite3 -readonly` read
never blocks the engine's writes):

```sh
J=<STATE_HOME>/paseka/engine/journal.sqlite3
S='agent:main:telegram:dm:<OWNER_CHAT_ID>'
c1() { curl -sS --unix-socket <RUNTIME_DIR>/paseka/inbox.sock -H 'Content-Type: application/json' -d "$2" "http://localhost/v1/$1"; echo; }
steps() {
  sqlite3 -readonly "$J" "SELECT turn, step, json_extract(route, '$.login_label'),
    json_extract(route, '$.vendor'), json_extract(route, '$.model') FROM steps
    WHERE session = (SELECT max(id) FROM sessions WHERE key = '$S') ORDER BY turn DESC, step DESC LIMIT 6"
}
```

## 1. Accounts, groups and the socket directory

As root:

```sh
id <PASEKA_USER>; id <QB_USER>
loginctl show-user <PASEKA_USER> -p Linger; loginctl show-user <QB_USER> -p Linger
usermod -aG <QB_GROUP> <PASEKA_USER>
install -d -o <QB_USER> -g <QB_GROUP> -m 2750 <QB_SOCKET_DIR>
```

Expected: both accounts exist, both print `Linger=yes`, and `<QB_SOCKET_DIR>` is
`drwxr-s---` of `<QB_USER>:<QB_GROUP>`. `<PASEKA_USER>`'s user manager has the new group only when
it starts after the `usermod`: `systemd-run --user --wait --pipe id -G`, run as `<PASEKA_USER>`,
must list `<QB_GROUP>`; until it does, restart that manager (`systemctl restart
user@<PASEKA_UID>.service`), which restarts every user unit of `<PASEKA_USER>`. A directory under
`/run` is gone after a reboot; create it again before step 7.

Pass: the group shows in the manager's list. Fail: it does not after the restart.

Roll back: `gpasswd -d <PASEKA_USER> <QB_GROUP>`, `rmdir <QB_SOCKET_DIR>`.

## 2. qb from the release of the pin

qb comes only from the release artifact that `[products.qb]` of `ecosystem.lock` names, checked
against its `sha256`; nothing is built on the host, and a qb already on the host is never
replaced by a lower version: `qbd` and the other clients of the host may need what it has
(ADR-0038 section 1). As `<QB_USER>`:

```sh
grep -E '^(version|commit|artifact|sha256) = ' <PASEKA_CHECKOUT>/ecosystem.lock
for b in /usr/local/bin/qb ~/.local/bin/qb; do [ -x "$b" ] && echo "$b: $("$b" --version)"; done
```

Compare each installed version with `<QB_VERSION>`, the pin's `version`:

- equal, and `sha256sum` of the binary prints `<QB_SHA256>`: it is the pin's binary; skip to
  the checkout below and install nothing.
- higher: keep it. qb keeps its wire contracts compatible within a major version, so the
  engine works with it; note both versions in the run's record and install nothing.
- lower, or none: install the artifact as below.

```sh
mkdir <QB_DOWNLOAD> && cd <QB_DOWNLOAD>
curl -fsSL -o qb <QB_ARTIFACT>
echo '<QB_SHA256>  qb' | sha256sum -c -
chmod 0755 qb && ./qb --version
install -D -m 0755 qb ~/.local/bin/qb
```

`qbd` runs `/usr/local/bin/qb`. Only when that one is absent or lower than `<QB_VERSION>`, as root,
keeping the binary it replaces:

```sh
cp -p /usr/local/bin/qb /usr/local/bin/qb.before-smoke   # only when one is there
install -m 0755 <QB_DOWNLOAD>/qb /usr/local/bin/qb
```

and restart `qbd` as in step 3. Then a checkout of the pin for qb's unit files and docs, from
which nothing is built:

```sh
git init -q <QB_CHECKOUT>
git -C <QB_CHECKOUT> fetch -q --depth 1 <QB_REPO> <QB_COMMIT>
git -C <QB_CHECKOUT> checkout -q FETCH_HEAD
sha256sum <QB_CHECKOUT>/docs/openapi-gateway.json
```

Expected: `sha256sum -c` prints `qb: OK`, `qb --version` prints `qb <QB_VERSION> (` and the
first 12 hex digits of `<QB_COMMIT>`, every qb on the host is at `<QB_VERSION>` or higher, and the
gateway contract's sum equals the one ADR-0038 section 1 gives (paseka's C4G is that file byte for
byte).

Pass: all hold. Fail: a sum that does not match (install nothing), or another gateway contract
sum.

Roll back: only what this step installed. `rm ~/.local/bin/qb` when it was installed here; as root
`mv /usr/local/bin/qb.before-smoke /usr/local/bin/qb` (or `rm /usr/local/bin/qb` when there was
none) and restart `qbd` as in step 3, only when this step replaced it; `rm -r <QB_DOWNLOAD>
<QB_CHECKOUT>`.

## 3. qbd: vendors, logins, role and the gateway as a client

When `qbd` is absent, install it as qb's `README.md` at the pin says ("Install as a service",
the group `qb-clients`, `deploy/systemd/qbd.socket` and `qbd.service`), and add `<QB_USER>` to
`qb-clients` (`usermod -aG qb-clients <QB_USER>`, as root). `<QB_USER>`'s user manager, which
runs the gateway of step 4, has the new group only when it starts after the `usermod`:
`systemd-run --user --wait --pipe id -Gn`, run as `<QB_USER>`, must list `qb-clients`; until it
does, restart that manager (`systemctl restart user@<QB_UID>.service`), which restarts every user
unit of `<QB_USER>`. Then, as root, keep the config and add the smoke's items (format: qb
`docs/config.md`, sections `[[vendors]]` to `[[clients]]`):

```sh
cp -p <QBD_CONFIG> <QBD_CONFIG>.before-smoke
```

```toml
[[vendors]]
name = "<VENDOR_SUB>"
windows = <SUB_WINDOWS>

[[vendors]]
name = "<VENDOR_KEY>"
windows = []

[[logins]]
name = "<QB_LOGIN_SUB>"
vendor = "<VENDOR_SUB>"

[[logins]]
name = "<QB_LOGIN_KEY>"
vendor = "<VENDOR_KEY>"

# Subscription first, the key as the last tier.
[[roles]]
name = "<QB_ROLE>"

[[roles.ladder]]
difficulty = 1
candidates = [
  { vendor = "<VENDOR_SUB>", model = "<MODEL_SUB>", tier = 1 },
  { vendor = "<VENDOR_KEY>", model = "<MODEL_KEY>", tier = 2 },
]

[[clients]]
name = "smoke-gateway"
uid = <QB_UID>
role = "<QB_ROLE>"
```

A `uid` is unique among qbd's clients, and under qb's shipped `qbd.service` it matches no caller
(`PrivateUsers=yes`): there, or when `<QB_UID>` is a client already, identify the gateway by
bearer instead (qb `docs/runbooks/hermes-secretary-cutover.md`, "qbd, if absent").

```sh
systemctl restart qbd.service
qb --socket <QBD_SOCKET> state          # as <QB_USER>
```

Expected: `qbd` restarts without a config line on stderr (`journalctl -u qbd -n 20`), and
`state` lists `<QB_LOGIN_SUB>` and `<QB_LOGIN_KEY>`. Note `[outcomes] rate_limit_backoff_s` of
`<QBD_CONFIG>` (default 60): step 10 runs within it.

Pass: both logins listed. Fail: exit code 2 of `qbd` with a field path, or a 401 to `state`
(`<QB_USER>` is not a client).

Roll back: `mv <QBD_CONFIG>.before-smoke <QBD_CONFIG>`, `systemctl restart qbd.service`. A
restart replays qbd's journal, so leases and marks of the other logins survive it (qb
`docs/journal.md`).

## 4. qb gateway: credentials, config and unit

As `<QB_USER>`, who must run no `qb-gateway.service` yet (`systemctl --user is-active
qb-gateway.service` prints `inactive`; on a host where it runs one, take another `<QB_USER>`).
The subscription login gets a sign-in of its own, never a credential another client refreshes;
the key comes from its env-file (qb `docs/config.md`, "Signing in" and "Importing credentials").
`~/.config/qb/gateway.toml`:

```toml
socket = "<QB_GATEWAY_SOCKET>"
socket_mode = 0o660
qbd_socket = "<QBD_SOCKET>"

# The engine runs as another uid.
[[clients]]
name = "paseka-engine"
uid = <PASEKA_UID>

[[logins]]
name = "<QB_LOGIN_SUB>"
kind = "oauth_anthropic"
credentials = "<QB_CREDENTIALS_DIR>/<QB_LOGIN_SUB>.json"

[[logins]]
name = "<QB_LOGIN_KEY>"
kind = "api_key"
api = "anthropic"
credentials = "<QB_CREDENTIALS_DIR>/<QB_LOGIN_KEY>.json"

[[routes]]
alias = "<ROUTE_MAIN>"
role = "<QB_ROLE>"
difficulty = 1
expected_minutes = 2

[[routes]]
alias = "<ROUTE_KEY>"
role = "<QB_ROLE>"
vendor = "<VENDOR_KEY>"
model = "<MODEL_KEY>"
expected_minutes = 2
```

A ChatGPT subscription is `kind = "chatgpt_oauth"`, and a key of another API family takes its
`api` (qb `docs/config.md`, "Gateway config").

```sh
install -d -m 0700 <QB_CREDENTIALS_DIR>
qb login --config ~/.config/qb/gateway.toml <QB_LOGIN_SUB>
qb login import --config ~/.config/qb/gateway.toml --from env --source <KEY_ENV_FILE> \
  --var <KEY_VAR> <QB_LOGIN_KEY>
install -D -m 0644 <QB_CHECKOUT>/deploy/systemd/qb-gateway.service \
  ~/.config/systemd/user/qb-gateway.service
systemctl --user daemon-reload
systemctl --user enable --now qb-gateway.service
qb --socket <QB_GATEWAY_SOCKET> health
curl -sS --unix-socket <QB_GATEWAY_SOCKET> http://localhost/v1/model/routes; echo
```

Then as `<PASEKA_USER>`:

```sh
curl -sS --unix-socket <QB_GATEWAY_SOCKET> http://localhost/v1/model/routes; echo
```

Expected: `qb login` prints an authorize URL and, after the pasted code, one line naming the
file; neither command prints a token. `journalctl --user -u qb-gateway -n 20` holds no
`gateway:` error. `ls -l <QB_GATEWAY_SOCKET>` shows `srw-rw----` of `<QB_USER>:<QB_GROUP>`.
Both `routes` calls answer `{"routes": [...]}` with `<ROUTE_KEY>` `ready` and its vendor and
model, and `<ROUTE_MAIN>` `ready` (C4G `GET /v1/model/routes`, ADR-0038).

Pass: the second `routes` call, as `<PASEKA_USER>`, answers. Fail: exit code 2 of the gateway
with a field path; `Permission denied` on the socket (step 1); a 401 `auth` (`<PASEKA_UID>` is not
in `[[clients]]`).

Roll back: `systemctl --user disable --now qb-gateway.service`, `rm
~/.config/systemd/user/qb-gateway.service ~/.config/qb/gateway.toml`, `systemctl --user
daemon-reload`, `rm -r <QB_CREDENTIALS_DIR>`. The sign-in of `<QB_LOGIN_SUB>` stays valid at the
vendor until revoked there.

## 5. The paseka release of `<COMMIT>`

As `<PASEKA_USER>`, from the artifact `paseka-x86_64-unknown-linux-musl` of the CI run of `<COMMIT>`
(docs/install.md; ADR-0042 section 10):

```sh
unzip paseka-x86_64-unknown-linux-musl.zip -d <RELEASE_DIR>
(cd <RELEASE_DIR> && sha256sum -c SHA256SUMS)
<PASEKA_CHECKOUT>/deploy/install.sh <RELEASE_DIR>
~/.local/bin/paseka --version
```

Expected: `sha256sum -c` prints `OK` for every file of the release, and `SHA256SUMS` equals
the `SHA256SUMS` notice of the run's `release` job.
The script prints `installed` or `unchanged` for each binary in `$HOME/.local/bin` and each unit in
`<CONFIG_HOME>/systemd/user`, the line `write <CONFIG_HOME>/paseka/paseka.toml before the first start`
and the `systemctl --user` commands; it starts nothing. `paseka --version`
prints `paseka <identity>`, its line in the `versions` notice of the run's `release` job (ADR-0109).

Pass: exit 0 and the binaries in place. Fail: `install.sh: verify: ...` (a file does not
match `SHA256SUMS`; nothing was copied) or another `install.sh: <step>: <reason>` line.

Roll back: remove the files the script reported `installed`; `systemctl --user daemon-reload`. A
release that was in place before is not installed again: upgrades only go forward (ADR-0173).

## 6. `paseka.toml`, the brain files and the inbox root

As `<PASEKA_USER>`. The roll back of this step and step 15 remove `<CONFIG_HOME>/paseka` and
`<STATE_HOME>/paseka` whole, so `<PASEKA_USER>` must have no paseka deployment there:

```sh
ls -d <CONFIG_HOME>/paseka <STATE_HOME>/paseka
```

Expected: `No such file or directory` for both. When either exists, the account has a paseka
deployment: take another `<PASEKA_USER>`, or stop its units (`systemctl --user stop
paseka-tg.service paseka-inbox.service paseka-engine.service`) and keep a copy first, then copy it back
after the roll back:

```sh
install -d -m 0700 <BACKUP_DIR>
cp -a <CONFIG_HOME>/paseka <BACKUP_DIR>/config-paseka
cp -a <STATE_HOME>/paseka <BACKUP_DIR>/state-paseka
```

`paseka.toml` is written from `docs/paseka.example.toml` (ADR-0040 sections 2 and 3). The written
paths follow the layout of ADR-0042 section 3, which the units' `ReadWritePaths` allow; every
other key of the example stays out:

```sh
umask 077
mkdir -p <CONFIG_HOME>/paseka <STATE_HOME>/paseka/engine/brain/skills <STATE_HOME>/paseka/inbox
cp <HERMES_HOME>/profiles/<PROFILE>/SOUL.md <STATE_HOME>/paseka/engine/brain/SOUL.md
touch <STATE_HOME>/paseka/inbox/ENABLED
"${EDITOR:-vi}" <CONFIG_HOME>/paseka/paseka.toml
```

```toml
[inbox]
root = "<STATE_HOME>/paseka/inbox"
socket = "<RUNTIME_DIR>/paseka/inbox.sock"
deliver = true

[engine]
journal = "<STATE_HOME>/paseka/engine/journal.sqlite3"
c6_socket = "<RUNTIME_DIR>/paseka/c6.sock"
owner_session = "agent:main:telegram:dm:<OWNER_CHAT_ID>"
default_route = "<ROUTE_MAIN>"
service_unit = "paseka-engine.service"
main_channel = "telegram"
soul_file = "<STATE_HOME>/paseka/engine/brain/SOUL.md"
memory_file = "<STATE_HOME>/paseka/engine/brain/memories/MEMORY.md"
user_file = "<STATE_HOME>/paseka/engine/brain/memories/USER.md"
skills_dir = "<STATE_HOME>/paseka/engine/brain/skills"
terminal_output = "<STATE_HOME>/paseka/engine/terminal"

[engine.compression]
route = "<ROUTE_MAIN>"

[qb]
socket = "<QB_GATEWAY_SOCKET>"

[telegram]
token_file = "<BOT_TOKEN_FILE>"
owner_ids = "<OWNER_CHAT_ID>"
attachments_dir = "<STATE_HOME>/paseka/telegram/attachments"
```

- `owner_session` is the key `paseka-tg` gives the owner's direct chat (ADR-0033 section 3); with
  another key the engine refuses the channel's `inbox_turns` and no inbox event is delivered
  (ADR-0036 section 5).
- `inbox/ENABLED` exists before `paseka-inbox` starts: the delivery loop checks it at start
  (ADR-0036 section 1).
- The SOUL.md is a copy; nothing is written under `<HERMES_HOME>`. The memory files start
  absent, so the system prompt has no MEMORY and USER PROFILE blocks (ADR-0020).
- No `PASEKA_*` setting variable may reach the units: each wins over its key in `paseka-engine`
  (ADR-0040 section 2), and no unit sets one (ADR-0042 section 2).

```sh
systemctl --user show-environment | grep '^PASEKA_'
stat -c '%a %U' <CONFIG_HOME>/paseka/paseka.toml <BOT_TOKEN_FILE>
printf %s <RUNTIME_DIR>/paseka/c6.sock | wc -c
```

Expected: `grep` prints nothing, both files are `600 <PASEKA_USER>`, the socket path has at most
107 bytes.

Pass: all three hold. Fail: a `PASEKA_` line (remove it with `systemctl --user unset-environment`
or from `environment.d`), a wider mode, a longer path.

The `paseka-engine run` lines of steps 10 and 14 use a config and a journal of their own: write
`<SMOKE_DIR>/brain/SOUL.md`, `<SMOKE_DIR>/brain/memories/MEMORY.md` and
`<SMOKE_DIR>/brain/memories/USER.md` for the smoke, then `<SMOKE_DIR>/paseka.toml`:

```toml
[qb]
socket = "<QB_GATEWAY_SOCKET>"

[engine]
journal = "<SMOKE_DIR>/a/journal.sqlite3"
terminal_output = "<SMOKE_DIR>/a/terminal-output"
soul_file = "<SMOKE_DIR>/brain/SOUL.md"
memory_file = "<SMOKE_DIR>/brain/memories/MEMORY.md"
user_file = "<SMOKE_DIR>/brain/memories/USER.md"
skills_dir = "<SMOKE_DIR>/brain/skills"
```

Run those lines from a plain login or ssh shell. A shell whose environment comes from a systemd
service (one a service's process opened with `su` or `systemd-run --scope`, for instance) carries
the service's `INVOCATION_ID` into a cgroup that names no service, and `paseka-engine run` then
exits 1 with `running under systemd (INVOCATION_ID is set) but /proc/self/cgroup names no service
unit; set engine.service_unit`: there run it as `env -u INVOCATION_ID paseka-engine run ...`
(section "paseka-engine run" below).

Roll back: `rm -r <CONFIG_HOME>/paseka <STATE_HOME>/paseka <SMOKE_DIR>`.

## 7. Start the units and `paseka status`

The four namespace options of the units (`ProtectSystem`, `ProtectHome`, `ReadWritePaths`,
`PrivateTmp`) apply only where the user manager may create an unprivileged user namespace; the
other hardening always applies (ADR-0042 section 8). The steps below give the same results
either way. Whether this host lets the manager create one, and the drop-in or system unit that
keeps the engine's tools from the host's secrets, is part 6 of
`docs/dev/runbooks/mvp-pilot-cutover.md` (ADR-0069); on a host that runs another assistant as the same
account, do that part before this step. Where the engine runs as a system unit, its `systemctl
--user` lines below are skipped by its drop-in, and its log is `journalctl -u paseka-engine`.

As `<PASEKA_USER>`:

```sh
systemctl --user daemon-reload
systemctl --user enable --now paseka-engine.service paseka-inbox.service paseka-tg.service
~/.local/bin/paseka status; echo "exit $?"
```

Expected (ADR-0040 section 5, ADR-0042 sections 4 and 7, ADR-0074, ADR-0109):

```text
inbox: up <RUNTIME_DIR>/paseka/inbox.sock (paseka-inbox <identity>)
queue: pending 0, leased 0, processing 0, deferred 0, uncertain 0, reconciled 0
engine: up <RUNTIME_DIR>/paseka/c6.sock (paseka-engine <identity>)
channel: up
session: agent:main:telegram:dm:<OWNER_CHAT_ID> idle since <time>, queue 0, route <ROUTE_MAIN>
last turn: none
qb: up <QB_GATEWAY_SOCKET> (<version>)
route <ROUTE_KEY>: ready <VENDOR_KEY>/<MODEL_KEY>
route <ROUTE_MAIN>: ready
hive-mcp: not configured
exit 0
```

The two `route` lines come in qb's order of the aliases. The `hive-mcp` line reads `up` only once
`docs/dev/runbooks/mvp-pilot-cutover.md` item 4.6 is set up, and never changes the exit status
(ADR-0074); up, it ends in `(paseka-hive-mcp <identity>)`. `<identity>` is the build identity
the release's `paseka --version` prints. `journalctl --user -u paseka-inbox -n 20`
has no `owner inbox delivery off` line, and `journalctl --user -u paseka-engine -n 20` holds
`paseka-engine ready <RUNTIME_DIR>/paseka/c6.sock`.

Pass: exit 0 with `channel: up`. Fail: exit 1 with a `down` or `unknown` line; its reason names
the cause (`connect: ...`, `runs as uid ...`, `401 auth` from qb, `no channel holds
inbox_turns` when `owner_session` or `owner_ids` is wrong). A unit that keeps restarting shows
its one stderr line in its journal (ADR-0042 section 7); exit 2 of `paseka status` is a config it
refused, with the line of ADR-0040 section 2.

Roll back: `systemctl --user disable --now paseka-tg.service paseka-inbox.service
paseka-engine.service`.

## 8. A turn with tools on the subscription

In Telegram, from the owner's account, to the smoke bot:

```text
Use the terminal tool to run `uname -s`, then use write_file to save its output to <STATE_HOME>/paseka/engine/smoke/tool-turn.txt, then reply with that output only.
```

Then, as `<PASEKA_USER>` once the reply is there, and as `<QB_USER>`:

```sh
~/.local/bin/paseka status
steps
cat <STATE_HOME>/paseka/engine/smoke/tool-turn.txt
qb --socket <QBD_SOCKET> state          # as <QB_USER>
```

Expected:

- Telegram: typing while the turn runs, no message for the model's text between tool calls,
  then the reply `Linux` to the owner's message (ADR-0034 section 2).
- `paseka status`: `session: ... idle since <time>, queue 0, route <ROUTE_MAIN>` and `last turn:
  <turn> completed at <time>`.
- Journal: at least two steps of the turn, each with `<QB_LOGIN_SUB>`, `<VENDOR_SUB>` and
  `<MODEL_SUB>` (C4G `RouteInfo`, ADR-0038); the file holds `Linux`.
- qb: `<QB_LOGIN_SUB>` is `ok` and its windows, where the vendor sent them, show `source`
  `stream` and an `observed_at` of the turn.

Pass: the reply, the file and the subscription login on every step. Fail: a step on
`<QB_LOGIN_KEY>` (the subscription login was not admissible: read its status in `state`), or a
provider failure reply (ADR-0034 section 2); `paseka status` names the C4G class.

Roll back: `rm -r <STATE_HOME>/paseka/engine/smoke`.

## 9. Fallback to the key with the subscription login dead

The login is made dead in qbd only: two 401 reports by login, as qb `docs/api.md` describes
`POST /v1/report` at the pin (`http_401` makes a login `auth_stale`, a second one `auth_dead`,
which no pick admits). No credential file is touched. As `<QB_USER>`, first record the
subscription login's windows for the roll back:

```sh
qb --socket <QBD_SOCKET> state          # note name, used and resets_at of each window of <QB_LOGIN_SUB>
qb --socket <QBD_SOCKET> report --login <QB_LOGIN_SUB> --outcome http_401
qb --socket <QBD_SOCKET> report --login <QB_LOGIN_SUB> --outcome http_401
curl -sS --unix-socket <QB_GATEWAY_SOCKET> http://localhost/v1/model/routes; echo
```

Expected: the reports answer `{"accepted": true, "login_status": "auth_stale"}`, then
`"login_status": "auth_dead"`; `routes` still shows `<ROUTE_MAIN>` `ready` (the key login is
`ok`). When `<QBD_CONFIG>` has `[hooks] on_dead`, that hook runs once for `<QB_LOGIN_SUB>`.

In Telegram:

```text
Use the terminal tool to run `date -u +%Y`, then reply with its output only.
```

Then `paseka status` and `steps` as `<PASEKA_USER>`.

Expected: the year as the reply, with typing as in step 8; `last turn: <turn> completed`; every
step of the turn on `<QB_LOGIN_KEY>`, `<VENDOR_KEY>`, `<MODEL_KEY>`. qbd no longer admits the
dead login, so the gateway's pick lands on the key's tier; the engine reaches models only
through the gateway and runs an ordinary turn, with no error event (ADR-0009, ADR-0038).

Pass: the key login on every step and no failure text in Telegram. Fail: a step on
`<QB_LOGIN_SUB>` (the reports did not reach the qbd the gateway asks), or the provider
authentication failed reply or another provider failure reply, with `paseka status` naming
`auth` or `no_route` (the key login is not admissible either).

Roll back: an `ok` report that carries a declared window clears `auth_dead` (qb `docs/api.md`,
`POST /v1/report`). Send back the values recorded above, one entry per window, leaving out
`resets_at` where `state` showed none:

```sh
curl -sS --unix-socket <QBD_SOCKET> -H 'Content-Type: application/json' \
  -d '{"login": "<QB_LOGIN_SUB>", "outcome": "ok", "windows": [{"name": "<WINDOW>", "utilization": <USED>, "resets_at": <RESETS_AT>}]}' \
  http://localhost/v1/report; echo
qb --socket <QBD_SOCKET> state
```

Expected: `"login_status": "ok"` and `state` shows `<QB_LOGIN_SUB>` `ok`; a `[hooks]
on_recover` runs once. A restart of `qbd` does not clear the mark: it replays it from its
journal.

## 10. Quota exhaustion: one line

Both logins of `<ROUTE_MAIN>` are made to wait with a 429 report each, which marks a login
`rate_limited` for `rate_limit_backoff_s` (step 3); qbd then answers the route's pick with
`wait` and the gateway ends the turn `quota_exhausted` with `resets_at` (qb `docs/api.md`,
"Errors"). Send the Telegram message and run the `paseka-engine run` line within that time. As
`<QB_USER>`:

```sh
qb --socket <QBD_SOCKET> report --login <QB_LOGIN_SUB> --outcome http_429
qb --socket <QBD_SOCKET> report --login <QB_LOGIN_KEY> --outcome http_429
```

In Telegram:

```text
Reply with the word: pong
```

As `<PASEKA_USER>`:

```sh
~/.local/bin/paseka status
~/.local/bin/paseka-engine run --config <SMOKE_DIR>/paseka.toml --session quota \
  --route <ROUTE_MAIN> --prompt hi; echo "exit $?"
```

Expected (port map R5 as ADR-0034 section 2 renders it):

- qb: each report answers `"login_status": "rate_limited"`.
- Telegram: within seconds and without retries, exactly one message, the reply to `pong`: the
  channel's text that the model's usage limit is used up and when it resets, in the owner's time.
- `paseka status`: `route <ROUTE_MAIN>: exhausted, resets <time>` and `last turn: <turn>
  quota_exhausted at <time>: quota exhausted on route <ROUTE_MAIN>; nearest reset ...`, the
  reset in both the same instant.
- `paseka-engine run`: stdout empty, stderr the same one line for `<ROUTE_MAIN>`, `exit 3`
  (section "paseka-engine run" below).
- Journal: the turn's prompt is the session's last message; no assistant message follows it.

Pass: one message, at once, naming the reset. Fail: a delay of minutes before it,
more than one message, a provider failure reply, or a reply `pong` (a mark ended before the
turn: repeat both reports and send at once).

Roll back: the marks end by time (an admin of `qbd` lifts them early with
`POST /v1/admin/logins/reset` and `quota`, qb `docs/api.md`); wait until the reset in the line, then
`curl -sS --unix-socket <QB_GATEWAY_SOCKET> http://localhost/v1/model/routes` shows `<ROUTE_MAIN>` `ready` again.

## 11. `/model`: switch the route alias

In Telegram, one message each, waiting for the answer (ADR-0033 section 4, ADR-0028 section 5):

```text
/model
/model <ROUTE_KEY>
Reply with the word: switched
/model nosuch-route
Reply with the word: never
/model <ROUTE_MAIN>
```

Run `paseka status` and `steps` as `<PASEKA_USER>` after the third and the sixth message.

Expected:

- `/model`: the current-model line ("Current: ") with `<ROUTE_MAIN>` in code.
- `/model <ROUTE_KEY>`: the switched text ("Model switched to ") with `<ROUTE_KEY>` in code, then the line about the
  session scope; `paseka status` reads `route <ROUTE_KEY>` in its `session:` line.
- `switched`: the reply; its step on `<VENDOR_KEY>` and `<MODEL_KEY>`. The running turn keeps
  its route; every later turn reads the stored alias (ADR-0028 section 5).
- `/model nosuch-route`: the switched text with `nosuch-route`: `set_route` checks only the
  alias syntax.
- `never`: a provider failure reply (ADR-0034 section 2), not the raw line; `paseka status`
  reads `last turn: <turn> failed at <time>: ...` naming `bad_request`.
- `/model <ROUTE_MAIN>`: the switched text; `paseka status` reads `route <ROUTE_MAIN>`.

Pass: each answer as above. Fail: the error reply ("Error: ") with an engine error on a valid alias, a step of
`switched` on `<VENDOR_SUB>`, or a `never` turn that ran.

Roll back: the last message is the roll back; `/new` also returns the key to
`engine.default_route` (ADR-0028 section 5).

## 12. An inbox event while the session is idle

The event is a C1 packet signed with the inbox's `producer.key` (C1, ADR-0007); paseka has no
publisher command, so a stdlib Python signs it and curl publishes it. As `<PASEKA_USER>`, with
`paseka status` showing the session `idle` and `channel: up`:

```sh
publish() {
  python3 -I - "$1" "$2" <STATE_HOME>/paseka/inbox/producer.key <<'EOF' |
import hashlib, hmac, json, sys, time
event_id, text, key_path = sys.argv[1:4]
def canonical(value):
    return json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode()
packet = {"version": 1, "kind": "task_result", "id": event_id, "payload": text,
          "source_ts": int(time.time()), "trust": "untrusted-source-data"}
with open(key_path, "rb") as f:
    packet["mac"] = hmac.new(f.read(), canonical(packet), hashlib.sha256).hexdigest()
sys.stdout.buffer.write(canonical({"packet": packet}))
EOF
  curl -sS --unix-socket <RUNTIME_DIR>/paseka/inbox.sock -H 'Content-Type: application/json' \
    --data-binary @- http://localhost/v1/publish; echo
}
publish <EVENT_ID_IDLE> 'Smoke check: the nightly build finished green. Tell the owner in one line.'
```

After the Telegram message:

```sh
c1 get '{"id": "<EVENT_ID_IDLE>"}'
~/.local/bin/paseka status
sqlite3 -readonly "$J" "SELECT event_id, attempt, delivery FROM deliveries"
```

Expected (ADR-0036 sections 2, 5, 6 and 7):

- `publish` answers `{"id": "<EVENT_ID_IDLE>"}`; the loop claims at once (the publish wakes
  it) and the engine runs the event as a quiet turn of the owner session.
- Telegram: within seconds, one message about the build, sent with sound, replying to nothing,
  with no typing before it.
- `get`: `status` `done`, `outcome` `success`, `attempts` 1, a `session_id`.
- `paseka status`: the queue all 0, `last turn: <turn> completed at <time>`.
- Journal: `<EVENT_ID_IDLE>|1|sent`.

Pass: one message and `success`. Fail, by the row: `pending` with `attempts` 0 (no claim:
`ENABLED` missing or `consumer.lock` held, see the `owner inbox delivery off` line in
`journalctl --user -u paseka-inbox`; or `channel: down`); `uncertain` (the turn gave no answer or
the send failed: `no_answer`, `send_failed`); `done` with `silent`, or `deferred` (the model
answered with a silence marker: republish under a new id with a payload that asks for an
owner-facing line; or the route ran out of quota before any tool ran: the event is offered again
at the reset).

Roll back: none; C1 keeps the settled row, and its id cannot be published again with other
content (`conflict`).

## 13. An inbox event published during a turn

In Telegram:

```text
Use the terminal tool to run `sleep 60; echo slept`, then reply with its output only.
```

While typing shows, as `<PASEKA_USER>`:

```sh
~/.local/bin/paseka status
publish <EVENT_ID_BUSY> 'Smoke check: the second build finished green. Tell the owner in one line.'
c1 get '{"id": "<EVENT_ID_BUSY>"}'
~/.local/bin/paseka status
```

After both Telegram messages: `c1 get '{"id": "<EVENT_ID_BUSY>"}'` and `paseka status` again.

Expected (ADR-0036 sections 2, 3 and 6):

- While the turn runs: `session: ... running since <time>`; `publish` answers the id; the row
  is `pending` with `attempts` 0 and the queue line reads `pending 1`. The loop asks `is_idle`
  every 2 s and claims nothing while the session runs.
- Telegram: `slept` as the reply to the owner's message, then, within seconds after it, the
  event message as in step 12.
- After it: the row `done`, `outcome` `success`, `attempts` 1; the queue all 0.

Pass: the event message after `slept`, and one claim. Fail: the event message before `slept`
or between parts of the turn, `attempts` above 1, or the row still `pending` a minute after
`slept` (as step 12).

Roll back: none, as step 12.

## 14. Engine checks with `paseka-engine run`

These run the engine's own turns against the same gateway, outside the units, on a journal of
their own; they check what the fakes cannot show of qb's answers. Run them while the session
of the units is idle, in a shell of their own as `<PASEKA_USER>`, and close that shell after
them. Every check writes only under `<SMOKE_DIR>`, which step 15 removes; a check that changes
more names its roll back. A result other than the one named is a failure: record the command,
its stdout, stderr and exit code, and the journal rows of the turn.

The config is `<SMOKE_DIR>/paseka.toml` of step 6.

```sh
export PASEKA_CONFIG=<SMOKE_DIR>/paseka.toml PATH=$HOME/.local/bin:$PATH
unset INVOCATION_ID   # inherited from a systemd service, it makes run refuse; see step 6
mkdir -p <SMOKE_DIR>/work && cd <SMOKE_DIR>/work
```

### 14.1 Plain turn

```sh
paseka-engine run --session smoke --route <ROUTE_MAIN> --prompt 'Answer with the single word: pong'
echo "exit $?"
```

Expected: stdout `pong` (in any case), `exit 0`, stderr empty. The journal directory
`<SMOKE_DIR>/a` is mode 0700 and `journal.sqlite3` is 0600 (`stat -c %a`). The journal holds
the step `s1-t1-0-<tag>` (12 hex digits) with the route and usage qb reported:

```sh
sqlite3 <SMOKE_DIR>/a/journal.sqlite3 'SELECT request_id, route, usage FROM steps'
```

### 14.2 Tool turn

```sh
paseka-engine run --session smoke --route <ROUTE_MAIN> \
  --prompt 'Use the write_file tool to create smoke.txt containing ok, then reply done'
```

Expected: exit 0, stdout contains `done`, `<SMOKE_DIR>/work/smoke.txt` contains `ok`, and the
journal holds at least two steps of turn 2 (`s1-t2-0`, `s1-t2-1`, ...) and a `tool_result`
message.

### 14.3 Continuation after a restart

Each invocation is a new process, so the next one is the restart.

```sh
paseka-engine run --session smoke --route <ROUTE_MAIN> --prompt 'Which word did you answer first?'
```

Expected: exit 0 and stdout names `pong`: qb received the stored history of turns 1 and 2.
The step id is `s1-t3-0`. Edit `<SMOKE_DIR>/brain/SOUL.md` and run the check again: the session
keeps the system prompt its first turn stored, so the edit does not reach it.

```sh
sqlite3 <SMOKE_DIR>/a/journal.sqlite3 'SELECT id, length(system_prompt) FROM sessions'
```

### 14.4 `--new`

```sh
paseka-engine run --session smoke --route <ROUTE_MAIN> --new --prompt 'Which word did you answer first?'
```

Expected: exit 0; the model says it has no earlier answer. The step id is `s2-t1-0`, session 2
stores a system prompt built from the edited SOUL.md, and session 1 keeps its rows:

```sh
sqlite3 <SMOKE_DIR>/a/journal.sqlite3 'SELECT id, key FROM sessions'
```

### 14.5 Two user messages in a row after an interrupted turn

A turn that ends without an assistant reply leaves its prompt as the last message, so the
next turn sends two user messages in a row. The quota turn of step 10 is one such turn; an
interrupted one is made by cutting the gateway while it streams:

```sh
paseka-engine run --session cut --route <ROUTE_MAIN> --prompt 'Count slowly from 1 to 300, one per line'
# while it runs, as <QB_USER>: systemctl --user restart qb-gateway.service
paseka-engine run --session cut --route <ROUTE_MAIN> --prompt 'Reply with the word: resumed'
paseka-engine run --session quota --route <ROUTE_MAIN> --prompt 'Reply with the word: resumed'
```

Expected: the cut run exits 1 with `paseka-engine: ...` naming the cut or the socket error.
Both later runs exit 0 with `resumed`: qb accepts a history whose last two messages are user
messages. The journal shows them:

```sh
sqlite3 <SMOKE_DIR>/a/journal.sqlite3 \
  "SELECT seq, turn, json_extract(message, '$.role') FROM messages
   WHERE session = (SELECT max(id) FROM sessions WHERE key = 'cut') ORDER BY seq"
```

The restart also cuts a turn the units run; run this check while the owner session is idle.

### 14.6 Repeated request id numbers

The request id of a step is `s<session>-t<turn>-<step>-<tag>`: the numbers come from journal
state, and the tag is drawn at random for each run of a turn. qb sees the same numbers again in
two cases.

Crash before the append: start a long turn and kill the process with SIGKILL while it
streams (the turn is not appended; Ctrl-C would append it), then run again.

```sh
paseka-engine run --session crash --route <ROUTE_MAIN> --prompt 'Count slowly from 1 to 300, one per line' &
# while it streams
kill -KILL $!
paseka-engine run --session crash --route <ROUTE_MAIN> --prompt 'Reply with the word: again'
```

Two journal files: point a second journal at the same qb.

```sh
PASEKA_ENGINE_JOURNAL=<SMOKE_DIR>/b/journal.sqlite3 \
  paseka-engine run --session other --route <ROUTE_MAIN> --prompt 'Reply with the word: second'
```

Expected: both runs exit 0 with their word. The killed turn and the rerun both send
`sNN-tMM-0-<tag>` with the same numbers and different tags (the rerun's id in the journal's
`steps` is the next turn after the last appended one, so the killed request carried its numbers
too), and the run on journal `b` sends `s1-t1-0-<tag>`, the numbers of check 14.1 under another
tag. qb answers each as a new turn: no `bad_request` for an id already running, and no replay
of the earlier answer.

### 14.7 SIGINT during a tool call

```sh
paseka-engine run --session stop --route <ROUTE_MAIN> --prompt 'Run this shell command and report its output: sleep 300; echo done' &
# once `pgrep -f 'sleep 300'` prints a pid
kill -INT $!; wait $!; echo "exit $?"
pgrep -f 'sleep 300' || echo gone
paseka-engine run --session stop --route <ROUTE_MAIN> --prompt 'Did the last command finish? Reply in one line.'
```

Expected: exit 130 with the one stderr line `paseka-engine: the turn was interrupted`, then
`gone`: the tool's process group did not outlive the engine. The journal holds the interrupted
turn's prompt, tool call and `[Command interrupted]` result, and the second run exits 0 with an
answer about the interrupted command: the next turn runs in the same history.

### 14.8 Cached tokens in `usage`

The engine takes `input` + `cache_read` + `cache_write` of a step's `usage` as the size of its
prompt (the compaction threshold, the empty-reply guard), so the three counts must not overlap:
C4G `Usage.input` counts the input tokens not read from the cache. With `engine.prompt_cache`
at its default the requests ask for one-hour breakpoints. Run the two turns within the cache
lifetime, while `<QB_LOGIN_SUB>` is ready, so both run on one login:

```sh
paseka-engine run --session cache --new --route <ROUTE_MAIN> --prompt 'Reply with the word: one'
paseka-engine run --session cache --route <ROUTE_MAIN> --prompt 'Reply with the word: two'
sqlite3 <SMOKE_DIR>/a/journal.sqlite3 \
  "SELECT request_id, json_extract(usage, '$.input'), json_extract(usage, '$.cache_read'),
     json_extract(usage, '$.cache_write'), json_extract(usage, '$.input')
     + json_extract(usage, '$.cache_read') + json_extract(usage, '$.cache_write')
   FROM steps WHERE session = (SELECT max(id) FROM sessions WHERE key = 'cache') ORDER BY turn"
```

Expected: the second step reads `cache_read` above 0 and an `input` far below its sum, and its
sum is at least the first step's and larger by about the tokens of the first reply and the
second prompt. A second sum below the first, or an `input` that alone is about the whole
prompt while `cache_read` is large, means the counts overlap: a defect against C4G. With
`cache_read` and `cache_write` 0 in both steps nothing was cached and the check is
inconclusive; record that.

### 14.9 Compaction on the compression route

Start a session and read the prompt size of its step, the last column:

```sh
paseka-engine run --session compact --new --route <ROUTE_MAIN> --prompt 'Reply with the word: start'
sqlite3 <SMOKE_DIR>/a/journal.sqlite3 \
  "SELECT request_id, json_extract(usage, '$.input') + json_extract(usage, '$.cache_read')
     + json_extract(usage, '$.cache_write')
   FROM steps WHERE session = (SELECT max(id) FROM sessions WHERE key = 'compact') ORDER BY turn"
```

Add to `<SMOKE_DIR>/paseka.toml`, with `<threshold>` that size plus 2000 and the aliases written
out:

```toml
[engine.compression]
route = "<ROUTE_KEY>"
protect_last_n = 3
threshold_tokens = <threshold>

[engine.routes.<ROUTE_MAIN>]
context_length = 200000
```

With these settings the threshold is `<threshold>`: the share of the window,
(200000 - 16384) * 0.75 = 137712 tokens, is above it. A turn of `run` compacts before a step
only from the emergency limit, `<emergency>` = `<threshold>` + (200000 - `<threshold>`) / 2
(ADR-0025 section 4). Run filler turns of about 10000 tokens each until one compacts, at most
20, and a last turn:

```sh
for n in $(seq 1 20); do
  paseka-engine run --session compact --route <ROUTE_MAIN> \
    --prompt "Filler $n: $(seq -s ' ' 1 6000). Reply with the word: noted" || break
  [ "$(sqlite3 <SMOKE_DIR>/a/journal.sqlite3 "SELECT count(*) FROM messages WHERE compacted = 1
     AND session = (SELECT max(id) FROM sessions WHERE key = 'compact')")" -gt 0 ] && break
done
paseka-engine run --session compact --route <ROUTE_MAIN> --prompt 'Reply with the word: done'
sqlite3 <SMOKE_DIR>/a/journal.sqlite3 \
  "SELECT request_id, json_extract(usage, '$.input') + json_extract(usage, '$.cache_read')
     + json_extract(usage, '$.cache_write')
   FROM steps WHERE session = (SELECT max(id) FROM sessions WHERE key = 'compact') ORDER BY turn"
```

Expected: every run exits 0, the loop stops before its twentieth turn and the last run prints
`done`. The steps' prompt sizes pass `<threshold>` with the first filler, and no turn compacts
while the last step's size stays under `<emergency>`; the turn after the first step at or above
`<emergency>` compacts before its first step: it keeps `start`, its reply and filler 1 at the
head, at least the last 3 messages at the tail, and replaces the messages between with one
summary message.

```sh
sqlite3 <SMOKE_DIR>/a/journal.sqlite3 \
  "SELECT seq, turn, active, compacted, instr(message, '[CONTEXT COMPACTION') > 0,
     instr(message, 'deterministic fallback') > 0
   FROM messages WHERE session = (SELECT max(id) FROM sessions WHERE key = 'compact') ORDER BY seq"
```

The compaction archives the live rows (`active` 0, `compacted` 1), and the rows a turn writes
live carry that turn's number. After the last turn:

- every live row (`active` 1, `compacted` 0) is of the compacting turn or the last one, exactly
  one of them reads 1 in the fifth column, and the last one is the reply `done`;
- the summary row reads 0 in the sixth column: the summary turn answered on `<ROUTE_KEY>`.

In qb, each summary turn picks with its own `run_id` `compact-<16 hex>` (it has no
`session_key`), while the session's steps pick with `run_id` `compact`. A sixth column of 1
means the summary turn failed and the engine wrote the deterministic fallback summary, for
example because qb refused the alias with `bad_request`; a summary turn that failed on `auth`,
`quota_exhausted`, its timeout or the connection leaves the session uncompacted instead.

Roll back: remove the two added sections.

### 14.10 A skill

Write `<SMOKE_DIR>/brain/skills/smoke/smoke-skill/SKILL.md`:

```markdown
---
name: smoke-skill
description: Holds the code word of the live smoke.
---

# Smoke skill

The code word is amber-lantern-42.
```

```sh
paseka-engine run --session skill --new --route <ROUTE_MAIN> \
  --prompt 'Load the skill smoke-skill with skill_view and reply with its code word only'
sqlite3 <SMOKE_DIR>/a/journal.sqlite3 \
  "SELECT instr(system_prompt, 'smoke-skill') > 0 FROM sessions WHERE key = 'skill'"
sqlite3 <SMOKE_DIR>/a/journal.sqlite3 \
  "SELECT seq, json_extract(message, '$.role'), json_extract(message, '$.content[0].type'),
     json_extract(message, '$.content[0].name'), json_extract(message, '$.content[0].input.name')
   FROM messages WHERE session = (SELECT max(id) FROM sessions WHERE key = 'skill') ORDER BY seq"
```

Expected: exit 0 and stdout `amber-lantern-42`; the session's system prompt indexes the skill
(1); the journal holds a `tool_use` of `skill_view` with the name `smoke-skill`, then its
`tool_result`. With `PASEKA_ENGINE_DISABLED_SKILLS=smoke-skill` and `--new` the new session's
system prompt leaves the skill out, a `skill_view` call of it gets an error result naming it
disabled, and no code word is printed.

### 14.11 An MCP tool

Run a Streamable HTTP MCP server on `<MCP_URL>`. Add to the `[engine]` section of
`<SMOKE_DIR>/paseka.toml` `mcp_servers = "smoke"`, and append:

```toml
[engine.mcp.smoke]
url = "<MCP_URL>"
```

When the server needs request headers, put them into an env-file of mode 0600 with
`env_file = "<SMOKE_DIR>/mcp-smoke.env"` in that section; use a synthetic value such as
`Authorization=Bearer smoke-token-0001`.

```sh
paseka-engine run --session mcp --new --route <ROUTE_MAIN> \
  --prompt 'Call the tool mcp__smoke__<MCP_TOOL> once and report its result in one line'
echo "exit $?"
sqlite3 <SMOKE_DIR>/a/journal.sqlite3 \
  "SELECT seq, json_extract(message, '$.content[0].type'), json_extract(message, '$.content[0].name'),
     substr(json_extract(message, '$.content[0].content'), 1, 80)
   FROM messages WHERE session = (SELECT max(id) FROM sessions WHERE key = 'mcp') ORDER BY seq"
sqlite3 <SMOKE_DIR>/a/journal.sqlite3 .dump | grep -c smoke-token-0001
```

Expected: exit 0, stderr empty, stdout reports the tool's answer; the journal holds a
`tool_use` of `mcp__smoke__<MCP_TOOL>` (every character outside `[A-Za-z0-9_]` of the tool name
as `_`) and its `tool_result` with the server's answer; the header value appears nowhere in the
journal (count 0). Stop the server and run the prompt again: stderr holds the one line
`paseka-engine: Failed to connect to MCP server 'smoke': <reason>`, the turn runs without the
server's tools and exits 0.

Roll back: stop the server, remove the MCP settings.

## 15. Stop and roll back

As `<PASEKA_USER>`:

```sh
systemctl --user stop paseka-tg.service paseka-inbox.service paseka-engine.service
systemctl --user show -p Id -p ActiveState -p Result paseka-engine.service paseka-inbox.service paseka-tg.service
~/.local/bin/paseka status; echo "exit $?"
```

Expected: each unit `ActiveState=inactive` with `Result=success`: SIGTERM ends each daemon
cleanly and none restarts (ADR-0042 sections 6 and 7). `paseka status` prints `inbox: down ...:
connect: ...`, `engine: down ...`, `qb: up ...` and exits 1. Telegram: a message sent now gets
no answer; `paseka-tg` was not polling.

Pass: all three inactive with `success`. Fail: a unit `failed` or active again (its journal
holds the cause).

Roll back the whole smoke, in this order, each step's own roll back:

1. paseka: `systemctl --user disable paseka-tg.service paseka-inbox.service paseka-engine.service`,
   then steps 6 and 5 (state, config, binaries and units), `systemctl --user daemon-reload`,
   and `rm -r <RELEASE_DIR>`. Keep a copy of `<STATE_HOME>/paseka/engine/journal.sqlite3` first
   when the run is to be reviewed.
2. qb: steps 4, 3 and 2, as `<QB_USER>` and root.
3. Accounts: step 1.
4. Telegram: revoke the smoke bot's token with BotFather when the bot is not kept, and remove
   `<BOT_TOKEN_FILE>`.

## 16. Route windows on an existing host

A step of its own on a host that already runs the units, after a release with ADR-0110 is
installed: every qb alias the owner can pick with `/model` gets a compaction window. The aliases
of such a host are `opus`, `sonnet`, `haiku`, `chat`, `compact` and `cheap`; below, `<ALIAS>`
is each in turn. Do it while `paseka status` shows the session `idle`.

Confirm. As `<PASEKA_USER>`:

```sh
systemctl --user restart paseka-engine.service
journalctl --user -u paseka-engine -n 20 | grep 'paseka-engine windows:'
curl -sS --unix-socket <QB_GATEWAY_SOCKET> http://localhost/v1/model/routes; echo
```

The windows line names every alias (section "Reference: `paseka-engine serve`"). For each
`<ALIAS>`:

- `<ALIAS> <tokens> (setting)`: the key in `paseka.toml` sets it; nothing to add.
- `<ALIAS> <tokens> (<model>)`: the default of the model qb pins, from the per-model table of
  "Reference: settings". It applies unless the alias's logins serve a smaller window than the
  table gives that model, as a 200000-token login of a Claude model the table lists at 1000000;
  then add the key with the smaller window.
- `<ALIAS> none`: a ladder route (no `model` in qb's answer), or a model the table lacks; add the
  key with the smallest window of the models the route can reach. For a ladder route qb names
  them: every `model` of the step's `candidates` in
  `curl -sS --unix-socket <QB_GATEWAY_SOCKET> 'http://localhost/v1/model/ladder?route=<ALIAS>'; echo`
  (C4G `GET /v1/model/ladder`).
- `gateway unreachable (...)`: fix qb first (step 4) and restart the engine again; the line then
  lists qb's aliases.

A session whose last prompt is already above `engine.compression.threshold_tokens` (the host's
value, else the default 300000) on an alias that gets its first window compacts once it is idle
after the restart that applies the key, shortly before its prompt cache ends (ADR-0025 section 4):
adding the key compacts the owner's conversation, so tell the owner first.

Edit. Back up the file, then add one section per alias that needs a key (`<TOKENS>` from the
vendor's model documentation), and `trace_file` under `[engine]` when it is unset:

```sh
cp -p <CONFIG_HOME>/paseka/paseka.toml <CONFIG_HOME>/paseka/paseka.toml.bak
```

```toml
[engine]
trace_file = "<STATE_HOME>/paseka/engine/trace.ndjson"

[engine.routes.<ALIAS>]
context_length = <TOKENS>
```

```sh
~/.local/bin/paseka status; echo "exit $?"
systemctl --user restart paseka-engine.service
journalctl --user -u paseka-engine -n 20 | grep 'paseka-engine windows:'
```

Expected: `paseka status` exits 0 (2 is a config it refused, with the line of ADR-0040 section 2),
and the windows line ends with `every route has a window`.

Live check, once per `<ALIAS>`. When the session was above the threshold on that alias, the
journal line `paseka-engine: idle compaction of session $S stored: <N> live messages` after the
restart of the edit is the live proof for it: check it as below and skip the temporary
threshold. Otherwise read the session's last prompt size with the shell helpers before step 1
(`$J`, `$S`):

```sh
sqlite3 -readonly "$J" "SELECT json_extract(usage, '$.input') + json_extract(usage, '$.cache_read')
  + json_extract(usage, '$.cache_write') FROM steps
  WHERE session = (SELECT max(id) FROM sessions WHERE key = '$S') ORDER BY turn DESC, step DESC LIMIT 1"
```

Note the current `threshold_tokens` of `[engine.compression]` and `prompt_cache` of `[engine]`
in `paseka.toml`, if the host has them
(`grep -nE '^(threshold_tokens|prompt_cache)' <CONFIG_HOME>/paseka/paseka.toml`). Set
`threshold_tokens = <that size minus 1000>` under `[engine.compression]` of `paseka.toml`
(the cap applies only to a route with a window, so a compaction proves the window) and
`prompt_cache = "off"` under `[engine]`, so the session compacts as soon as it is idle (ADR-0025
section 4), restart the engine, and in Telegram send:

```text
/model <ALIAS>
Reply with the word: compacted
```

Then, as `<PASEKA_USER>`:

```sh
T=<STATE_HOME>/paseka/engine/trace.ndjson
grep '"kind":"turn"' "$T" | tail -1
journalctl --user -u paseka-engine -n 50 | grep 'idle compaction of session'
```

Expected: the last `turn` line holds `"route":"<ALIAS>"`, and the journal holds
`paseka-engine: idle compaction of session $S stored: <N> live messages` after it. Afterwards
put back the `threshold_tokens` and `prompt_cache` values you noted, removing a line only where
the host had none, restart the engine and send `/model` with the alias the owner uses.

Pass: every alias in the windows line with a window and a stored idle compaction after a turn of
each. Fail: an alias `none` after the edit (its key is missing or misspelt: the section name is
the alias), or no `stored` line after a turn of that route (the windows line of the last start
names the route's window).

Roll back:

```sh
cp -p <CONFIG_HOME>/paseka/paseka.toml.bak <CONFIG_HOME>/paseka/paseka.toml
systemctl --user restart paseka-engine.service
```

## Reference: `paseka-engine run`

```sh
paseka-engine run --session S --route ALIAS --prompt TEXT [--new] [--channel NAME] [--event] [--config PATH]
```

Runs one turn of the current session of key `S` on the route `ALIAS`, whatever route the
session stores, with the built-in tools in the current directory, appends the turn to the journal and prints the final assistant text to stdout. A
turn that reaches its step limit asks the model once more, without tools, for a summary and
prints it. A reply without visible text is retried; one that stays empty prints `(empty)`. `--new` first starts an empty session for `S`; the older sessions stay in the
journal. The first turn of a session builds its system prompt from the prompt files and the
host and stores it with the session; every later turn sends it unchanged. `--channel NAME`
names the channel the prompt came on and `--event` marks it as an event rather than the
owner's message; a turn is a top-level owner turn only when the owner's prompt comes on the
channel `engine.main_channel` names (ADR-0022).

| Exit | Meaning | stderr |
|---|---|---|
| 0 | The model stopped, or the step limit was reached. | nothing |
| 1 | Any other failure: settings, journal, gateway error, transport. | `paseka-engine: <reason>` |
| 2 | Usage error. | the usage line |
| 3 | Every login of the route is out of quota. | `quota exhausted on route <route>; nearest reset <UTC time>` |
| 130 | SIGINT, SIGTERM or SIGHUP interrupted the turn: its tool process groups were killed and its gateway turn cancelled (ADR-0029). | `paseka-engine: the turn was interrupted` |

Under systemd (`INVOCATION_ID` set) the `terminal` tool's guard needs the engine's service unit:
`engine.service_unit`, or else the last `.service` component of `/proc/self/cgroup`. A process
that inherited `INVOCATION_ID` from a service but runs in a cgroup that names no service (a
one-shot run from a shell such a service opened in a session or scope) finds none and exits 1
with `running under systemd (INVOCATION_ID is set) but /proc/self/cgroup names no service unit;
set engine.service_unit`; run it with `env -u INVOCATION_ID` or set `engine.service_unit`.

Every turn that reached the gateway is appended, whatever its exit code: the prompt, the
messages the turn produced and the request ids of its steps. The first SIGINT, SIGTERM or
SIGHUP ends the turn and the process exits once the turn is appended; later ones change
nothing. A process killed before the append, by SIGKILL or by a signal that arrives while the
settings are read, stores nothing of its turn.

## Reference: `paseka-engine serve`

```sh
paseka-engine serve [--config PATH]
```

Reads its settings once, opens the journal, binds the C6 socket `engine.c6_socket` with mode
0600, reads qb's routes and writes the windows line to stderr, prints `paseka-engine ready
<socket>` to stdout and serves C6 per ADR-0008 until `accept`
fails: `inject` and `is_idle` on the session `engine.owner_session`, `status`, `submit_turn`,
`interrupt` and `set_route` (ADR-0028). `interrupt` ends the running turn of a session as a
signal ends the turn of `run` and drops the turn queued next; the turn reports `interrupted`
once it is appended. Each submitted turn is a turn of `run` with `--route` set to the alias
`set_route` stored with the session, else `engine.default_route`, its `channel` as `--channel`
and its `new` as `--new`; a session runs one turn at a time and queues up to 32 more, and
different sessions run at the same time. An injected event is such a turn of the owner session
with its payload as `--prompt` and `--event`, started only while that session runs and queues
no turn. The turn settings come from the config file read at the start and from
the environment when each turn starts, as `run` reads them; one that would fail a `run` fails
that turn with outcome `failed`. A missing directory of the socket is created 0700; a directory that is
not the user's or that other users can access fails the start, as does any setting below. A
failed start or a failed `accept` exits 1 with one stderr line `paseka-engine: <reason>`, a
refused config exits 2. The first SIGINT or SIGTERM drains `serve` (ADR-0170): no new turn
starts, the running turns have 120 s to end, then 10 s to unwind and be appended once
interrupted, and it exits 0 with the stderr line `paseka-engine: stopped`.

The windows line names each alias qb lists, then `engine.default_route`,
`engine.compression.route` and `night.route` when qb does not list them, each with its window
(see `engine.routes.<alias>.context_length`) and where it came from, then the aliases without
one:

```text
paseka-engine windows: cheap none, chat 100000 (setting), main 200000 (claude-haiku-4-5); without a window: cheap
paseka-engine windows: gateway unreachable (<reason>), settings only; main none, compact none, small none; without a window: main, compact, small
```

The routes read at the start serve every turn; when that read failed, each turn reads them
again, and each C6 `set_route` replaces them with its own read. A turn on an alias without a
window runs as the settings row says.

## Reference: settings

`run` and `serve` require `paseka.toml`, found from `--config PATH`, else `PASEKA_CONFIG`, else
`$XDG_CONFIG_HOME/paseka/paseka.toml` when that is absolute, else `$HOME/.config/paseka/paseka.toml`
(ADR-0040 section 2); with no file there the start fails with
`paseka-engine: config <path>: <reason>`. The file is read through `paseka_contracts::config`,
which checks it whole against C9. Each environment variable wins over its key, so an empty
file with every setting in the environment runs. Of the settings with a row below, only
`engine.concurrent_tool_timeout`, `engine.max_steps`, `engine.prompt_cache`,
`engine.hardline_malformed_mode`, `engine.empty_response_guard.enabled`,
`engine.skills_index`, `engine.stall_guards`, `engine.memory_char_limit`, `engine.user_char_limit`, `engine.web_extract_char_limit`,
`engine.spill_*`, `engine.no_ask_guard.timeout`, the `engine.tool_loop_guardrails.*` and
`engine.compression.*` settings and `security.redact_secrets` have a default, and
`garden.socket`, `memory.socket`, `engine.service_unit`, `engine.timezone`, `engine.disabled_skills`, `engine.web_helper`,
`engine.main_channel`, `engine.turn_reminder_file`, `engine.task_board_file`,
`engine.no_ask_guard.route`, `engine.mcp_servers` and the `engine.routes.<alias>.*` settings may stay unset. The engine's
settings without a row are optional too; `docs/paseka.example.toml` describes them.
`engine.c6_socket`, `engine.owner_session` and `engine.default_route` are read by `serve`
only, which requires them. The other `engine.web_*` settings are read only when
`engine.web_helper` is set, the other `engine.no_ask_guard.*` settings only when
`engine.no_ask_guard.route` is set, the `engine.mcp.<server>.*` settings only for the
servers `engine.mcp_servers` names; of these only `url` is required.

| Config key | Environment variable | Value |
|---|---|---|
| (the file itself) | `PASEKA_CONFIG` | Path of the config file when no `--config PATH` is given. |
| `qb.socket` | `PASEKA_QB_SOCKET` | Unix socket of the qb gateway. |
| `garden.socket` | `PASEKA_GARDEN_SOCKET` | C7 socket of `paseka-garden serve`, which the `forget`, `archive_search` and `garden_*` tools and the recall of an owner turn connect to: the `query` of `forget` lists the seedbed's records beside the history candidates, `seed:<seq>` refs are marked and lifted there, and every journal ref it marks or lifts goes to the garden's forget queue; `archive_search` asks the garden first. Unset or unreachable: `forget` says so in a `garden` line, refuses `seed:` refs and keeps journal marks without the queue (ADR-0051 section 5); `archive_search` says so in a `garden_error` line and goes on to the history. |
| `memory.socket` | `PASEKA_MEMORY_SOCKET` | C10 socket of `paseka-memory serve`, which the `archive_search`, `archive_read` and `forget` tools connect to: `archive_search` asks the forest after the garden, and the archive when the garden, the forest and the history find nothing, `archive_read` reads an item's original, `forget` marks forest records. Unset: `archive_read` is not offered, and `archive_search` and `forget` only with `garden.socket` set. Unreachable: `archive_read`, and `archive_search` when no earlier tier found anything, fail the call saying so (ADR-0051 section 6). |
| `engine.c6_socket` | `PASEKA_ENGINE_C6_SOCKET` | Path of the C6 socket of `serve`, at most 107 bytes, in a directory only the user can access. |
| `engine.owner_session` | `PASEKA_ENGINE_OWNER_SESSION` | Session key of the owner's session, which `inject` runs events in and `is_idle` reports on; 1 to 128 chars. |
| `engine.default_route` | `PASEKA_ENGINE_DEFAULT_ROUTE` | Route alias in qb on which the turns of `serve` run in a session that stores none, matching `^[a-z][a-z0-9_-]{0,63}$`. A global `set_route` (`/model <alias> --global`) stores a default in the journal that takes its place until the next global switch (ADR-0094). |
| `engine.journal` | `PASEKA_ENGINE_JOURNAL` | Absolute path of the journal file. |
| `engine.terminal_output` | `PASEKA_ENGINE_TERMINAL_OUTPUT` | Absolute path of the directory for the full output of `terminal` calls whose result was cut. |
| `engine.spill_result_chars` | `PASEKA_ENGINE_SPILL_RESULT_CHARS` | Characters of one tool result past which it is saved whole to `spillover/<call id>.txt` under `engine.terminal_output` (mode 0600 in a directory of mode 0700) and the model gets a `<persisted-output>` block with its size, the file's path and a preview instead; `read_file` alone is never saved. On a route with `context_length` it is lowered to 15% of the window's characters (4 per token), not below 8000. The first saved result of a process removes the saved results older than 24 hours. A positive integer. Default 100000. |
| `engine.spill_mcp_result_chars` | `PASEKA_ENGINE_SPILL_MCP_RESULT_CHARS` | The same threshold for one result of an MCP tool (`mcp__<server>__<tool>`), at most `engine.spill_result_chars` as the window lowers it; a positive integer. Default 50000. |
| `engine.spill_step_chars` | `PASEKA_ENGINE_SPILL_STEP_CHARS` | Characters of all the tool results of one step past which the largest result not saved yet is saved, `read_file` included, until the step's results are within it. On a route with `context_length` it is lowered to 30% of the window's characters, not below 16000. A positive integer. Default 200000. |
| `engine.spill_preview_chars` | `PASEKA_ENGINE_SPILL_PREVIEW_CHARS` | Most characters of the preview of a saved result, cut after its last newline when that keeps more than half; a positive integer. Default 1500. |
| `engine.concurrent_tool_timeout` | `PASEKA_ENGINE_CONCURRENT_TOOL_TIMEOUT` | Seconds a parallel batch of tool calls may run; a call still running after that is answered with a timeout error. `0` or less means no deadline. Default 420. |
| `engine.max_steps` | `PASEKA_ENGINE_MAX_STEPS` | Steps of one turn before the summary request. `0` or less, `none`, `null`, `unlimited`, `infinite`, `infinity`, `inf` or `∞` means no limit. Default 200. |
| `engine.prompt_cache` | `PASEKA_ENGINE_PROMPT_CACHE` | C4G cache mode of every turn, compaction and `no-ask-guard` classifier request: `auto_1h` (qb places its breakpoints with the one-hour lifetime), `auto`, or `off`, which sends no cache field. In `serve` it also sets when an idle session over the compaction threshold compacts: 90 s before the cache's lifetime ends (5 minutes for `auto`, 1 hour for `auto_1h`), at once with `off`. Any other value, or an empty one, refuses the start naming the key. Default `auto_1h`. |
| `engine.hardline_malformed_mode` | `PASEKA_ENGINE_HARDLINE_MALFORMED_MODE` | What the hardline floor of `terminal` does with a command whose grep pattern operands do not parse: `warn` writes `paseka-engine: Hardline downgraded to warning: ...` to stderr, with secrets masked as `security.redact_secrets` says, and runs it unless a hardline pattern or a command substitution in command position refuses it, `block` refuses it (ADR-0016 section 14). Any other value, or an empty one, fails the turn naming the key. Default `warn`. |
| `engine.empty_response_guard.enabled` | `PASEKA_ENGINE_EMPTY_RESPONSE_GUARD_ENABLED` | Two empty replies in a row with zero output tokens from one route end the empty-reply retries early; on unless set to a value other than `1`, `true`, `yes` or `on` (any case). Default on. |
| `engine.service_unit` | `PASEKA_ENGINE_SERVICE_UNIT` | The systemd service unit running the engine, with or without `.service`; `terminal` refuses a command that would restart, stop or kill it. Unset: under systemd (`INVOCATION_ID` set) the unit is the last `.service` component of the engine's cgroup path, and the engine refuses to start when there is none; outside systemd the guard is off. |
| `engine.soul_file` | `PASEKA_ENGINE_SOUL_FILE` | SOUL.md, the identity that opens the system prompt. A missing or blank file fails the turn. |
| `engine.memory_file` | `PASEKA_ENGINE_MEMORY_FILE` | MEMORY.md, rendered as the MEMORY block and written by the `memory` tool under the sibling lock file `MEMORY.md.lock`; absent means no block. |
| `engine.user_file` | `PASEKA_ENGINE_USER_FILE` | USER.md, rendered as the USER PROFILE block and written by the `memory` tool (target `user`) under `USER.md.lock`; absent means no block. |
| `engine.memory_char_limit` | `PASEKA_ENGINE_MEMORY_CHAR_LIMIT` | Char limit of the MEMORY store: the `memory` tool refuses a write past it, and the MEMORY block header shows it; a larger file is rendered in full at 100%. Default 2200. |
| `engine.user_char_limit` | `PASEKA_ENGINE_USER_CHAR_LIMIT` | The same for the USER store and the USER PROFILE block. Default 1375. |
| `engine.skills_dir` | `PASEKA_ENGINE_SKILLS_DIR` | Absolute path of the skills directory: one directory per skill with its `SKILL.md`, under category directories. `skills_list` and `skill_view` read it, the skills index lists it, and C6 `skills_dir` names it. Absent means no index; `skills_list` creates it. |
| `engine.disabled_skills` | `PASEKA_ENGINE_DISABLED_SKILLS` | Comma-separated names (frontmatter `name` or directory name) of the skills the index, `skills_list` and `skill_view` leave out. Unset: none. |
| `engine.skills_index` | `PASEKA_ENGINE_SKILLS_INDEX` | Puts the skills index (`## Skills (mandatory)`) into the system prompt of new sessions; off unless set to `1`, `true`, `yes` or `on` (any case). Default off: the search meta-skill of the core sends the agent to `skills_list` and `skill_view` (ADR-0054). |
| `engine.task_board_file` | `PASEKA_ENGINE_TASK_BOARD_FILE` | Absolute path of the file telling how to reach the task board: its address and commands. The task-delegation meta-skill of the core names it and the engine does not read it. Unset: the meta-skill points to the hive's tools when the hive is connected (an MCP server named `hive` in `engine.mcp_servers`), else says that no task board is configured. |
| `engine.core.<id>.file` | `PASEKA_ENGINE_CORE_<ID>_FILE` | Absolute path of the UTF-8 file whose stripped text replaces the shipped text of the safeguard or meta-skill `<id>` (`no_unasked_messages`, `no_unfiled_promises`, `no_irreversible_deletion`, `search`, `terminal_and_files`, `task_delegation`; ADR-0054 section 3). A missing, unreadable or blank file fails the turn, and refuses the start of `serve`, naming the key. An id that is not shipped does the same naming its key. |
| `engine.core.<id>.enabled` | `PASEKA_ENGINE_CORE_<ID>_ENABLED` | Keeps the safeguard or meta-skill `<id>` in the system prompt; on unless set to a value other than `1`, `true`, `yes` or `on` (any case). Default on. |
| `engine.timezone` | `PASEKA_ENGINE_TIMEZONE` | IANA zone of the `Conversation started` line, read from the system zone database. Unset: the host's local time from `/etc/localtime`, UTC without that file. |
| `engine.web_helper` | `PASEKA_ENGINE_WEB_HELPER` | Path of the `paseka-web` helper (`cargo build --release --locked -p paseka-engine --features web --bin paseka-web`). Set: `web_search` and `web_extract` are offered and each call runs the helper once with an empty environment; the helper reads only `EXA_API_KEY` from the stash of the config (`stash.dir`, the owner sends it with `/secret EXA_API_KEY`) at each call, so the key never enters argv, an environment, the journal or a tool result, and without it the call answers an error naming `/secret EXA_API_KEY`. Unset: no web tools. A path that is not UTF-8, here or in `stash.dir`, refuses the start naming its key. |
| `engine.web_base_url` | `PASEKA_ENGINE_WEB_BASE_URL` | Base URL of the Exa API, an `https://` URL; `/search` and `/contents` are appended to it. A build with the `web-loopback-http` test switch also takes an `http://` URL whose host is a loopback address literal. |
| `engine.web_store` | `PASEKA_ENGINE_WEB_STORE` | Absolute path of the directory for the full text of each page `web_extract` cut; the result's footer names the file. A path that is not UTF-8 refuses the start naming the key. |
| `engine.web_extract_char_limit` | `PASEKA_ENGINE_WEB_EXTRACT_CHAR_LIMIT` | Characters per page a `web_extract` call without `char_limit` returns whole, clamped to 2000-500000. Default 15000. |
| `engine.mcp_servers` | `PASEKA_ENGINE_MCP_SERVERS` | Names of the MCP servers, comma separated. At the start of each turn every server is connected at once, until the turn is interrupted; one that fails is reported on stderr as `paseka-engine: Failed to connect to MCP server '<server>': <reason>` and the run goes on without its tools. Its tools are offered as `mcp__<server>__<tool>`, every character outside `[A-Za-z0-9_]` of both parts as `_`. |
| `engine.mcp.<server>.url` | `PASEKA_ENGINE_MCP_<SERVER>_URL` | `http://` URL of the server's Streamable HTTP endpoint on `127.0.0.1`, `[::1]` or `localhost` (resolving only to loopback); any other URL fails the run with an error naming the key. |
| `engine.mcp.<server>.env_file` | `PASEKA_ENGINE_MCP_<SERVER>_ENV_FILE` | Absolute path of an env-file whose `NAME=value` lines are the request headers of the server, for example `Authorization=Bearer <token>`. The values never reach argv, an environment, the journal, a tool result or stderr. Unset: no extra headers. |
| `engine.mcp.<server>.timeout` | `PASEKA_ENGINE_MCP_<SERVER>_TIMEOUT` | Seconds one call to the server may take before it fails with `MCP call timed out`. `0` or less means no deadline. Default 300. |
| `engine.mcp.<server>.connect_timeout` | `PASEKA_ENGINE_MCP_<SERVER>_CONNECT_TIMEOUT` | Seconds connecting to the server and listing its tools may take. `0` or less means no deadline. Default 60. |
| `engine.mcp.<server>.tools.include` | `PASEKA_ENGINE_MCP_<SERVER>_TOOLS_INCLUDE` | Tools of the server to offer, comma separated exact names or globs with `*`, `?` or `[...]`. Unset: all. |
| `engine.mcp.<server>.tools.resources` | `PASEKA_ENGINE_MCP_<SERVER>_TOOLS_RESOURCES` | Offers `list_resources` and `read_resource` of a server that advertises resources; on unless set to a value other than `1`, `true`, `yes` or `on` (any case). Default on. |
| `engine.mcp.<server>.tools.prompts` | `PASEKA_ENGINE_MCP_<SERVER>_TOOLS_PROMPTS` | Offers `list_prompts` and `get_prompt` of a server that advertises prompts; read as `tools.resources`. Default on. |
| `engine.main_channel` | `PASEKA_ENGINE_MAIN_CHANNEL` | The channel whose owner prompts (`--channel` equal to it, no `--event`) are top-level owner turns. Unset: no turn is one. |
| `engine.turn_reminder_file` | `PASEKA_ENGINE_TURN_REMINDER_FILE` | Absolute path of the UTF-8 file whose bytes, unchanged, are part of the turn context that ends every request of a top-level owner turn as its own message; the journal and the system prompt never carry them. Read when each turn starts; a missing or unreadable file fails that turn, an empty one is off. Unset: off. |
| `engine.no_ask_guard.route` | `PASEKA_ENGINE_NO_ASK_GUARD_ROUTE` | Route alias in qb of the no-ask-guard classifier. Set: on a top-level owner turn, a final reply whose last two non-blank lines (code blocks and URLs left out) hold a `?` goes to one tool-less request on this route per part of the reply; on an `extra` verdict the reply does not end the turn, which continues with the note, at most 2 times per turn; a `legit` verdict, a failure, a timeout or a quota answer delivers the reply as it is (ADR-0023). Unset: off, and no other `engine.no_ask_guard.*` setting is read. |
| `engine.no_ask_guard.note_file` | `PASEKA_ENGINE_NO_ASK_GUARD_NOTE_FILE` | Absolute path of the UTF-8 continuation note: the whole user message sent after a held-back reply, with one or more `{chain}` placeholders for the 16-hex chain id; `{{` and `}}` stand for braces. Read when each turn starts; unset, missing, unreadable or without `{chain}` fails that turn. |
| `engine.no_ask_guard.instructions_file` | `PASEKA_ENGINE_NO_ASK_GUARD_INSTRUCTIONS_FILE` | Absolute path of the UTF-8 classifier instructions with the placeholders `{tag}` (a one-time `⟦DATA-<12 hex>⟧` marker), `{owner}` (the end of the owner's prompt) and `{reply}` (a part of the reply), braces as in the note. The classifier answers with a JSON object whose `verdict` is `extra` or `legit`. Read when each turn starts; unset, missing, unreadable or without one of the placeholders fails that turn. |
| `engine.no_ask_guard.log` | `PASEKA_ENGINE_NO_ASK_GUARD_LOG` | Absolute path of the JSON-lines file of the guard's records (`pass`, `pass_loop_cap`, `suppressed_continue`, `continuation_done`); its directory is created. A held-back reply whose record cannot be written is delivered instead. |
| `engine.no_ask_guard.timeout` | `PASEKA_ENGINE_NO_ASK_GUARD_TIMEOUT` | Seconds one classifier request may take before it is cancelled and the reply delivered. `0` or less means no deadline. Default 45. |
| `engine.tool_loop_guardrails.warnings_enabled` | `PASEKA_ENGINE_TOOL_LOOP_GUARDRAILS_WARNINGS_ENABLED` | Appends a `[Tool loop warning: ...]` line to the result of a call that failed again with identical arguments, a tool that failed again this turn, or a read-only call (`read_file`, `search_files`, `web_search`, `web_extract`) that returned the same result again (ADR-0016 section 12); on unless set to a value other than `1`, `true`, `yes` or `on` (any case). Default on. |
| `engine.tool_loop_guardrails.hard_stop_enabled` | `PASEKA_ENGINE_TOOL_LOOP_GUARDRAILS_HARD_STOP_ENABLED` | Blocks a call past its `hard_stop_after` count before it runs, halts the turn at the `same_tool_failure` count, and ends the turn after that batch with a fixed answer naming the tool; on only for `1`, `true`, `yes` or `on` (any case). Default off. |
| `engine.tool_loop_guardrails.warn_after.exact_failure` | `PASEKA_ENGINE_TOOL_LOOP_GUARDRAILS_WARN_AFTER_EXACT_FAILURE` | Failures of one call with identical arguments in a turn that warn; a positive integer. Default 2. |
| `engine.tool_loop_guardrails.warn_after.same_tool_failure` | `PASEKA_ENGINE_TOOL_LOOP_GUARDRAILS_WARN_AFTER_SAME_TOOL_FAILURE` | Failures of one tool in a turn, with no success of it between, that warn; a positive integer. Default 3. |
| `engine.tool_loop_guardrails.warn_after.idempotent_no_progress` | `PASEKA_ENGINE_TOOL_LOOP_GUARDRAILS_WARN_AFTER_IDEMPOTENT_NO_PROGRESS` | Unchanged results in a turn of one read-only call with identical arguments, each the same as its previous one, that warn; a positive integer. Default 2. |
| `engine.tool_loop_guardrails.hard_stop_after.exact_failure` | `PASEKA_ENGINE_TOOL_LOOP_GUARDRAILS_HARD_STOP_AFTER_EXACT_FAILURE` | With hard stop: failures of one call with identical arguments after which it is blocked; a positive integer. Default 5. |
| `engine.tool_loop_guardrails.hard_stop_after.same_tool_failure` | `PASEKA_ENGINE_TOOL_LOOP_GUARDRAILS_HARD_STOP_AFTER_SAME_TOOL_FAILURE` | With hard stop: failures of one tool at which the turn halts; a positive integer. Default 8. |
| `engine.tool_loop_guardrails.hard_stop_after.idempotent_no_progress` | `PASEKA_ENGINE_TOOL_LOOP_GUARDRAILS_HARD_STOP_AFTER_IDEMPOTENT_NO_PROGRESS` | With hard stop: unchanged results of one read-only call with identical arguments after which it is blocked; a positive integer. Default 5. |
| `engine.tool_loop_guardrails.loop_caps.max_web_searches` | `PASEKA_ENGINE_TOOL_LOOP_GUARDRAILS_LOOP_CAPS_MAX_WEB_SEARCHES` | `web_search` calls one turn may make, hard stop on or off; the next one does not run, gets a `loop_web_search_cap` result and the turn ends after its batch with the fixed answer naming the tool. A non-negative integer; `0` is no limit. Default 50. |
| `engine.stall_guards` | `PASEKA_ENGINE_STALL_GUARDS` | Within a turn, from the 3rd consecutive call of one tool with identical arguments and an identical result, appends a `[note: this is the 3rd consecutive identical call ...]` line; from the 2nd, replaces a successful result of 512 characters or more with a `[note: this result is byte-identical ...]` reference to the first call of the run (ADR-0016 section 12); on unless set to a value other than `1`, `true`, `yes` or `on` (any case). Default on. |
| `engine.compression.route` | `PASEKA_ENGINE_COMPRESSION_ROUTE` | Route alias in qb of the compaction summary turn, a tool-less turn without `session_key` whose `request_id` is `compact-<16 hex>`. An alias qb refuses makes every compaction store the deterministic fallback summary. Default `compact`. |
| `engine.compression.timeout` | `PASEKA_ENGINE_COMPRESSION_TIMEOUT` | Seconds the summary turn may take before it is cancelled. `0` or less means no deadline. Default 450. |
| `engine.compression.protect_last_n` | `PASEKA_ENGINE_COMPRESSION_PROTECT_LAST_N` | Recent messages a compaction keeps verbatim at least, read as 3 to 8; a non-negative integer. Default 20. |
| `engine.compression.target_ratio` | `PASEKA_ENGINE_COMPRESSION_TARGET_RATIO` | Share of the threshold kept as the verbatim tail, clamped to 0.10-0.80; a decimal number, in the file a string such as `"0.2"` or an integer. Default 0.20. |
| `engine.compression.threshold` | `PASEKA_ENGINE_COMPRESSION_THRESHOLD` | Share of the route's input budget (`context_length` less the step's `max_tokens`) at which the session is due for compaction (`serve` compacts it once idle, a detached turn between its steps), raised to 0.75 for a window under 512000 tokens and floored at 64000 tokens unless that leaves no room; a decimal number as `target_ratio`. Default 0.3. |
| `engine.compression.threshold_tokens` | `PASEKA_ENGINE_COMPRESSION_THRESHOLD_TOKENS` | Prompt tokens at which the session is due for compaction at the latest, whatever the share gives; a non-negative integer, `0` sets no cap. Default 300000. |
| `engine.compression.proactive_prune_tokens` | `PASEKA_ENGINE_COMPRESSION_PROACTIVE_PRUNE_TOKENS` | Prompt tokens, read as the compaction reads them, from which a step after tool calls that did not compact prunes old tool results without a model turn, with or without a window (ADR-0098); a non-negative integer, `0` never prunes. Default 120000. |
| `engine.compression.proactive_prune_min_result_chars` | `PASEKA_ENGINE_COMPRESSION_PROACTIVE_PRUNE_MIN_RESULT_CHARS` | Characters above which such a prune replaces a tool result outside the last `protect_last_n` messages with its one-line description; a non-negative integer, at least 200, `0` is the default. Default 8000. |
| `engine.compression.proactive_prune_min_reclaim_tokens` | `PASEKA_ENGINE_COMPRESSION_PROACTIVE_PRUNE_MIN_RECLAIM_TOKENS` | Rough tokens such a prune must reclaim to be kept; a kept prune waits for the session to regrow by at least `proactive_prune_tokens` before the next. A non-negative integer, `0` keeps any prune. Default 4096. |
| `engine.routes.<alias>.context_length` | `PASEKA_ENGINE_ROUTES_<ALIAS>_CONTEXT_LENGTH` | Context length in tokens of the model behind the route alias, a positive integer. The window of a route is this setting; unset, the default of the model qb pins to the alias in `GET /v1/model/routes`, from the per-model table below; with no pinned model (a ladder route), no table entry or the gateway unreachable, no window (ADR-0110). With a window, a session whose last step's prompt (`input` + `cache_read` + `cache_write` of its usage) reached the threshold is compacted while idle in `serve`, shortly before the prompt cache of `engine.prompt_cache` ends, and a turn compacts before a step only when that prompt reached the emergency limit, halfway from the threshold to `context_length` (a detached turn from the threshold; ADR-0025 section 4). Without one, only a `context_too_long` answer compacts, sized for a 256000-token window. |
| `engine.routes.<alias>.max_tokens` | `PASEKA_ENGINE_ROUTES_<ALIAS>_MAX_TOKENS` | `max_tokens` of every step on the route alias, which the window reserves for output; a positive integer. Default 16384. A compaction summary turn always reserves 16384. |
| `security.redact_secrets` | `PASEKA_SECURITY_REDACT_SECRETS` | Masks secrets in the output of `terminal`, `read_file` and `search_files`; on unless set to a value other than `1`, `true`, `yes` or `on` (any case). Default on. |

Per-model default windows: a model id, lowercased, takes the tokens of the longest text of the
table it contains, the earlier row on a tie, so `claude-opus-4-8-20261001` takes 1000000 from
`claude-opus-4-8` and `claude-haiku-4-5` takes 200000 from `claude`.

| Text the model id contains | Tokens |
|---|---|
| `claude-fable-5`, `claude-fable`, `claude-opus-5`, `claude-sonnet-5`, `claude-opus-4-8`, `claude-opus-4.8`, `claude-opus-4-7`, `claude-opus-4.7`, `claude-opus-4-6`, `claude-sonnet-4-6`, `claude-opus-4.6`, `claude-sonnet-4.6` | 1000000 |
| `claude` | 200000 |
| `gpt-5.6-luna`, `gpt-5.6-terra`, `gpt-5.6-sol`, `gpt-5.5` | 1050000 |
| `gpt-5.4-nano`, `gpt-5.4-mini` | 400000 |
| `gpt-5.4` | 1050000 |
| `gpt-5.3-codex-spark`, `gpt-5.1-chat` | 128000 |
| `gpt-5` | 400000 |
| `gpt-4.1` | 1047576 |
| `gpt-4` | 128000 |
| `gemini` | 1048576 |
| `gemma-4`, `gemma4`, `gemma-4-31b` | 256000 |
| `gemma-3` | 131072 |
| `gemma` | 8192 |
| `deepseek-v4-pro`, `deepseek-v4-flash`, `deepseek-chat`, `deepseek-reasoner` | 1000000 |
| `deepseek` | 128000 |
| `llama` | 131072 |
| `qwen3.8-max` | 1000000 |
| `qwen3.6-plus`, `qwen3.7-plus` | 1048576 |
| `qwen3-coder-plus` | 1000000 |
| `qwen3-coder`, `qwen3-max` | 262144 |
| `qwen` | 131072 |
| `minimax-m3` | 1000000 |
| `minimax` | 204800 |
| `glm-5.2` | 1048576 |
| `glm-5.2:free` | 256000 |
| `glm` | 202752 |
| `grok-composer` | 200000 |
| `grok-build-latest` | 500000 |
| `grok-build`, `grok-code-fast` | 256000 |
| `grok-2-vision` | 8192 |
| `grok-4-fast`, `grok-4.20` | 2000000 |
| `grok-4.6`, `grok-4.5` | 500000 |
| `grok-4.3` | 1000000 |
| `grok-4` | 256000 |
| `grok-3`, `grok-2`, `grok` | 131072 |
| `kimi-k3` | 1048576 |
| `kimi`, `solar-open2` | 262144 |
| `solar-pro3` | 131072 |
| `solar-pro2` | 65536 |
| `solar-mini` | 32768 |
| `hy3-preview`, `hy3` | 262144 |
| `x-preview-f`, `ox-alpha` | 1048576 |
| `nemotron-3.5-lightning` | 1000000 |
| `nemotron` | 131072 |
| `laguna-s-2.1`, `laguna-xs-2.1`, `trinity`, `elephant` | 262144 |
| `mimo-v2-pro`, `mimo-v2.5-pro`, `mimo-v2.5` | 1048576 |
| `mimo-v2-omni`, `mimo-v2-flash` | 262144 |

The config file accepts only section headers, `key = "string"`, `key = integer`,
`key = true` or `false`, one-line arrays `key = ["string", ...]`, comments and blank lines; any
other line fails with
`config <path> line <n>: <reason>`, and so do a section or key C9 does not list
(`unknown section [<name>]`, `unknown key <key>: paseka reads no such key, delete line <n> from
<path>`) and a value of another kind than C9 gives
its key (`<key> must be a string` and the like). A section `[engine.mcp.<server>]` names a
server whose name is a bare key; one whose server the server list does not name fails with
`config <path> line <n>: section [engine.mcp.<server>] is not listed in engine.mcp_servers
(PASEKA_ENGINE_MCP_SERVERS)`.
