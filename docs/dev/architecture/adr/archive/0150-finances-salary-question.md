# ADR-0150: The salary question of "Finances" (ADR-0142 phase 3) and a monthly schedule in C12

Status: accepted, archived: ADR-0144, "From ADR-0150"
Date: 2026-12-01
Affects: crates/plugin-finances, plugins/finances, contract:C12, crates/core, docs/dev/architecture/module-map.md
Relates to: ADR-0142 (the finances plugin, section 3 «Salary», phase 3, the owner's answer 4),
ADR-0144 (the finances crate), ADR-0129 (C12, the host, its amendment of 2026-11-30: the
schedules as hive series), ADR-0100 (reminders: claim, send, withdraw), ADR-0130 section 10 (a
plugin's settings have one place, Settings → Plugins)

## Context

ADR-0142 section 3: "An `income_plan` row makes a schedule of the plugin: on the expected day the
assistant asks one question ("has the salary come? the amount and the date?"). The answer logs the income. No
answer repeats the question the next day, at most three times. The amount is never guessed or
carried over from last month." The owner's answer 4 (2026-12-01, msg 15140): about the 27th of
each month, in EUR, "4500 euro in hand".

Two facts of the code shape the decision:

- A plugin's `[[schedule]]` becomes a hive series made by the host from the manifest and the
  plugin's settings only (ADR-0129, amendment of 2026-11-30): a `cron` as given or an
  `at_setting` as a daily time. The host never reads a plugin's store, and C12 had no schedule on
  a day of the month.
- The owner's remark 9: a plugin's settings are set in one place, Settings → Plugins
  (ADR-0130 section 10), or in the chat through the host's `plugin_settings`.

## Decision

1. **The plan is settings.** The `income_plan` of ADR-0142 section 2 is four settings of the
   finances plugin, one salary: `salary_day` (`int`, the day of the month 1 to 28, empty by
   default, which is no plan), `salary_currency` (`enum`, EUR by default), `salary_usual`
   (`decimal`, empty by default: the amount the owner said it usually is, shown in the question
   as a hint, never stored as a record) and `salary_time` (`time`, 10:00 by default, the time of
   the question). They are on the plugin's page in Settings → Plugins → "Finances" like every
   setting, so the host can make the schedule from them. A second income plan is a later change.
2. **C12 0.1.5 (additive): a monthly schedule.** `Schedule.day_setting` names an `int` setting
   whose value is the day of the month, and `Schedule.days` (1 to 7, 1 by default) the days in a
   row it falls on; the time is the `at_setting`. The host makes the hive series
   `M H D,D+1,..,D+days-1 * *` (`series::monthly`), none while either value is empty or the day
   is not 1 to 28 (every month has those days, so no month is skipped; with 28 and three days a
   February is asked once). The manifest check refuses a `day_setting` that is not an `int`
   setting, one without an `at_setting` naming a `time` setting, one beside `cron` or `every`,
   and `days` outside 1 to 7 or without `day_setting`.
3. **The schedule** `salary` of the finances plugin: `day_setting = "salary_day"`, `days = 3`,
   `at_setting = "salary_time"`, `tool = "finances_salary"`, the text "Has the salary come? How much
   came in hand, and on what date?". The owner's 27th gives `0 10 27,28,29 * *`.
4. **The tool `finances_salary`** (write, agent face), called by the secretary when the reminder
   falls due. It works out the month of the latest planned day not after today and answers:
   - `ask: false, why: "no_plan"` while there is no plan;
   - `ask: false, why: "logged"` when an income of that month is logged already (from the salary
     question, or any income in the salary category from seven days before the planned day to
     today, such as the owner's own "got paid"); an open salary question is then closed by it;
   - `ask: false, why: "not_due"` more than six days after the planned day;
   - `ask: false, why: "asked_enough"` after three questions in the month;
   - otherwise `ask: true` with the question and its id. The first ask opens one question in
     `waiting` ("Waiting for you") holding a draft income without an amount (the plan's currency, the
     salary category, `origin = salary`, `source_ref = salary:YYYY-MM`); the next asks repeat the
     same question. The new table `salary_ask` (migration `0002-salary.sql`) counts the asks of
     each month and names the question; it holds no amount.
   With `status: true` it only reports the plan and the month's state.
5. **The answer logs the income.** The owner's reply is `finances_waiting answer` with the
   question's id and his words (`text`), or `amount`, `currency` and the new `at` (the day the
   money came in). For a salary question the program takes the day from `at` or from the words
   (`27.12`, `2026-12-27`, "27 December", "on the 27th", "yesterday"; a day later than today is of the
   year before), today when none is named, and the amount from the words without that date. A
   reply with no amount ("not yet") or with more than one number besides its date
   ("4 500") logs nothing and the question stays open. The words are kept verbatim as the record's
   `words`. The amount is never taken from the plan, from `salary_usual` or from a month before.
6. **A reminder with nothing to ask is withdrawn.** The goal of every plugin series card now
   says: when the tool's answer has `ask: false`, withdraw the reminder (ADR-0100 `reminder
   withdraw --reason`) instead of sending it. A reminder no one claims within the hive's
   `unclaimed_s` is still sent word for word by the hive (ADR-0100); then the owner may get the
   question on the next day although he answered, which is the hive's fallback, not this
   plugin's choice.

## Consequences

- The salary is asked on the owner's day and the two after it, three times at most, and only
  while not logged; nothing about it is stored until the owner names the amount.
- The owner's amount (4500 EUR) lives only in his install's settings, never in this repository.
- C12 0.1.5 is additive; packages declaring 0.1.x stay compatible.

## Alternatives considered

- **A table `income_plan` in the plugin's store, as ADR-0142 section 2 wrote**: the host makes
  the series from the manifest and settings and never reads a store, and remark 9 keeps a
  plugin's settings in Settings → Plugins. Rejected for one salary; the table may come with
  several incomes.
- **A daily schedule whose tool decides**: the hive sends an unclaimed reminder word for word, so
  the owner would get "Has the salary come?" every day. Rejected.
- **Offering the usual amount as an option to tap**: one tap would log an amount the owner did
  not say for this month. Rejected: it is a hint in the question only.
