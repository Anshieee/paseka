# ADR-0126: Product plugins: the package, its manifest, one logic behind the agent and the clients, and nutrition as the first plugin

Status: accepted, partly built
Date: 2026-11-30
Affects: none
Amended by: ADR-0177 (section 18: a plugin name is `[a-z][a-z0-9_]{0,31}`; `-` is refused).
Built: phase 1 (the host, ADR-0129), phase 2 (the web client, ADR-0130), and of phase 5 finances,
garmin and activity. Not built: the Telegram Mini App (phase 3), the plugins autobiography and
meds, nutrition's `expenditure` target mode, the online barcode lookup of section 11.2.
Amended by: ADR-0177 (sections 3, 8 and 10: C12 1.0 has no `[[input]]`, `[[prompt]]`, `[budget]`,
`[[event]]` and `[[on]]`, and no plugin prompts), ADR-0160 (section 10: garmin is a connector that
sends standard data types; no plugin asks it for data), ADR-0154 (the packages reach an install by
download).
Relates to: ADR-0002 (module classes), ADR-0016 (the engine loads no Hermes plugins), ADR-0047 (the garden as a live module), ADR-0054 (the core tier and skills as data), ADR-0056 and ADR-0064 (the connector runner, its launcher and its network broker), ADR-0071 (typed tools over MCP for the engine), ADR-0082 and ADR-0100 (timed cards, series and reminders), ADR-0085 (the owner's images reach the model), ADR-0091 (hardware profiles), ADR-0108 (one SQLite writer per file), ADR-0115 and ADR-0118 (backup and module manifests), ADR-0119 (the strict TOML subset), ADR-0125 (the eval suite and the plugin eval contract of its section 6.10, proposed)

## Context

- The owner's dashboard decisions (2026-11-30). Paseka gets a main dashboard for a
  non-technical user: important settings and functions turned on and off with a checkbox.
  Product functions beyond the core come as plugins: nutrition (calories and macros),
  autobiography and people cards, finances, and more later; the developer trace is a plugin
  that is off by default. Turning a plugin on makes the bot start asking for its inputs (meal
  photos, receipts, barcodes) and makes a tab appear in the web client; turning it off stops it
  and keeps the data. A plugin ships "scripts and evaluated prompts". Prompts are hidden but
  editable, behind the warning that quality may degrade. One backend serves several clients: the
  web (full), a Telegram Mini App (short), a mobile app later. **The logic lives in the engine's
  API; clients only show.** Each plugin gives a web tab and a Mini App card. Paseka is open
  source and self-hosted: no plans, prices or payment screens; the owner brings their own model
  subscription or keys through qb.
- Three clickable dashboard sketches exist (fictional data). The owner kept all three as
  **themes**: one structure of components, the theme only changes the look. The sketches
  flattened the functions (a plugin was a toggle and a static list), so before a real dashboard
  is built the structure of a plugin has to be fixed. The owner asked to start with nutrition,
  where the most has accumulated.
- What has accumulated. The reference secretary (the owner's own deployment, private) has kept a
  food journal for several weeks. Its parts, and what each taught:
  - A day file per logical day, written by a script that refuses a meal without all seven
    values (energy, protein, fat, carbohydrate, saturated fat, free sugar, fibre). Almost every
    record carries all seven values, **most carry at least one estimate**, many were written
    after the fact (the time eaten differs from the time logged), and some carry caffeine. The
    record shape drifted: besides the documented keys, several ad-hoc keys appeared (notes on
    values, the basis of a caffeine figure, a correction time), and one record carries its
    values flat instead of nested. A composite meal is one record with the components only in
    its text, so it cannot be recomputed when a product's values are corrected.
  - A catalogue of the owner's products in free Markdown: entries with aliases ("the
    pudding", "the granola"), brand, pack size, the default portion, values per 100 g with a
    source mark (label or estimate), caffeine per serving, spoon and portion calibrations, the
    current batch-cooked dish, places and their dishes, and an archive of products from a
    previous country of residence. Rules grown on it: an alias takes the catalogue's portion and
    values without asking; a value the owner names wins over the catalogue; a product changes
    (new brand) in the catalogue first, then it is logged; the source order is label, then Open
    Food Facts by barcode or name, then an estimate, and the record names the source; a weight
    without a qualifier is raw, before cooking.
  - A skill with many reference notes of corrections: leftovers spread over days, a pot
    cooked once and eaten in parts, a photo of the dish first and of the label later, a pack
    eaten in fractions, the same meal reported twice, a correction that must edit in place, a
    "drank it" that answered a reminder of something else, a meal from a named place whose menu
    must be looked up before estimating.
  - A private web dashboard that reads the day files and computes its own totals, the shares of
    free sugar and saturated fat in the day's energy (WHO limits), the target ranges and "unknown
    is not zero"; the agent's script computes the same totals separately. Two implementations of
    one arithmetic have already disagreed on what "incomplete" means.
  - The owner's targets live in a notes file that both the agent and the dashboard read.
  - Meds, activity, sleep and weight share the same day file with food. They are not nutrition.
- What paseka has today. Modules are crates (class 2) or class-1 products (ADR-0002); the
  engine loads no in-process plugins (ADR-0016) and reads skills from one directory (ADR-0054).
  Source connectors are out-of-process programs with a manifest, run by the core's runner under
  Landlock, seccomp and a network broker (ADR-0056, ADR-0064); typed tools reach the engine over
  MCP (ADR-0071); reminders are hive series (ADR-0082, ADR-0100); backups are driven by module
  manifests (ADR-0118). There is no HTTP API for clients and no web client yet. All code in this
  repository is Rust; Python only in `hive-py/` and `ci/`.
- The eval contract of a plugin is ADR-0125 section 6.10 (proposed, open): a plugin package
  carries `evals/`, must ship the scenarios `.contract`, `.toggle`, `.rights`, `.capture`,
  `.query`, `.zeros`, `.injection`, `.reminders`, `.prompt-edit`, `.cost`, and is not offered as a
  checkbox while its check fails. This record defines the package those scenarios check.

The word "module" already means a crate in this repository. This record says **product plugin**
(what the owner calls a "module" or a "plugin" of the dashboard), or plugin for short.

## Decision

### 1. What a plugin is, and the test for one

A product plugin is an optional function of the owner's life that owns one domain of records,
can be turned off without anything else in paseka breaking, and is built from data the owner
gives it. Nutrition, finances, autobiography and people cards, meds and the developer trace are
plugins. The garden, the archive, the hive, channels, reminders, qb and the dashboard's own
pages (home, settings, advanced, developers) are core: everything else depends on them.

The test, as ADR-0002's for classes: a function is a plugin when (1) the owner can do without it,
(2) its records are its own: no core module and no other plugin reads its store, and another
plugin reaches its data only through its declared read tools and events (section 10), (3) it
reaches the core only through the services of section 6 and the contract of section 3, and (4)
its domain does not overlap another plugin's (a meal is nutrition, the money paid for it is finances; ADR-0125's
`.zeros` checks that neither lands in the other).

A plugin is not a crate class and not code inside the engine. It is a **package**: data (manifest,
skills, prompts, schema, view specs, evals, a seed catalogue) plus at most one program that does
the plugin's logic out of process.

### 2. The package

```
plugins/<name>/
  plugin.toml          the manifest (section 3)
  skills/<skill>/      skills in the engine's format: SKILL.md and references/ (ADR-0054)
  prompts/<id>.md      factory prompts the owner may override (section 8)
  schema/              NNNN-<slug>.sql migrations of the plugin's store, forward only
  views/               web.json (the tab) and card.json (the Mini App card), section 7
  seed/                optional shipped data (a generic catalogue), loaded on first enable
  evals/               the scenarios of ADR-0125 section 6.10 and their fictional gold
  LICENSE, README.md
```

The program is built from a crate and is not in the package tree:

- **First-party plugins** live in this repository: the package under `plugins/<name>/`, the
  program in the crate `crates/plugin-<name>`, package and binary `paseka-plugin-<name>`, class 2,
  contracts C12 and C9, workspace dependency `paseka-contracts` only (hard rule 1). It is released
  with the other binaries and covered by budgets like them. Its own ADR names its dependencies.
- **Other plugins** (later, phase 4) are the same package in a directory `plugins.dir` of the
  owner's server, as connectors are in `connectors.dir` (ADR-0056): the program may be in any
  language, because it speaks only the wire of section 4. The developer trace, today its own
  repository, becomes such a package built in that repository.
- A plugin without logic of its own (prompts and skills only) ships no program; its tools are
  none and its views read only core endpoints. Every plugin named by the owner has logic, so this
  is the exception.

Reason: one repository for the first plugins keeps contract changes atomic (a C12 bump, the host
and the plugin in one pull request) while the contract is young; the directory form keeps the
door open for plugins we do not write.

### 3. The manifest `plugin.toml` and the contract C12

The keys in force are those of `contracts/c12-plugin.schema.json`; ADR-0177 section 1 says which of
the first design below are gone (`[[input]]`, `[[prompt]]`, `[budget]`, `[[event]]`, `[[on]]`) and
what replaced them.

The manifest is read by the strict TOML subset of ADR-0119 (tables, arrays of tables, strings,
integers, booleans, flat arrays). Its JSON form is defined in a new contract **C12 "Product
plugin" 0.1.0** (`contracts/c12-plugin.schema.json`), which also holds the program's wire messages
(section 4) and the view spec (section 7). Fields:

| Field | Meaning |
|---|---|
| `name` | `^[a-z][a-z0-9_-]{0,31}$`, equal to the directory name; the namespace of its tools, tags, settings, store and series. ADR-0177 section 18 removes `-` from this pattern. |
| `version` | the plugin's semver; the store's schema version is separate (`schema/`) |
| `contract` | the C12 version it speaks; the host refuses another major |
| `class` | `product` (on the Functions page) or `developer` (on the Developers page, off by default) |
| `default_enabled` | false for every plugin; the owner turns it on |
| `title`, `summary` | per language (`ru`, `en`): what the checkbox says and what turning it on will make the bot do, in the owner's words, no jargon |
| `program` | the binary name, or absent |
| `[[tool]]` | each operation the program serves: `name`, `kind` (`read` or `write`), `faces` (`agent`, `client`, or both, section 5), input and output as `$ref` into C12 or the plugin's own schema file |
| `[rights]` | `network`: `host:port` entries for the broker (nutrition: the Open Food Facts API); `archive`: C10 sources it may read (for example the owner's photos); `garden`: the fact kinds it may propose (section 6); `hive`: whether it creates series (for reminders) |
| `[[setting]]` | typed owner settings shown on its settings card: `key`, `type` (`int`, `decimal`, `bool`, `time`, `enum`, `range`), `default`, `label` per language, `dated` (a setting whose history matters, as targets do) |
| `[[schedule]]` | reminders and periodic jobs: `id`, `cron` or `every`, the owner-language text or the tool to call, `quiet_hours` respected (always true for owner-facing ones) |
| `[[input]]` | what the plugin claims from the owner's messages, for the routing skill: `kind` (`photo`, `barcode`, `receipt`, `text`, `voice`), a one-line description per language |
| `[[prompt]]` | `id`, file, sha256 of the factory text, the eval scenarios that cover it |
| `[budget]` | model calls and an upper bound in dollars per day of normal use (ADR-0125 `.cost`) |
| `evals` | the evals directory |
| `[[uses]]` | another plugin this one depends on (section 10): `plugin`, `version` (a semver range), `tools` (that plugin's `read` tools it may call), `events` (that plugin's events it listens to), `required` (false for every first-party plugin) |
| `[[event]]` | an event the plugin emits (section 10): `name` (`<plugin>.<verb_in_past>`, for example `nutrition.meal_logged`), payload as `$ref` (ids, the day and small numbers; never the owner's words, photos or a record's contents), a one-line description |
| `[[on]]` | an event it listens to: `event` (its own, a used plugin's, or a core event of section 10), `tool` (one of its own `write` tools, which the host calls with the event) |

C9 gains `plugins.dir` (default `@DATA@/plugins`), `plugins.state` (default
`@STATE@/plugins`) and `engine.day_start` (section 6). Which plugins are on is **state, not configuration**: the owner toggles it
from the dashboard (no function lives only in the console), so it is kept by the host (section
4), and `paseka plugin enable|disable` is the same operation from the console.

### 4. The host and the program's wire

A new binary **`paseka-plugins`** of `paseka-core`, beside `paseka-connectors` and for the same
reasons (ADR-0056 section 1: the core holds the registry, the config and the launcher; the engine's
unit is the agent's sandbox, not a supervisor). It:

- keeps the registry `@STATE@/plugins/host.sqlite`: installed packages with version and sha256,
  enabled flag, schema version, the owner's prompt overrides and settings, an audit line per
  toggle, edit and migration;
- serves the plugins' tools to the engine as one MCP server on loopback (the pattern of
  ADR-0071: typed tools, a refusal with a reason instead of a traceback), listing only the
  tools of enabled plugins with `agent` in `faces`;
- serves the same tools, plus manifest, settings, prompts and views, to the client API of section
  5 over its Unix socket;
- runs the program **once per call**: one C12 `Request` JSON on stdin, one `Response` on stdout
  (with at most the `Call`/`Result` exchanges of section 10 between them),
  under the launcher of ADR-0056 and ADR-0064 (Landlock: read the package, read and write
  `@STATE@/plugins/<name>/` only; seccomp; the network broker with the manifest's `network`
  hosts; a kill at the call's deadline). Calls to one plugin are serialised, so its store has one
  writer (ADR-0108). No plugin process exists between calls, so an installed plugin costs no RSS
  (the `lite` profile of ADR-0091 has 4 GiB for everything);
- relays a plugin's calls to the read tools of the plugins it uses, keeps the event outbox and
  delivers events, and emits the core events (section 10);
- turns a plugin on and off (section 9) and writes its backup manifest (ADR-0118).

The program owns its store `@STATE@/plugins/<name>/store.sqlite` and applies the package's
migrations on `migrate` requests. It calls a model only through qb's C4G socket, passed by the
host as a capability (ADR-0125 `.contract` fails any other path), and only for steps that need
judgement; the agent's turn has already done the understanding in most calls (section 5).

Rejected: a long-lived daemon per plugin (RSS on `lite`, a supervisor per plugin, idle threads);
plugins as dynamic libraries or WebAssembly inside the engine (an unsafe ABI, or a runtime crate
whose size breaks the engine's 4 MiB budget, ADR-0053; and one faulty plugin would share the
agent's address space, the reason ADR-0056 gave for connectors); the plugin's logic as model
instructions only, with the model writing JSON files (the reference deployment's state: schema
drift, arithmetic done twice, totals not reproducible).

### 5. One logic, two faces: the agent and the clients

The owner's rule "logic in the engine's API, clients only show" is kept by having **each operation
exist once, in the plugin program**, and be reached two ways:

- **The agent's face.** The engine sees the plugin's tools over MCP. The model does what only a
  model can: understand the owner's words, a photo or a menu, choose catalogue candidates, guess
  an amount, estimate an unknown product. It then calls a tool with a structured request; the
  program does resolution, arithmetic, validation, deduplication and storage, and answers with the
  stored record and the day's totals, which the model reports. The model never adds numbers the
  owner will see.
- **The clients' face.** A new daemon **`paseka-api`** (its own ADR, phase 2) is the one HTTP
  backend of the web client, the Mini App and a future mobile app: core endpoints (home: done,
  waiting, next; settings; advanced: prompts; plugins: list and toggle) and, per enabled plugin,
  its `client` tools under `/plugins/<name>/...`, passed through the host. It holds no plugin
  logic and computes nothing a plugin computes. It checks the owner's session (a web login, the
  Telegram Mini App's signed init data) and nothing else.
- A "waiting for you" question (the dashboards' "Waiting for you": "one slice of bread or two?") is a
  record the plugin creates with its options; the bot asks it in the chat, the web and the card
  show it, and an answer from any of them is one `write` tool call. Whichever answers first wins;
  the others show it answered.

### 6. Core services a plugin uses, and what it never does itself

| Need | Core service | Not allowed in a plugin |
|---|---|---|
| The day a record belongs to | the owner's time zone is the existing `engine.timezone`; the day boundary is a new C9 key `engine.day_start` (default `00:00`; the reference deployment uses `02:00`); the host computes `day` and passes it with every request | its own day rule |
| Reminders and periodic jobs | hive series created by the host from `[[schedule]]` on enable, tagged `plugin:<name>`, removed on disable (ADR-0082, ADR-0100); language from `engine.language`; quiet hours a core setting of the dashboard (phase 2; the keys `quiet_start` and `quiet_end` of ADR-0143); a reminder that only says a goal is behind is a `[goals]` item of ADR-0143, not a schedule | its own timer or daemon |
| Photos, voice, receipts | the channel stores the original in the archive (C10); the model sees the image (ADR-0085); a record keeps the archive item id | keeping its own copy of an original |
| Long-term facts | `garden_propose` of the fact kinds in `rights.garden` only (nutrition: none in phase 1; a dislike or an allergy the owner states is a garden fact the core agent writes, not the plugin) | writing its ledger into the garden |
| Web lookups | the broker to the declared hosts; menu search through the agent's web tool in the turn | any other host |
| Owner messages | none: a plugin never messages the owner directly; it creates a "waiting" record or a series card | sending anything |
| Model calls | qb C4G only, within `[budget]` | any key or vendor client |
| Knowing that a day has ended | the core event `core.day_closed` from the host at `engine.day_start` (section 10) | its own midnight timer |
| Another plugin's data | that plugin's declared read tools and events, through the host (section 10) | reading its store, or calling its write tools |

**What a plugin sees, and what the clients see.** A plugin sees the requests the host passes it
(what the agent or a client put into a tool call, archive item ids, the day, the language and
the time zone), the archive sources of its `rights.archive`, the answers and events of the
plugins in its `[[uses]]`, and its own store. It does not see the conversation, the garden
(beyond proposing its declared kinds), the owner's identity or another plugin's store. Its
network reaches only its declared hosts, and what it sends there is what the lookup needs
(nutrition sends a barcode or a product name to Open Food Facts, nothing about the owner).
`paseka-api` gives a client session only the core endpoints and the `client` tools and views of
enabled plugins, for the one owner of the deployment; a session is a web login or the Mini App's
signed init data matching the owner's Telegram id. Plugin stores leave the server only in the
owner's backup.

### 7. Views: declarative, themed by the client

A plugin ships no JavaScript. `views/web.json` (the tab) and `views/card.json` (the Mini App card)
are C12 view specs: an ordered list of components from a fixed set, each bound to a `client` read
tool and its arguments:

`stat` (a value against a target range, with "unknown" distinct from zero), `ledger` (records of a
day, collapsible, each expandable to its items), `matrix` (days by metrics, sums and averages,
today marked), `series` (a metric over a period), `list`, `waiting` (questions with options),
`form` (a write tool's input), `catalogue` (searchable entries with edit), `settings` (the
manifest's settings).

The clients render these components; a theme (the owner's three: notebook, panel, calm list)
styles the same components, so every plugin gets every theme for free and no plugin can break
one. The card is the short form: at most three `stat` and one `waiting`. Rejected: plugin-shipped
JS or HTML (third-party code inside the owner's session, a theme per plugin per client); one
hand-written page per plugin per client (the logic would leak into the clients again). A plugin
that needs a component the set lacks proposes it to C12; the set grows by contract, not by
plugin.

### 8. Prompts and skills

The point on prompts is replaced by ADR-0177 section 1: a package holds no prompts; a text the
owner may change is a setting of the type "long text".

- A plugin's skills are installed into the engine's one skills directory under the category
  `plugin-<name>` when it is enabled, and removed when it is disabled; the engine's rule of one
  directory (ADR-0016, ADR-0054) stays. A skill cannot override the core tier (safeguards and
  meta-skills).
- A prompt is a factory text in the package with its sha256. The owner's override is stored by the
  host; the advanced page shows the diff against the factory text, "restore" returns the factory
  sha256, and an edit triggers the cheap run of the prompt's eval scenarios (ADR-0125 `.prompt-edit`)
  whose result is shown next to the factory figure. A plugin upgrade with a new factory text keeps
  the override and marks it "made against an older factory version" with the new diff.

### 9. Turning on, off, upgrading

| Step | Enable | Disable |
|---|---|---|
| Package | verify sha256 against the release (first-party) or the owner's pin (others) | — |
| Store | create or migrate forward; load `seed/` once | kept byte for byte |
| Tools | listed to the engine and the API | removed from both |
| Skills | copied into `plugin-<name>` | removed |
| Schedules | series created, tagged `plugin:<name>` | series cancelled |
| Views | tab and card appear | the tab shows "off, data kept, turn on?" |
| Backup | its store in the module manifests | still backed up while the store exists |
| Dependents | `core.plugin_enabled` lets plugins that use it refresh what they derive | their calls to it answer `unavailable: off`, its events stop, nothing is queued (section 10) |
| Audit | one line | one line |

Deleting a plugin's data is a separate owner action with its own confirmation (the safeguard
against irreversible deletion, ADR-0054). An upgrade runs the new migrations; a migration that
fails leaves the old schema and the old program in place and the plugin on, with one line to the
owner. There are no down-migrations; the backup is the way back.

### 10. Dependencies between plugins, and events

Amended by ADR-0160 and ADR-0177: data of a device or a service comes from a connector as standard
data types (`data.<type>`), kept by the core's data layer where ADR-0167 says so, and a plugin
reads them by type; events between plugins and the core events of this section are gone. `[[uses]]`
with another plugin's `read` tools stays. The example with garmin below shows the first design.

Plugins share no store and their domains do not overlap (section 1), yet one plugin's picture of
the owner's day is often better with another's data: the energy an optional device plugin (`garmin`) counts as spent
belongs next to the energy `nutrition` counts as eaten. A plugin reaches another plugin's data in
exactly two ways, both through the host and both declared in its manifest. There is no third way:
no shared table, no read of another store, no core-owned copy of a plugin's metric.

**Pull: the read tools of a used plugin.** A plugin with `[[uses]] plugin = "garmin", tools =
["garmin_energy_day"]` may, while it serves a call, ask the host to call those tools:

- In the middle of its call the program writes a C12 `Call` (`tool`, `args`) line on stdout. The
  host checks that the tool is in the caller's `[[uses]]`, is a `read` tool, and belongs to an
  enabled plugin whose version is in range. It runs the tool (that plugin's own program, sandbox
  and store; nothing of the caller's is visible to it) and writes the `Result` on the caller's
  stdin.
- The callee sees the request marked `on_behalf_of = "<caller>"` and **may not make calls of its
  own in it** (depth one), so there are no chains; a cycle in `[[uses]]` is refused at install
  as well. The call spends the caller's deadline.
- The answer is the caller's to use in that response. If the caller keeps any of it, it keeps a
  snapshot with the source and the time, as a meal item keeps a product's values.
- **Writes never cross.** A plugin never calls another plugin's `write` tools. If something
  should happen in another domain, the plugin emits an event and the other plugin decides.

**Push: events.** A plugin's `Response` may carry events declared in its `[[event]]`:

- The host takes events only from a successful response, that is, after the program has
  committed its store. It writes them to an outbox in the registry and delivers each one to
  every enabled plugin with a matching `[[on]]` by calling that listener's named `write` tool with
  the event. A listener of another plugin's events must list them under that plugin's
  `[[uses]] events`.
- Delivery is at least once and in order per emitter. Each event has an id, and the listener's
  tool is idempotent on it (an eval delivers twice). A failed delivery is retried with backoff
  and dropped after a day with one audit line.
- An event carries ids, the day and small numbers, never the owner's words, photos or a record.
  A listener that needs more reads it through a declared read tool, so `[rights]` and `[[uses]]`
  still govern what crosses.
- Events are not queued for a disabled listener. Once enabled, it reads what it needs through its
  read tools.
- Events are not messages to the owner and do not wake the agent. What the owner sees stays
  schedules and waiting records (section 6); the clients poll read tools.
- The host emits three **core events** that any plugin may listen to without `[[uses]]`:
  `core.day_closed {day}` at `engine.day_start` for the day that has just ended,
  `core.plugin_enabled {plugin}` and `core.plugin_disabled {plugin}`. A record that arrives
  later for a closed day is still accepted; the plugin then emits its own `<plugin>.day_changed`.

**When a used plugin is off.** `required = false`, the rule for every first-party plugin and the
recommendation for all, means:

- the plugin can be enabled while the used plugin is off, too old or not installed;
- a `Call` to it answers the refusal `unavailable` with the reason (`off`, `not_installed`,
  `version`). The caller treats that as **unknown, not zero**, like any missing value. A view
  component that depends on it shows "needs <plugin>: off" with a link to turn it on, not a blank
  and not a zero;
- its events stop and nothing is queued; on `core.plugin_enabled` the dependent refreshes what it
  derives.

`required = true` is allowed only for third-party plugins that are add-ons of another plugin. The
Functions page then turns the dependency on together with the dependent, after showing both, and
refuses to turn it off while the dependent is on, naming the dependent. ADR-0125's `.toggle`
scenario runs every plugin once with each of its used plugins off, and that run must pass.

**Worked through: `garmin` → `nutrition`.** `garmin` is an **optional plugin, off by default**,
for an owner who wears a Garmin device. It is a source plugin, not part of the core and not a
part of `body` or `nutrition`: its program syncs the owner's Garmin Connect account on a
`[[schedule]]` (hourly) through the network broker (`rights.network`), the credential held as a
pointer (section 6), and keeps its own store of device days (steps, sleep, heart rate summary,
activities, weight, energy). Its read tools are `garmin_day(day)` and `garmin_energy_day(day)`,
which answers `{active_kcal, resting_kcal, final}`. It emits `garmin.day_synced {day}` when a
sync adds or changes a day. Nothing of it is in the core: no Garmin code, no core metric, no
Garmin key in `paseka.toml`. (Whether device data should also reach the archive for memory is a
separate question for a later record; this one does not need it.)

**Nutrition does not depend on Garmin, and neither does `body`.** `nutrition` and `body` are
complete without `garmin`: nutrition logs, counts, corrects, shows its targets and closes its days;
`body` takes the owner's own entries of activity, sleep and weight. `garmin` only adds to them:

- `nutrition` declares `garmin` with `required = false`, and the first-party rule below
  (`required = false`) and the eval of section 12 keep it so: no `nutrition` tool, view or
  schedule needs `garmin` to work.
- `body` may declare `garmin` the same way and, on `garmin.day_synced`, copy device activity,
  sleep and weight into its own store through its own write tools with `origin = device`; with
  `garmin` off it simply has no device rows. (`body` is phase 5, its own record.)
- `garmin` is not a prerequisite of any plugin of this record. The first-party rule of this
  section (`required = false`) already says so; this paragraph states it for the owner who asked.

`nutrition` declares:

```toml
[[uses]]
plugin = "garmin"
version = "^0.1"
tools = ["garmin_energy_day"]
events = ["garmin.day_synced"]
required = false

[[on]]
event = "core.day_closed"
tool = "nutrition_close_day"

[[on]]
event = "garmin.day_synced"
tool = "nutrition_close_day"
```

- **Energy target.** The nutrition setting `energy_target_mode` is `fixed` (the default: the
  owner's dated range) or `expenditure` (the range is energy spent plus or minus a dated margin).
  `expenditure` is offered only while `garmin` is enabled. In that mode `nutrition_day` calls
  `garmin_energy_day` for the day and answers intake, expenditure, balance and the derived
  target, each with its source.
- **The day closes.** On `core.day_closed`, `nutrition_close_day` writes a `day_summary` row:
  totals, completeness, the targets in force and, if `garmin` answered, the expenditure with its
  source. A past day is judged by this row. On `garmin.day_synced` for a closed day (the watch
  synced the next morning), it recomputes only the expenditure columns; meals are untouched.
- **`garmin` is off, or was never on.** The default state. `garmin_energy_day` answers
  `unavailable: off` (or `not_installed`) and nutrition uses the owner's **fixed range** as the
  energy target, in either mode setting, and says so ("target: fixed range"). The energy balance
  is not shown as a number, since nothing was spent that nutrition knows of; it is not shown as
  zero. Everything else is unchanged: the logging, the totals, the protein, free sugar,
  saturated fat and fibre targets, the evening summary and the closed days. The setting offers
  `expenditure` only after `garmin` is turned on.

  Closed days keep the expenditure they stored, with its source and time. Nutrition's `.toggle`
  run checks exactly this, and so does the `plugin.nutrition` eval below, run with `garmin`
  off and with it on.
- **Exercise and nutrition on one screen.** This is composition, not dependency. The home page
  (core) shows the card of every enabled plugin, each filled from its own read tools: the
  exercise count against its norm from `body`, the day's energy and protein from `nutrition`,
  side by side, neither reading the other. A plugin's own tab may also show a `stat` bound to a
  used plugin's `client` read tool listed in its `[[uses]]`, with the same "off" rendering.
- **The evening summary** is nutrition's schedule (section 11.4), not an event handler. It calls
  `nutrition_day`, which already includes expenditure when `garmin` is on. (Amended by ADR-0139:
  the evening summary is the core's, one a day at the core setting `summary_time`; nutrition's
  `[evening]` block calls `nutrition_day` for it, and nutrition has no schedule or time of its own
  for it.)

The reference deployment does this with two scripts writing one day file and a dashboard parsing
it with its own copy of the rules; an exercise norm is parsed by the dashboard and again by a
fallback script. Under this record each number has one owner, and every other plugin reads it
through that owner's tool.

### 11. The first plugin: `nutrition` ("Nutrition and macros")

#### 11.1 Store

| Table | What it holds | From the reference deployment's lesson |
|---|---|---|
| `product` | the owner's catalogue: names and aliases, brand, barcode, unit (g or ml), pieces (one piece = n g), the default portion, per-100 values of the seven nutrients plus caffeine and salt, **a source per value** (`label`, `off:<barcode>`, `estimate`, `owner`), `valid_from`/`valid_to`, `archived` | the catalogue is the default; a brand change starts a new version, old meals keep theirs; products of a previous country are archived, not deleted |
| `dish` | a batch the owner cooked: ingredients with raw amounts, total cooked weight if known, the share eaten so far | a pot cooked once and eaten in parts over days |
| `meal` | `at` (when eaten), `logged_at`, `day` (from the core rule at write), the owner's words verbatim, `origin` (`chat`, `photo`, `barcode`, `receipt`, `backfill`, `import`), archive ids of photos | many meals are written after the fact; the words are kept whole |
| `meal_item` | one component: a product or a dish share or a free description, amount and unit, the resolved values (a snapshot), which values are estimates, the source | composite meals become recomputable; "unknown is not zero" per value |
| `meal_revision` | every edit of a meal: the previous version, the reason, the time | corrections edit in place and stay auditable |
| `target` | dated targets: energy range, protein minimum, free sugar and saturated fat as a share of energy, fibre minimum | a past day is judged by the targets it had |
| `waiting` | open questions with options | "one slice or two?" in chat, web and card |
| `day_summary` | per closed day: totals, completeness, the targets in force, the expenditure from `garmin` with its source if it answered (section 10) | a past day is judged as it was; a late device sync updates only its own columns |

The seven values are required on every item, each either known or marked an estimate; null means
unknown and is never summed as zero. Amended 2026-12-01 by the owner: no value is left unknown,
the agent always gives its best guess marked an estimate, so `nutrition_log` and the catalogue
refuse `null` among the seven and an empty day is 0, not "unknown" (ADR-0133 section 4); the
web shows no "unknown" for them. Caffeine is optional and absent means unknown. A weight
without a qualifier is raw. All of these are checks in the program, not in the prompt.

#### 11.2 Tools

| Tool | Kind | Faces | What the program does |
|---|---|---|---|
| `nutrition_find` | read | agent, client | catalogue search by alias, name or barcode; candidates with their default portion |
| `nutrition_lookup_barcode` | read | agent, client | the local catalogue first, then Open Food Facts through the broker; a hit is returned as a proposed product, not saved |
| `nutrition_product_upsert` | write | agent, client | adds or versions a product; a value from a label wins over OFF, OFF over an estimate, the owner over all |
| `nutrition_log` | write | agent, client | a meal with its items; resolves aliases to the catalogue's portion and values, fills the snapshot, refuses an item without its values unless marked estimates, refuses a duplicate of a meal logged within the last hour with the same items, answers the stored meal and the day's totals |
| `nutrition_correct` | write | agent, client | edits a meal or an item in place, writes a revision, answers the new day totals |
| `nutrition_dish` | write | agent, client | a batch dish and a share eaten from it |
| `nutrition_day` | read | agent, client | the day's meals, totals, shares of energy, the targets of that day and each one's state (met, over, under, unknown) |
| `nutrition_period` | read | agent, client | sums and averages over days (averages over completed days only), the matrix of the tab |
| `nutrition_waiting` | read/write | agent, client | open questions; an answer |
| `nutrition_close_day` | write | none (the host calls it for `core.day_closed` and `garmin.day_synced`) | writes or updates the day's `day_summary`; idempotent on the event id |

The agent's skill (`skills/nutrition-logging/`) is the generic part of the reference skill: the
catalogue is the default and is not asked about, look up a place's menu before estimating, a
packaged product goes through its barcode, the photo of the label may come after the photo of the
dish, a short "done" is matched against recent reminders before it is read as food, report the
meal's values, the day's total and the gap to the protein target in two lines. Of the reference
notes, these become generic skill text: an alias without a question; the owner's number wins;
a brand change goes to the catalogue first; a weight is raw unless said otherwise; label, then
Open Food Facts, then an estimate, with the source named; a value read in kJ is converted and
marked; sweeteners are not free sugar; the dish photo may come before the label; a pack eaten
in fractions and a pot eaten over days are a dish; a meal logged after the fact keeps the time
eaten; the same meal reported twice is one; a correction edits in place; a named place's menu
is looked up before estimating; a question about a food is not a report of eating it. These
stay with the owner's deployment: their products and nicknames, places and countries, protein
sources, and anything about medication.

#### 11.3 Views

Web tab: `stat` energy, protein, free sugar share, saturated fat share, fibre against the day's
targets; `waiting`; `ledger` of the day; `matrix` of the week (energy, protein, fibre, caffeine);
`series` of energy and protein over a month; `catalogue`; `settings` (targets, reminder times).
Mini App card: energy and protein against targets, one `waiting`.

#### 11.4 Settings and schedules

Settings: the targets (dated; no default for energy and protein, the owner sets them on the first
day; WHO defaults for free sugar below 10 % and saturated fat at most 10 % of energy, fibre at least
25 g), "weights are raw" (on), `energy_target_mode` (`fixed` or `expenditure`, section 10;
`expenditure` is offered only while `garmin` is enabled; the default is `fixed`, and nutrition works fully without `garmin`), the reminder times. Schedules: an optional
"what did you eat?" at times the owner picks (off until set), and an evening summary of the day (on,
after the last meal time, respecting quiet hours).

Events (section 10). Nutrition emits `nutrition.meal_logged {meal_id, day, at}`,
`nutrition.meal_corrected {meal_id, day}` and `nutrition.day_changed {day}` (a late meal or a
correction for a day already closed). It listens to `core.day_closed` and, through its
`[[uses]]`, to `garmin.day_synced`. In phase 1 nobody else listens. The first outside listener
is expected to be `meds` (phase 5): a dose taken "with food" can wait for `nutrition.meal_logged`
instead of a fixed time, and with nutrition off it falls back to its fixed time.

#### 11.5 Not nutrition

Meds and supplements (with their dose reminders), activity, sleep and weight are other plugins
(`meds`, `body`), even though the reference deployment keeps them in one day file. Garmin is a
separate optional plugin, off by default (section 10), not part of the core, of `body` or of
`nutrition`. **Nutrition does not depend on Garmin**: it reads `garmin` only as section 10
shows, and only while the owner has turned it on. Ordering food
from a delivery service is not a plugin of this record.

#### 11.6 Moving the reference deployment

An importer is not shipped code: a one-off hive card converts the reference deployment's day files
(every meal as one `meal` with one free-description item carrying its stored values, estimates
and caffeine kept, `origin = import`) and its Markdown catalogue (model-assisted, each product
reviewed against its source mark) through the plugin's own write tools, so every imported row
passes the same checks as a new one. The old files stay as they are until the owner retires them.

### 12. Evals

The package's `evals/` follows ADR-0125 section 6.10 unchanged: the ten required scenarios and the
nutrition additions of its item 3 (photo, text, barcode, named place; aliases without a question;
barcode from the local catalogue first; totals equal the sum exactly; caffeine on caffeinated
drinks). This record adds three assertions to `plugin.nutrition` that come from its store:
a correction leaves one meal and one revision; a product version change leaves old meals' values
untouched; a day boundary other than midnight puts a meal at 01:30 in the previous day. From
section 10 it adds three more: with `garmin` off or not installed (the default), `plugin.nutrition` passes every scenario and `nutrition_day` answers the fixed range as the energy target, no energy balance and the other targets unchanged, and `expenditure` is not offered; with `garmin` on, `expenditure` mode adds the expenditure with its source, and turning `garmin` off again returns the fixed range while closed days keep what they stored; the same for `plugin.body` with `garmin` off; `core.day_closed`
delivered twice leaves one `day_summary`; a `Call` to a tool not in `[[uses]]`, or to a `write`
tool, is refused by the host.

### 13. Phases, each with its own ADR where hard rule 2 asks for one

1. **C12 0.1.0, `paseka-plugins`, the `nutrition` program and package, agent face only.** The
   owner uses nutrition in chat with the logic in code; the reference deployment moves (11.6).
   ADRs: the contract, the host binary, the crate `plugin-nutrition`. C12 0.1.0 already holds
   `[[uses]]`, `[[event]]`, `[[on]]` and the `Call`/`Result` messages; the host ships the outbox and
   `core.day_closed` now, because nutrition closes its days with it. Calls between plugins are
   first exercised with the optional `garmin` plugin (phase 5); until then `energy_target_mode = expenditure` is not
   offered.
2. **`paseka-api` and the web client with the view components and the three themes.** The
   Functions page toggles plugins; the nutrition tab and the advanced prompts page work.
3. **The Mini App** with the card form of the views.
4. **`plugins.dir` for plugins we do not write**, their pins, and the developer trace moved to a
   package.
5. The next plugins in the owner's order: finances, autobiography and people cards, meds, body. Then the optional `garmin` plugin (off by default; its own record), which nutrition and body can use but never need.

## Consequences

- Every number the owner sees about a plugin's domain is computed once, by the plugin program,
  and is the same in the chat, the web and the card. The model understands; the code counts.
- The reference deployment's schema drift ends: the store has a schema, migrations and checks;
  composite meals are itemised and recomputable; corrections leave a history.
- A plugin costs nothing while idle (no process) and can be dropped without touching the core.
- The dashboard's three themes cover every plugin because plugins describe views and do not draw
  them. The price: a plugin is limited to the component set until C12 grows.
- The core grows by two binaries (`paseka-plugins`, `paseka-api`), one contract (C12) and three C9
  keys. The engine does not change beyond one more MCP server in its config.
- Owner settings that are state (enabled plugins, targets, prompt overrides) live in SQLite stores,
  not in `paseka.toml`; they are backed up through ADR-0118 and edited from the dashboard or the
  console by the same operations.
- **Nutrition does not depend on Garmin.** Garmin is an optional plugin, off by default, outside the core; `nutrition` and `body` work fully without it, and the energy target is the owner's fixed range until the owner turns `garmin` on. A device vendor is never a prerequisite of a plugin of this record.
- Plugins depend on each other only through declared read tools and declared events, so a
  plugin can always be turned off: its dependents show "unknown" where its data was, never a
  zero and never an error page.
- ADR-0125 section 6.10 gets the package it checks; its `.contract` scenario reads this record's
  manifest.

## Alternatives considered

- **Plugins as skills and prompts only** (no program): the reference deployment's design. Rejected
  for the drift and duplicated arithmetic described in the context.
- **Plugin logic inside `paseka-api`** (the API computes, the agent calls the API): two faces would
  still need one implementation, and the agent would depend on a web daemon being up. The host
  serves both faces from one program instead.
- **Plugin records in the garden** as facts: the garden is for facts with provenance and
  retrieval; a ledger of thousands of numeric rows would crowd retrieval and has no use for
  embeddings. The plugin keeps a ledger; the garden keeps what the owner would remember.
- **One shared database for all plugins**: two writers on one file (ADR-0108) and no store
  isolation for `.rights`.
- **Each plugin in its own repository from the start**: contract changes would need coordinated
  releases while C12 is young. Kept for phase 4.
- **Reading another plugin's store read-only** for dependencies: it couples the reader to the
  other plugin's schema, which then cannot migrate freely, and it bypasses `[rights]`. The read
  tools are the plugin's public interface; the store is not.
- **A shared core metric store** (energy spent, weight) that plugins write and read: the core
  would own domain meanings it does not understand, and two plugins could write one metric.
- **Only events, with each plugin keeping copies of what it needs**: every dependent would
  re-implement another domain's corrections. Events say what changed; reads fetch the current
  value from its owner.
- **No events, only schedules and polling**: "the day has closed" and "the watch resynced
  yesterday" would need every plugin to keep its own timer and diff, which section 6 forbids.
- **A port of the reference agent's plugins**: Hermes plugins are in-process hooks on the agent
  loop (ADR-0016), a different thing; there is nothing to port for product plugins, so this
  record is a design, not a deviation.

## Amendment of 2026-12-06: no default targets

Section 11.4 gave WHO defaults for free sugar, saturated fat and fibre. They are removed: no target
has a default, and the owner sets each one, as for energy and protein. ADR-0143's amendment of
2026-12-06 says why: on a fresh install the defaults became goal nudges about targets nobody set.
