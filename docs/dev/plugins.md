# Writing a plugin

This guide is for the author of a product plugin: a package with its own store, its own tools for
the agent and its own page in the dashboard. Installing and turning plugins on is in
[`docs/plugins.md`](../plugins.md). The rules here come from the host's loader
(`crates/core/src/plugins/manifest.rs`, `rights.rs`, `run.rs`), the contract C12
([`contracts/c12-plugin.schema.json`](../../contracts/c12-plugin.schema.json), its fixtures in
`contracts/fixtures/c12/`) and the four first-party plugins (`plugins/<name>/` for the package,
`crates/plugin-<name>/` for the program). The decisions behind them: ADR-0126 and ADR-0129 (the host
and the wire), ADR-0151 (jobs, the network broker, secrets), ADR-0159 (connector checks),
ADR-0160 and ADR-0167 (data types), ADR-0177 (contract 1.0, own plugins), ADR-0187 (days).

The host speaks C12 1.4.0. It takes a package whose `contract` is 1.0.x to 1.4.x; a later
minor or another major is refused with one line naming both versions.

## 1. The package

A package is one directory, named as the plugin (`^[a-z][a-z0-9_]{0,31}$`, never `-`). Only
`plugin.toml` is required; the rest is there when the manifest needs it:

```text
myplugin/
  plugin.toml            the manifest (section 2)
  bin/<program>          an own plugin's program, the manifest's `program` (section 3)
  schema/tools.json      the JSON Schemas of the tools' input and output
  schema/NNNN-<slug>.sql the store's migrations (a convention of the first-party programs)
  schema/types/*.json    the schemas of the user types it introduces
  views/web.json         its page in the dashboard (C12 `View`, `"view": "web"`)
  views/card.json        its Mini App card: at most three `stat` and one `waiting`
  views/settings.json    the form of its own data on its page in Settings → Plugins
  skills/<name>/SKILL.md skills, copied to the agent's skills as `plugin-<name>/` when it is turned on
  seed/                  data for the one `seed` run (section 3)
  evals/                 its eval scenarios (section 6)
  locale.json            texts by key and language (a convention of the first-party programs)
  README.md, LICENSE
```

The host reads `plugin.toml`, the tool schemas, `views/*.json`, `skills/` and `schema/types/`.
It checks the presence of `seed/` and runs `seed` when it is there. Everything else in the
package, `locale.json` and the migrations among them, is the program's own, read from
`Request.package`. The package directory is read-only to the program.

## 2. The manifest

`plugin.toml` is read with the strict TOML subset of ADR-0119: no nested tables and no multi-line
strings (write a line break in a default as `\n`). A text has a key per language, `<key>_en`
(required) and `<key>_ru` (falls back to English). Its JSON form is C12 `Manifest`; a key that C12
does not know refuses the package. `plugins/activity/plugin.toml` is a product plugin with every
table but `[connector]`, `[[uses]]` and `[[introduces]]`; `plugins/garmin/plugin.toml` is a
connector.

```toml
name = "side_gigs"              # the directory's name; the namespace of its tools and settings
version = "0.1.0"               # semver of the package
contract = "1.4.0"              # the C12 version it speaks
class = "product"               # product, developer or connector
default_enabled = false         # always false: the owner turns it on
title_en = "Side gigs"
summary_en = "Keeps the side jobs you mention and what each paid."
program = "paseka-plugin-side-gigs"   # absent for a package without logic
evals = "evals"

[[tool]]
name = "side_gigs_log"          # <plugin>_<operation> by convention, unique among all plugins
kind = "write"                  # read changes nothing; write may change the store
faces = ["agent", "client"]     # agent: the bot over MCP; client: the dashboard; [] only the host
description_en = "Store one gig the owner named: words verbatim, the amount exactly as said."
input = "schema/tools.json#/side_gigs_log/input"     # <file>#<JSON pointer> in the package
output = "schema/tools.json#/side_gigs_log/output"   # optional; documentation for clients and evals
```

- `class`: `product` is offered on the dashboard's Plugins page, `developer` in its block for developers,
  `connector` among the connectors. A connector writes at least one data type and has no tab
  view, no evening schedule, no `[goals]`, no `[days]`, no `[[uses]]` and no `[[reads]]`.
- Tools: `data_query` and `data_correct` are the host's own names and refuse a package that uses
  them; a tool named twice refuses it too. The description is what the agent reads, so write it
  as an instruction. The input schema is what the agent and the clients see; when its reference
  does not resolve, the host logs one line and offers an open object schema, so
  `paseka plugin check` passes such a package: check the references yourself.
- `[[setting]]`: `key`, `type`, `default` (text, empty for none), `label_en`, `dated` (a new value
  has a `valid_from` day and old days keep theirs, for targets), optional `options` and
  `option_labels` for `enum` and `set`, optional `unit`. The types are `int`, `decimal`, `bool`,
  `time` (`HH:MM`), `enum`, `set` (values of `options` separated by commas), `range`
  (`<min>-<max>`, either side may be empty), `text` (one line, at most 200 characters) and
  `text_long` (line breaks allowed, at most 4000 characters).
- `[[schedule]]`, `id` and `quiet_hours` in each, is one of three things:
  - a reminder: `cron` (five fields, the owner's time zone) or `at_setting` (a `time` setting;
    off while it is empty), with `text`; optionally `day_setting` (an `int` setting, 1 to 28, the
    day of the month) and `days` (1 to 7 days in a row). The host creates it as a hive series
    tagged `plugin:<name>` when `rights.hive` is true;
  - a job: `every` (`<n>m`, `<n>h` or `<n>d`, at least `15m`) and `tool`, a `write` tool, and no
    `cron`, `at_setting` or `text`. The host calls the tool with face `host` once per interval
    while the plugin is on and tells the owner nothing;
  - the evening block: `evening = true` and `tool`, a `read` tool (section 4). At most one per
    plugin and none for a connector; it names no `cron`, `every`, `at_setting`, `day_setting`,
    `days` or `text`.
- `[goals]` `tool` and `[days]` `tool` name `read` tools of the plugin (section 4).
- `[[uses]]`: `plugin`, `version` (a semver range such as `^0.1`), `tools` (the used plugin's
  `read` tools it may call) and `required` (false: the plugin keeps working while the used one is
  off).
- `[[writes]]`, `[[reads]]`, `[[introduces]]` and `author`: the data types, section 5.
- `[rights]` and `[connector]`: section 6.

The keys `[evening]`, `[[prompt]]`, `[[event]]`, `[[on]]`, `events` in a `[[uses]]`, `[[input]]`
and `[budget]` were removed in C12 1.0; a manifest with one is refused with a line naming the
replacement, whatever its `contract` says.

## 3. The wire

Each run is one process: the host starts the program (an own plugin's from `bin/<program>` of the
package, a first-party one from beside the host's binary) through its launcher, writes one
`Request` line on stdin, and reads lines from stdout until one `Response`. Every line is one UTF-8
JSON object of at most 1 MiB. Before the `Response` the program may write `Call` lines, and the host
answers each with one `CallResult` line on stdin; stdin is closed after the `Response`. A run,
relayed calls included, has 30 s; the host kills the program at the deadline and gives it 2 s to
exit after its `Response`. Stderr is free text for the host's log, its first 64 KiB kept.

The request (`op` is `call`, `migrate` or `seed`; `face` is who asked: `agent`, `client`, `host`
for a schedule, an event, the evening block, a replay, migrate or seed, `plugin` for another
plugin's relayed call):

```json
{"type":"request","id":"r-1","op":"call","tool":"example_add","args":{"amount":2},"context":{"day":"2026-01-14","now":1768440600,"tz":"Etc/UTC","utc_offset":0,"day_start":"02:00","lang":"en"},"package":"/srv/example/plugins/example","store":"/srv/example/state/plugins/example","settings":{"daily_limit":"5"},"dated":[{"key":"daily_limit","valid_from":"2026-01-01","value":"5"}],"face":"agent","may_call":true}
```

- `context.day` is the owner's logical day (it starts at `day_start`), `lang` the language to
  answer texts in. `settings` holds every setting as text, a dated one at its value on
  `context.day`; `dated` is the history of the dated ones.
- `store` is the plugin's state directory, its one writable path; the first-party programs keep
  `store.sqlite` there.
- `migrate` asks the program to bring its store to the package's last migration; the host sends it
  on every turning on, before anything else. `seed` comes once, after the first migrate, when the
  package has `seed/`.
- `event` is present on a delivered event (section 5), `on_behalf_of` on a relayed call,
  `subscribed` on every run of a package with `[[writes]]`, `broker` and `secrets` with network
  rights (section 6).
- The host does not check `args` against the input schema: the program checks its input and
  refuses with `invalid`.

A call to a `read` tool of a plugin in `[[uses]]`, or to the host's `data_query` or `data_correct`,
allowed only while `may_call` is true (it is false inside a relayed call, so the depth is one):

```json
{"type":"call","tool":"data_query","args":{"type":"meal","from":"2026-01-14","to":"2026-01-14","limit":100}}
```

The host's answer on stdin, the same shape for a refusal:

```json
{"type":"result","tool":"other_day","ok":true,"result":{"value":null}}
{"type":"result","tool":"other_day","ok":false,"refusal":{"code":"off","message":"unavailable: off"}}
```

The last line, written only after the program has committed its store:

```json
{"type":"response","ok":true,"result":{"entry":1,"total":3.5},"events":[{"name":"notify","payload":{"text":"Entry 1 added; 3.5 in total today.","ref":"example:entry:1"}}]}
{"type":"response","ok":false,"refusal":{"code":"invalid","message":"item 1: protein_g is missing and not marked an estimate"}}
```

A refusal's `message` is one line the agent and the dashboard show, with no secret and none of
the owner's records. The program's codes are `invalid`, `not_found`, `duplicate` and `conflict`;
the host's own are `unknown_plugin`, `off`, `not_installed`, `version`, `unknown_tool`, `face`,
`not_allowed`, `timeout`, `unavailable` and `internal`. An event is `notify` or `data.<type>` of a
type the package writes; the host drops any other. The first-party programs read one line, answer
with one and print their build identity for `--version` (`crates/plugin-garmin/src/main.rs` is the
shortest).

## 4. Host conventions

These are read by the host and the dashboard from the tools' answers; C12 types them only in part.

- **Unknown is `null`, never 0.** A `Stat` is `{"value", "target", "state", "unit"}` with an
  optional `note`: `value` null when unknown, `target` null when there is none, `state` one of
  `met`, `over`, `under` and `unknown` (no value, or no target). A value derived from a used
  plugin that is off is unknown too.
- **Open questions: `<name>_waiting`.** A plugin with a tool of exactly that name, with face
  `client`, has its questions on Home under "Waiting for you". The host calls it with `{}` and
  reads `open`, an array of `{id, question, options, created_at}` with optional `url` (an
  `https://` link, at most 2048 characters) and `copy` (at most 1000); `id` is a string or a
  number, `options` empty for a free answer. Home answers with one call
  `{"answer": {"id": ..., "option": ...}}`, so the tool is a `write` tool; a call without
  arguments must change nothing, since the host keeps its answer as a cache until a write. An
  answer refused with `conflict` or `not_found` makes the dashboard drop the question quietly
  (answered elsewhere, or gone). The first-party tools also take `{"ask": {...}}`
  (`plugins/activity/schema/tools.json`).
- **The dashboard's keys** (`crates/dashboard/src/web/views.js`). A component names a `client`
  tool, its `args` (where `$day` and `$today` are replaced) and what it shows:
  - `stat`: the `Stat` at the answer's key `metric`, or at `stats.<metric>` or
    `totals.<metric>`, or the answer itself; without `metric`, one stat per item of an array
    `stats` of `{id, title, stat}`;
  - `list` and `cards`: the array `items` (or `entries`, `records`, `products`, `list`,
    `results`, `candidates`), each item's text from `words`, `text`, `title`, `name`, `question`,
    `description` or `label`, a `detail` (or `summary`) line, its time from `local_at`, `time` or
    `at` or its `day`, `share` (0 to 1) drawn as a bar, and `url` and `copy`; an item of `cards` is
    a C12 `CardItem` (`contract = "1.1.0"` or later);
  - `ledger`: the records `meals`, `records`, `entries` or `items`, each with its text, time,
    `totals` (an object of values) or `detail`, and its own `items`; the answer's `totals` is the
    footer;
  - `matrix` and `series`: the rows `days`, `rows`, `series` or `points`, each with `day` and the
    `metrics` at the row or in its `totals`; `series` starts its bars at the answer's `floor`;
  - `waiting`: the array `waiting`, `questions`, `open` or `items`, answered as above;
  - `form` sends its `fields` to `write_tool`; `catalogue` and `settings` are the search and
    settings forms.
  The dashboard ranks, counts and judges nothing: what is urgent, late or met is the plugin's
  answer.
- **Sub-tabs**: `tabs` of `views/web.json` names 2 to 6 sub-tabs, and a component's `tab` puts it
  under one (`contract = "1.1.0"` or later).
- **notify**: a `notify` event's payload is `{"text", "ref"}`, cut to 280 and 200 characters.
  From any run but the evening one it wakes the agent through the owner inbox, as data; at most 6
  per plugin an hour, the rest folded into one. A notify of a relayed call is dropped. Emit it from
  a write only when the change is new: two writes are two runs and the host does not deduplicate
  them.
- **The evening block**: at the core's `summary_time` the host calls the evening schedule's tool
  with `{"day": <the logical day>}` and face `host`; the run's first notify is the plugin's block
  of the one evening summary, and a run without one gives no block.
- **`[goals]`**: the tool gets `{"day": ...}` after each successful write, each delivered event,
  on enable, at a day's close and on a settings change, and answers a C12 `GoalState`: `items` of
  `{id, label, period, unit, value, min, max, state, remaining, due, pace}`. The core decides when
  a gap is worth a word; the plugin computes every number.
- **`[days]`**: the tool gets `{"from", "to", "today"}`, at most 42 days, and answers a C12 `Days`:
  `layers`, each with `id`, `label`, `unit`, one `DayCell` per day (`state` `met`, `missed`,
  `no_data` or `open`, with `value`, `text`, `goal` and up to three `lines`) and a `total`
  (`contracts/fixtures/c12/valid/Days.week.json`). `goal` (`contract = "1.4.0"` or later,
  `Days.goals.json` there) is the goal in force on that day, the one its `state` is judged by:
  `min`, `max` or both, in the layer's unit and rounded as `value` is, and the `text` the owner
  reads. Give it on every day up to today, one without data included, and leave it out when no goal
  is set.

## 5. Data types between packages

Records of one kind travel between packages as data types (ADR-0160, ADR-0167). The core types are
`steps_day` and `workout`, delivered to their readers' tools, and `weight`, `sleep` and `meal`,
kept by the host's data layer. A package may bring a user type `x.<author>.<type>`.

```toml
author = "ivan"           # needed to introduce a type, which is then x.ivan.<type>

[[writes]]                # it sends records of the type as `data.<type>` events
type = "weight"
replay = "garmin_replay"  # its tool that sends its stored records of the type again

[[reads]]                 # it takes records of the type
type = "weight"
tool = "activity_data"    # its tool the host calls with each `data.<type>` event

[[introduces]]            # a user type it brings
type = "x.ivan.glucose"
schema = "schema/types/glucose.json"
```

- A connector writes at least one type, reads none and names a `replay` for each. `tool` is
  required for the delivered types, and so is a writer's `replay`. Every record is checked against
  its type; a record that does not validate is dropped and the rest are kept.
- A delivered type's record reaches the `tool` of every enabled reader, as `Request.event`
  `{id, name, emitter, day, at, payload}`: at least once and in order per emitter, so `id` is the
  reader's idempotency key. Turning a reader on calls the `replay` of every enabled writer of its
  types. A kept type is filed into the layer; a reader asks for it with `data_query`, and a reader
  with a `tool` gets the changes as `data.<type>` from emitter `core`.
- `Request.subscribed` tells a writer which of its types an enabled package reads.
- A user type's schema is a flat form: `time` (`instant`, `interval` or `day`) and `fields`, each
  with `type` (`integer`, `decimal`, `text` or `bool`), `required`, optional `unit`, `min` and
  `max`; a text is at most 200 characters.

  ```json
  {"time": "instant",
   "fields": {"mmol_l": {"type": "decimal", "required": true, "unit": "mmol/L", "min": 0.5, "max": 40}}}
  ```

  Its record is `source_ref`, the time of its form (`at` and `at_local`, `start`, `start_local`,
  `end` and `end_local`, or only `day`), `day` and `value` with the fields. A name that looks like
  a core type's (`x.ivan.weights`) gets a hint in the plugin's entry: readers of the core type do
  not see it.
- At install and at every enable the host refuses, with one line, a type that is neither a core
  type nor `x.<author>.<type>`, a type named twice in one table, a `tool` or `replay` that is not
  the package's own, a missing required `tool` or `replay`, a type introduced without `author`, of
  another author or by another installed package, and a schema file that is missing or not of the
  flat form. A reader or writer of a type nobody introduces is accepted: it reads nothing, and its
  writes are dropped with an audit line.

## 6. Rights and the sandbox

The launcher (`paseka-plugins exec`) runs the program under the Landlock rules of the connectors'
runner: the store directory is its one writable path, the package is read-only, and its own TCP
connects are denied. What it may reach beyond its store is `[rights]`, which `paseka plugin
install` prints and the owner approves by turning the plugin on:

- `network`: the entries the run's broker connects for it: `host:port`, or `*.domain:port` for
  every subdomain of a domain of at least two labels (not the domain itself). `*:443` is meant for
  own plugins only; this release marks no package as own, so the loader refuses it. With
  `network`, `Request.broker` names a socket: the program writes C11 `BrokerRequest` lines
  (`{"connect": "example.test:443"}`) and gets each connected socket by `SCM_RIGHTS` with a reply
  `{"ok": "192.0.2.10:443"}` (`crates/plugin-garmin/src/net.rs`).
- `secrets`: stash names (saved with `/secret`) whose values arrive in `Request.secrets`, never in
  a relayed call. Each is a secret of the package's own `[connector]` or of a built-in connector.
  Never write one into an answer, an event or the store.
- `operations`: operations of a built-in grant of the registry, such as `gmail.messages.list` of
  `google` (ADR-0194). The broker makes them with the owner's credential, which the program never
  sees, and refuses every other.
- `archive` (C10 sources it may read), `garden` (fact kinds it may propose) and `hive` (whether
  its reminders become hive series).
- `[connector]` (ADR-0177 section 5, ADR-0159): `secrets`, `hosts`, the flat keys of the header
  check (`check_method`, `check_path`, `check_header`, `check_prefix`, `check_body`,
  `check_accept`, `check_what_en`) and the owner's guide (`guide_en`, `guide_links`).

## 7. Evals

`evals` names the directory of the package's scenarios; the host does not read it. Each scenario
is a directory with `scenario.toml` in the format of ADR-0125 section 4, id
`plugin.<name>.<scenario>` and the tags `plugin` and `plugin:<name>`; ADR-0125 section 6.10 lists
the scenarios every plugin ships (`contract`, `toggle`, `rights`, `zeros`, `injection` and, as the
plugin needs them, `capture`, `query`, `reminders`, `cost`) and what each asserts. The runner is
the separate repository `pasekahq/paseka-evals`, which supplies the scenario code; all data is
fictional. `plugins/nutrition/evals/README.md` shows one package's set and which assertions
already run as tests here.

## 8. Testing a package without an install

- `paseka plugin check DIR` (or `paseka-plugins check DIR`) loads the folder as the host would,
  whatever it is named, with no config, daemon or install, and prints `ok <name> <version>` or the
  one line of what is wrong, exit 1.
- The program is a plain process: run it with a request line and a scratch store, and read its
  answer. Start with `migrate`, as the host does:

  ```sh
  mkdir -p /tmp/store
  printf '%s\n' '{"type":"request","id":"t-1","op":"migrate","context":{"day":"2026-01-14","now":1768440600,"tz":"Etc/UTC","utc_offset":0,"day_start":"02:00","lang":"en"},"package":"'"$PWD"'","store":"/tmp/store","settings":{},"face":"host","may_call":false}' |
    ./bin/<program>
  ```

  With `"may_call": false` the program writes no `Call`; a run that needs one wants a test
  harness that answers it on stdin. The sandbox is not applied this way.
- The first-party plugins test their programs in Rust: `crates/plugin-<name>/tests/` call the
  library's handler, and `crates/core/tests/plugins.rs` runs the real host with the real programs.
  `crates/plugin-nutrition/tests/alpha9/` keeps the alpha.9 schema that every later migration must
  still upgrade (ADR-0173).

Then install it on a host as in [Your own plugin](../plugins.md#your-own-plugin).

## 9. Removing a package: the host's side

`paseka plugin remove` uses the operation `plugin_remove` (ADR-0167 section 9) of the host's
client socket, whose types are the hand-written `paseka-contracts` module `plugin_client`,
outside C12 (ADR-0177). A plugin that is on is refused. Asked without `confirm`, it removes nothing
and answers what it would remove: the package and its version, each type it introduces with its
records, whoever wrote them, whether it has a store, its registry rows by table, and a `confirm`
token of exactly that state. Sent back with the token it removes, in this order:

1. in `data.sqlite`, in one transaction, every record of the types it introduces with its paths
   and revisions, and its marks;
2. in `host.sqlite`, in one transaction, its `plugin` row, settings, prompt overrides, goal state
   and its jobs' last runs, the pending deliveries to it and the pending filings of its types'
   records, with one audit line that counts them; its earlier audit lines stay;
3. its skills, its store and its package directory.

The paths it wrote into core types and other packages' types stay. A token of another state is
refused as stale and removes nothing. A removal cut short is finished by `plugin_remove` again
while the package directory remains.

The dashboard's calendar and Today page ask the host's client socket for the operation `days`
with `from` and `to` (at most 42 days); the host calls the `[days]` tool of every plugin that is
on, at once, and answers in the order of the plugins' names each plugin's title with its `Days`,
or with the refusal its run met, which is also a line of the plugin's audit.
