# AGENTS.md: `paseka-toml-subset`

The strict TOML subset of ADR-0118 section 4.1 (ADR-0119): `parse` turns a text into the
top-level entries and the tables in file order, or one `Error` with its line and reason.

Read the root `AGENTS.md` first. Rules specific to this crate:

- The grammar is ADR-0118 section 4.1 and nothing more: `[table]` and `[[array]]` headers, bare
  keys of `[A-Za-z0-9_-]`, basic strings with the escapes `\t`, `\n`, `\"` and `\\`, unsigned
  decimal integers up to `i64::MAX`, `true` and `false`, arrays of strings or of integers that may
  span lines with comments and a trailing comma, `#` comments. Every other TOML form is an error
  naming its kind and line; a key twice in one table, a `[table]` twice, one name as both
  `[name]` and `[[name]]` or as a top-level key too are errors on the later line. Widening the
  grammar needs an ADR, since every user's files change meaning with it.
- It reads syntax only: which tables and keys a file may hold, their types and ranges are the
  user's checks. The empty array is `Value::Strs`.
- `parse` refuses floats; the users' own files are read with it.
- `parse_lenient` (ADR-0136 section 5) reads every TOML form for files of other programs (qb's
  gateway config in `paseka doctor`): quoted and dotted keys in headers and entries joined by `.`
  into one name, literal and multi-line strings and every escape as `Value::Str`, a decimal float
  outside an array as `Value::Float`; it reads to their end and skips, without an entry, values
  `Value` does not hold (inline tables, nested or mixed arrays, other integer forms, `inf`, `nan`,
  dates). It still refuses text that is no TOML with its line. Never read the users' own files with
  it, and add no `Value` variant for a skipped form.
- It is a library crate (class `"lib"`, ADR-0072): no dependency, no workspace crate, no binary;
  it reads no file, environment or `paseka.toml`, the caller hands it the text. Only the modules
  in `users` of its `Cargo.toml` may depend on it; a new user needs an ADR. `cargo xtask arch`
  enforces this.
- Check: `python3 -m ci.broad_check` from the repository root.
