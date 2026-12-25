# AGENTS.md — `paseka-plugin-activity`

The program of the activity product plugin "Sport and movement" (ADR-0141, ADR-0147): one C12
`Request` on stdin, one `Response` on stdout per run; the store `store.sqlite` in the directory the
host names.

Read the root `AGENTS.md` first. Rules specific to this crate:

- Speak only C12: the host runs this program once per operation under the connectors' launcher
  (ADR-0129 section 5); it has no network, no other file than its store and its package, and
  never a model. No device code: connectors such as Garmin write the C12 types `steps_day` and
  `workout`, which the host delivers to `activity_data` (`src/source.rs`, ADR-0160); the
  connector's name is only a label, and the plugin works the same with no connector.
- Weight is not a kind (ADR-0165, `src/weight.rs`) and is kept by the core's data layer
  (ADR-0167 section 10), outside the day's sums, goals and nudges. The weight tools reach it with
  the C12 call exchange (`src/main.rs`: a `Call` line out, a `CallResult` line in), only in a run
  that may call: a hand entry is a `data.weight` record `activity:hand:<id>`, a correction is
  `data_correct`, the view pages `data_query`.
- Sleep is not a kind either and is kept by the same layer (ADR-0167 sections 4.2 and 10,
  `src/sleep.rs`): a hand night or nap is a `data.sleep` record `activity:hand:<id>`, refused when
  a hand record of its kind overlaps it; whether it joins a watch's night is the layer's rule, never
  this crate's. `activity_sleep_correct` is `data_correct`, `activity_sleep` pages `data_query`.
  The hand ids of every type come from one counter, `weight_hand` (`src/layer.rs`).
  The owner's words in Russian come from `plugins/activity/locale.json` or from
  `src/locale.ru.txt` (`src/russian.rs`), never from a `.rs`; a `.rs` holds only the Russian the
  owner may type.
- Kinds are the owner's data: the package ships none, and a kind the owner has not got becomes a
  question, never a kind, until the owner says yes (or saves it in Settings → Plugins). The two
  exceptions are the built-in "Steps" and "Running" (ADR-0152, `source::BUILTINS`): a connector's
  steps and runs file into them with no question, and "Steps" can be turned on by hand.
- An amount is an integer in thousandths of its kind's unit (`src/amount.rs`), read from decimal
  text, never through a float. A day with no entry is 0, never unknown. A week is the ISO week,
  Monday to Sunday.
- Every number the owner sees about his activity is computed here: sums, the best result of a
  `max` kind, the state of a goal (`met`, `under`, `over`) and what remains to it.
- `activity_days` is the C12 `Days` of the dashboard's calendar (`[days]`, ADR-0187, `src/days.rs`):
  the layers `steps` (the built-in "Steps" against its day goal, judged as `activity_period`
  judges it), `sleep` and `weight` (read with `data_query`, judged against the optional dated
  settings `sleep_goal_hours`, a minimum, and `weight_goal_kg`, a ceiling). A layer without its goal
  is `open`, never judged by a default; the totals count only the days before `today`.
- `activity_goals` is the C12 `GoalState` of the core's goal nudges (ADR-0143): at most 64 items,
  the `under` ones kept first. No schedule reminds about a goal; the core's nudges do.
- The store changes only by a new migration in `plugins/activity/schema/NNNN-<slug>.sql`, applied
  forward on `migrate`; never edit an applied one. The store of a version above 0 and below
  `store::OLDEST`, v0.1.0-alpha.9's, is refused, never upgraded; `tests/schema.rs` pins a fresh
  store and opens one built from v0.1.0-alpha.9's migrations in `tests/alpha9/schema` (ADR-0175).
  The tools' input schemas live in `plugins/activity/schema/tools.json`; the argument types here
  deny unknown fields and must match it.
- The package is data: nothing of `plugins/activity/` is compiled in; migrations are read from the
  package directory of the request.
- Fictional data only in tests and evals. Entries and words never leave the install.
- Check: as the root `AGENTS.md`, "Commands", says.
