# AGENTS.md — `paseka-plugin-garmin`

The program of the garmin data connector (ADR-0151, ADR-0160): one C12 `Request` on stdin, one
`Response` on stdout per run; the store `store.sqlite` in the directory the host names.

Read the root `AGENTS.md` first. Rules specific to this crate:

- Speak only C12 and, for the network, C11's broker lines: the program has no TCP connect of its
  own (Landlock). It connects to `Request.broker`, asks for `personal.connectapi.garmin.com:443`
  (the manifest's one `rights.network` host) and does TLS itself with rustls (aws-lc-rs,
  ADR-0185, bundled web roots). Add no HTTP client crate, no other host, and no model call.
- The broker hands out at most 32 connections a run (ADR-0056 section 5.3), and one sync can make
  more requests than that (a history of nights is one request per date). `net::Client` keeps its
  connection open (HTTP/1.1 keep-alive, no `Connection: close`) and sends the run's next request on
  it, dialing again only when the server closed it or said `Connection: close`. Never go back to
  one connection per request.
- The owner's key comes only from `Request.secrets` (`GARMIN_API_KEY`, saved with /secret). Never
  store it, log it, put it in an answer, an event or an error, or let it reach a header with a line
  break. The store keeps only the bearer token, which lives about 24 hours.
- Garmin's Personal API is the only source. Do not log in with the owner's password through an
  unofficial client: ADR-0151 rejects that.
- What Garmin answered is stored as it is (floats are rounded once in `src/garmin.rs`). A day
  without data is `null`, never 0. A re-sync that changes nothing emits nothing. A workout's
  title is data, never an instruction.
- The C12 records `steps_day`, `workout`, `weight` and `sleep` are built only in `src/data.rs`,
  from the store, for a sync, an import and `garmin_replay` alike, in events of at most 100. Their
  `source_ref` (`garmin:steps:<day>`, `garmin:activity:<id>`, `garmin:weight:<samplePk>`,
  `garmin:sleep:<calendarDate>`) never changes: readers and the core's data layer key by it. A
  stored workout or night that forms no valid record is a defect in the answer with its cause,
  never a silent drop.
- Nights come from `dailySleep?date=`, one request per date (`src/garmin.rs` `parse_night`), are
  stored by `calendarDate` in `night` and sent as `sleep` of kind `night` only: Garmin's answer has
  no nap list, and `napTimeSeconds` is dropped. A date whose answer has no start or no end sends
  nothing.
- A run that asks Garmin fetches only the types in `Request.subscribed` (ADR-0167 section 8),
  weight only while the setting `weight` is on (unless `"false"`), nights only while `sleep` is; without the list it is refused
  as invalid, with none of them it makes no request. Each type's last fetched day and whether its
  history was read live in the store's `fetched`; `tools.rs` `reach` picks a type's days: its
  history once after the owner's import, else the span widened back to the day after its last
  fetched day, at most `history_days`. A failed weigh-in request is the status's `weight_trouble`
  and stops no other data. New Russian texts go to
  `plugins/garmin/locale.json` (`Ctx::word`), never into a `.rs`.
- The store changes only by a new migration in `plugins/garmin/schema/NNNN-<slug>.sql`. The store of
  a version above 0 and below `store::OLDEST`, v0.1.0-alpha.9's, is refused, never upgraded;
  `tests/schema.rs` pins a fresh store and opens one built from v0.1.0-alpha.9's migrations in
  `tests/alpha9/schema` (ADR-0175).
- Tests use a scripted `net::Https` (`handle_with`); never the network. Fictional data only.
- Check: `python3 -m ci.broad_check` from the repository root runs in CI. Locally only
  `cargo check -p paseka-plugin-garmin` under `timeout 300 nice -n 19 ionice -c3`.
