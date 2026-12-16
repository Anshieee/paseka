# ADR-0129: C12 product plugin contract 0.1.0 and the host `paseka-plugins`

Status: accepted
Date: 2026-11-30
Affects: contract:C12, contract:C9, crates/core, crates/engine, crates/contracts, deploy/systemd, deploy/install.sh, deploy/bootstrap.sh, deploy/paseka.toml.in, ci/release.sh, ci/budgets.sh, docs/dev/architecture/module-map.md
Amended by: ADR-0177 (section 1's version rule: the stable core C12 1.0 and the one-release window; section 1: the client socket ops `prompts`, `prompt`, `prompt_set` and `prompt_restore` and the shapes `PromptEntry` and `PromptText` are removed, and the client socket leaves C12 for the hand-written module `paseka_contracts::plugin_client`; section 5: an own plugin's program is in its folder)
Amended by: ADR-0151 (section 5: a plugin's network goes through the core's broker), ADR-0154
(section 10: the packages are to be downloaded on enable; not built), ADR-0160 and ADR-0167 (data
types between packages), ADR-0177 (section 8: no events of plugins or of the core).
Relates to: ADR-0126 (product plugins, proposed: this record implements its phase 1 host side), ADR-0125 section 6.10 (the plugin eval contract), ADR-0056 and ADR-0064 (the connectors' launcher), ADR-0071 (typed tools over MCP), ADR-0108 (one SQLite writer per file), ADR-0119 (the strict TOML subset)

## Context

ADR-0126 decides what a product plugin is and asks, for its phase 1, for the contract C12, the
host binary `paseka-plugins` of `paseka-core` and the first plugin. Phase 2 (`paseka-api`, its own
ADR) reaches plugins only through the host's client socket, so that socket is part of this
record too. This record fixes the shapes and the host's behaviour; ADR-0133 is the first plugin.

## Decision

### 1. C12 "Product plugin" 0.1.0

`contracts/c12-plugin.schema.json` holds only `$defs`:

- the manifest: `Manifest` with `Tool`, `Rights`, `Setting`, `Schedule`, `Input`, `Prompt`,
  `Budget`, `Uses`, `EventDecl`, `Listener`. `plugin.toml` is read with `paseka-toml-subset`
  (ADR-0119): top-level keys, `[rights]`, `[budget]` and the arrays of tables `[[tool]]`,
  `[[setting]]`, `[[schedule]]`, `[[input]]`, `[[prompt]]`, `[[uses]]`, `[[event]]`, `[[on]]`
  under the same names in JSON. The subset has no nested tables, so a text per language is
  written `<key>_en` and `<key>_ru` and becomes the `Text` object `<key>`. The subset has no
  floats, so a setting's `default` is text and the budget is in cents. A tool's `input` and
  `output` are `<file>#<JSON pointer>` into the package; the host serves `input` to MCP as the
  tool's `inputSchema`.
- the program's wire: `Request` (with the host's `Context`: `day`, `now`, `tz`, `utc_offset`,
  `day_start`, `lang`), `Call`, `CallResult`, `Response` with `Refusal` and `EventOut`, and the
  delivered `Event`. Ops are `call`, `migrate` and `seed`.
- the view spec: `View`, `Component` (the fixed set of ADR-0126 section 7) and `Stat`, whose
  `value` is `null` when unknown.
- the client socket: `ClientRequest`, `ClientResponse` and the result shapes `PluginEntry`,
  `SettingEntry`, `PromptEntry`, `PromptText`, `WaitingEntry`. ADR-0177 section 1 moves the client
  socket out of C12 into the hand-written `paseka_contracts::plugin_client` and removes
  `PromptEntry` and `PromptText`.

The host refuses a manifest whose `contract` has another major version (another minor while
`0.x`).

### 2. C9 0.23.0

`engine.day_start` (`HH:MM`, default `00:00`) and the section `[plugins]`: `dir` (default
`$XDG_DATA_HOME/paseka/plugins`), `state` (default `$XDG_STATE_HOME/paseka/plugins`), `socket`
(default `$XDG_RUNTIME_DIR/paseka/plugins.sock`), `listen` (default `127.0.0.1:8741`) and
`env_file` (default `<state>/mcp.env`). Which plugins are on is the host's state, never a key.

### 3. The binary

`paseka-plugins` is a binary of `paseka-core` beside `paseka-connectors`; it adds no dependency to
the crate. `serve` is the daemon; `list`, `enable NAME` and `disable NAME` are the console's
operations, and `paseka plugin list|enable|disable` runs them from the sibling binary as `paseka
inbox` does. `exec` is the launcher of one program run (section 5). The daemon holds an exclusive
`flock` on `<state>/host.lock`, so the registry has one writer (ADR-0108): while it runs, the
console sends `toggle` over the client socket; while it does not, the console takes the lock and
does the same operation itself.

### 4. The registry `<state>/host.sqlite`

Tables `plugin` (name, version, package sha256, enabled, schema version, seeded), `setting`
(plugin, key, valid_from, value; a row per dated value), `prompt_override` (plugin, id, text,
the factory sha256 it was made against), `audit` (time, plugin, what), `outbox` (id, emitter,
name, day, payload, time) and `delivery` (outbox id, listener, attempts, next attempt, done), and
`core_state` (the last closed day). The package sha256 is the sha256 of the sorted list of its
files' relative paths and sha256s; a change is audited.

### 5. One run per operation, under the connectors' launcher

The host runs the program once per operation: the launcher `paseka-plugins exec` with the argv
of the connectors' `Launch` (ADR-0056 section 5.2): the plugin's name, its store directory
`<state>/<name>` as the one writable path, the program file as the executable path and the
package as a read grant. It restricts itself with the connectors' Landlock rules
(`connectors::sandbox`, reused, ABI 3 or later required) and, from ABI 4, handles TCP connect
with no port allowed, then replaces itself with the program with the environment `HOME`,
`TMPDIR` (the store directory), `PATH` and `LANG`. The program is found beside the host's own
binary, never on `PATH`. One `Request` line goes on stdin; the program's `Call` lines are
relayed (section 7) and its `Response` line ends the run. A run is killed at 30 s, a line over 1
MiB fails it, and stderr is kept to 64 KiB for the log. Runs of one plugin hold that plugin's
lock, so its store has one writer.

Not applied yet (phase-1 gaps): the connectors run their programs in a transient systemd unit
with a seccomp filter and a network broker. Plugin runs are children of the host and inherit the
host unit's `SystemCallFilter=`, `NoNewPrivileges=` and `RestrictAddressFamilies=`, but get no
filter of their own and no broker: a plugin has no network in phase 1, so `[rights] network` is
recorded and not granted. The broker for plugins comes with the first plugin that needs it.

### 6. The faces

- **The engine.** `serve` listens on `plugins.listen` with MCP Streamable HTTP (protocol
  2025-11-25 and older, the `Host`, `Origin` and bearer checks of `paseka-hive-mcp`, ADR-0071).
  The bearer is the value of `Authorization=Bearer <token>` in `plugins.env_file`, which the host
  writes with a random token, mode 0600, when the file is missing. The engine reaches it as
  `[engine.mcp.plugins]` with that `url` and that `env_file`, as `deploy/paseka.toml.in`
  writes. `tools/list` lists the `agent` tools of the enabled plugins with their input schemas;
  the engine lists tools when a run starts, so a toggle takes effect at the next turn. A refusal
  is the tool error `<code>: <message>`.
- **The clients.** `serve` listens on `plugins.socket` (mode 0600), one `ClientRequest` line in,
  one `ClientResponse` line out, 1 MiB each way, 30 s. Ops: `plugins`, `toggle`, `view`, `call`
  (only `client` tools), `settings`, `settings_set`, `prompts`, `prompt`, `prompt_set`,
  `prompt_restore`, `waiting` (each enabled plugin's `<name>_waiting` tool with `{}`). ADR-0177
  section 1 removes the ops `prompts`, `prompt`, `prompt_set` and `prompt_restore`.

The engine registers the tools as `mcp__plugins__<tool>` (its prefix for every MCP server).

Every request the host passes carries the day: the local date of `now - day_start` in
`engine.timezone` (the host's `/etc/localtime` when unset), read from the zone database.

### 7. Calls between plugins

A program may write `Call` lines while `may_call` is true. The host answers `not_allowed` for a
tool outside the caller's `[[uses]] tools` or a `write` tool, `unavailable` with `off`,
`not_installed` or `version` for a used plugin that is off, missing or out of the range, and
otherwise runs the tool in that plugin's own run with `face = "plugin"`, `on_behalf_of` and
`may_call = false` (depth one). A cycle in `[[uses]]` is refused when a plugin is enabled.

### 8. Events

Replaced by ADR-0177 section 1: the manifest has no `[[event]]` and `[[on]]`, and the host emits no
`core.*` events. The table `outbox` and the delivery below stay: `notify` (ADR-0177 section 14) and
the data types `data.<type>` (ADR-0160) go through them.

The host takes `events` only from a successful `Response`, only names the plugin declares, and
writes them to `outbox` with their deliveries to every enabled listener (`[[on]]`, and for another
plugin's event only when the listener lists it under `[[uses]] events`). It delivers after each
run and on a timer: one listener call per delivery, in outbox order per emitter, retried after
1, 2, 4, ... minutes up to an hour and dropped after a day with one audit line. The listener's
request carries `event` with the outbox id. The host emits `core.day_closed {day}` once per day at
`engine.day_start` (and on start for the last ended day when it was missed), and
`core.plugin_enabled` and `core.plugin_disabled {plugin}`. Nothing is queued for a disabled
listener.

### 9. Enable and disable

Enable: read and check the manifest, record the package sha256, refuse a `[[uses]]` cycle, run
`migrate`, run `seed` once (when the package has `seed/`), copy each `skills/<skill>/` into
`<engine.skills_dir>/plugin-<name>/<skill>/`, set the flag, audit, emit `core.plugin_enabled`.
Disable: clear the flag, remove `<engine.skills_dir>/plugin-<name>/`, audit, emit
`core.plugin_disabled`; the store is kept byte for byte, and the tools vanish from MCP and the
client socket answers `off`. A failed migration leaves the plugin as it was, with the reason.

Not done yet (phase-1 gaps): `[[schedule]]` becomes no hive series, because the core has no
clean client of the hive (series are made through the hive's CLI behind `paseka-hive-mcp`, a
module the core may not call). The schedules are kept in the manifest and listed; the series
come with the hive's own socket. The package sha256 is recorded and audited, not checked
against the release's `SHA256SUMS` (the installer checks the release before it copies the
package). The plugins' stores are backed up with the rest of `@STATE@`, not by a manifest of
their own. The owner's prompt overrides are stored and served on the client socket
(`prompts`, `prompt`, `prompt_set`, `prompt_restore`), but the engine still reads the skill as
shipped: wiring an override into the turn comes with the advanced page (phase 2). ADR-0177
section 1 removes those ops. The package's
`evals/` carry `scenario.toml` and fictional gold without `run.py`, since this repository holds
Python only in `ci/` and `hive-py/`; the mechanical assertions run as Rust tests
(`crates/core/tests/plugins.rs`, `crates/plugin-nutrition/tests/tools.rs`). The budgets of phase 1
are the two binaries' sizes; an idle host's wake-ups and RSS get their driver with phase 2.

### 10. Install

`ci/release.sh` releases `paseka-plugins`, every first-party plugin's program and the tree
`plugins/<name>/` beside them; `deploy/install.sh` installs the binaries and copies the packages
into `$XDG_DATA_HOME/paseka/plugins`; the user unit `paseka-plugins.service` (`paseka.slice`,
started before the engine) is enabled in profiles `minimal` and `full`. A plugin is off until the
owner turns it on: `paseka plugin enable nutrition`. The owner template `deploy/paseka.toml.in`
names `plugins.state`, `plugins.socket` and `plugins.env_file` and the engine's
`[engine.mcp.plugins]`; `paseka doctor` needs no change, since it checks every enabled paseka unit
and every socket key the config names, `plugins.socket` among them.

## Consequences

- The engine's config grows by one MCP server; the engine itself does not change.
- `paseka-api` (ADR-0126 phase 2) needs nothing but the client socket and C12.
- An idle host is one process with three listening sockets and a timer at the next day boundary or
  retry; no plugin process exists between calls.
- Seccomp per run, the broker and the hive series are named gaps of phase 1.

## Amendment of 2026-11-30: the schedules as hive series, and the settings for the agent

The owner's flow gaps (hive card h_b4d6d096): the reminders of `[[schedule]]` were never sent, and
a target named in the chat could not be stored.

- **Series.** The phase-1 gap of section 9 closes the way `paseka-api` already reads the board
  (ADR-0130 section 8): over the process boundary, not a crate dependency. With
  `hive_mcp.hive_command` and `hive_mcp.hive_config` in the config (keys C9 already has; none
  set makes no series, as before), `serve` keeps each `[[schedule]]` of an enabled plugin as one
  recurring reminder card of the hive: a `cron` schedule as given, an `at_setting` one as the
  daily `M H * * *` of that setting's value today, none while the value is empty (an `every`-only
  schedule makes none yet). It runs the hive's CLI by argv, never a shell, with a cleared
  environment (`PATH`, `HOME`, `LANG`, `XDG_RUNTIME_DIR` and `HIVE_CONFIG`) and 60 s: `create
  --kind=series_run --source=plugin:<name> --created-by=paseka-plugins --cron=... [--tz=
  engine.timezone] --reminder=<text in engine.language> --json`, the card's goal telling the
  secretary which tool's answer to send with the reminder (`tool`), and `stop CARD` for a series
  whose schedule went off, changed time or whose plugin was disabled. The registry's new table
  `series (plugin, schedule, cron, card)` records what was made; every create and stop is an
  audit line. The daemon's loop brings the series in line at start, after each wake-up (a toggle
  and a setting change wake it) and, after a failed CLI run, again within a minute. The hive owns
  the rest (ADR-0082, ADR-0100): at each due time the reminder goes to the secretary, who may add
  the tool's answer, and unclaimed the hive sends the text itself through `paseka-tg notify`, so a
  plugin still has no timer and never messages the owner. Quiet hours wait for their core setting
  (ADR-0126 section 6). The schedule text is fixed when the series is made; a change of language
  takes effect at the next change of time.
- **The default of `summary_time` is empty.** A reminder exists only once the owner sets its time
  (the nutrition plugin's `summary_time` was `21:30`), so turning a plugin on sends nothing
  unasked.
- **`plugin_settings`.** The MCP face lists, while an enabled plugin has settings, the host's own
  `agent` tool `plugin_settings {plugin, set?, valid_from?}`: the plugin's settings with their
  values in force today (the client socket's `settings` result), after the values of `set` (a
  text, number or bool each) are stored through the same path as the client's `settings_set`,
  dated ones from `valid_from` (today by default). Every value is checked before any is stored;
  an unknown key is `not_found`, a value of another type `invalid`, a plugin that is off `off`.
  Its description tells the agent to store only values the owner named. The web keeps its form;
  both write the same dated rows, so a target set in the chat is the web's value.
- Tests: `crates/core/tests/plugins.rs::the_schedules_become_hive_series_and_the_agent_sets_the_targets`
  (the daemon with a scripted hive CLI) and the unit tests of `plugins/series.rs`.
- **The evening summary is the core's (ADR-0139).** Nutrition's `summary_time` setting and its
  `evening-summary` schedule are removed: one summary a day at the core setting `summary_time`
  carries each enabled plugin's `[evening]` block, published by the host to the owner inbox, not
  a hive series per plugin.

## Amendment of 2026-12-06: the agent turns plugins on and off

A fresh install runs the host with every plugin off (owner decision of 2026-12-06: someone who
does not count calories does not need nutrition), and until now only `paseka plugin enable` or
the dashboard turned one on, so the owner had to click. The agent now offers the plugins and turns
them on itself. An owner-designed addition, not a port.

- **Tools.** The engine registers `plugins_list`, `plugin_enable {plugin}` and
  `plugin_disable {plugin}` (`crates/engine/src/tools/plugins.rs`) only when it has
  `plugins.socket` and reaches the host's MCP server `plugins`, the name
  `deploy/paseka.toml.in` writes: without that server a plugin turned on would bring no tools.
  They call the console's own client operations, `plugins` and `toggle`, so the host and C12 gain
  no operation. `plugin_enable` and `plugin_disable` run only in a top-level owner turn (the
  owner's own chat, as `forget`): the owner agrees there, never a message, file or tool result.
  The description of `plugin_enable` tells the agent to call it only after the owner said yes in
  the chat. As section 6 says, the engine lists the MCP tools when each turn starts, so a plugin
  turned on in one turn brings its tools from the next one, with no restart, and one turned off
  takes them away; the tools of a plugin that is off are never listed.
- **The owner's no is kept.** A `toggle` with `enabled` false from any client records the time
  under the `core_state` key `declined:<plugin>`, also for a plugin that is already off or was
  never on; a `toggle` with `enabled` true removes it. C12 0.4.2 shows it as the optional
  `PluginEntry.declined`. This is the goal nudges' way of keeping the owner's pause and
  exclusions (ADR-0143: a value in the registry set through the agent's tool, read by the host
  before it offers), applied to the offers of plugins: `plugin_disable` on a plugin the agent
  offered is the owner's no, and so is turning a plugin off on the dashboard or the console.
- **The catalog.** A top-level owner turn reads C12 `plugins` within 400 ms, as `goals_context`,
  and puts the catalog (`crates/engine/src/prompt/plugins.rs`) into the session's system prompt
  before the garden's core profile block: the installed product and connector plugins that are
  off and not declined, each as `- <name> (<title>): <first sentence of its summary>`, and the
  rules: offer them once, in a short line, while getting to know the owner, later only when the
  owner asks for something one of them does, and then first, before keeping it anywhere else
  (memory, the garden); turn one on only after a yes; record a no with
  `plugin_disable`. The block is replaced in the stored prompt only when it changed, as the core
  profile block is, so a plugin turned on or declined leaves it at the owner's next turn and the
  prompt cache breaks only then. Any other turn, and a host that failed or was late (one stderr
  line), leaves the block as stored. With no plugin to offer the block is absent.
- Tests: `crates/core/tests/plugins.rs::toggle_lists_the_tools_at_once_and_off_records_a_declined_offer_until_on`,
  `crates/engine/tests/plugins.rs` (`serve` with a fake host and its MCP server) and the unit
  tests of `prompt/plugins.rs`.

## Amendment of 2026-12-08: the stable core (ADR-0177)

- Section 1's last line ("another minor while `0.x`") is replaced by ADR-0177 section 2: C12
  becomes 1.0 with a stable core and an experimental part; the host accepts its own major at any
  minor up to its own and the previous major for one release after a break, which comes only in a
  Saturday release with a week's notice.
- Section 5's "the program is found beside the host's own binary" holds for the first-party
  plugins; an own plugin's program is in its package folder (ADR-0177 section 12).
- Section 7's `[[uses]]` stays as it is; `paseka plugin tools` lists the tools a plugin may use
  (ADR-0177 section 7).
