# garmin: steps and workouts from a Garmin watch

The garmin data connector of paseka (ADR-0151, ADR-0160, ADR-0167), C12 class `connector`. It is off
by default. The program `paseka-plugin-garmin` (crate `crates/plugin-garmin`) reads the owner's
steps, workouts, weigh-ins and nights from Garmin's official Personal API with the owner's own key.
It reaches the API only through the host's network broker. The key is created in Garmin Connect
(Settings → Personal API) and saved with `/secret` as `GARMIN_API_KEY`; it reaches the program only
in `Request.secrets` and is never stored by it. The plugin syncs every hour (a host job), keeps what
Garmin answered, and emits, for each added or changed day of steps and workout, the C12 records
`data.steps_day` and `data.workout` (at most 100 per event; a day of 0 steps sends none).

It fetches a type only while an enabled package reads it (ADR-0167 section 8): every run of a tool
that asks Garmin (`garmin_sync`, `garmin_history` `preview` and `import`, the history's answer) is
refused as invalid without `Request.subscribed`, and asks Garmin only for the step days while
`steps_day` is subscribed, the workouts while `workout` is, the weigh-ins while `weight` is and the
setting `weight` is on, and the nights while `sleep` is. With none of them it makes no request and
answers zero counts. Per type the store keeps the last day fetched and whether its history was read.
A sync reads the sync's days, widened for each type: - once, the first time the type is subscribed
after the owner imported the history: its history, the last `history_days` of steps, workouts or
nights, every weigh-in; - after the type went unread: from its last fetched day, read again, at
most `history_days` back, in steps requests of at most 28 days, Garmin's pages of workouts and one
nights request per date.

The owner's import reads the history of the subscribed types only; each other type reads its own on
its first subscription. While the history is declined or not yet answered, a new type reads only the
sync's days. `garmin_replay {type, from?}` sends the stored records of a type again; the host calls
it when a reader of the type is turned on. Every plugin that reads the types, such as "Sport and
movement", and the core's data layer keep each record once by its `source_ref`
(`garmin:steps:<day>`, `garmin:activity:<id>`, `garmin:weight:<samplePk>`,
`garmin:sleep:<calendarDate>`), so nothing is doubled. A workout carries its distance, duration,
steps, and its average heart rate and elevation gain when the watch measured them (`avg_hr`,
`elevation_gain_m`; ADR-0152 section 3).

Weigh-ins (ADR-0165), on by default with the setting `weight`: an Index scale's or one typed into
Garmin Connect, read from `/weight-service/weight/range/<from>/<to>?includeAll=true` with the
sync's days and every one as weight's history, stored by Garmin's `samplePk` and sent as
`data.weight`
(`garmin:weight:<samplePk>`, the weight in grams, the instant with its offset, `source_type` such
as `index_scale` or `manual`). A failed weigh-in request stops neither steps nor workouts; the
status names it.

Nights (ADR-0167 section 10): one `GET /wellness-service/wellness/dailySleep?date=YYYY-MM-DD` per
date of the sync's days, which answers one flat night. A date whose answer has no start or no end
stores and sends nothing. The store keeps each night by its `calendarDate` (migration
`0006-night.sql`) and sends it as a `data.sleep` record of kind `night`:
`garmin:sleep:<calendarDate>`, `day` the `calendarDate`, the interval from `sleepStartTimestampGMT`
and `sleepEndTimestampGMT` (epoch milliseconds), each offset from the matching `...Local` value,
`asleep_s` from `sleepTimeSeconds`, `deep_s`, `light_s`, `rem_s` and `awake_s` from Garmin's
`deep/light/rem/awakeSleepSeconds`, and `score` from `sleepScores.overall.value` when present.
Garmin's daily sleep has no nap list: `napTimeSeconds`, a total without an interval, is dropped, and
garmin writes no nap. A night Garmin scores again is sent again; the layer keeps it as a revision of
Garmin's path.

- `plugin.toml`: the manifest (C12 1.0.0): `rights.network` (one host), `rights.secrets`, the
  hourly job, the settings `history_days` and `weight`, `[[writes]]` `steps_day`, `workout`,
  `weight` and `sleep`.
- `locale.json`: the Russian of the texts the program builds that are not in the manifest;
  a file that does not parse or is not an object of `{en, ru}` texts is named on stderr, and
  the texts stay English.
- `schema/`: the store's migrations (a store older than v0.1.0-alpha.9's is refused) and the
  tools' schemas.
- `views/settings.json`: Settings → Connectors → Garmin, which shows the connection, the last sync
  and its error, the key's expiry note, and the history's question ("Waiting for you").
- `evals/`: the scenarios.

Without garmin, "Sport and movement" works as before (manual entries only).
