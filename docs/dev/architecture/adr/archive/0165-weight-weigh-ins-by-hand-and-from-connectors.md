# ADR-0165: Weight in "Sport and movement": weigh-ins by hand and the standard data type `weigh_in`

Status: accepted, archived: ADR-0167, "From ADR-0165"
Date: 2026-12-04
Affects: contract:C12, crates/core, crates/plugin-activity, plugins/activity, crates/plugin-garmin, plugins/garmin, crates/api
Amends: ADR-0160 (section 2, the table of standard data types)
Relates to: ADR-0141 (the activity plugin), ADR-0147 (its crate), ADR-0151 (garmin), ADR-0152 (built-in kinds), ADR-0126 (view components)

## Context

The owner, 2026-12-04 (msg 16137, 16139), asked for weight on the body dashboard,
entered by hand or pulled from connectors, with Garmin's pulling on right away as the example.

- The body's measures live in "Sport and movement" (`activity`, ADR-0141): it is the plugin that
  already takes a connected watch's data (ADR-0160) and the tab the owner opens for his body.
- A weigh-in is not an activity: it has no sum over a day, no goal of "at least", and the owner's
  kinds (ADR-0141 section 2) are amounts of things done. Making weight one more built-in kind
  (ADR-0152) would put it in the day's sums, the week's matrix and the goal nudges, where it means
  nothing.
- Garmin keeps the owner's weigh-ins from an Index scale or typed into Garmin Connect. The Personal
  API (ADR-0151) answers `GET /weight-service/weight/range/<from>/<to>?includeAll=true` with
  `dailyWeightSummaries[].allWeightMetrics[]`: `samplePk` (the weigh-in's id), `calendarDate`,
  `timestampGMT` and `date` (Unix milliseconds of the instant and of the local wall time),
  `weight` (grams, a float) and `sourceType` (`INDEX_SCALE`, `MANUAL`, `MFP`, `USER_SETTING`).
  Checked with the owner's key on 2026-12-04: one request of the whole history answered 200 with
  a few hundred weigh-ins in about 200 KB.

## Decision

### 1. The standard data type `weigh_in` (C12 0.1.13)

ADR-0160 section 2's table gains one row:

| Type | Record (`?` optional) | Garmin now |
|---|---|---|
| `weigh_in` | `source_ref`, `at` (RFC 3339 with the offset), `at_local` (`YYYY-MM-DD HH:MM`), `day` (the local calendar day), `weight_g` (integer grams, at least 1), `source_type?` (the source's own kind of weigh-in, such as `index_scale` or `manual`) | yes |

The host checks a `weigh_in` record as it checks the others (its `source_ref` belongs to the
emitter, `at` carries its offset, `day` is a date) and drops a bad one with its audit line.

### 2. Weigh-ins in `activity`: not a kind

- The core's data layer keeps and merges every weigh-in, the owner's hand entries and the
  connectors' records alike; activity sends, corrects and reads them through it (ADR-0167
  section 10). The rules below are the layer's for the type `weight`.
- **By hand**: `activity_weight_log` (faces `agent` and `client`) with the weight in kg as the
  owner said it (decimal text, never through a float), and optionally the local time (`HH:MM` or
  `YYYY-MM-DD HH:MM`, or the web form's `day` and `time`); now by default, never in the future. The
  same weight by hand within the hour is refused as a duplicate unless `force`, as `activity_log`
  does. `activity_weight_correct` changes a weigh-in's weight or time with a reason, keeping the
  previous version, or deletes one; a corrected value is the owner's and no later record
  overrides it.
- **From connectors**: each record is kept by its `source_ref`, so a redelivery or a replay
  updates its path in place and never doubles.
- A correction's bare `HH:MM` is a time of the weigh-in's own date, never of today.
- **The same weigh-in by two paths is one weigh-in.** A record (or a hand entry) joins a live
  weigh-in that has no path of its own source when their times are at most 3 hours apart and
  their weights at most 0.5 kg apart, the nearest in time first. Two weigh-ins of one connector
  are never joined (a scale's morning and evening weigh-ins stay two), nor two hand entries.
- **Which value it shows**: the owner's correction; else the primary source's record (the setting
  `primary_source`, else the first connector a record was filed from, ADR-0160 section 5); else
  another connector's, the first linked; else the hand entry. A scale measures what the owner
  read off it, so the device's grams win over the typed ones; the entry keeps both and names both.
- **Every weigh-in names its paths**: "Garmin", "Garmin · by hand", "by hand".
- **The day's weight** is the day's last weigh-in, as Garmin Connect shows it.

### 3. The tab

`activity_weight` (faces `agent` and `client`) answers, for the days up to `to` (90 by default):
the last weigh-in as a C12 `Stat` (`last`: value in kg, no target, its time and paths as the
note), the day series `days` (`weight_kg`, `null` on a day without a weigh-in, never 0), the
weigh-ins of the period with their paths (`records`), and `floor`, the whole kilogram under the
period's lowest weight. "Sport and movement"'s web view gets four components bound to it and to
the log tool, with no new component type:

- a `stat` "Weight" (`metric` `last`) in the row of stats;
- a `series` "Weight, 90 days" whose bars start at the answer's `floor`: the dashboard's series
  renderer draws from a numeric `floor` when the answer has one (a measure whose changes are
  small next to its size), else from 0 as before;
- a `ledger` "Weigh-ins" with each weigh-in's time, weight and paths;
- a `form` "Log weight" with the fields weight (kg), day and time. C12 `Component` gains `fields`
  (each a `FormField`: `key`, `label`, `type` of `text`, `int`, `decimal`, `date`, `time` or
  `bool`, optional `default`), which the dashboard already drew; a form with fields sends the
  view's `args` (here `origin: web`) with the fields' values over them, and an empty field is
  absent.

### 4. Garmin provides `weigh_in`, on by default

- garmin 0.3.0 declares `[[provides]] type = "weigh_in"` and a setting `weight` (bool, default
  `true`, "Weigh-ins"): while it is on, the hourly sync also reads the weigh-ins of its days, a
  history import reads every weigh-in (one request from 2000-01-01, within the response limit
  of 16 MB), and the history's preview counts them. A Garmin already connected gets the setting on
  with the upgrade, and because its owner already imported the history, the first sync after the
  upgrade reads the weigh-in history once by itself (`sync.weight_history`).
- The store keeps each weigh-in by `samplePk` (migration `0004-weigh-in.sql`): its calendar day,
  the instant, the UTC offset (`date - timestampGMT` when it is whole minutes within 14 hours,
  else the owner's offset at the sync), the grams rounded once, and `sourceType` in snake case.
  Its record's `source_ref` is `garmin:weight:<samplePk>`; `garmin_replay` replays the type.
- A weigh-in request that fails stops nothing: the steps and workouts of the sync are stored and
  sent, and the status shows the weigh-ins' failure in one line.
- Turning the setting off stops the reading; what activity already holds stays.

## Consequences

- Any connector (a Withings or Xiaomi scale later) adds weigh-ins to "Sport and movement" by
  declaring `[[provides]] type = "weigh_in"`; the "Sources" section lists it with "weigh-ins"
  beside steps and workouts.
- Weight is outside the day's sums, the week's matrix, goals and nudges.
- C12 0.1.13 is additive: `DataType` `weigh_in`, `WeighIn`, `WeighInPayload`, `Component.fields`
  and `FormField`.

## Alternatives considered

- **A built-in kind "Weight" (ADR-0152)**: it would be summed per day, shown in the week's
  matrix and offered goals of "at least"; rejected.
- **A separate "Body" plugin**: a new crate, budgets and a second consumer of Garmin for one
  measure; the owner asked for weight on the tab he already uses. A body plugin can take
  `weigh_in` later by consuming it, as any plugin can.
- **The owner's value over the scale's when both name one weigh-in**: the hand entry is usually
  the scale's number read off later; the device's grams are exact. The owner's correction still
  overrides both.
- **Merging by the same day only**: a morning and an evening weigh-in differ by half a kilogram
  and both are real; the 3-hour and 0.5 kg window keeps them apart while a hand entry typed after
  stepping off the scale joins it.
