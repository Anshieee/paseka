# AGENTS.md: `paseka-civil`

Proleptic Gregorian day counts (`days_from_civil`, `civil_from_days`, `weekday`, `month_len`)
and the local time of a time zone (`Zone`) read from its compiled zone file (`TZif`, RFC 8536)
with its POSIX `TZ` footer (ADR-0166).

Read the root `AGENTS.md` first. Rules specific to this crate:

- One reader for every user: a zone file is refused when its header counts overflow or the data
  block they describe does not fit; a footer that is no valid POSIX rule leaves the zone without
  a rule. Instants of the rule are computed in `i128`, so any `i64` Unix time has a local time.
- It is a library crate (class `"lib"`, ADR-0072): no dependency, no workspace crate, no binary;
  it reads no environment or `paseka.toml` and opens only the paths its caller hands it
  (`ZONEINFO_DIRS` is the default search path the caller passes to `Zone::named`; the host's
  `/etc/localtime` is the caller's to open with `Zone::from_file`). Only the modules in `users`
  of its `Cargo.toml` may depend on it; a new user needs an ADR. `cargo xtask arch` enforces this.
- `tests/zoneinfo.rs` compares the reader with Python's `zoneinfo` over the zone files in
  `tests/fixtures/zoneinfo/`, at every transition. `python3 ci/civil_zones.py` writes the files and
  the table together; never edit or update one without the other.
- Check: as the root `AGENTS.md`, "Commands", says.
