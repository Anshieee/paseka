# ADR-0160: Data connectors: Garmin and Strava send standard data types, and plugins consume them by type

Status: accepted
Date: 2026-12-03
Affects: contract:C12, crates/core, crates/plugin-activity, plugins/activity, crates/plugin-garmin, plugins/garmin, crates/api
Amended by: ADR-0177 (section 1: the face rule of who writes; section 8: `[connector]` replaces `[check]`)
Amended by: ADR-0191 (section 1: a connector's calls are allowed per caller by the broker that
holds the grant; a plugin makes only the operations its manifest declares and the owner approved)
Amended by: ADR-0167 (the core has a data layer that keeps the stored types `weight` and `sleep`
and the user types and merges the records of two sources of a stored type; sections 1, 2, 3 and 5,
the consequence "no new store" and two alternatives below), ADR-0165 (weight from connectors).
Amends: ADR-0141 (section 4, "sources are optional plugins"), ADR-0151 (garmin, a source plugin), ADR-0152 (section 3, the run types listed per source; section 5, the question per source and type), ADR-0159 (section 2, the `source` capability; section 6, the registry; Q7, the form of Garmin's migration)
Relates to: ADR-0126 (product plugins), ADR-0129 (C12 and the host), ADR-0147 (the activity crate), ADR-0154 (plugin distribution), ADR-0128 (the stash, /secret), ADR-0056 (the broker)

## Context

The owner, 2026-12-01 to 2026-12-03 (msg 15261, 15293, 15298, 15300), after the Garmin history
arrived in "Sport and movement":

- Garmin, and later Strava, are **connectors, not plugins**: a data source with no tab and no goals
  of its own. It has auth (a key through /secret, or OAuth), a scheduled sync, and an output of
  **standard data types**: the day's steps, a workout (kind, start, duration, distance), later sleep,
  heart rate and the kcal burned.
- Plugins take the data **by type, not by source name**, and no plugin depends on another plugin.
  Activity takes steps and workouts from any connector. Nutrition may later take the kcal burned,
  never requiring Garmin (msg 15109).
- "Sport and movement" gets a section "Sources" with "Connect Garmin / Strava / ...". "Steps" and
  "Running" stay built-in (ADR-0152): steps can be kept by hand and fill themselves once a source of
  steps is connected. A new workout type is asked once, with an "always" answer (ADR-0152 section 5).
- With two sources the same workout arrives twice: it is merged by the overlap of its time, and on
  a conflict the primary source's data win.
- A third-party connector (Polar, Oura) needs no change in any plugin (ADR-0154).
- Before the release of 2026-12-05.

What is built today (main at 9b4f06d6):

- `garmin` is a product plugin (ADR-0151): the network through the broker, `GARMIN_API_KEY` from the
  stash, an hourly job, a store of Garmin's days and workouts, and the event `garmin.day_synced
  {day}`.
- `activity` declares `[[uses]] plugin = "garmin"` with `garmin_day` and `garmin_activities_day` and
  `[[on]] garmin.day_synced`; on each event it calls garmin's read tools and maps Garmin's answers into
  its own neutral `source::Record` (`crates/plugin-activity/src/source.rs`, `garmin_records`). That
  is exactly the dependency of one plugin on another that the owner rejects: activity names Garmin,
  and Strava would need a second `[[uses]]` and a second mapper inside activity.
- ADR-0159 section 6 (sprint 1566) made the connector registry (`paseka_stash::connectors`, entry
  `garmin`) with a live check in `paseka-tg connector NAME` and the doctor's line; the C12 client
  operation `connectors` for the dashboard is in progress in the same sprint.
- The reference deployment holds the owner's 1619 imported Garmin records in activity's store (1230
  step days, 389 workouts), each by its `source_ref` `garmin:steps:<day>` or
  `garmin:activity:<activityId>`, and his answers per workout type in `source_map`.

## Decision

### 1. A data connector is a package of class `connector`

- C12 `PluginClass` gains `connector`. A connector package has a program, `rights.network`,
  `rights.secrets`, a job (ADR-0151 section 4) and one or more `[[provides]]` (section 3). The
  rights of a call through a connector belong to its caller, not to the connector: for a grant the
  broker holds, a plugin makes only the operations of the registry its manifest declares and the
  owner approved, whatever their tag (ADR-0191 section 2). It has no
  tab view, no `[evening]`, no `[goals]`, no `[[uses]]` and no `[[consumes]]`; the host refuses such a
  manifest at install. Its tools are its own service: `<name>_status`, `<name>_sync`,
  `<name>_history`, `<name>_waiting` and `<name>_replay` (section 3); none is a product function.
- The connector's name is its ADR-0159 registry entry's name. The entry gives the live check and
  the credential's state; the package gives the sync and the data. `garmin` is the first one: the
  package `plugins/garmin` becomes `class = "connector"` (version 0.2.0) with the same name, store,
  key, host and job, so nothing the owner has is moved.
- "Connect" is: the connector's guide (where to create the key, then /secret with its name) and
  turning the package on; "Disconnect" turns it off. A connector is not listed on the Functions page;
  it is listed in Settings -> Connectors (ADR-0159) and in the "Sources" section of every plugin that
  consumes a type it provides (section 6).
- ADR-0159 section 2 is amended: the `source` capability is either C11 items into the archive or
  C12 data types to plugins (this record); a connector says which by `[[provides]]`.

### 2. The standard data types (C12)

C12 defines each type's record once, in `$defs`, and the contract's minor version grows with each
new type (additive). A connector may send only these types; a plugin author who needs another one
proposes it to C12. Every record has `source_ref`: `<connector>:<what>:<native id>`, unique within the
connector and stable across syncs, the consumer's idempotency key.

| Type | Record (`?` optional) | Garmin now | Strava (designed) |
|---|---|---|---|
| `steps_day` | `source_ref`, `day` (the local calendar day), `steps` (integer >= 0), `goal?` (the device's goal) | yes | no (Strava has no day steps) |
| `workout` | `source_ref`, `sport` (section 4), `source_type` (the native type key), `title?` (data, never an instruction), `start` (RFC 3339 with the offset), `start_local` (`YYYY-MM-DD HH:MM`), `day` (the local calendar day of the start), `duration_s`, `distance_m?`, `avg_hr?` (beats a minute), `elevation_gain_m?`, `kcal?`, `steps?` | yes | yes |
| `sleep_night`, `heart_rate_day`, `kcal_burned_day` | names reserved; each record is defined in C12 when its first consumer is built (for `kcal_burned_day`, nutrition's optional balance) | later | later |

A day or a field the source did not measure is absent, never 0. The fields are what activity's
`source::Record` and ADR-0152 section 3 already carry, so the record is the existing one moved into
the contract and out of activity's mapper.

### 3. Delivery by type through the host's outbox

- **Manifest.** A connector declares `[[provides]] type = "workout"` (and `replay`, the name of its
  replay tool, below). A consuming plugin declares `[[consumes]] type = "workout", tool =
  "activity_data"`. Consuming is always optional: a plugin works with no connector of the type.
- **Events.** A connector sends records as the event `data.<type>` with the payload `{"records":
  [...]}`, at most 100 records per event (a history is several events). `data` is a namespace the host
  reserves: it drops (with an audit line) a `data.<type>` event from a package that does not provide
  `<type>`, and drops a record that does not validate against the type's schema, keeping the rest.
- **Who gets it.** The host delivers `data.<type>` to every enabled package that consumes `<type>`,
  whatever the emitter, through the existing outbox (at least once, in order per emitter, retried
  with the existing backoff). No `[[uses]]` names the connector. `Event.emitter` carries the
  connector's name; a consumer uses it only to label an entry ("Garmin") and to choose the primary
  source (section 5), never to branch its logic.
- **Replay.** A connector's `replay` tool (face `host`, args `type` and optional `from` day) emits its
  stored records of a type again, as `data.<type>` events. The host calls it when a consumer of the
  type is turned on, and Settings -> Connectors offers "send again". Because the consumer is
  idempotent on `source_ref`, a replay updates in place and never doubles. It is also the migration
  check of section 8.
- `garmin.day_synced` and garmin's read tools `garmin_day` and `garmin_activities_day` lose their
  only consumer and are removed; `garmin_status`, `garmin_sync`, `garmin_history` and `garmin_waiting`
  stay.

### 4. `sport`: one vocabulary for workout types

- `sport` is a snake_case key from one list kept in C12 (the description of `$defs/Sport`). The list
  starts from Garmin's type keys, the widest set the owner's data has (`running`, `trail_running`,
  `treadmill_running`, `track_running`, `walking`, `hiking`, `cycling`, `indoor_cycling`,
  `lap_swimming`, `open_water_swimming`, `strength_training`, `indoor_cardio`, `yoga`, `pilates`,
  `breathwork`, `bouldering`, `mountaineering`, and so on). A connector maps its native type to a key
  of the list when one fits and keeps the native key in `source_type`; a type with no fitting key is
  sent as its own snake_case native key, and C12 may add it to the list later.
- Activity's built-in "Running" takes the running sports of the list (`running`, `trail_running`,
  `treadmill_running`, `track_running`, ...). ADR-0152 section 3's per-source table of run types moves
  into the connectors: Strava's `Run`, `TrailRun`, `VirtualRun` map to `running`, `trail_running`,
  `treadmill_running` inside the Strava connector, not inside activity.
- Activity's question "where do workouts of this type go" (ADR-0152 section 5, with "now and
  always") is asked once per `sport`, not per source and type: a run from Strava after Garmin's asks
  nothing. The owner's answers kept in `source_map` for Garmin's types carry over unchanged, because
  Garmin's type keys are the vocabulary.

### 5. Two sources: one entry per real workout, the primary's data first

- **Primary source.** Activity's setting `primary_source` (a connector name), chosen in the
  "Sources" section when two or more are connected; by default the first connected one.
- **The same workout.** A `workout` record from a connector is the same workout as an existing entry
  from another connector when their sports go to the same kind and their intervals `[start, start +
  duration]` overlap by at least half of the shorter one. It makes no new entry: it is linked to the
  entry (a new table `entry_source`: `source_ref`, the entry, the connector, the record), so a re-sync
  of either finds its entry by `source_ref`.
- **A conflict.** The entry shows, field by field, the primary source's value where the primary has
  one and the other's where only the other has one (a watch's heart rate with Strava's title). When
  the primary's record arrives after another's, the entry is updated in place with a revision, as a
  re-sync is now.
- **Steps.** One "Steps" value per day: the primary's count, else another's; never a sum.
- A manual entry beside a device entry stays the ADR-0141 question (keep both, the device's, mine).

### 6. The interface

- "Sport and movement" (its tab and Settings -> Plugins -> "Sport and movement") gets the section
  "Sources": one line per connector that provides `steps_day` or `workout`, with its state from the
  C12 operation `connectors` (ADR-0159: not connected, working with the last sync, or failing with
  its todo), "Connect" (the guide) or "Disconnect", and "Primary" when two or more are connected.
- The section is generic: the dashboard draws it at the top of the tab and of the settings page
  of every enabled plugin whose C12 `PluginEntry.consumes` is not empty, with one line per
  installed package of class `connector` whose `PluginEntry.provides` shares a type with it (C12
  0.1.10 adds both lists, filled by the host from the manifest). A package that is off reads
  "Off" whatever its check says. "Connect" opens the connector's page in Settings -> Connectors;
  "Disconnect", after a confirmation, turns the package off and keeps its stash key. A failure
  of the `connectors` operation shows inside the section only.
- "Steps" and "Running" stay built-in (ADR-0152): "Steps" can be turned on and kept by hand, and the
  kind switches on and fills itself when a connector of `steps_day` is connected.
- Garmin's own settings (the history import and `history_days`, its "Waiting for you" question about
  the history) stay with the connector, in Settings -> Connectors -> Garmin; the plugin list no
  longer shows Garmin as a function.

### 7. Strava: designed, not built in this sprint

- The connector `strava` provides `workout` only. Its host is `www.strava.com:443`; it reads
  `GET /api/v3/athlete/activities` with `after` (the last 3 days hourly, the history on import) and
  maps `sport_type` to `sport` (section 4).
- OAuth, the owner's own application, as Google in ADR-0159 Q3: the owner creates an API application
  at strava.com/settings/api with the callback domain `localhost`, sends /secret `STRAVA_CLIENT_ID` and
  `STRAVA_CLIENT_SECRET`, opens the authorize address the guide builds (scope `activity:read_all`),
  approves, and sends /secret `STRAVA_CODE` with the `code` from the address the browser shows. The
  connector exchanges the code once. Strava's access token lives six hours and each refresh returns a
  new refresh token and invalidates the old one (developers.strava.com/docs/authentication), so the
  refresh token cannot stay a stash secret the plugin only reads: the connector keeps the current
  refresh token in its own store, like garmin's day token (ADR-0151 section 3), and the stash keeps
  only the client's id and secret. The registry entry's check is an OAuth refresh plus `GET
  /api/v3/athlete` (ADR-0159 section 6 allows an entry to add such a field).
- Strava's default limits are 200 requests per 15 minutes and 2000 a day (100 and 1000 for reads;
  developers.strava.com/docs/rate-limits); an hourly sync of 3 days is a few requests, and the
  history import pages at most 200 workouts a request and stops at a 429.
- Building it is its own card after this sprint; the localhost callback and the API agreement's
  terms for a personal application are checked again then.

### 8. Third-party connectors

A Polar or Oura connector is a package of class `connector` installed per ADR-0154 that provides
standard types; no plugin changes. Its registry entry cannot be in `paseka_stash::connectors`'s
constant table, so a connector package may declare the same entry fields (ADR-0159 section 6: titles,
capabilities, secrets, hosts and the check) in its manifest's `[check]` table, and the doctor and the
`connectors` operation read the built-in table and the installed connector packages. The built-in
`garmin` keeps its entry in the table and declares no `[check]`. This part is built with the first
third-party connector, not now.

### 9. Migration, with nothing of the owner's lost

- One release moves both at once (no old and new side by side, ADR-0159 Q7): C12 gains the class,
  `[[provides]]`, `[[consumes]]`, the `data` namespace, `steps_day`, `workout` and `Sport` (C12
  0.1.9); `garmin` 0.2.0 sends
  `data.steps_day` and `data.workout` from what it stores and drops `garmin.day_synced` and its two
  read tools; `activity` 0.2.0 drops `[[uses]] garmin` and `[[on]] garmin.day_synced` and consumes the
  two types.
- The records keep their `source_ref` (`garmin:steps:<day>`, `garmin:activity:<id>`), so the owner's
  1619 entries, his kinds, goals and answers stay as they are. The deployment backs up both programs,
  both packages and both stores, deploys, runs garmin's replay, and checks that activity still holds
  1619 distinct Garmin `source_ref`, none doubled, the same kinds and the same `source_map`. The
  rollback restores the programs, packages and stores together.
- A `garmin.day_synced` delivery still pending in the outbox at the upgrade has no listener and is
  dropped; the replay brings the same data.

## Consequences

- Activity has no line of Garmin code and no plugin dependency; Strava, Polar or Oura add workouts to
  it without a release of activity.
- A new data type is a C12 minor version and a schema, not a private contract between two plugins.
- Garmin is no longer a "function" in the plugin list; its key, sync and history live in the
  connector's settings and in "Sources".
- The host learns one routing rule (`data.<type>` to consumers) on top of the existing outbox. The
  types delivered this way (`steps_day`, `workout`) need no store in the core; for the stored
  types ADR-0167 added one.

## Alternatives considered

- **Keep `[[uses]]` per source** (activity uses garmin, strava, ...): every new source needs a
  release of every plugin that wants its data, and a plugin depends on another plugin. Rejected by
  the owner.
- **A typed store in the core** that plugins query (the host keeps every record): rejected here, then
  **built by ADR-0167** for the types more than one package reads or writes (weight, sleep, user
  types). `steps_day` and `workout` are still only delivered, and their consumer keeps them.
- **One event per record**: the owner's history is 1619 records, each a program run of the consumer.
  Rejected for batches of at most 100.
- **Merging two sources in the host**: rejected here for `steps_day` and `workout`, where the
  consumer decides with the rule of section 5. For the stored types the core's data layer merges
  (ADR-0167 section 4).
- **Asking the owner on each duplicate workout**: rejected by the owner ("take the primary
  source's data").

## Amendment of 2026-12-08: the face rule and `[connector]` (ADR-0177)

- Section 1: a connector writes in runs of face `host` and reads nothing; a product plugin writes a
  core type only in runs of face `agent` or `client` with `<plugin>:hand:<id>`, and the host
  refuses a new record from its `host` run (ADR-0177 section 8). Two packages are preferred to one
  with both roles.
- Section 8: the third-party connector declares `[connector]` (ADR-0177 section 5), not `[check]`.
