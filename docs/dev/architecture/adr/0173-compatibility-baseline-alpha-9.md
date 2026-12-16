# ADR-0173: Compatibility baseline: v0.1.0-alpha.9; installs and formats before it are unsupported

Status: accepted
Date: 2026-12-06
Affects: none
Takes over: ADR-0172, ADR-0175 (the last section).
Amends: ADR-0117 (section 3, no refusal of drop-ins 10 to 40 without 05); by the amendment of 2026-12-07 on downgrades, ADR-0158 (section 2, the rollback), ADR-0068 (section 5), ADR-0153 (section 6, step 3) and ADR-0125 (section 6.1, `install.rollback`)
Relates to: ADR-0114 (`deploy/bootstrap.sh`, its reruns and upgrades), ADR-0068 (section 5, the hive's migrations), ADR-0113 (the move from the old names), ADR-0171 (releases with the garden's model), ADR-0172 (the C9 keys and journal versions cut before alpha.9), ADR-0175 (the plugins' paths from before alpha.9)
Amended by: the amendment of 2026-12-07 below (an upgrade brings qb's config to the release while it is as the bootstrap wrote it); the second amendment of 2026-12-07 below (no downgrades).

## Context

- Until 2026-12-06 paseka had no users: only the owner's own test hosts ran it, reinstalled at
  will. The tree still carried code for installs older than anything that runs: migration chains
  of the stores, readers and aliases of old names and formats, "if an old X exists, convert it"
  branches in the bootstrap and the installer, fixtures of older releases, and docs that told an
  older install how to move.
- The owner's first directive of 2026-12-06, before the release: pre-alpha, zero users, no upgrade
  paths. Wave 4 began cutting that code (ADR-0172 for the C9 keys and the journal's versions).
- The same day the owner tagged v0.1.0-alpha.9 and a first user installed it. The owner's second
  directive: from now on backward compatibility is required.

## Decision

1. **Installs and formats from before v0.1.0-alpha.9 are unsupported.** Their shims, migrations
   from them, readers of their formats, fixtures and docs may be cut. A store, file or config key
   of such an install is refused with one clear error that names it and says to reinstall or
   remove it; it is never ignored silently.
2. **v0.1.0-alpha.9 is the compatibility baseline.** Everything it writes keeps working in every
   later release: the stores and journals, `paseka.toml` and the other config files, the plugins'
   schemas and data, the hive's database and `hive.toml`, the garden's model asset, qb's binary
   and config, and the bootstrap's records.
3. **Rerunning the install command upgrades an alpha.9 install in place**, keeping its config,
   credentials, data and qb (an older qb than a new pin is replaced, ADR-0114). The command runs
   the `bootstrap.sh` of the release it installs (ADR-0114, amended 2026-12-06), so the script of
   every later release upgrades alpha.9, and a change of `main`'s script reaches an install with
   the next tag.
4. **A later format change comes with a real migration** from the alpha.9 shape and from every
   release after it, tested on a fixture of that shape. Removing or renaming a contract field
   stays a breaking change with a major bump and an ADR (AGENTS.md hard rule 3).

`AGENTS.md` carries the rule among its conventions; `docs/install.md` and `docs/install-agent.md`
say that an upgrade starts from alpha.9.

## Consequences

- What wave 4 merged before the tag is part of alpha.9 and so of the baseline. A change after the
  tag drops nothing alpha.9 writes.
- In the deploy files: `deploy/install.sh --system` no longer refuses drop-ins 10 to 40 without
  05, which only a host installed before ADR-0117 has; the move of a host under the old names
  leaves `docs/install.md`. The bootstrap's upgrade behaviour stays: a qb older than the pin
  replaced, `qbd.toml` rewritten for a new bearer, root mode taking the profile of the account's
  own record, the `paseka.toml` merge adding the template's new keys, and units outside the
  profile disabled.
- An install of an earlier pre-release is removed with `--uninstall` and installed again.

## Amendment 2026-12-07: qb's config on an upgrade

Decision 3 kept qb's config as it was. A change of `deploy/qb/*.toml.in` after alpha.9 then never
reached an alpha.9 install. Now an upgrade replaces `/etc/qb/qbd.toml` and `gateway.toml` with the
release's, filled with the host's values and keeping the login, the bearer, the credential and its
`token_url` and `base_url`, while both are as the bootstrap wrote them. An edited file stays, and
the release's file is put beside it to merge by hand. A file with alpha.9's bytes counts as
unedited: `deploy/qb/v0.1.0-alpha.9/` keeps that release's two templates. Later releases record a
sha256 per file in a file of its own, and the records keep alpha.9's lines, so their format needs no
migration. The upgrade also stops the engine, drained, around qb's restart. The rules and their
test: ADR-0114, amendment of 2026-12-07.

## Amendment 2026-12-07: no downgrades

The owner's decision of 2026-12-07: downgrades are not supported. Upgrades only go forward, from
alpha.9 to a later release. An older release may refuse the stores, journals and records a newer
one wrote, and installing it over a newer install, by `--tag` or otherwise, is no rollback. The
README, `docs/install.md` (whose section is "Upgrade" now) and `docs/install-agent.md` say so and
promise no rollback.

This replaces the rollbacks of other ADRs: the older release installed again of ADR-0158 (its
context and section 2), the previous release's hive on data a newer one touched of ADR-0068
section 5, the rollback to the previous release in the release gate of ADR-0153 (section 6, step
3) and the scenario `install.rollback` of ADR-0125 (section 6.1). Their rules stay for the upgrade
itself: the hive's store still changes only additively (ADR-0068 section 5), so the dispatcher of
the previous release in `hive/previous`, which runs until the upgrade restarts it, keeps working on
a store the new release opened, and wire changes stay additive with fallbacks for the same reason.

## Rules carried over from retired ADRs

The sections named below are those of the retired record, so an old reference still finds its rule.

### From ADR-0172: No config keys or journal versions kept for older installs

- Decisions 1 and 2: the C9 decoder keeps no list of removed keys. A `paseka.toml` that holds a key
  outside C9, a removed one included, is refused by every binary with `config <file> line <n>:
  unknown key <key>`; deleting the line is the fix. A key removed after alpha.9 falls under
  decision 4 above, not under this.
- Decision 3: the engine's journal has no migration from before alpha.9. `Journal::open` creates a
  new or empty file directly at the current schema version, 12 in alpha.9. A file of another
  version is refused, never converted: `journal <file> has schema version <n>, this engine reads
  only 12: remove the file or reinstall`. A later version comes with a migration from 12.

### From ADR-0175: The plugins keep no path from before v0.1.0-alpha.9: no data import, no goal tone, no older store (C12 0.5.0)

The whole record is in `archive/`; what holds of it:
- Decision 3: the data layer `data.sqlite` is created directly at version 2, alpha.9's. A file of
  another version is refused naming its path, its version and the host's. The `mark` rows of kind
  `import` and the revisions of cause `imported` that an alpha.9 file may hold stay readable and
  are never written.
- Decision 4: each plugin's store module has `OLDEST`, the version of alpha.9's store (activity 8,
  garmin 6, nutrition 2, finances 2). A store above 0 and below it is refused at `migrate` and at
  every call, naming the file, its version and `OLDEST`, and saying to remove the plugin's store
  directory or reinstall.
- Each plugin crate's `tests/schema.rs` pins a fresh store, builds a store from alpha.9's
  migrations as released (`tests/alpha9/schema`) and checks that the package opens it with the
  owner's rows and that a later migration applies to both; `tests/layer.rs` does the same for the
  data layer. These tests stay.
- The migration files themselves may be renamed, removed or squashed (amendment of 2026-12-07): an
  install removes the plugin files a release no longer ships (ADR-0042 section 12).
- activity's tables `weigh_in`, `weigh_in_source` and `weigh_in_revision` stay in its schema
  unread; a later migration may drop them. A stored `goal_nudges_tone` is ignored like any unknown
  key.
