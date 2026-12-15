# ADR-0133: The crate `plugin-nutrition`, the program of the nutrition plugin

Status: accepted
Date: 2026-11-30
Affects: crates/plugin-nutrition, dep:paseka-contracts, dep:serde, dep:serde_json, dep:rusqlite, plugins/nutrition, Cargo.toml, Cargo.lock, ci/release.sh, ci/budgets.sh, docs/dev/architecture/module-map.md
Amended by: ADR-0177 (points 3 and 6: no events between plugins, so `nutrition_close_day` is gone
and `event_seen` and `day_summary` stay unused in the store; the evening block is
`nutrition_evening`).
Relates to: ADR-0126 sections 2, 11 and 12 (product plugins and nutrition, proposed), ADR-0129 (C12 and the host), ADR-0125 section 6.10 (the plugin eval contract)

## Context

ADR-0126 makes nutrition the first product plugin and asks for its program as the crate
`crates/plugin-<name>`, class 2, with an ADR naming its dependencies. ADR-0129 fixes the wire the
program speaks. This record fixes the crate and the choices ADR-0126 leaves to it.

## Decision

1. **The crate.** `crates/plugin-nutrition`, package and binary `paseka-plugin-nutrition`, class 2,
   contracts C12. Dependencies: `paseka-contracts` (the C12 types), `serde` and `serde_json` (the
   wire and the tools' arguments), `rusqlite` with bundled SQLite (the store). Nothing else; no
   network client. It is released and budgeted with the other binaries.
2. **The package** `plugins/nutrition/`: `plugin.toml`, `schema/0001-init.sql` (migrations,
   forward only, the store's `user_version` is the last applied number) and `schema/tools.json`
   (each tool's input and output schema), `skills/nutrition-logging/`, `prompts/`,
   `views/web.json` and `views/card.json`, `seed/products.json` (a small generic catalogue, every
   value an `estimate`) and `evals/`. The program reads the migrations and the seed from the
   package directory the host names; nothing of the package is compiled in.
3. **The store** `store.sqlite` in the plugin's state directory: the tables of ADR-0126 section
   11.1 (`product` with a row per version, `dish`, `meal`, `meal_item` with the value snapshot,
   `meal_revision`, `waiting`, `day_summary`) and `event_seen` (the ids of the events it has
   handled). The targets are the host's dated settings (ADR-0129 section 4), passed with their
   history in every request, so the store has no `target` table: a past day is judged by the
   values in force on it, and `day_summary` keeps the targets it was closed with.
4. **The values.** The seven values are energy (kcal), protein, fat, carbohydrate, saturated fat,
   free sugar and fibre (g); caffeine (mg) and salt (g) are optional. Every item must have all
   seven, each a number; a free item or a product without them, or with one of them `null`, is
   refused (the owner, 2026-12-01: there are no missing values, a value not given is the agent's
   best guess marked an estimate), and its numbers count as known only unless the item or the
   value is marked an estimate. A total over no item is 0 (an empty day ate nothing) and so is a
   share of energy of an empty day. A `null` stored before 2026-12-01 still counts: a total is
   the sum of the known values with `complete = false` when any item's value is unknown, never a
   zero for unknown; its state against a target is `unknown` when incomplete and under, `over`
   when the known part is already over.
5. **The day.** The host passes the day of `now`. A meal eaten at another time names `at` as
   local `HH:MM` or `YYYY-MM-DD HH:MM`; its day is the date of `at - day_start` in local time, its
   Unix time `at - utc_offset` with the offset of `now` (an `at` across a change of the offset
   may be off by that change).
6. **The tools** are those of ADR-0126 section 11.2. `nutrition_log` refuses (`duplicate`) a meal
   whose items equal those of a meal logged in the last hour unless `force` is set.
   `nutrition_correct` edits in place and writes one `meal_revision` with the previous version.
   `nutrition_product_upsert` starts a new version when the brand or a value changes, and keeps a
   value whose source ranks higher (owner over label over Open Food Facts over estimate); old
   meals keep their snapshot. `nutrition_close_day` is gone with the events between plugins
   (ADR-0177). `nutrition_waiting` lists open questions, asks one or answers one; it is a `write` tool.
7. **Phase-1 limits.** `nutrition_lookup_barcode` answers from the local catalogue only, and
   otherwise "not found locally; online lookup unavailable": the host grants no network yet
   (ADR-0129 section 5). `energy_target_mode` offers only `fixed`; `expenditure` waits for the
   `body` plugin. The reminders of `[[schedule]]` are hive series since the amendment of
   2026-11-30 of ADR-0129 section 9.

## Consequences

- Every number of the owner's food journal is computed by this program, for the agent and for
  the clients alike.
- A schema change is a new migration file in the package and a test, never an edit of an old one.

## Amendment of 2026-11-30: questions the program opens itself

"Waiting for you" had a tool and no question (hive card h_b4d6d096). Now:

- `nutrition_log` still logs a catalogue item without an amount at once, as its usual portion
  or one piece (an alias without a question, ADR-0126 section 11), and in the same transaction
  opens a question about it in `waiting`: "How much X was it? I logged ..." in the request's
  language, with three options (half, one, two) each carrying its grams. The answer lists the
  questions opened under `asked`, and the tool's description tells the agent to add the question
  to its reply in one line.
- `nutrition_waiting` answers an open question once: the first answer, from the agent in the
  chat or from a client on the web, counts, and a later one is `conflict`. An answer to a
  question the program opened that names grams (an option, or a text such as "150 g") corrects
  the item in place as one `meal_revision`, scales its values, moves the meal's fingerprint and
  answers `applied`, the meal and the day; the events are those of `nutrition_correct`. A text
  without grams is kept and changes nothing (`applied: false`), and so is any answer whose meal
  was corrected or deleted since: the question keeps the meal's revision when it was asked,
  since a correction may give a new item the old item's id. A question the agent asks itself (`ask`) is unchanged.
- Migration `0002-waiting-items.sql` adds `waiting.item_id`, `waiting.meal_revision`,
  `waiting.grams` (the options' grams) and `waiting.applied`; the store's version is 2.
- Test: `crates/plugin-nutrition/tests/tools.rs::an_amount_not_given_opens_a_question_whose_first_answer_corrects_the_meal`.
