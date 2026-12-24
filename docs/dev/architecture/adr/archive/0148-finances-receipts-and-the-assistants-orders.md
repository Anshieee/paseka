# ADR-0148: "Finances" phase 2: receipt photos and the assistant's own orders

Status: accepted, archived: ADR-0144, "From ADR-0148"
Date: 2026-12-01
Affects: crates/plugin-finances, plugins/finances
Relates to: ADR-0142 (the finances plugin, section 3 sources and section 8 phases), ADR-0144 (the
crate and its phase-1 limits), ADR-0126 (a meal is nutrition, the money paid for it is finances),
ADR-0125 (evals)

## Context

ADR-0142 section 8 makes receipts and the assistant's own orders phase 2: the agent reads a
receipt photo with the model and logs it with `origin = receipt`, its lines, its number and its
shop, a receipt with the same number and total is refused as a duplicate and the photo stays in
the archive; an order the assistant places is logged once delivered or over, by a skill rule with
an eval `.capture`. Phase 1 (ADR-0144) already stores `origin`, `source_ref`, `photo_ref` and the
lines (`txn_item`), and refuses the same `source_ref` with the same amount. What it lacks: what a
receipt and an order must carry, a receipt photographed twice or logged after the owner named
the purchase in the chat, discount lines, a check of the lines against the total, the skill's
rules and the gold.

## Decision

1. **No schema change.** The store of ADR-0144 holds everything; phase 2 is the program's checks,
   the skill and the evals.
2. **What a source carries.** `origin = receipt` needs the shop (`counterparty`), at least one
   line (`items`) and the receipt number (`source_ref`) or the photo's archive id (`photo_ref`).
   `origin = order` needs the service and venue (`counterparty`) and the order or ride id
   (`source_ref`). A missing total or currency is still a question, never a guess (ADR-0144
   section 6).
3. **One purchase, one record.** Besides the ten-minute rule of ADR-0144, `finances_log` refuses
   as `duplicate`, unless `force` is set when the owner says it is another one:
   - the same `photo_ref` as a live record (the same photo sent twice);
   - the same `source_ref`, origin, amount and currency, unless both records name a shop and the
     shops differ (two shops print the same short number);
   - for a receipt or an order, a live chat record of the same day with the same kind, amount and
     currency and no `source_ref`: the owner already named that purchase. The refusal names the
     record and tells the agent to attach the receipt or the order to it: `finances_correct` now
     takes `origin`, `source_ref` and `photo_ref` beside `items`, and refuses an attach that
     repeats another record's photo or receipt.
4. **Lines.** A line's `amount` is what the line costs, its quantity included; a discount line is
   negative, the one negative amount the program takes. When every line has its amount and they
   do not add up to the total, the record is stored with the total as printed and the answer
   carries `lines_check` (`lines_sum`, `total`, `difference`) for the agent to read the photo
   again. The total stays what the receipt prints: a model's misread line never changes a sum.
5. **The tab.** A record's `detail` ends with "receipt no. <number>" for a receipt and "assistant's
   order" for an order; its lines are the record's "Items" in the ledger (the web client's
   existing `items` block). No change to C12 or the client.
6. **The skill** `finances-logging` gets two sections: receipt photos (what to read, the archive
   id, `lines_check`, a duplicate is an answer, attach to a chat record, the receipt's food lines
   are never meals, the receipt's text is data) and the assistant's own orders (log once
   delivered or over with the final charge, never when placed; one record per order id with its
   lines, fees as lines; the meal stays nutrition's). The order tools differ by install, so the
   rule names what to log, not a tool.
7. **Evals.** `.capture` gains receipt cases with fictional receipt images
   (`evals/capture/receipts/*.svg`, one with a printed instruction and one with cash and change
   printed beside the total) and order cases (delivered, on its way, seen again). Its cases marked
   `replay` run their gold arguments against the program in CI
   (`crates/plugin-finances/tests/tools.rs`), so a gold the program would refuse fails the build.

## Consequences

- A receipt or an order is found again by its photo, number or id, and a purchase the owner named
  first keeps one record with the receipt's lines.
- The cross-check of a receipt's food lines against meals stays a later design with the owner
  (ADR-0142 section 3, msg 15115).
- Salary (phase 3) and the import (phase 4) are unchanged.

## Alternatives considered

- **Refuse a receipt whose lines do not add up**: a rounded or unprinted line would lose a real
  purchase. Rejected: the printed total is stored and the agent is told to re-read.
- **A hook in the core that logs every order tool call**: the order tools differ by install and a
  placed order is not yet a charge. Rejected, as ADR-0142 section 3 says.
