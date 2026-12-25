# AGENTS.md — `paseka-plugin-finances`

The program of the finances product plugin "Finances" (ADR-0142, ADR-0144, ADR-0148, the salary ADR-0150): one C12 `Request` on
stdin, one `Response` on stdout per run; the store `store.sqlite` in the directory the host names.

Read the root `AGENTS.md` first. Rules specific to this crate:

- Speak only C12: the host runs this program once per operation under the connectors' launcher
  (ADR-0129 section 5); it has no network, no other file than its store and its package, and
  never a model. Rates are stored by the agent with `finances_rate`, never fetched here.
- Money is an integer in the minor units of its ISO 4217 currency (`src/money.rs`), read from
  decimal text, never through a float. A sum never mixes currencies: another currency converts
  only at a stored rate, and a total without one names what it left out (`rates_missing`).
- Deposits and debts are balances, never summed as expenses or income; a transfer is summed
  nowhere. A missing amount or currency opens a question; it is never guessed.
- Every number the owner sees about money is computed here; the tab shows whole units of the main
  currency with its code, the tools' answers keep the exact minor units.
- The salary (`src/payday.rs`, ADR-0150) is asked three times a month at most and only while not
  logged; its question holds a draft without an amount, and only the owner's answer completes it.
- `finances_days` is the C12 `Days` of the dashboard's calendar (`[days]`, ADR-0187,
  `src/days.rs`): the layer `money`, a day's expenses only (no income, deposit, debt or transfer)
  converted as `finances_day` sums them, judged against the optional dated `daily_budget`; a day
  without a budget is `open`, never judged by a default. Its words come from
  `plugins/finances/locale.json`; every other Russian text comes from `src/locale.ru.txt`
  (`src/russian.rs`). A `.rs` holds only the Russian the owner may type.
- The store changes only by a new migration in `plugins/finances/schema/NNNN-<slug>.sql`, applied
  forward on `migrate`; never edit an applied one. The store of a version above 0 and below
  `store::OLDEST`, v0.1.0-alpha.9's, is refused, never upgraded; `tests/schema.rs` pins a fresh
  store and opens one built from v0.1.0-alpha.9's migrations in `tests/alpha9/schema` (ADR-0175).
  The tools' input schemas live in `plugins/finances/schema/tools.json`; the argument types here
  deny unknown fields and must match it.
- The package is data: nothing of `plugins/finances/` is compiled in; migrations and the seed are
  read from the package directory of the request.
- Fictional data only in tests, seeds and evals. Amounts, words and counterparties never leave
  the install (ADR-0142 section 5).
- Check: as the root `AGENTS.md`, "Commands", says.
