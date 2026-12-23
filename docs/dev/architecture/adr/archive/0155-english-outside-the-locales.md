# ADR-0155: English outside the locales: Russian only in locale files and Russian-input fixtures, guarded by `cargo xtask lang`

Status: accepted, archived: `AGENTS.md` hard rule 9 and `xtask/src/lang.rs`
Date: 2026-12-01
Affects: none
Relates to: ADR-0113 (the old-name guard `cargo xtask names`, the pattern this guard follows), ADR-0126 and ADR-0129 (the plugins' manifests and views with their `_ru` and `"ru"` locale keys), ADR-0130 (the dashboard's locale file `crates/dashboard/src/web/i18n.js`), ADR-0153 (the release of 2026-12-05)

## Context

- paseka is an open-source product written in English. Russian is one locale among others.
- The tree holds Russian far outside the locales: on 2026-12-01 `git grep -P '\p{Cyrillic}'`
  finds it in 291 files. Most of it is legitimate: the dashboard's Russian locale, Russian
  input in fixtures, evals and tests, the word lists of the Russian morphology. The rest is not:
  comments and docs, ADR prose, hard-coded Russian UI strings in Rust (`ctx.say("...", "...")`,
  `ru: "..."` tables, Telegram replies), Russian model prompts, plugin skills, and commit
  messages and pull request titles that name the built-in activity kinds by their Russian names.
- The owner on 2026-12-01 (msg 15302):

> В гите у нас дофига русского. Почему-то "ждет вас" и "шаги" и много еще - пишется на русском. Надо бы это как-то пресечь на будущее

  ("There is a lot of Russian in git. For some reason "waiting for you", "steps" and much more
  are written in Russian. This should be stopped for the future.")

## Decision

### 1. The rule

Everything is written in English: identifiers, enum values, database keys, manifest names,
labels in code, comments, docs, ADRs, test names, commit messages and pull request titles.
Russian may appear only:

- in a **locale file**: the Russian of a translation (`crates/dashboard/src/web/i18n.js`, `README.ru.md`),
  and the Russian value of a locale key (`title_ru = ...`, `"ru": ...`) in a plugin's `.toml` or
  `.json` under `plugins/`;
- as **Russian input** that code reads or a test feeds it: fixtures, evals, seeds, the eval
  banks, the messages a test sends, and the word lists that recognise Russian input (morphology,
  transliteration, currency and month names, answer words);
- as **the owner's words quoted verbatim** on a Markdown quote line (`> ...`) of an ADR or a
  commit message, with an English translation beside it.

A built-in item the owner sees (a kind, a category, a section such as "Waiting for you") has an
English key; its Russian name is a translation in a locale file, not the key.

### 2. The guard

`cargo xtask lang [--base REV]` (job `architecture`, and in `cargo xtask check`) fails on:

- a line with Cyrillic in a text file git tracks or would add that no entry of
  `xtask/lang-allowlist.txt` and no line rule of section 1 covers, named by file and line;
- Cyrillic in a path;
- with `--base`, a non-merge commit after `REV` whose message has Cyrillic outside a `> ` line;
- with `PR_TITLE` set (CI sets it on a pull request), a title with Cyrillic.

The allowlist has three kinds: `locale <path>` and `input <path>`, any amount; and
`debt <path> <lines>`, a file still to be translated with at most that many lines of Cyrillic.
The debt budget is a ratchet: above it fails, below it fails until the budget is lowered (or the
entry removed at 0), so a cleaned line can not come back and a new Russian line fails even in a
file with debt. New entries of kind `debt` and raised budgets are not accepted.

Binary files (a NUL byte in the first 8000 bytes, or not UTF-8) are skipped.

### 3. Agents

`AGENTS.md` carries the rule as a hard rule, so coding agents write English. The same rule goes
into the workspace context of the Hive's heads outside this repository.

### 4. The clean-up

The debt of section 2 is paid in steps, each a pull request that lowers the budgets it cleans:

1. comments, docs, ADR prose (an owner's words kept as a `> ` quote), skills and test names
   translated;
2. hard-coded Russian UI strings in Rust (`ctx.say`, `ru:` tables, Telegram replies, the
   feedback and alert texts, the Russian model prompts) moved behind keys into locale files;
3. stored values the owner sees (the built-in activity kinds' names, the finances categories,
   the manifests' titles) keep an English key with the display name from a locale; a change of
   stored data comes with a migration, a backup and a rollback.

A file whose remaining Russian is only input (section 1) moves from `debt` to `input`.

## Consequences

- New Russian outside a locale or an input fails CI with the file and line, the commit or the
  title.
- The baseline of 2026-12-01 is 139 debt files with 1768 lines; the allowlist shows what is left.
- A Russian-input fixture is accepted by placing it under a fixtures, evals or seed tree; a new
  locale file is a new `locale` entry, reviewed as such.
