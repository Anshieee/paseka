# ADR-0177: C12 1.0: a stable core of the plugin contract, own plugins, rights, connectors in the manifest and own data types

Status: accepted, partly built
Date: 2026-12-08
Affects: contract:C12
Takes over: ADR-0154 (the last section).
Not built: section 6 (`rights.archive_write`, `archive_put`), section 7's `paseka plugin tools`,
section 10 (the consent screen and the tab "Rights"; the rights are printed by `paseka plugin
install`), section 11 (`paseka plugin types` and the similarity warning), the 10-minute floor of
section 15 (every job has the 15-minute floor), section 16.
Amends: ADR-0129 (section 1, the version rule; section 5, where the program is found), ADR-0151 (sections 2 and 3, the network and secret rights), ADR-0154 (section 3, the rights shown at install; section 4, the personal plugin), ADR-0159 (section 1, "a plugin does not hold credentials"; section 6, the registry is only a compiled table), ADR-0160 (section 1, who writes from which run; section 8, the third-party connector's `[check]`), ADR-0167 (section 2, how the list of core types grows; section 9, the limits and the hint of a user type), ADR-0125 (the plugin evals: the scenario id `plugin.<name>.<scenario>` allows `_` in `<name>`)
Relates to: ADR-0153 (the weekly release), ADR-0175 (C12 0.5.0), ADR-0126 (product plugins), ADR-0128 (the stash, /secret), ADR-0056 and ADR-0059 (the broker, C11, the archive's sources), ADR-0119 (the TOML subset), ADR-0125 (the plugins' eval scenario ids)

## Context

The owner's decisions in chat on 2026-12-08 (msg 18052 to 18073), after the first plugin built
outside this repository (`vladmesh/paseka-side-hustle`, its friction log `docs/plugin-dx-notes.md`,
13 gaps filed in the product tracker) and the GitHub watcher of the hive
(`hive-py/hive/github_watch.py`, a two-minute poll that hands events to the owner inbox).

What is true at C12 0.5.0 (`crates/core/src/plugins/manifest.rs`, `CONTRACT`):

- The host refuses a manifest whose `contract` has another minor while the major is 0
  (`compatible`). C12 went from 0.1.0 to 0.5.0 in a week with five breaking minors, so every
  outside plugin broke at each one, and the first-party plugins moved in the same pull request.
- A package arrives only with a release (ADR-0129 section 10, ADR-0154 section 1), and its program
  is found beside the host's binary (ADR-0129 section 5). ADR-0154 section 4 left the personal
  plugin undecided.
- `rights.secrets` lists stash names (the schema's pattern `^[A-Za-z0-9_.-]{1,64}$`, so no `*`) and
  `rights.network` lists exact `host:port` entries (`^[A-Za-z0-9.-]+:[0-9]{1,5}$`); the broker's
  `Policy` matches them exactly. Nothing is shown to the owner at enable.
- The connector registry is the compiled table `paseka_stash::connectors` (ADR-0159 section 6);
  ADR-0160 section 8 planned a `[check]` table for a third-party connector, not built. ADR-0159
  section 1 says a plugin "does not hold credentials", while garmin, the first source, reads
  `GARMIN_API_KEY` through `rights.secrets`.
- A user type `x.<author>.<type>` exists (ADR-0167 section 9) with a name hint at install; nothing
  lists the types an author could reuse.
- `PluginName` allows `-`, `ToolName` does not, so a plugin named with a hyphen has no
  `<name>_waiting` (gap 4); a name with `_` breaks ADR-0125's scenario ids (gap 13).

## Decision

### 1. C12 1.0 is one stable core; there is no experimental part

- **The core** is what an ordinary plugin needs and what is promised to stay:
  - the wire: one JSON line in (`Request` with `Context`), `Call` and `CallResult` lines, one line
    out (`Response`, `Refusal`, `EventOut`); the ops `call`, `migrate` and `seed`;
  - `Manifest` with `[[tool]]` and `[rights]`;
  - "Waiting for you": the `<name>_waiting` tool and `WaitingEntry`;
  - `[[schedule]]` (cron, `at_setting`, jobs);
  - `[[setting]]` and `Request.settings`;
  - the views: `View`, `Component`, `ComponentType`, `Stat`;
  - the data mechanism: `[[reads]]`, `[[writes]]`, `[[introduces]]`, the host tools `data_query`
    and `data_correct`, the change event `data.<type>`, the core types and the user types
    `x.<author>.<type>`.
- **The list of core types grows only by addition.** A new core type is a minor version. To make
  that true, 1.0 opens `DataTypeName` to the grammar of a dotless name (`[a-z][a-z0-9_]{0,31}`) plus
  `x.<author>.<type>`, with the known list in its description: a program never refuses a type name
  it did not declare, and the host still accepts as core only the names of its compiled list. (At
  0.x adding `sleep` was breaking, C12 0.4.0, because the pattern was the closed list.)
- **There is no experimental part** (owner's decision, msg 18081 to 18089). What was marked
  experimental is folded into the core or removed from the manifest:
  - `[evening]` becomes a `[[schedule]]` with `evening = true` whose run emits a `notify`
    (section 14), the plugin's block of the evening summary (below);
  - `[[prompt]]` becomes a setting of the type "long text" (`[[setting]]`);
  - `[[event]]` and `[[on]]` between plugins become own data types `x.<author>.<type>` with
    `[[reads]]`: the events a plugin receives are the change events `data.<type>`;
  - `[[uses]] events`, which only let an `[[on]]` hear another plugin's event, is removed with
    `[[on]]` and refused with the line "`[[uses]] events` went with `[[on]]`; delete it" (PO
    decision);
  - `[[input]]` and `[budget]` are removed from the manifest;
  - OAuth and the other `ClientOp`s are not part of C12: they are a separate internal contract
    between the host and its clients (below), with no promise to plugins.
  The schema carries no `"x-stability"` marks; a key that is removed is refused by
  `paseka plugin check` with a line naming what replaces it.
- The evening summary stays one message of the core a day, at the owner's `summary_time`. A
  plugin takes part with one `[[schedule]]` that has `evening = true` and names `tool`, a `read`
  tool of the plugin, and none of `cron`, `every`, `at_setting`, `day_setting`, `days` and `text`;
  a plugin has at most one, and a connector has none. At `summary_time` the host runs that tool for
  the day, and the run's `notify` (its `text` and `ref`) is the plugin's block of the core's one
  evening summary; a second `notify` of the same run is ignored. The guards (PO decision):
  - an evening `notify` goes only into the summary: it is never delivered on its own and does not
    count against the hourly limit of section 14;
  - each first-party `<name>_evening` line carries the day's key numbers that the plugin's read
    tool's result gives today, in the owner's language (`Context.lang`), at most 280 characters;
  - there is one evening message a day, and a plugin whose evening run gives no line is left out.
- The host delivers no `core.*` event to a plugin in 1.0.0. A
  plugin derives its day state from `Context.day`, the owner's logical day (`engine.day_start`): a
  day before it is closed.
- The client socket (`ClientRequest`, `ClientResponse`, `ClientOp` and their results, OAuth
  included) is the internal contract between the host and its clients: the dashboard
  (`paseka-api`), the engine and the console (`paseka plugin`). It is not the plugin's contract and
  carries no promise. Its types are hand-written in the `paseka-contracts` module
  `src/plugin_client.rs`, outside C12 and with no contract id of their own (PO decision).
- At C12 1.0.0 every first-party manifest moves to `contract = "1.0.0"`; 1.0.0 is 0.5.0 with `[goals]` in the core,
  the experimental keys folded or removed as above, and the opened `DataTypeName`; a first-party
  manifest that used a removed key moves to its replacement in the same pull request.

### 2. How the core changes

- Additive (a new optional field, a new core type, a new component): a minor version, in any
  release.
- Breaking (a removed or renamed key, a new required field, a changed meaning): only in the
  Saturday release (ADR-0153), announced a week before in `contracts/CHANGELOG.md` with what an
  outside plugin must change, and the host accepts the previous major for one more release.
- The host's rule (replaces ADR-0129 section 1's "another minor while `0.x`"): it accepts a
  manifest of its own major at any minor up to its own, and of the previous major during the one
  release after a break; a later minor than its own, or any other major, is refused with one line
  naming both versions. The release that brings 1.0.0 is the release of 2026-12-12 (v0.1.0), the
  first stable release (the owner's decision, msg 18294 and 18297); the 0.5.0 manifests are the
  previous version for v0.1.0, and the next release closes that window. The previous-major window
  covers only manifests without removed keys: a manifest holding a removed key is refused at
  `paseka plugin check`, install and enable in every contract version.

### 3. Secrets: an explicit list of names, for every plugin

- `rights.secrets` names each secret; there is no `*` or pattern, for a first-party, an index or
  an own plugin alike (the schema already refuses `*`; 1.0 states it as a rule, not an accident of
  the pattern).
- A name in `rights.secrets` is a secret of the package's own `[connector]` (section 5) or of a
  built-in registry entry; any other name is refused at check and install.
- A listed secret the stash does not hold does not stop the install: the consent screen and
  `paseka plugin install` say "send /secret NAME" with the connector's guide.

### 4. Network: `host:port`, a subdomain mask, and `*` only for an own plugin

- An entry is `host:port`, or `*.domain:port`, which matches every subdomain of `domain` (not
  `domain` itself) at that port; `domain` has at least two labels.
- `*:443`, any host at that port, is allowed only to an own plugin (section 12), with a large
  warning at install that the plugin can send the owner's data anywhere. The index (ADR-0154)
  refuses it.
- The broker keeps the rest of ADR-0151 section 2: public addresses only, at most 32 connections,
  Landlock denies the program's own connects.

### 5. A connector is declared in its manifest

- A package declares its connector in the top-level table `[connector]`: `secrets` (the stash
  names), `hosts` (`host:port`), the check of ADR-0159 section 6 (a header check: `check_what_en`,
  `check_what_ru`, `check_method`, `check_path`, `check_header`, `check_prefix`, `check_body`,
  `check_accept`) and the guide (`guide_en`, `guide_ru`, one step per item, and `guide_links`).
  The subset has no nested tables (ADR-0119), so the keys are flat. An OAuth check stays in the
  compiled table until a package needs one.
- A `[connector]` may omit the check keys, for a credential no header check can test (a GitHub
  App's key); the doctor shows it as declared, with no check (PO decision).
- The host enters the package's connector into the registry at install and removes it with the
  package; the doctor and the `connectors` operation read the compiled table and the installed
  connectors alike. The compiled table of `paseka-stash` stays only for the built-in connectors.
  This replaces ADR-0160 section 8's `[check]`.
- `rights.secrets` refers to the package's connector (section 3). This removes ADR-0159's
  contradiction: the credential belongs to a connector and lives in the stash; a plugin gets the
  values of the secrets its rights name in `Request.secrets` for one run and never stores them.

### 6. An own plugin may write raw items into its source's archive

- `rights.archive_write = true` lets an own plugin put raw items into the archive (C10) under the
  source `<plugin name>`, through the host: a host `Call` tool `archive_put` with C11 `Item`s
  (external id, cursor, bytes), which the host puts as the C11 runner does. No separate C11
  runner, manifest or schedule is needed.
- Long and raw material goes there, not into a data type (section 9).

### 7. `[[uses]]` stays, and `paseka plugin tools` lists what may be used

- `[[uses]]` keeps ADR-0129 section 7 without its `events` key (section 1): only `read` tools of
  another plugin, depth one, and always optional (a used plugin that is off answers
  `unavailable`).
- `paseka plugin tools` lists the installed plugins' tools with their kind, face and input schema,
  in place of a catalog.

### 8. The boundary between a plugin and a connector is the face

- A **plugin** (class `product` or `developer`) adds records only in runs of face `agent` or
  `client`: the owner's own entry. Its `source_ref` is `<plugin>:<what>:<id>` with any `<what>`,
  `hand` or its own, such as `nutrition:meal:<id>` (PO decision).
- A record a plugin sends from a run of another face (`host`: a job, an event, a replay; `plugin`:
  a relayed call) is filed only when the layer already holds its `(type, source_ref)`, so a replay
  may resend and change what the layer holds. A new one is dropped by the host with an audit line
  of the plugin naming the type and the `source_ref`; a routed type (`steps_day`, `workout`) is
  never held, so it is always dropped. The one exception is the one-time first replay of a kept
  type (ADR-0167 section 8): until the layer marks it done, it may add records (PO decision).
- A **connector** (class `connector`) reads nothing and has no tab view; the host refuses a
  connector with `[[reads]]` or `views/web.json` at load (ADR-0160 section 1). Its records are
  filed from a run of any face: its job, its replay, and its own tools the owner runs, such as a
  "Sync now" (PO decision).
- Two packages, a plugin and a connector, are preferred to one package with both roles.

### 9. An own type, and a connector to it

- A package may introduce its own type and a connector may write it (ADR-0167 section 9).
- Limits of a user type: fields are a number, a text of at most 200 characters, or a bool; time is
  an instant, an interval of at most 24 hours, or a day; records of two sources are never merged.
  Long and raw content goes to the archive (section 6). A type others need becomes a core type
  through C12 (section 11).

### 10. Rights in the dashboard

- **Consent at install.** Before the first enable the dashboard shows the package's rights:
  secrets with their connector and whether the stash holds them, network entries (the `*`
  warning), archive write, the types read, written and introduced, `[[uses]]`. Required rights are
  on; optional ones are on and may be unticked. Nothing runs before the owner confirms.
- **The tab "Rights"** of each plugin shows what is granted and revokes an optional right without
  a reinstall; the host stops passing it at the next run.
- **An update that adds a right** is not turned on until the owner confirms it; until then the
  installed version keeps running.
- **Fields and types are never added from a dialog.** A change of a type is a change of the code:
  the owner's bot edits the plugin's folder, `paseka plugin check` passes, and the install takes
  it.

### 11. Against duplicate types

- `paseka plugin types` lists the core types and the installed user types with their time form
  and fields.
- `paseka plugin check` and the install compare a new user type with every core type and
  installed user type: the same time form, and an overlap of fields by their normalized names
  (lower case, `_` removed, a final `s` removed), their units, and a dictionary of synonyms kept per
  core type (ADR-0167 section 9's list, extended to field names). A match is a warning, never a
  refusal: one line in the check and a yellow line on the consent screen naming the similar type.
- A duplicate found later is moved into the core type by the record move of the data layer.

### 12. The own plugin

- `paseka plugin install <folder>` installs a package from a local folder: it runs the checks of
  `paseka plugin check`, copies the package into `plugins.dir`, records its sha256, and opens the
  consent of section 10.
- The program lives in the plugin's folder (`bin/<program>` in the package), not beside the host's
  binary; this replaces ADR-0129 section 5's rule for an own plugin, and an upgrade of paseka does
  not touch it.
- The registry marks the package `own`; it runs in the same sandbox as every plugin; it updates
  outside the releases, when the owner installs the folder again.
- An own plugin useful to others goes to the index under ADR-0154.

### 13. The criterion that the core is ready

The core is ready when two real plugins stand on it without a hack (no file outside the package,
no hand edit of the install):

- the GitHub watcher (now `hive-py/hive/github_watch.py`, a copy in the private
  `pasekahq/maintainer-tools`): a job with `rights.network = ["api.github.com:443"]`, the App's id
  and key as `rights.secrets` of its own `[connector]`, its state in its store, and the events it
  finds reaching the owner;
- the side hustle plugin (`vladmesh/paseka-side-hustle`): installed with `paseka plugin install`,
  "Waiting for you", its views, its settings.

What each still lacked (the poll interval, the wake-up, links and copy in views) is decided in
sections 14, 15 and 19.

### 14. A plugin wakes the agent with `notify` (owner decision, msg 18077)

- A plugin may emit an event `notify` (a short text and an optional reference). The host puts it
  into the owner inbox as data (C1), never as an instruction: the agent reads it like any other
  inbox item and does not obey it.
- The core limits the frequency per plugin (default at most 6 an hour; the excess is folded into
  one line, "N more notifications from <plugin>"). The plugin cannot raise the limit. The
  `notify` of an evening run is not counted and goes only into the evening summary (section 1).
- The secretary decides on its own whether to write to the owner; `notify` is a wake-up, not a
  message to the owner. The GitHub watcher and the side hustle's answered "Waiting for you" use
  it (gap 7).
- The host event `core.waiting_answered` and "no wake-up" (the former variants b and c) are not
  taken.

### 15. The shortest interval of a job (owner decision, msg 18077; amends ADR-0151 section 4)

- The minimum `every` of a background job (`[[schedule]]` with `every` and `tool`) is **10
  minutes** for an own plugin (installed from a local folder, section 12) and **15 minutes** for a
  plugin from the index (ADR-0154).
- The check is made at install (`paseka plugin check` and `paseka plugin install`): a shorter
  `every` is refused with one line naming the floor that applies to the package. The package's
  `own` mark decides which floor applies, so a package moved to the index gets the 15-minute check
  at its review.
- The rest of ADR-0151 section 4 stands: the time is recorded before the run, so a failing source
  is tried once per interval.

### 16. The agent gets plugin tools by retrieval (owner decision, msg 18081 to 18089)

Deferred: not part of C12 1.0.0; it waits for the retrieval architecture work (owner msg 18226).

- Not every plugin tool is in every turn. At install the host builds an index of the tools by
  name, description and arguments (full-text search plus e5-small embeddings, as in the garden).
- Before a turn the engine takes the owner's message and the one or two before it, and puts the top
  5 tool schemas into the turn.
- A tool picked this way stays for the next 10 messages, not to the end of the session.
- The fallback is a tool for finding tools: for Claude models the provider's tool search
  (`defer_loading`); for other models the host tool `plugin_tools`.
- The contract: each tool must have a clear description, and `paseka plugin check` checks it (it
  must exist, say what the tool does and when to use it, and not repeat the name only).
- Quality is measured by an eval on past turns: the share of misses of the top 5 (a turn whose
  needed tool was not in it).

### 17. Assumptions confirmed by the owner (msg 18091)

These were assumptions of the draft; they are accepted decisions now:

- Section 3: a name in `rights.secrets` that belongs neither to the package's own `[connector]` nor
  to the built-in registry is refused at `paseka plugin check` and at install.
- Section 8: a replay in a `host` run may resend the `<plugin>:hand:` records the layer already
  holds, and may add none.
- Section 5: `[connector]` uses flat keys and only the header check; an OAuth check stays in the
  compiled table.

### 18. Plugin names (owner decision, msg 18226 to 18228)

- A plugin name is `[a-z][a-z0-9_]{0,31}`; `-` is refused. `PluginName` loses `-` from its
  pattern `^[a-z][a-z0-9_-]{0,31}$`, so every plugin has a valid `<name>_waiting` and other
  `<name>_<operation>` tool names (gap 4).
- The eval scenario id `plugin.<name>.<scenario>` of ADR-0125 allows `_` in `<name>` (gap 13);
  this amends ADR-0125's rule of where a plugin's evals live.

### 19. Links and copy in views (owner decision, msg 18226 to 18228)

- A waiting entry ("Waiting for you", `WaitingEntry`) and an item of a list or ledger component
  gain two optional fields: `url`, a link the dashboard opens in a new tab, and `copy`, a text the
  dashboard copies with a copy button (gap 6).
- C12 defines no item of a list or ledger component: the item is the free answer of the tool the
  `Component` binds. So `url` and `copy` of such an item are named in the `Component` description,
  not in a new item definition; `WaitingEntry` gains them as fields.
- Both are additive fields of the core 1.0: a plugin that sets neither is unchanged.

## Consequences

- An outside plugin that uses only the core breaks at most once a release, after a week's notice,
  and keeps working through that release.
- The host gains: the version rule, the subdomain match in the broker, the `[connector]` registry
  entries, the face rule for writes, `archive_put`, the `own` mark, the consent and the rights
  revocation, and the commands `install`, `check`, `tools` and `types`.
- ADR-0159's "a plugin does not hold credentials" now reads: it holds none in its store; it gets
  them per run through its connector's rights.
- The host gains `notify` with its per-plugin limit, and the install check of the job interval
  (10 minutes own, 15 minutes index).
- Section 16 is deferred: it is not part of C12 1.0.0 and waits for the retrieval architecture
  work. When taken, it gives the engine a tool index, a per-turn top 5 with a 10-message hold,
  `plugin_tools`, and the description check in `paseka plugin check`.
- The owner's evening keeps its content: the one evening message a day is composed from the
  plugins' evening lines, which carry the same key numbers as today's read tool results.

## Alternatives considered

- **A compatibility window of N weeks for every 0.x minor** (gap 5, first ask): keeps the whole
  contract moving; rejected for a stable core with a one-release window.
- **A star in `rights.secrets`**: a plugin would read every key the owner has; rejected.
- **A separate C11 runner for an own plugin's archive**: a second manifest and schedule for the
  same package; rejected for `archive_put` through the host.
- **Adding fields or types from a dashboard dialog**: a type's schema would drift from the code
  that writes it; rejected.
- **One package with a plugin role and a connector role**: allowed by the grammar but discouraged;
  the face rule keeps the roles apart.

## Rules carried over from retired ADRs

The sections named below are those of the retired record, so an old reference still finds its rule.

### From ADR-0154: Plugin distribution: an archive per first-party plugin downloaded on enable, and later a plugin index for third-party authors

- Section 1, decided and not built: first-party plugins stay in this repository under the common
  release tag of ADR-0153, each published as an archive of its own beside the core's and
  downloaded, checked and unpacked when the owner turns the plugin on, so that a new plugin does
  not grow every install. Today one release archive holds them all, and an install puts all of them
  in place, turned off.
- Section 2, later: with the first third-party author comes a separate index repository in the
  style of Homebrew or crates.io. It has one file per plugin: where its source is, its versions,
  the C12 range, the checksum of its archive per platform and its signature. The code and the
  builds stay in the authors' repositories; paseka neither hosts nor builds them, and they update
  on their own schedule.
- Section 3: two tiers, "checked by Paseka" and "community", the second installed with a warning.
  The index refuses `*:443` in `rights.network` (section 4 above). A WASM sandbox for untrusted
  plugins is a possible later step, not decided.
- Section 4, the owner's own plugin, is decided by section 12 above.
