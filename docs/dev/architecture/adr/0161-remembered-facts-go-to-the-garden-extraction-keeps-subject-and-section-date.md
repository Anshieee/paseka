# ADR-0161: Facts the owner asks to remember go to the garden; extraction keeps the subject and the section date

Status: accepted
Date: 2026-12-03
Affects: crates/engine
Amends: ADR-0020 (the memory guidance of the stable tier), ADR-0078 (section 3, the input and rules of stages a and c)
Relates to: ADR-0047 (garden tools), ADR-0138 (core prompts in a store), ADR-0140 (a seed in the install language)

## Context

The owner approved this hotfix on 2026-12-03 (msg 15915–15917). It answers ummanu issue
08445638bb5e8030e296, items b and c in part.

1. **"Remember" went to the wrong place.** A new install has a one-line SOUL, so the shipped
   guidance decides where a remembered fact goes.
   - `memory_guidance` is ported from the reference agent's memory guidance. It said "save durable
     facts using the memory tool".
   - The `memory` tool description (reference agent's memory tool) said "save proactively when
     the user states a ... personal detail".
   - `garden_propose` said "when the owner asks you to remember something".
   - With the guidance on its side, the memory tool won. Facts about the owner's life landed in
     MEMORY.md, which has a cap of about 3,500 characters and is injected every turn. They never
     reached the garden, the store that holds them with entities, dates and review.
2. **Stage a dropped the subject and the date.** Seed 9436 of the owner's garden came from a
   2026-10-19 section of a journal file about a contractor vacancy, "20 or 40 h/week ... part-time
   20 h is compatible with [the owner's employer]".
   - The import had already shortened it. Stage a then made fact f15654 from it, an `employer`
     fact about the owner, "works at [employer] on a part-time 20 h/week contract".
   - The fact was dated 2026-11-22, the file's date, not the section's date.
   - The model never saw the record's `source_ref`, which carries the dated section heading. It
     saw only the written date and the importer's `valid_from`, which is the file's date.

## Decision

1. **Where facts go.** The seed of `memory_guidance` now splits the two stores.
   - Facts about the owner's life go to the garden at once through `garden_propose`, one fact per
     call, naming its subject and date. This covers the owner himself, people, affairs, work,
     money, documents, places, events and dates, and in particular what the owner asks to
     remember.
   - MEMORY.md and USER.md keep only short working agreements about the assistant's conduct:
     style and conduct preferences, recurring corrections, the environment, tool quirks and
     conventions.
   - Without `garden_propose` (no garden configured), such facts still go to the memory tool.
   - The rest of the ported guidance stays: no task progress, declarative phrasing, procedures
     as skills.
   - The seed exists in both install languages, as with `background_work` (ADR-0140). The Russian
     text is the locale file `crates/engine/src/prompt/memory_guidance.ru.md`.
   - The descriptions of the `memory` tool (its WHEN, a new NOT HERE, and TARGETS) and of
     `garden_propose` say the same.
   - This is a deliberate deviation from the reference agent, which has no garden. Its memory
     guidance and memory tool description are kept word for word wherever they do not conflict
     with the garden.
2. **Rollout.** A changed seed follows the store's rule (ADR-0138). A host whose
   `memory_guidance` in force is still a seed version gets the new seed in force from its next
   new session. An owner's edit stays in force and is flagged as behind the new seed.
3. **The stage a input.**
   - Each seed line now carries the record's `source_ref`.
   - When the fragment after `#` starts with `YYYY-MM-DD`, the line also carries that date as
     `section_date`, a date before 1970 included. This is how an importer names the dated
     heading of a log.
   - A given `valid_from` later than the section date is left out of the line, because it is the
     date the file was saved.
   - In the proposal, a candidate without its own start takes the section date as `valid_from`,
     and `observed_at` is never later than the section date.
4. **Rules of stages a and c.**
   - **Subject.** A fact keeps the subject of the clause it comes from. A vacancy, offer, plan,
     option, comparison or "compatible with" remark is a fact about that thing, on its own entity.
     It is never a current-state fact or an attribute such as `employer` about the owner or about
     the thing it is compared with. Clauses about different subjects are not merged, and the
     owner is not made the subject of something the record does not attribute to him.
   - **Date (stage a).** A record dates from its section date, then from a date in its text or
     `source_ref`, and only then from its written date.

## Consequences

- "Remember" facts reach the garden on the same turn and get the night review. MEMORY.md stays
  small.
- Facts from append-only logs keep their section dates. A vacancy no longer becomes the owner's
  job.
- Not in this ADR (still open in issue 08445638bb5e8030e296):
  - the library as a night source;
  - recheck TTL for present-tense facts;
  - cross-entity judge hints;
  - the judge reading the quote.
- Tests:
  - `crates/engine/tests/core_prompts.rs`: both languages, and a store still on the old seed.
  - The unit tests of `tools/memory.rs` and `tools/garden.rs`, for the descriptions.
  - The unit tests of `night/extract.rs`.
  - `crates/engine/tests/night.rs`: the regression record of seed 9436 as the fixture
    `tests/fixtures/night/seed-9436.json`.
