# ADR-0190: The important days: the garden's dated facts on the shared calendar

Status: accepted
Date: 2026-12-17
Affects: contract:C7, crates/garden, crates/core, crates/api
Relates to: ADR-0187 (the plugins' days and the shared calendar, whose section 5 leaves the
`important` layer to "a plugin or the core"), ADR-0043 (the garden's valid time), ADR-0047 (the
garden's socket), ADR-0078 (the night's extraction, which writes a date its source gives as
00:00 UTC of the day)

## Context

The shared calendar of ADR-0187 has a row "important days" (issue #966, mockup A), and its
section 5 gives the row to the layer `important` of the plugins' days, to be answered "once a
plugin or the core answers them". Nothing did: the row stayed empty on the owner's calendar.

The important days are in the garden already. The night's extraction writes a fact of an `event`
entity (a flight, a party, a deadline, a release) with `valid_from` set to the date its source
gave, as 00:00 UTC of that day, and a fact without a given date with `valid_from` at the moment
it was observed (`crates/engine/src/night/extract.rs`). A person's `birthday` is a single-valued
attribute whose `valid_from` is the date of birth when the source gave one. So a fact falls on a
day exactly when its `valid_from` is a midnight in UTC. The garden had no method to list them by
date: `search` ranks by words and meaning, never by valid time. And no plugin may read the
garden (a plugin's `rights.garden` names only the fact kinds it may propose).

## Decision

1. **C7 `dated` (0.23.0, additive).** `{from, to}`, days `YYYY-MM-DD`, at most 62, answers
   `{items, truncated?}`: per day, then birthdays before events, then by name, at most 500. An
   item is `day`, `kind` (`event` or `birthday`), `entity`, `name`, `fact`, `text` and, of a
   birthday, the `year` of its date. An event is a current fact of an `event` entity whose
   `valid_from` is a UTC midnight inside the range and after the fact's `observed_at`: its source
   named the day ahead of it, as a meeting, a deadline, a party or a release is announced. The
   night also dates what a record says happened on the record's own day; those facts are the
   day's log, which the day summary tells (ADR-0188), not its important days, and on the
   reference host they were most of the dated events (up to 83 a day against at most 21 named
   ahead). An event is listed once per entity and day, by its earliest fact.
   A birthday counts only when its `valid_from` is before its `observed_at` (a birthday told
   without a date starts at the moment it was told). An item's `text` is cut to 240 characters. A birthday is a current `birthday` fact of a `person` given as a date, listed on
   each anniversary inside the range and never before the year of the date; 29 February falls on
   28 February of a common year. A secret, superseded, expired or merged-away fact is never
   listed. The method only reads, and like every method but `search` and `pointers` it is the
   owner's. `paseka-garden serve` answers it from its read connection.
2. **The core answers the layer.** The plugin host's `days` (ADR-0187 section 2) reads the new
   optional setting `garden.socket` (the key the engine already reads); when it is set, the host
   asks the garden's `dated` for the same range at the same time as it runs the plugins'
   `[days]` tools, and appends its own entry `garden` to the answer, marked `core: true` (a
   field of the client socket's `DaysEntry`, not of a contract): one layer `important`, labelled
   in the asked language, one cell per day. A day with items is `open` (an important day is
   never judged), its `value` the count, its `lines` the first three names (a birthday's name
   followed by a cake), its `text` the first name with `+N` for the others, each within C12's
   bounds; a day without any is `no_data`. A failed call is the entry's refusal, `unavailable`,
   and one line on stderr; the plugins' entries do not wait for it beyond their own deadline. The
   core is a C7 client from now on, of this one read-only method.
3. **The dashboard** draws the entry with no change of its calendar but one: an entry marked
   `core` has no plugin tab, so the day page gives its records no link into a plugin. Apart from
   the entry, a cell of a mark row (`goals`, `important`) that its source judged `met` or
   `missed` keeps its green or amber in the week and the month instead of the mark's colour,
   as ADR-0187 colours every judged day. The layer
   fills the "important days" row of the week, the ★ words of the month grid and the day page.

## Consequences

- Every event the night extracts with a date named ahead of it, and every birthday given as a
  date, appears on the owner's calendar the morning after it is written, with no new store and
  nothing for the owner to enter. An event first heard of on its own day or later does not.
- Facts written with a date their source gave but about a day that is not important to the owner
  (a release date in a chat, a slot at a bank) show too: the layer lists what the garden holds as
  dated, and no model judges importance. A ranking or a filter is a later decision.
- `paseka-plugins` connects to the garden's socket, under the runtime directory its unit may
  already write; an install without a garden (`garden.socket` unset) answers no such entry, and
  the dashboard keeps the empty row.
