# nutrition: Nutrition, calories and macros

The first product plugin of paseka (ADR-0126 section 11, ADR-0133). The program
`paseka-plugin-nutrition` (crate `crates/plugin-nutrition`) keeps the owner's food journal: a
catalogue with versions, meals with their items, dishes cooked once and eaten in parts, dated
targets and waiting questions. Every number is computed by the program; the agent
and the clients only show it.

Only meals reach the core data layer (ADR-0167 section 4.3): each write that changes a meal's items
or time sends it as a `data.meal` record `nutrition:meal:<id>` with the meal's time and its totals
of energy, protein, fat and carbs (one decimal; `estimate` when any of them is a best guess or
incomplete), a deleted meal with `deleted`; `nutrition_replay` sends every stored meal again. The
catalogue, dishes, portions and items stay in the plugin's store. The plugin emits no other event
and listens to none: a past day answers its totals against its own dated targets.

The plugin reads the layer's `weight` (ADR-0167 section 10) and writes none: `nutrition_day`
answers `weight`, the last weigh-in on or before the day (its kg, day and local time), and the tab
shows it in kg. Nothing is computed from it. With no weigh-in, in a run that may not call, or
while the layer moves the type, the answer has no `weight`.

The dashboard's calendar, the Today page and the day page read the plugin's days (`[days]`,
`nutrition_days`, ADR-0187): the layer `food`, each day's energy against the energy target in
force that day as `nutrition_period` judges it (`met`, `missed`, `open` without a target or while
today runs, `no_data` without a meal), its protein and meals as lines, and the sum and the mean of
the days before today.

- `plugin.toml`: the manifest (C12 `Manifest`).
- `locale.json`: the Russian of the texts the program builds that are not in the manifest;
  a file that does not parse or is not an object of `{en, ru}` texts is named on stderr, and
  the texts stay English.
- `schema/`: the store's migrations (`NNNN-<slug>.sql`, forward only; a store older than
  v0.1.0-alpha.9's is refused) and the tools' input and output schemas (`tools.json`).
- `skills/nutrition-logging/`: the agent's skill, copied into the engine's skills directory under
  `plugin-nutrition` while the plugin is on.
- `views/`: the web tab and the Mini App card (C12 `View`).
- `seed/products.json`: a small generic catalogue; every value an estimate.
- `evals/`: the scenarios of ADR-0125 section 6.10.

Turn it on with `paseka plugin enable nutrition`; turn it off with `paseka plugin disable
nutrition` (the data is kept).
