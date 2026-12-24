# ADR-0142: The finances plugin "Finances": income and expenses from chat, receipts, the assistant's own orders and the salary

Status: accepted
Date: 2026-12-01
Affects: plugins/finances (new package)
Relates to: ADR-0126 (product plugins; finances first in the order of phase 5; a meal is
nutrition, the money paid for it is finances), ADR-0129 (C12 and the host), ADR-0130 (paseka-api
and the web client), ADR-0133 (the crate of a plugin's program, the pattern for
`plugin-finances`), ADR-0139 (one evening summary), ADR-0127 (feedback and statistics: what never
leaves the install)

## Context

The owner's remarks on the dashboard (2026-12-01, remark 12):

- A new tab and module "Finances": income and expenses, with a clear visualisation (by category
  and over time, chosen when the work is set).
- Sources of records:
  - the chat (the owner's words);
  - photos of receipts (recognised);
  - orders the assistant places itself (food, taxi and so on), written automatically;
  - the salary: the assistant asks for the amount and the date it came in, and writes it.
- An import of the history the assistant has kept by hand since 2026-11-20 is to be clarified
  when the work is set.

The assistant already keeps a ledger in its own notes on the reference deployment (one line per
record: date, kind, amount, currency, category, what, the owner's words). It holds kinds that
are not expenses: refundable deposits, debts, a transfer to a family member that is partly spent
on the owner's behalf. Amounts come in more than one currency (EUR, RSD). That ledger is the
working example for this record.

## Decision

### 1. The plugin

`finances` ("Finances" / "Finances") is a product plugin by the test of ADR-0126 section 1. Its
program is `paseka-plugin-finances` (crate `crates/plugin-finances`, its own crate record like
ADR-0133); its package is `plugins/finances/`. It is off by default.

### 2. Store

| Record | What it holds |
|---|---|
| `txn` | `kind` (`expense`, `income`, `deposit`, `deposit_back`, `debt`, `debt_back`, `transfer`), the amount as an integer in minor units with its ISO 4217 currency (never a float), `at`, `day`, a category, the place or counterparty, the owner's words verbatim, `origin` (`chat`, `receipt`, `order`, `salary`, `import`, `web`), `source_ref` (receipt number, order id), the archive id of a receipt photo, revisions |
| `txn_item` | the lines of a receipt or an order: name, quantity, amount |
| `category` | the owner's categories, with a seed set he edits (groceries, eating out, transport, home, clothes, health, phone and subscriptions, taxes, fees, other) |
| `income_plan` | an expected income (salary): name, the expected day of the month, the currency; never an amount the owner did not say |
| `waiting` | open questions with options |

Expenses and income are summed. Deposits and debts are balances: open until returned, shown
apart, never summed as an expense. The rule comes from the assistant's ledger.

Each currency is summed apart. A total in one currency (the owner's main one, a setting)
converts only at a rate the program stores with the day it is for. Where the rate comes from is
open question 2. With no rate, the total says that a part is in another currency, and does not
guess.

### 3. Sources

- **Chat.** `finances_log` with the owner's words verbatim. A missing amount or currency is a
  question, never a guess. Unlike nutrition, money has no "best guess".
- **Receipt photo.** The agent reads the photo with the model, as nutrition does with food
  photos. It calls `finances_log` with `origin = receipt`, the lines as `txn_item`, the receipt
  number and the shop. The photo stays in the archive. A receipt with the same number and total
  is refused as a duplicate. The food lines of a receipt are not meals: nutrition does not read
  them, and the cross-check of purchases against meals is a later design with the owner (msg 15115).
- **The assistant's own orders.** When the assistant places an order (food delivery, taxi,
  shopping), it writes one `txn` with `origin = order` and the lines once the order is delivered
  or the ride is over, with the final amount. This is a skill rule with an eval (`.capture`), not
  a hook in the core. The order tools differ by install.
- **Salary.** An `income_plan` row makes a schedule of the plugin: on the expected day the
  assistant asks one question ("has the salary come? the amount and the date?"). The answer logs the income. No
  answer repeats the question the next day, at most three times. The amount is never guessed or
  carried over from last month.
- **Web.** Add, correct and delete a record. The "Waiting for you" answers.

### 4. Views

- `stat`: this month's expenses and income in the main currency, and the open deposits and debts.
- By category: the month's expenses per category (bar list, a C12 `list` with values; a new C12
  `bars` component only if the list does not read well, its own contract change).
- Over time: a `series` of daily expenses over 30 days and a `matrix` of months by category.
- `ledger` of records with their receipt lines; `waiting`.
- The evening summary (ADR-0139) gets one block: today's expenses and any open question.

### 5. Privacy

Amounts, counterparties, receipt lines and photos never leave the install: not in feedback, not
in statistics, not in a bug report (ADR-0127's allowlist names none of this plugin's fields). The
plugin has no network.

### 6. Import of the existing ledger

One tool, `finances_import`, reads the assistant's ledger lines (the format of section 2). It
shows a preview (records, kinds, currencies, lines it could not read) and writes only after the
owner confirms. After the import, the ledger in the notes is frozen and new records go only to
the plugin. Whether to import at all is open question 1 (the owner: yes). The tool is specified in
ADR-0144 item 11.

### 7. Evals (ADR-0125)

`.capture` (chat phrases, receipts, an order record), `.zeros` (no invented, lost or duplicate
record; a deposit is never an expense; no currency mixed in a sum without a rate), `.query`
("how much did I spend on taxis in November"), `.rights`, `.toggle`, `.injection` (receipt text is
data), and `.privacy` (no amount in an outward document).

### 8. Phases

1. `plugin-finances` and its package: store, categories, chat logging, web tab, summary block.
2. Receipts and the assistant's orders: skill rules, the duplicate check, evals.
3. Salary: `income_plan` and its question.
4. The import of the ledger, if the owner says yes.

## Open questions for the owner

1. Import the assistant's ledger kept since 2026-11-20 into the plugin? Default: yes, once, with
   a preview; the ledger in the notes is then frozen.
2. Main currency and rates: EUR as the main currency; other currencies (RSD) converted at the
   ECB rate of the day (fetched by the core's broker), or only at the rate the owner names, or
   kept apart. Default: kept apart until the owner chooses.
3. The visualisation: by category and over time both, as in section 4. Default: both.
4. The salary: which day of the month to ask, and in which currency. Default: no plan until the
   owner names the day.
5. Deposits and debts in this module, as balances "Debts and deposits"? Default: yes.
6. Budgets or limits per category: out of scope now? Default: out.
7. Bank statements (CSV or PDF import): later? Default: later, its own card.

## The owner's answers (2026-12-01)

Through the secretary, msg 15140 and 15142:

1. Import the ledger: yes, once, with a preview; the ledger in the notes is then frozen (phase 4).
2. Main currency and rates: "A setting is needed, euro by default". The main currency is a plugin
   setting in Settings → Plugins, EUR by default; each record keeps its own currency and amount, and
   totals and charts convert at the ECB rate of the record's day. The ECB publishes no RSD rate;
   ADR-0144 section 7 takes the National Bank of Serbia's middle rate for it.
3. Both visualisations, by category and over time (default).
4. The salary: about the 27th of each month, in EUR (phase 3; the amount the owner named is his
   data, kept in his install, not in this repository).
5. Deposits and debts in this module as balances "Debts and deposits" (default).
6. Budgets: out of scope (default).
7. Bank statements: later, their own card (default).

Phase 1 is ADR-0144. Phase 2 is ADR-0148. Phase 3, the salary, is ADR-0150: the `income_plan` is the
plugin's salary settings in Settings → Plugins, its schedule a monthly one of C12 0.1.5.

## Consequences

- Money is integer minor units with a currency everywhere. A sum never mixes currencies silently.
- The assistant's ledger in its notes ends once the plugin is on, and records have one home.
- Receipts go to finances, meals to nutrition. Their cross-check is a later design.

## Alternatives considered

- **Keep the ledger in the assistant's notes and only draw it**: no checks, no de-duplication,
  sums done by the model. Rejected: every number the owner sees is computed by a program
  (ADR-0126 section 5).
- **Amounts as floats**: rounding errors in sums. Rejected.
- **A bank connection as the first source**: needs credentials to a bank and a provider per
  country. The owner named chat, receipts, orders and salary. A bank is later, if asked.
