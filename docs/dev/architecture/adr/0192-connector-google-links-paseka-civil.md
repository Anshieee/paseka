# ADR-0192: paseka-connector-google links paseka-civil for Calendar's RFC 3339 times

Status: accepted
Date: 2026-12-17
Affects: crates/connector-google, crates/civil, dep:paseka-civil
Relates to: ADR-0191 (the Google source connectors, section 13 the Calendar connector),
ADR-0072 (library crates and their users)

## Context

`paseka-connector-calendar` reads each event's `updated`, an RFC 3339 time, into the item's `at`,
and starts a full listing at `timeMin`, the RFC 3339 time 30 days before the run (ADR-0191
section 13). Both need the proleptic Gregorian day count of a date and its inverse. The library
crate `paseka-civil` holds them (`days_from_civil`, `civil_from_days`, `month_len`), and a module
may link a library only when the library lists it among its `users` (ADR-0072).

## Decision

`paseka-connector-google` depends on `paseka-civil` by path, and `paseka-civil` lists
`paseka-connector-google` in its `users`. The connector parses and writes the RFC 3339 times
itself on those day counts; it uses no time zone of `paseka-civil`, since Calendar's times carry
their offset and `timeMin` is written in UTC.

## Consequences

- The day counts have one implementation for the connector and the modules that already link
  `paseka-civil`; no copy goes into `connector-google`.
- `paseka-civil` links no workspace crate and has no dependency, so the connector's binaries gain
  only the few functions they call, within the 768 KiB rows of ADR-0191 section 10.
