# finances: Finances

The finances product plugin of paseka (ADR-0142, ADR-0144, ADR-0148). The program
`paseka-plugin-finances` (crate `crates/plugin-finances`) keeps the owner's money journal: records
from the chat with the owner's words, receipt photos with their lines and the assistant's own
orders (one record per receipt, photo or order), kinds and categories, deposits and debts as balances apart
from expenses, rates per 1 EUR stored by the agent, waiting questions. Every number is computed by
the program; the agent and the clients only show it. Money is an integer in minor units with its
ISO 4217 currency.

- `plugin.toml`: the manifest (C12 `Manifest`); the setting `main_currency` (EUR by default) and
  the salary plan `salary_day`, `salary_currency`, `salary_usual`, `salary_time` with its monthly
  schedule `salary` and the tool `finances_salary` (ADR-0150); the calendar's optional
  `daily_budget` (dated, in the main currency).
- `locale.json`: the Russian of the texts the program builds that are not in the manifest;
  a file that does not parse or is not an object of `{en, ru}` texts is named on stderr, and
  the texts stay English.
- `schema/`: the store's migrations (`NNNN-<slug>.sql`, forward only; a store older than
  v0.1.0-alpha.9's is refused) and the tools' input and output schemas (`tools.json`).
- `skills/finances-logging/`: the agent's skill, copied into the engine's skills directory under
  `plugin-finances` while the plugin is on.
- `views/`: the web tab and the Mini App card (C12 `View`).
- `seed/categories.json`: the default categories in Russian and English.
- `evals/`: the scenarios of ADR-0142 section 7.

The dashboard's calendar, the Today page and the day page read the plugin's days (`[days]`,
`finances_days`, ADR-0187): the layer `money`, each day's expenses in the main currency converted
as `finances_day` sums them, against the optional `daily_budget` in force that day (`met` at or
under it, `missed` over it, `open` without a budget or while today runs, `no_data` without an
expense), its two largest categories, and the sum and the mean of the days before today.

Turn it on in Settings → Plugins or with `paseka plugin enable finances`; turn it off with `paseka
plugin disable finances` (the data is kept).
