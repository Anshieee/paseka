# activity: Sport and movement

The activity product plugin of paseka (ADR-0141, ADR-0147). The program
`paseka-plugin-activity` (crate `crates/plugin-activity`) keeps the owner's own kinds of activity
(push-ups, yoga: none is shipped) besides the built-in "Steps" and "Running" (ADR-0152), their goals by day or week, and the entries from the
chat and the web. Every number is computed by the program; the agent and the clients only show
it. A day without an entry is 0; a week is the ISO week, Monday to Sunday.

- `plugin.toml`: the manifest (C12 `Manifest`); three typed settings, `primary_source` and the
  calendar's optional goals `sleep_goal_hours` and `weight_goal_kg`.
- `locale.json`: the Russian of the texts the program builds that are not in the manifest;
  a file that does not parse or is not an object of `{en, ru}` texts is named on stderr, and
  the texts stay English.
- `schema/`: the store's migrations (`NNNN-<slug>.sql`, forward only; a store older than
  v0.1.0-alpha.9's is refused) and the tools' input and output schemas (`tools.json`).
- `skills/activity-logging/`: the agent's skill, copied into the engine's skills directory under
  `plugin-activity` while the plugin is on.
- `views/web.json`: the tab; `views/settings.json`: the kinds and goals form of Settings →
  Plugins → "Sport and movement" and the list of workout types from connectors with where each
  goes (C12 view `settings`).
- `evals/`: the scenarios of ADR-0141 section 7.

Turn it on in Settings → Plugins (or on the Functions page) or with `paseka plugin enable
activity`; turn it off with `paseka plugin disable activity` (the data is kept). It reads the
C12 data types `steps_day` and `workout` from any connector, such as `garmin` (ADR-0160): the host
delivers them to `activity_data`, which keeps each record once by its `source_ref`, so a replay
never doubles. Two connectors' records of one workout (the same kind, intervals overlapping by at
least half of the shorter one) or of one day's steps make one entry, which shows field by field
the values of the primary source, the setting `primary_source` or else the first connector a
record was filed from, and the other's where the primary's record has none. Steps and runs file into the built-in "Steps" and "Running", which appear by
themselves; a run shows its distance, duration and pace, and its average heart rate and elevation
gain when the connector sent them. Each other sport is asked once on "Waiting for you", whatever
the connector (what the sport is, in one line; how many wait and since when; the answer is kept
and can be changed in Settings), and so is each manual entry next to a connector's of the same
kind and day (ADR-0152). Without a connector nothing changes.

Weight (ADR-0165) is outside the kinds: no day's sum, no place in the week's matrix. A
weigh-in is logged by hand (`activity_weight_log`, from the chat or the tab's form "Log weight")
or comes from any connector that writes the C12 type `weight`, such as `garmin`. The core's data
layer keeps every weigh-in (ADR-0167 section 10): the hand entry is a `data.weight` record
`activity:hand:<id>` with the owner's words, checked first by `data_query` against the same weight
by hand within the hour. Each path is kept by its `source_ref`, so a redelivery never doubles; a
hand entry and a connector's record (or two connectors' records) at most 3 hours and 0.5 kg apart
are one weigh-in, which shows the primary source's record (the core setting `primary_source`),
else another connector's, else the hand entry, and names every source. The owner's correction
(`activity_weight_correct`, the host's `data_correct`) wins over any later record. The tab shows the
last weigh-in with its change over 30 days, the weight of each day over 90 days (the day's last
weigh-in; a day without one is unknown, never 0) on a chart that starts at the whole kilogram under
the period's lowest, and the weigh-ins with their sources, all read by `data_query`.

Sleep (ADR-0167 sections 4.2 and 10) is outside the kinds too. A night or a nap is logged by hand
(`activity_sleep_log`, from the chat, «went to bed at 1:30, got up at 9», or the tab's form "Log
sleep") or comes from any connector that writes the C12 type `sleep`, such as `garmin`'s nights.
The end is read like a weigh-in's time and is never in the future; a bare start later than the
end's time is on the day before the end's date. The hand entry is a `data.sleep` record
`activity:hand:<id>` with the owner's words, its `day` the date it ended, checked first by
`data_query` against a hand entry of the same kind that overlaps it (refused, naming that record's
id). The layer joins a hand night and a connector's night into one record that shows the owner's
interval and the connector's measures (asleep time, stages, score); a nap is always its own
record. The owner corrects or deletes one with `activity_sleep_correct` (the host's
`data_correct`). `activity_sleep` reads 14 days by default: last night (the latest night by its
end that ended on the day asked; none when the watch has not synced it, and the note then names
the day of the last known night), the day's naps and the period's records with their sources;
the tab shows last night's duration and interval, the form and the period's records.

The dashboard's calendar, the Today page and the day page read the plugin's days (`[days]`,
`activity_days`, ADR-0187): for each day of the range asked, at most 42, the layer `steps` (the
built-in "Steps" against its day goal, the day's other kinds as its lines), `sleep` (the day's night
in hours against the optional setting `sleep_goal_hours`) and `weight` (the day's last weigh-in
against the optional ceiling `weight_goal_kg`), each day `met`, `missed`, `open` (no goal set, or
today still running) or `no_data`, with the sum and the mean of the days before today.
