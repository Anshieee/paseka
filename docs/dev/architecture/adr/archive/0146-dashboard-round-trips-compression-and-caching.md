# ADR-0146: Fewer round trips, compressed answers and immutable files for the dashboard

Status: accepted, archived: `crates/api/AGENTS.md` and ADR-0130 section 4
Date: 2026-12-01
Affects: crates/api, dep:miniz_oxide, Cargo.lock, docs/dev/architecture/adr/0130-paseka-api-and-the-web-client.md
Amended by: ADR-0196 (point 3: the embedded files are deflated at build time)
Relates to: ADR-0130 (paseka-api and the web client), ADR-0145 (the hive's reader), ADR-0060 (`miniz_oxide` in the archive)

## Context

The performance audit of the dashboard (2026-12-01) measured that each request through the
owner's tunnel (Tailscale Funnel) costs 90 to 100 ms from the host itself, and more from a phone.
A cold load made four to five sequential round trips: the HTML, five files, `session`, then
`settings` and `plugins`, then the page's data. The "Nutrition" tab added two more: its view spec,
then 11 tool calls, 8 of them the same `nutrition_day`. The files went uncompressed (185 KB
instead of about 48 KB) and were revalidated on every load (`Cache-Control: no-cache`), and every
answer closed its connection. The owner approved item P1 of the audit on 2026-12-01.

## Decision

1. **One bootstrap.** `GET /api/bootstrap` gives `session`, `settings` and `plugins` (or
   `plugins_refusal` with its status) in one answer. The client sends it without `lang` when the
   browser has no language chosen, so the install's language applies, and asks the page's own
   data (Home, the board, a card, a plugin's view spec, Models) at the same moment instead of
   after it. A tab change asks the page's data beside the shell's `settings` and `plugins`.
2. **One request per view drawing.** `POST /api/plugins/<p>/calls` with `{"calls": [{"tool",
   "args"}, ...]}` (1 to 32) passes each call to the host as `call/<tool>` would, in order, and
   answers `{"results": [{"status", "body"}]}`, each as that endpoint would have answered it.
   The daemon substitutes nothing and keeps no answer, as before. The client gathers the reading
   calls one drawing of a view makes, asks identical ones (same tool and arguments) once and
   sends them as one request per plugin. A plugin's view spec is kept in the page's memory until
   a plugin is turned on or off. "Nutrition": one request instead of 11.
3. **Compression.** `miniz_oxide` (already the archive's, ADR-0060; MIT/Apache-2.0/Zlib, no
   unsafe in its deflate) compresses into the gzip frame of RFC 1952 (`src/gzip.rs`, its CRC-32
   written here). The embedded files are stored as deflate streams made at build time at
   level 9 (ADR-0196), `index.html` deflated again with its version links once per daemon life; a
   JSON answer of 1 KiB or more is compressed at level 3 per request. Both go only to a client whose
   `Accept-Encoding` takes gzip, with `Vary: Accept-Encoding`; the compressed file has its own
   ETag (`"…-gz"`).
4. **Immutable files.** `index.html` names every other file with `?v=<version>`, the first 12
   hex digits of a sha256 over all embedded files (also in `data-v` of `<html>`). A theme the
   client switches to is linked without it and revalidated, so no DOM text becomes a URL. A file asked for with this build's version is answered with
   `Cache-Control: public, max-age=31536000, immutable`; the index, and a file without the version
   or with another one, stay `no-cache` with their ETag. A new build changes the version, so the
   next index names new URLs.
5. **Keep-alive.** An HTTP/1.1 connection without `Connection: close` stays open after its
   answer for up to 100 requests, idle at most 5 s, while fewer than 6 of the 8 connections are
   being served; above that, each answer closes its connection, so idle ones never hold the last
   threads. Bytes after a request's body are the next request (`http::read_next`).

## Consequences

- A cold load: the HTML, the files, then the bootstrap together with the page's data, so two
  round trips after the files (four to five before). A warm load asks only for the index
  (304) and the API, without revalidating the five files. Measured in a browser on loopback, no
  file goes over the network on a reload.
- The files are about four times smaller on the wire; the board and a card three to six times.
- The daemon's binary gains `miniz_oxide`'s deflate (tens of KiB); the embedded files are only
  in their compressed form.
- The owner's gate in front of the daemon opens one connection per request, so keep-alive pays
  off only for a front that reuses its connections; it costs nothing to the gate.
