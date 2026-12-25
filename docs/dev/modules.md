# Modules

Status: alpha (see [ROADMAP.md](../../ROADMAP.md)). `paseka-hive` and `paseka-glue` are still empty
shells; the task hive that runs is the Python one in `hive-py/`.

| Crate | Purpose |
|---|---|
| `paseka-contracts` | Rust types generated from `contracts/` |
| `paseka-core` | owner inbox and events, module registry, config, notifications, MCP tools, `paseka` CLI, `paseka-connectors` runner of the source connectors with `paseka-connectors-https`, the holder of a run's grant |
| `paseka-hive` | task cards executed by agent "heads", acceptance, delivery |
| `paseka-garden` | garden of typed facts about the owner's life and their retrieval ([README](../../crates/garden/README.md)) |
| `paseka-memory` | archive of raw items of every source and the forest of session summaries made from it (C10) ([README](../../crates/memory/README.md)) |
| `paseka-runtime-adapters` | client of C6, used by the tests that pin the C6 wire and drive the engine over it; no foreign runtime has an adapter |
| `paseka-channels` | owner channels (Telegram first) |
| `paseka-glue` | bridges to standalone products (quota balancer, A2A gate) |
| `paseka-engine` | own agent loop: tools, sessions; models only through the qb gateway |
| `paseka-connector-test` | source connector over a synthetic source, the test subject of the connector runner (C11) |
| `paseka-connector-google` | Google source connectors (C11): `paseka-connector-gmail` and `paseka-connector-calendar` put the owner's Gmail messages and the events of the owner's primary calendar into the archive through the runner's broker, which holds the owner's Google grant (ADR-0191) |
| `paseka-connector-custom` | the custom connector wrapper (C11): serves the user's own MCP server or JSON-printing CLI program as a read-only source mapped by its `recipe.json`, refusing by code any tool or command that may write, send or delete (ADR-0193) |
| `paseka-api` | the web dashboard and the clients' API: plugins on and off, each plugin's page drawn from its view spec, settings, prompts; one dark look, Russian and English ([details](../dashboard.md), ADR-0130) |
| `paseka-plugins` (a binary of `paseka-core`) | the host of the product plugins: turns one on and off, runs its store and tools, and gives the engine its tools over MCP ([details](../plugins.md), ADR-0126, ADR-0129) |
| `paseka-plugin-nutrition` | the first plugin, the food journal with calories, protein, fat and carbs ([details](../plugins.md), ADR-0133) |
| `paseka-plugin-garmin` | Garmin (optional, off by default): steps, workouts, weigh-ins and nights from the owner's Garmin through Garmin's Personal API with the owner's own key saved with /secret, imported into "Sport and movement" without doubles ([details](../plugins.md), ADR-0151) |
| `paseka-plugin-activity` | "Sport and movement": the owner's own kinds of activity and goals by day or week, entries from the chat, an empty day 0 ([details](../plugins.md), ADR-0147) |
| `paseka-plugin-finances` | the money journal "Finances": expenses and income from the chat with categories, deposits and debts as balances, totals in the main currency ([details](../plugins.md), ADR-0144) |
| `paseka-feedback` | signals of an unhappy owner, local insights, the statistics batch and bug reports that leave only after the owner's yes ([details](../feedback.md), ADR-0127) |
| `paseka-intake` | the project's own intake of approved reports; not run by an owner ([details](../feedback.md), ADR-0137) |
| `paseka-stash` | the owner's secrets: the one-time form protocol and the encrypted store ([details](../secrets.md), ADR-0128) |
| `paseka-priv` | privileged helper: a root daemon that runs a fixed, audited list of root commands for an engine installed with its sandbox, which has no sudo (ADR-0073, ADR-0117) |
| `paseka-backup` | backup of the modules' state over restic, with SQLite snapshots and several repositories ([details](../runbooks/backup-restore.md), ADR-0118) |
| `paseka-hive-mcp` | the task hive's tools for the engine over MCP on loopback, each call run as the hive's CLI (ADR-0071) |
| `paseka-garden-embed` | the garden's embedder helper, a binary package of `paseka-garden` (ADR-0104) |
| `paseka-infer` | library: the inference stack under the garden's embedder (ADR-0087) |
| `paseka-dashboard` | library: the web dashboard's files, deflated at build time (ADR-0196) |
| `paseka-civil` | library: calendar days and time zones (ADR-0166) |
| `paseka-lasting` | library: lasting and changing attributes of a person, the age of a stale statement (ADR-0199) |
| `paseka-https` | library: the HTTPS client over sockets its user connects (ADR-0191) |
| `paseka-toml-subset` | library: the strict TOML subset of manifests and policies (ADR-0119) |

Modules never depend on each other; they share only the generated contract types and talk
over the wire. Standalone products (for example [qb](https://github.com/pasekahq/quota-balancer))
live in their own repositories and are pinned in [`ecosystem.lock`](../../ecosystem.lock).
The current module graph: [docs/dev/architecture/module-map.md](architecture/module-map.md).
Decisions: [docs/dev/architecture/adr/](architecture/adr/).

## Crate classes

The [module map](architecture/module-map.md) gives each crate's class, and every crate and
`hive-py/` has its own `AGENTS.md`. Hard rule 1 of the root `AGENTS.md` holds the dependency rules
of the classes; `cargo xtask arch` enforces them.

- Library crates (class `"lib"`, ADR-0072): pure computation with no binary, config, environment,
  process or socket of their own beyond what their `AGENTS.md` grants;
  `[package.metadata.paseka] users` names the modules that may link them. They have no budget row
  of their own.
- Binary packages (class `"bin"`, ADR-0104): binaries of the one module crate named in
  `[package.metadata.paseka] module`, built at another opt-level than that module's package; no
  library, no build script, no contract of their own; they depend on their module,
  `paseka-contracts` and library crates that list them in `users`.

## Other trees

- `crates/pack_relocs.rs`: the one build script of the packages with a shipped binary; a new one
  names it in its manifest as `build = "../pack_relocs.rs"` (ADR-0027 section 6).
- `hive-py/`: the Python task hive (ADR-0068); its rules are in its `AGENTS.md`.
- `plugins/<name>/`: a first-party plugin package (ADR-0126, ADR-0129): `plugin.toml`, `schema/`,
  `locale.json`, `skills/`, `views/`, `seed/` and `evals/`. Data only: the program is the crate
  `crates/plugin-<name>`. Fictional data only.
- `contracts/`: the language-neutral contracts, their fixtures and `CHANGELOG.md` (hard rule 3).
- `ecosystem.lock`: the pins of class-1 products (hard rule 4).
- `xtask/`: the repository checks, `cargo xtask <command>`; the commands are listed in
  `xtask/src/main.rs`.
- `ci/`: the stdlib drivers of the CI jobs and budgets; each states what it checks in its own
  docstring.
- `deploy/`: the install, bootstrap and rollback scripts, the systemd units and the hardening
  playbook. Every service of `deploy/systemd/` sets one class slice as `Slice=` (ADR-0103,
  `cargo xtask units`); a unit change keeps the `systemd-units` CI job green: its exposure
  threshold, `systemd-analyze verify` and the start test.
- `fuzz/`: the cargo-fuzz targets, a crate outside the workspace (ADR-0090).
