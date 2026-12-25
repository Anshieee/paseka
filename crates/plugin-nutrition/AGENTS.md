# AGENTS.md — `paseka-plugin-nutrition`

The program of the nutrition product plugin (ADR-0126 section 11, ADR-0133): one C12 `Request` on
stdin, a `Call` out and a `CallResult` in for each host tool it calls, one `Response` on stdout per
run; the store `store.sqlite` in the directory the host names.

Read the root `AGENTS.md` first. Rules specific to this crate:

- Speak only C12: the host runs this program once per operation under the connectors' launcher
  (ADR-0129 section 5); it has no network, no other file than its store and its package, and
  never a model.
- Every number the owner sees about food is computed here, once: the agent and the clients only
  show it. The seven values are required on every item, each a number (a best guess marked an
  estimate when not known; `null` is refused, owner 2026-12-01); a total over no item is 0, a
  `null` stored before that is never summed as zero; an estimate stays marked.
- Meals are published to the core data layer as `data.meal` records (`layer.rs`, ADR-0167
  section 4.3): every write that changes a meal's items or time sends it in the same response, a
  deletion sends its last version with `deleted`, and `nutrition_replay` sends them all. Nothing
  else of the store is published.
- The program reads the layer's `weight` only for `nutrition_day`'s `weight` (`weight.rs`, ADR-0167
  section 10), through the host's `data_query` over the C12 call exchange of `main.rs`: the last
  live weigh-in by time on or before the day, from the 30 days up to it, else from all days before.
  It writes no weight and computes nothing from one. No weigh-in or a run that may not call leave
  the field out; a refusal of `data_query` fails the tool.
- `nutrition_days` is the C12 `Days` of the dashboard's calendar (`[days]`, ADR-0187,
  `src/days.rs`): the layer `food`, each day's energy judged with `report::stats` against the
  targets in force that day, so the calendar and `nutrition_period`'s states never disagree.
  Its Russian words come from `plugins/nutrition/locale.json`, the other Russian texts from
  `src/locale.ru.txt` (`src/russian.rs`), never from a `.rs`.
- The store changes only by a new migration in `plugins/nutrition/schema/NNNN-<slug>.sql`, applied
  forward on `migrate`; never edit an applied one. The store of a version above 0 and below
  `store::OLDEST`, v0.1.0-alpha.9's, is refused, never upgraded; `tests/schema.rs` pins a fresh
  store and opens one built from v0.1.0-alpha.9's migrations in `tests/alpha9/schema` (ADR-0175).
  The tools' input schemas live in `plugins/nutrition/schema/tools.json`; the argument types here
  deny unknown fields and must match it.
- The package is data: nothing of `plugins/nutrition/` is compiled in; migrations and the seed are
  read from the package directory of the request.
- Fictional data only in tests, seeds and evals.
- Check: as the root `AGENTS.md`, "Commands", says.
