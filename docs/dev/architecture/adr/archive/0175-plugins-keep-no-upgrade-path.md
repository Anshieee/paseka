# ADR-0175: The plugins keep no path from before v0.1.0-alpha.9: no data import, no goal tone, no older store (C12 0.5.0)

Status: accepted, archived: ADR-0173, "From ADR-0175"
Date: 2026-12-06
Affects: contract:C12, crates/core, crates/engine, crates/plugin-activity, plugins/activity, crates/plugin-garmin, plugins/garmin, crates/plugin-nutrition, plugins/nutrition, crates/plugin-finances, plugins/finances
Amends: ADR-0167 (section 5, `Writes.import`; section 8, the replays of a held type; section 10, the move of weight and the hold; section 12, the C12 version)
Relates to: ADR-0143 (amendment of the tone), ADR-0129 (C12 and the host), ADR-0141, ADR-0151, ADR-0133, ADR-0142 (the plugins' stores)
Amended by: the amendment of 2026-12-07 below (an install removes the plugin files a release no longer ships, so decision 4's reason holds no longer).

## Context

The owner's directive of 2026-12-06: "pre-alpha, zero users, no upgrade paths". Nothing written
by an earlier release has to be read by this one; a store, file or key of an earlier release is
refused with one clear error that names it, never converted. The same day the owner tagged
v0.1.0-alpha.9 and a first user installed it, and the rule became: everything v0.1.0-alpha.9
writes keeps working and upgrades; only what is older is cut.

The plugins carried three paths from before alpha.9:

- The move of activity's weigh-ins into the core's data layer (ADR-0167 section 10): C12's
  `Writes.import` with `DataImport`, `DataImportPage`, `DataImportRecord`, `DataImportSource`,
  `DataImportRevision`, `DataDeletion` and `DataCause`; the host's hold of a type until its import
  ran, with the `unavailable` refusal of `data_query` and `data_correct` while it lasted; the
  copy of activity's own `primary_source` into the core's; activity's `activity_weight_export`.
  On an install of alpha.9 the import never runs: activity was never enabled before, so its mark
  is set without a call.
- `GoalOffer.tone` with `GoalTone`, deprecated since C12 0.1.7 (alpha.9 never sends it), and the
  refusal of the removed core setting `goal_nudges_tone`.
- Data moves in the plugins' migrations (activity's 0005, 0006 and 0008, garmin's 0005) and in the
  data layer's second migration, which convert stores older than alpha.9.

## Decision

1. **C12 0.5.0, breaking.** `Writes.import` and the definitions above are removed, and so are
   `GoalOffer.tone` and `GoalTone`. `data_query` and `data_correct` are no longer refused for a
   held type: no type is held. Every manifest moves to `contract = "0.5.0"`; an install replaces
   the first-party packages' manifests with the release's. The engine's test of the goal offer
   drops `tone`.
2. **The host.** The hold, the import's pages, the replays lifted after it and the copy of
   `primary_source` are removed. A stored `goal_nudges_tone` is ignored like any unknown key; an
   attempt to set it is refused as a key that is not the goal nudges'.
3. **The data layer** `data.sqlite` keeps alpha.9's schema at version 2 and creates a new file in
   it directly. A file of another version is refused naming its path, its version and the host's,
   and saying to remove it or reinstall. The `mark` rows of kind `import` and the revisions of
   cause `imported` an alpha.9 file may hold stay readable and are never written.
4. **The plugin stores keep their chains.** An install copies the release's plugin files over the
   installed package and removes none, so a renamed or removed migration would leave alpha.9's
   files beside the new ones; the chains therefore keep every file. The data-moving statements
   are dropped from activity's 0005, 0006 and 0008 and garmin's 0005; a fresh store gets the same
   schema and rows as before, and a store of alpha.9 never runs them again. Each store module has
   `OLDEST`, the version of alpha.9's store (activity 8, garmin 6, nutrition 2, finances 2): a
   store above 0 and below it is refused at `migrate` and at every call, naming the file, its
   version and `OLDEST`, and saying to remove the plugin's store directory or reinstall. Each
   plugin crate's `tests/schema.rs` pins a fresh store in `tests/schema.txt` (written from
   alpha.9's chain), builds a store from alpha.9's migrations as released (`tests/alpha9/schema`),
   checks that the package opens it as it is with the owner's rows and that a later migration
   applies to it and to a fresh store alike, and checks the refusal. `tests/layer.rs` does the same
   for a layer file built from alpha.9's migrations (`tests/fixtures/layer-alpha9.sql`).

## Consequences

- An upgrade from alpha.9 keeps every plugin store and the data layer as they are. An install
  older than alpha.9 cannot be upgraded in place: its stores are refused until removed.
- activity's `weigh_in`, `weigh_in_source` and `weigh_in_revision` stay in its schema, unread; a
  later migration may drop them.
- The core setting `primary_source` keeps its reader in the layer's merge; no code writes it now.

## Alternatives

- **Squash each chain into one file.** Rejected for the installed packages above: alpha.9's files
  would stay beside the squashed one and repeat its numbers.
- **Keep the import as a generic move into the layer.** It has one producer (activity's weight)
  and runs only on a store older than alpha.9; a later move would be designed for its own type.

## Amendment 2026-12-07: the reason for keeping every migration file is gone

Decision 4 kept every file of the plugins' migration chains, and the squash was rejected, because
an install removed no plugin file. Since ADR-0042 section 12 (amendment of 2026-12-07) it does: once
a release is in place, the install removes each plugin file it or v0.1.0-alpha.9 put in place that
the release no longer ships, while the file has the bytes it was installed with, so an alpha.9
install loses its old files too. A later release may rename, remove or squash a migration file.
What stays is the rest of decision 4: each store's `OLDEST` and the tests that open a store built
from alpha.9's migrations as released and apply the later ones to it.
