# ADR-0130: `paseka-api` and the web client

Status: accepted
Date: 2026-11-30
Affects: crates/api, crates/channels, bin:paseka-api, dep:paseka-contracts, dep:serde_json, dep:sha2, contract:C9, contract:C4, contract:C4G, contract:C6, contract:C7, contract:C12, Cargo.toml, Cargo.lock, docs/dev/architecture/module-map.md, AGENTS.md, deploy/systemd, deploy/install.sh, deploy/bootstrap.sh, ci/release.sh, ci/budgets.sh, ci/api_budget.py, ci/install_run.py, ci/bootstrap_run.py, .github/workflows/ci.yml, README.md
Amended by: ADR-0196 (section 5: the client's files live in `crates/dashboard`, deflated at build time); ADR-0177 (section 1: the plugin prompt ops are removed, so `/api/prompts` and the plugin prompt list and editor of Settings > Advanced are gone; the core prompts' routes `/api/core-prompts` of ADR-0138 stay).
Relates to: ADR-0126 (product plugins; this is its phase 2 for the web, sections 5, 7 and 13.2), ADR-0125 (the `ops.dashboard-plugins` line and `.prompt-edit`), ADR-0129 (C12 and the host `paseka-plugins`, whose client socket this daemon speaks), ADR-0071 (the hand-written HTTP of `paseka-hive-mcp`), ADR-0042 and ADR-0103 (user units and their class slices), ADR-0053 and ADR-0091 (budgets and the `lite` profile)

## Context

ADR-0126 section 5 gives the clients one HTTP backend, `paseka-api`, that holds no plugin logic:
it checks the owner's session and passes the core's and the plugins' operations through. Section
7 gives the clients a fixed set of view components. The owner's dashboard
decisions (2026-11-30) fix the pages: Home (done, waiting, next), Plugins (a toggle per
plugin, "the data stays"), Settings, Advanced (prompts with the verbatim warning
`CHANGE AT YOUR OWN RISK QUALITY MAY DEGRADE`, whose Russian is `WARNING` in `i18n.js`, a diff with
the factory text, "restore factory", "check after edit"), and nothing about tariffs, prices or payments.

The host `paseka-plugins` (ADR-0129) serves the plugins to clients on a Unix socket: one JSON
request, one JSON answer, `op` one of `plugins`, `toggle`, `view`, `call`, `settings`,
`settings_set`, `prompts`, `prompt`, `prompt_set`, `prompt_restore`, `waiting` (C12
`ClientRequest` / `ClientResponse`).

## Decision

### 1. The crate

- New crate `crates/api`, package and binary `paseka-api`, class 2, contracts C9 and C12. It
  depends on `paseka-contracts` (the C9 decoder, the C12 client types), `serde_json` and `sha2`,
  all three already in `Cargo.lock`. No HTTP framework, no async runtime, no TLS: the HTTP/1.1
  of one connection is the 230 lines of `paseka-hive-mcp` (ADR-0071) adapted, one thread per
  connection, at most 8 at once, `Connection: close`. TLS and a public name are a reverse
  proxy's job (section 4).
- Commands: `paseka-api serve [--config PATH]` (the daemon), `paseka-api login [--config PATH]`
  (prints a one-time login link, section 3), `paseka-api --version`. Exit 2 for a refused
  command line or config, 1 when the address cannot be bound.
- The daemon is idle between requests: it blocks in `accept`, holds no timer and no cache
  (0 wake-ups idle).

### 2. Configuration (C9)

A new table `[api]`:

| Key | Meaning |
|---|---|
| `api.listen` | the TCP address, default `127.0.0.1:8760`; any address may be set, a non-loopback one is the owner's choice |
| `api.url` | the address the owner opens, the base of the login link and the one other `Host` and `Origin` the daemon accepts besides `listen` (for a reverse proxy); default `http://<api.listen>` |

The plugin host's socket is `plugins.socket` of ADR-0129 (default
`$XDG_RUNTIME_DIR/paseka/plugins.sock`). The session state lives in
`$PASEKA_API_STATE`, which the unit sets to its `StateDirectory` `%S/paseka/api`, else in
`$XDG_STATE_HOME/paseka/api` (`$HOME/.local/state/paseka/api`), the same directory for the unit
and for `paseka-api login` run by the account. The core settings the dashboard shows are
`engine.language`, `engine.timezone` and `engine.day_start`, read from `paseka.toml` at start
(a restart shows a change); the core has no write path for them yet, so the dashboard shows them read-only.

### 3. Sessions: a one-time login link

- `paseka-api login`, run by the account, draws 32 bytes from `/dev/urandom`, writes the file
  `<state>/logins/<sha256 of the token>` (mode 0600) holding its expiry, ten minutes on, and
  prints `<api.url>/#/login/<token>`. The token is in the fragment, which a browser never sends
  and a link preview never fetches, so a messenger's preview cannot use it up.
- The client posts the token to `POST /api/login`. The daemon removes the login file; only the
  request whose removal succeeds and finds the expiry ahead gets a session, so a token works once
  and an expired one never. It then draws a session token, writes
  `<state>/sessions/<sha256>` with the session's expiry (30 days) and answers with
  `Set-Cookie: paseka_session=<token>; Path=/; HttpOnly; SameSite=Strict; Max-Age=2592000`
  (and `Secure` when `api.url` is `https`). `POST /api/logout` removes the session file.
- Every `/api/` request but `login` needs a live session: else `401`. A request that changes
  anything must be `application/json` and, when it carries `Origin`, come from `api.url` or the
  listen address; every request's `Host` must be one of those (a rebinding name gets `403`).
- Only hashes are stored; the state directory is 0700. Expired login and session files are
  removed when the next login or session is made.
- The Mini App's signed init data (ADR-0126 section 5) is phase 3 and not here. The bot's
  `/dashboard` gives the same one-time link (section 12, amendment of 2026-12-08).

### 4. What the API exposes

All under `/api/`, JSON in and out; `lang` is `ru` or `en`, default `engine.language`.

| Method and path | Host `op` or source |
|---|---|
| `POST /api/login`, `POST /api/logout` | section 3 |
| `GET /api/bootstrap` | `session`, `settings` and the host's `plugins` (or `plugins_refusal` with its status) in one answer (ADR-0146) |
| `GET /api/session` | the install language, `api.url`, the build identity, whether the prompt check exists (`false`, section 6), whether the agents' board exists (`board`, section 8) |
| `GET /api/home` | `waiting` of the host, each entry with `created_local`; `today`; `done` and `next` from the hive's board (section 8), else `null` with a reason |
| `GET /api/board` | the hive's board in five columns (section 8) |
| `GET /api/board/card/<id>` | one card of the board from the inside, read only: the hive's `inspect <id> --json --no-github` and `file <id> REPORT.md` (section 8) |
| `GET /api/models`, `PUT /api/models/routes/<alias>` | qb's routes, ladders and logins, and the switch of one route (section 9) |
| `GET /api/goals`, `GET /api/goals/<id>` | `aims_heads` with the query's `state` when given, `aim_get` (ADR-0189 section 3); an `<id>` that is not a positive whole number is `404` `not_found` without asking the host |
| `POST /api/goals/<id>/state` | `aim_state`, the body `{"state": "done" \| "rejected", "reason"?}` |
| `POST /api/goals/<id>/edit` | `aim_edit`, the body exactly one of `gist`, `due` and `next_step` (`{text, owner}`), and `reason`?; `due` and `next_step` may be `null` for none. The cause of both changes is the actor `owner`, with a fixed reason when the body gives none; any other body is `400` `invalid` without asking the host |
| `GET /api/people` | the garden's C7 `people` with the query's `q`, `limit` and `offset` when given |
| `GET /api/people/<id>` | C7 `person`, the owner's own card included |
| `GET /api/people/<id>/facts` | C7 `person_facts` with the query's `part` (`current`, `past` or `upcoming`), and `limit` and `offset` when given |
| `POST /api/people/<id>/important` | C7 `person_important`, the body exactly `{"important": true \| false}` |
| `GET /api/plugins` | `plugins` |
| `POST /api/plugins/<name>/toggle` | `toggle` |
| `GET /api/plugins/<name>/view/<web\|card>` | `view` |
| `POST /api/plugins/<name>/call/<tool>` | `call`, the body the tool's `args` |
| `POST /api/plugins/<name>/calls` | `call` for each of 1 to 32 `{tool, args}` in order, `{"results": [{status, body}]}` as each `call/<tool>` would answer (ADR-0146) |
| `GET`, `POST /api/plugins/<name>/settings` | `settings`, `settings_set` |
| `GET /api/settings` | `engine.language`, `engine.timezone`, `engine.day_start`, read-only, `today`, and `server`: the host name of `/proc/sys/kernel/hostname` and `api.url` |
| `GET /api/prompts`, `GET`, `PUT /api/prompts/<plugin>/<id>`, `POST .../restore` | `prompts`, `prompt`, `prompt_set`, `prompt_restore`. Removed by ADR-0177 section 1; the core prompts' `/api/core-prompts` routes of ADR-0138 stay. |

- A host answer `ok` becomes `200` with its `result` unchanged. A refusal becomes
  `{"refusal": {code, message}}` with `404` (`unknown_plugin`, `unknown_tool`, `not_found`), `409` (`off`),
  `403` (`face`), `400` (`invalid`), `503` (`unavailable`), `502` (`internal`). The host not
  answering is `503` `unavailable`. The client shows each refusal as such: `off` is the
  "turned off, data kept" screen, not an error page.
- The people are asked at the garden's C7 socket `garden.socket`, one request per connection as at
  the engine's C6 socket, the garden's uid checked against the daemon's own. `<id>` is the entity's
  id, percent-encoded. An answer is checked against C7 and passed on unchanged. A refusal keeps the
  garden's code and message: `not_found` is `404`, `invalid_request` `400`, `busy` `503`, any other
  code `502`. Without `garden.socket` every route is `404` `not_configured`; a garden that does not
  answer or runs as another uid is `503` `unavailable`, an answer that is not C7 `502` `internal`.
  Without asking the garden, a `limit` or `offset` that is no whole number, a `q` that does not
  decode to UTF-8, a missing or unknown `part` and any other body are `400` `invalid`, an `<id>`
  that is empty or does not decode `404` `not_found`.
- "Done today" and "next" come from the hive's board when `[hive_mcp]` names the hive (section
  8). Without a hive `GET /api/home` says so (`"done": null, "done_reason": "not_available"`)
  and the page leaves the block out instead of an empty list that would read as "nothing done";
  a hive that cannot be read now is `"unavailable"` and the page says so in plain words.
- The daemon computes nothing a plugin computes. It substitutes no argument (the client
  replaces `$day` and `$today`) and caches no answer.
- Days and times are the install's, never the browser's: the owner's day and a plugin's times
  are in `engine.timezone` (else the zone of `/etc/localtime`, else UTC, as the plugin host
  chooses) shifted by `engine.day_start`. The daemon reads that zone with a copy of the host's
  `TZif` reader (modules share no code, ADR-0001) and answers the logical day as `today`, which
  the client uses for `$today` and the first `$day`, and a waiting question's `created_at` also
  as `created_local` (`YYYY-MM-DD HH:MM`). The client shows a time only from such local text
  (a meal's `local_at`) and converts no Unix time into a date or time; a browser in another
  zone shows the same `12:19` the program stored.

### 5. The web client

- Vanilla JS and CSS, no build step, no npm dependency, no CDN, no web font: `index.html`,
  `app.js` (pages and routing), `views.js` (the component renderers), `calendar.js` (ADR-0187),
  `i18n.js`, `base.css` and `icon.svg`, under `crates/dashboard/src/web/`,
  embedded as deflate streams made at build time (ADR-0196) and served with their sha256 as a
  strong `ETag`,
  `Cache-Control: no-cache` and a `Content-Security-Policy` of `default-src 'self'` (no inline
  script, no inline style attribute set by markup, no frame ancestors).
- The sections are on top: Today (`#/`) with the count of what waits, Goals, Agents,
  Plugins and Settings.
  The calendar is linked from Today, the page of each plugin that is on, developer ones included,
  from Plugins.
- Hash routing: `#/` Today, `#/goals`, `#/calendar` and `#/day/<day>` (ADR-0187), `#/agents`, `#/board` (section 8), `#/functions` (Plugins), `#/tab/<plugin>`, `#/settings`, `#/settings/plugins` and `#/settings/plugins/<plugin>` (section 10), `#/settings/models` (section 9), `#/settings/secretary`
  and `#/settings/secretary/<plugin>/<id>` (section 6; the former `#/advanced` paths redirect there), `#/login/<token>`.
- Goals (`#/goals`, ADR-0189) shows the live goals in columns by the owner of the next step (`owner`, `agent`,
  `third_party`, none), those in `looks_done` in a group that asks to confirm, and `done` and `rejected` behind a
  switch. It asks one list per state, so closed goals never push live ones over the list's bound, and the closed
  states only once the switch is on. A goal opens in place from `GET /api/goals/<id>`; its journal has no times, since
  the answer gives only Unix ones (section 4). After each `state` or `edit` request, whatever its outcome, the page
  reads the goal again and shows that answer; until then the goal's controls are locked. A list with `cut` says that
  older goals are not shown, and a failed read is shown as such with a retry, never as an empty list.
- A plugin tab is rendered only from its `views/web.json` spec through one renderer per C12
  component (`stat`, `ledger`, `matrix`, `series`, `list`, `waiting`, `form`, `catalogue`,
  `settings`); there is no page written for one plugin. `stat` shows a dash for `null`
  (the word "unknown" only as its title), never `0`, and no state line for state `unknown`
  (the owner, 2026-12-01: the word was shown twice on an empty day). An unknown component type renders a line naming it, so a newer C12 does not break
  the page.
- The look is one, dark and dense: `base.css` holds it, with its colours as custom properties of
  `:root`. There is no theme setting and no light mode. Text has a contrast of at least 4.5:1 (large
  text 3:1), keyboard focus is visible on every control, and no page scrolls sideways: a wide table
  scrolls inside its own box. UI strings are Russian and English, the install language by default,
  switchable on the Settings page for this browser.
- The layout works from 360 px. Nothing in it names a tariff, a price or a payment; the
  "server" part shows only live facts of this install (host name, address, version) and no
  general text.
- One screen (the owner, 2026-11-30): a page fits one screen and long lists fold; only a page
  that is itself a list scrolls. A plugin tab puts its `stat`s in one row and the other
  components in two columns on a screen 1000 px or wider (`waiting`, `ledger`, `list`, `form`
  in the first, the rest in the second, by component type, never by plugin); every block but a
  stat folds under its title, `form`, `series` and `catalogue` start folded, and
  the browser remembers each block's state; a `ledger` shows its last three records, each on
  one line until opened, and a "show more" button; a `series` draws its metrics as small charts
  side by side. A plugin's form is on its own page of Settings (section 10), and the agents'
  board scrolls inside its columns, not the page. The measure is a
  1440×900 screen.
  An `enum` setting with a single option is not shown: it is no choice (the owner, remark 7).

### 6. Prompts

The owner (2026-12-01, remark 13): the Advanced page is not a top tab; it is the sub-tab
Settings → "the assistant's settings" (`#/settings/secretary`), beside
General, Plugins and Models, with the same warning verbatim at its top. An old `#/advanced` link
is replaced by its `#/settings/secretary` path.

The Advanced page lists the host's prompts, shows the edit form behind the warning verbatim, a
line diff of the text against the factory text (computed in the client: it is presentation, not
plugin logic), "restore factory" (`prompt_restore`) and "check after edit". The eval runner of
ADR-0125 `.prompt-edit` does not exist yet and the host offers no op for it, so the button says
that the check is not available yet; it becomes live when the host gains the op. ADR-0177
section 1 removes the plugin prompts from this page; it keeps the core prompts of ADR-0138.

### 7. Install and budgets

- `paseka-api` is released with the other static musl binaries (`ci/release.sh`, `SHA256SUMS`),
  installed by `deploy/install.sh` with the user unit `paseka-api.service` in `paseka.slice`
  (the owner's interactive class, ADR-0103), and enabled by `deploy/bootstrap.sh` in both
  profiles. The unit writes only `%S/paseka/api`.
- Budgets (`ci/budgets.sh`, `ci/api_budget.py` on a fake host socket): static binary at most
  1.5 MiB with the client's files (about 100 KiB of them); VmHWM of `serve` after 200 requests,
  among them tool answers of 256 KiB, at most 2,304 kB; median spawn to the ready
  line at most 10 ms; 0 voluntary context switches in 10 s idle. A daemon of this size fits the
  `lite` profile's 4 GiB beside the others (ADR-0091).

### 8. The agents' board (amendment, 2026-11-30)

The owner retires the old personal dashboard for this one, so its board of the hive's cards
moves here, as the section Agents (ADR-0187).

- Source: the hive's own CLI `board --json` (`hive-py`, `api.board`), run as
  `hive_mcp.hive_command board --json` with `HIVE_CONFIG=hive_mcp.hive_config`, the two C9 keys
  `paseka-hive-mcp` reads, so no new key: one argv vector, never a shell, the environment
  cleared to `PATH`, `HOME`, `LANG` and `XDG_RUNTIME_DIR`, killed after 20 s, stdout read up
  to 4 MiB. The daemon reads; it never creates, steers or cancels a card. One run at a time; a
  snapshot serves 15 s, so a page that refreshes every 30 s and Home together run the CLI at
  most four times a minute. A snapshot older than 15 s but younger than 10 minutes is answered
  at once while one background run refreshes it (`refreshing: true` in `/api/board`, and the
  board page asks again 2 s later); only an older one, or none, waits for the run, so a
  failing CLI still shows as `503`. The CLI takes 0.3 s on an idle host and seconds on a busy
  one, and the page waited for it on nearly every open and refresh (amendment of 2026-11-30).
  Superseded in part by ADR-0145 (2026-12-01): the daemon reads through the hive's long-lived
  reader `hive_mcp.hive_command reader` and the CLI only while the hive has none; once there is
  a snapshot every request is answered from it at once however old it is, with its age. Without `[hive_mcp]` there is no board (`/api/board` is `404`
  `not_configured`, `session.board` is `false`, the tab is not shown).
- Columns: the hive decides where a card stands; the daemon only splits the hive's
  `in_progress` by state (`check` and `review` are "checking", the rest "in progress") and its
  `waiting` by cause (`queue` is "queued", every other cause "waiting"), keeps the hive's order,
  and keeps the newest 40 of `done` (the hive's two days). A card carries its title, state,
  step, round and parent, how long it has been in its column (`for_s`, from `waiting_since` or
  the last update), what it waits for (the hive's cause, reason, the cards it waits on and the
  time of a hold or retry, a hold more than a year ahead shown as open-ended), and for a done
  card when it finished and how long it took. Every time is the install's wall time
  (`*_local`), so the client converts no epoch (section 4).
- A card opens (amendment of 2026-12-01, the owner's remark 14: in the old dashboard a card
  opened, here it did not). Its title on the board links to `#/board/<id>`, a page that shows
  what the card is and where it stands, read only: its state, step, round, how long it has gone,
  what it waits for (the hive's cause and reason, the cards it waits on, its place in the queue,
  a hold or a retry), its epic, children and the cards it waits on or that wait on it, its goal
  and the judge's criteria, what its working heads do now (model, how long, the command or pull
  request they wait on, their last actions), every round newest first with its runs (role,
  model and effort, start and end, outcome, the first line of the run's report, an error), its
  gate (passed or not, its output), the judge's verdict and reason and the round's verdict, the
  judge's last remark, the steers, and the report: `REPORT.md` of the card's workspace up to
  64 KiB, else the last report a run left in the hive. `GET /api/board/card/<id>` takes an id of
  `h_` and 4 to 32 lowercase hex digits (anything else is `404` `unknown_card` without a run)
  and runs, with the same argv, environment, 20 s and 4 MiB as the board, the hive's CLI
  `inspect <id> --json --no-github` (the source of the hive's own `hive_inspect`, which masks
  credentials and asks no `gh`) and `file <id> REPORT.md --limit 65536` (`hive_file`), one card
  read at a time and none cached; a card the hive does not know is `404` `unknown_card`, a CLI
  that fails `503` `unavailable`. The answer is built field by field: no prompt, process id,
  unit, workspace path or token count leaves the daemon, long texts are cut with a mark, and
  every time is the install's wall time. It never creates, steers, cancels or resolves a card.
- Home: "done today" is the owner's cards (not the hive's `system` or `series_run` ones) the
  board's `done` finished on the owner's logical day, newest first; "next" is the owner's cards
  the hive holds until a time within 14 days and, from the board's `series` list, the next start
  within 14 days of each plugin's schedule (`source` `plugin:<name>`) and each reminder series
  (amendment of 2026-11-30, card h_dbaee5f5), soonest first. At most 12 each.
- The unit's `MemoryMax` grows from 64 MiB to 128 MiB for the CLI's interpreter, which runs in
  the unit's cgroup; a hive whose SQLite store needs its directory writable for a reader names
  it in a drop-in `ReadWritePaths=`, as `paseka-hive-mcp.service` does. The budgets of
  section 7 run with a fake of the hive's CLI and do not change; they check that the idle daemon
  has no child process (2026-12-24).

### 9. Models and subscriptions (amendment, 2026-11-30)

The owner wants to see and switch which model and effort each job runs on, and which
subscriptions and keys are connected with their state and limits, keys by name only. qb owns all
of it; the dashboard reads and edits it only through qb's wire, and the crate gains the contracts
C4G (the gateway) and C4 (qbd), both already vendored at the pin.

- Source, with `qb.socket` set (the engine's key; without it `/api/models` is `404`
  `not_configured`, `session.models` is `false` and the page is not shown): the gateway's
  `GET /v1/model/config/routes` (the `[[routes]]` items and which logins are `api_key` ones),
  `GET /v1/model/routes` (each route's state), `GET /v1/model/ladder?role=` of each role a ladder
  route names (its steps and candidates, model and effort) and `GET /v1/model/spend`; with
  `api.qbd_bearer_file`, qbd's `GET /v1/state` and `GET /v1/roles` at `api.qbd_socket` (default
  `/run/qb/qb.sock`) with that bearer, for each login's status and windows and for every step of a
  role's ladder: the gateway's ladder answer holds only the steps a route names, so without qbd's
  roles a route moved off a step could not be moved back. The config routes need the gateway's own
  uid, which the dashboard shares on a one-account install; another account gets the states
  only, read-only. One request reads a handful of answers (one ladder per role), each within 10 s and 2 MiB; nothing is
  cached and no timer runs.
- `GET /api/models` answers the routes in the config's order with what the install uses each
  for (the route keys `engine.default_route`, `engine.compression.route`,
  `engine.no_ask_guard.route`, `night.route`, `feedback.bug_route`), its kind (`pin`, `ladder`,
  `chain`), model and effort or ladder step, the models a pin may switch to (those the gateway's
  routes and ladders name for the pin's vendor), and its state; the ladders; the logins by name
  with `subscription` or `key`, status, each window's used share and reset as the install's wall
  time, and a capped key's used share of its month. It answers names, models, efforts, states,
  shares and times only: never a credential path, a key, a token, a bearer or an amount of
  money (section 5's rule on prices), whatever extra field qb's answers carry.
- Superseded by section 11 (2026-12-01): the page no longer switches a route of qb, and
  `PUT /api/models/routes/<alias>` is gone. As first built, it took `{"sha256": <the page's>,
  "model", "effort"}` (a pin) or `{"sha256", "step"}` (a ladder route) and switched one route as
  qb's own config edit: the daemon
  reads the config again, refuses `409` `changed` when its hash is not the page's, checks the
  model against the pin's vendor's models, the effort against C4G's efforts and the step against
  the role's steps (the gateway's and qbd's) (`400` `invalid`), and sends `PUT /v1/model/config/routes` with every item
  unchanged but that one and `If-Match` of the read; qb validates, backs the file up, writes it
  and reloads (qb's `412` is `409` `changed`, its `400` is `400` `refused` with its words). A chain
  route and a ladder's candidates (qbd's roles) are not switched here. The daemon never writes a
  file of qb and logs no body.
- `api.models_edit = false` (default `true`) makes the page read-only: the switch is `403`
  `read_only` before it is asked (section 11: the engine, no longer qb).
- The page is a sub-tab of Settings, `#/settings/models`, one screen: the routes the install
  uses first, the rest folded; the logins with a bar per window.

### 10. Settings in one place (amendment, 2026-11-30)

The owner (remark 9): a plugin's settings were drawn twice, on its tab (the view's `settings`
component) and on the Settings page, and every new plugin would repeat it. As in an editor's
settings, they now have one place.

- Settings has sub-tabs: General (`#/settings`: this browser's language and calendar week, time, server, session), Plugins
  (`#/settings/plugins`) and, with qb, Models and subscriptions (section 9).
- Plugins lists every installed plugin, product first, developer ones apart, each with its
  switch (`toggle`, the same as on the Plugins page) and a link to its page. `#/settings/plugins/<plugin>`
  is the only page that draws the plugin's form (C12 `settings` and `settings_set`, from the
  manifest's `[[setting]]`), unfolded, with the plugin's switch; a plugin that is off keeps its
  settings and the page says they act once it is on.
- A plugin tab draws no form: its head has a gear "Settings" linking to that page when the
  plugin has settings. A view's `settings` component of the tab's own plugin is not drawn; one
  naming another plugin is a link to that plugin's page. C12 is unchanged; a plugin's view may
  keep the component.
- One search field on every Settings page searches all settings at once: the general ones (by
  their section, name and the words of their values, in the client's language), the plugins by
  name, and every plugin setting by its label, key, unit and options. A hit of a plugin setting
  is its own field, editable in place and saved by the same `settings_set`; a general hit links
  to its page. The search reads each plugin's settings fresh and asks the host nothing new. A
  general setting added later is listed in the client's search index beside its block.

### 11. The conversation's real model, words for each route (amendment, 2026-12-01)

The owner saw "Conversation `chat`: claude-sonnet-5-5" on the page while the assistant answered on
Opus: the page read the configured route `engine.default_route` and qb's route behind it, but the
owner had switched the model in the chat with `/model opus --global`, which the engine keeps in
its journal (C8 `DefaultRoute`, ADR-0094), not in either config. The owner also asked for a choice
of model on the page and for each row in plain words.

- The conversation's model is the engine's, read over C6 (the crate already speaks it, ADR-0138)
  with `engine.c6_socket` and `engine.owner_session` set: `status` of the owner session gives the
  route its next turn runs on (its own `/model`, else the default), and `status` of
  `models::DEFAULT_PROBE`, a key no turn ever runs on, gives the engine's default route (a global
  `/model`, else the configured one), as C6 `SessionStatus.route` defines it for a key without a
  session. `GET /api/models` answers them as `chat`: `current`, `default`, `configured` (the alias
  of `engine.default_route`), `editable` and `choices`, each alias of the gateway with the model and
  effort it runs while its first login answers (a pin's own, a chain's first step, a ladder
  route's step's first candidate). Without the engine or the owner session `chat` is `null` and
  `chat_reason` says why (`not_configured`, `unavailable`); the rest of the page is as before. The
  page shows the conversation as its own row with the model in force, and says when this
  conversation differs from the default (until `/new`) and when the default is not the configured
  route.
- `PUT /api/models/chat` with `{"route": <alias>}` is the owner's `/model <alias> --global`: C6
  `set_route` with `global` on the owner session. The engine stores it in its journal, keeps it
  across restarts, clears it when the alias is the configured one and refuses an alias its gateway
  does not list (`400` `refused` with its words); a body without a C6 alias is `400` `invalid`.
  Nothing restarts and no config file is written; the turn running finishes on its model.
  `api.models_edit = false` refuses it `403` `read_only` before the engine is asked.
- The routes of qb are not switched from the page any more: qb's config edit (C4G `PUT
  /v1/model/config/routes`, qb 0.3.0) renders every `[[routes]]` item anew at the place of the
  first one, so comments inside an item are lost and the comments between items (on a real
  install, the notes on why a route is pinned to a login) move below the last route. The page says
  in plain words that the other rows are changed in qb's settings and why. When qb edits an item in
  place, the switch of section 9 can come back.
- Each row says what the route is for in one line: the uses the install's route keys name, with a
  built-in line per use; for any other alias, the owner's words of `[api.routes.<alias>]` `name`
  and `note` (C9 0.29.0), since only the install knows what its other routes serve (another
  assistant's judge, its cheap jobs); else a ladder route is offered as a choice for `/model` and
  any other is "another job on this server". The alias is shown small beside the name, and the
  effort where a route or a candidate names one.

### 12. The login link from the bot (amendment, 2026-12-08)

An owner-designed addition, not a port. The owner asked for the link in the chat: on a phone,
`paseka-api login` needs an SSH session first.

- `/dashboard` (also `/dashboard@<bot>`) becomes `Output::Dashboard` in the channel's ingress,
  after the stash's and the feedback block's commands, flushing a pending coalesced turn first
  as they do. It never becomes a turn and the model cannot make one. The ingress lets only the
  owner's private chat through, so the link goes to no one the account's own `paseka-api login`
  would not reach.
- `paseka-tg` runs `paseka-api login` from its own directory, never from `PATH`, on a thread of
  its own, as it runs `paseka-feedback` (ADR-0134), and replies with the printed link. The
  channel neither links `crates/api` nor writes the login file itself: `paseka-api` stays the
  one writer of its state's format.
- When the link's host is this machine's own (loopback, `localhost` or the unspecified address),
  the reply adds how to open it: an SSH tunnel with the link's port, or a public TLS address
  with `api.url`. A missing `paseka-api` and its failure line are answered in words. The words
  are in the channel's locale files `tg/dashboard.en.txt` and `tg/dashboard.ru.txt`, in
  `engine.language`.
- `paseka-tg.service` gets `paseka/api` as a state directory with `ReadWritePaths=` and
  `PASEKA_API_STATE=%S/paseka/api`, the path `paseka-api.service` sets, so the login file lands
  where the daemon looks.
- The owner docs give Tailscale Funnel as one ready proxy: `tailscale funnel --https=8443` to
  the loopback listener, and `api.url` its `https://<machine>.<tailnet>.ts.net:8443`.

### 13. Sub-tabs and cards (amendment, 2026-12-12)

An owner-designed addition, not a port. The owner (msg 19290) on a plugin tab that listed its
platforms as long lines of text above its feed:

> Это всё ещё нечитаемо. Нужны карточки площадок, причём подвкладкой, чтобы их было удобно
> смотреть, а не листать сто лет. Они должны быть удобными и красивыми, а не набором нечитаемого
> текста. Чтобы сразу было видно, чего не хватает.

(It is still unreadable. The platforms need cards, and in a sub-tab, so they are easy to look
through instead of scrolling for ages. They must be handy and good-looking, not a heap of
unreadable text, so that what is missing shows at once.)

The view spec could not say any of it: the component set had no grid, no badge and no sub-tab.
C12 1.1.0 adds them for every plugin, additively; no view written for one plugin.

- `View.tabs` (2 to 6 `ViewTab`s of `id` and `title`) and `Component.tab`. The components without
  a `tab` come first, in the order and columns of section 5; then the sub-tabs' bar (a WAI-ARIA
  tablist, arrows move between sub-tabs) and the open sub-tab's components, laid out the same way.
  The first sub-tab is open until the owner picks another; the pick is kept in `localStorage` per
  plugin. A sub-tab's components are drawn, and their tools called, only when it is first opened.
  A component naming a sub-tab the view does not list shows above the bar.
- The component `cards`: its tool's `items` (`CardItem`) as a grid of compact cards across the
  whole width above the two columns, in the answer's order. The face holds the logo letter
  (`mark`, else the title's first letter, on a square whose hue comes from the title), the title,
  the status `chip`, the `progress` bar with `value/max`, the `due` date as a filled label with a
  clock and the `badges`; each label has a `Tone` (`good`, `warn`, `bad`, `neutral`), each
  with its colour. `urgent` marks the card with the attention colour. The face is a
  button: a tap opens the card across the whole grid with `steps` (numbered, each with a link out),
  the `checks` (tick, cross or question mark, with the state also as screen-reader text) and the
  `facts`, then the item's `url` and `copy`. Items with `archived: true` sit in a folded
  "Archive · n" after the grid.
- The client still ranks, counts and judges nothing (section 5): the order, the tones, the
  progress numbers and the badges' words are the plugin's. Links are drawn only for `https://`.
- The host speaks C12 1.1.0 and takes 1.0.x packages unchanged; a package using `tabs` or `cards`
  declares 1.1.0, so an older host refuses it with its one line rather than drawing a tab whose
  blocks it cannot read.

## Consequences

- The owner gets the dashboard on loopback; reaching it from a phone is an SSH tunnel or the
  owner's own reverse proxy with `api.url` set.
- Every plugin gets the look and both languages without a line of client code, and a
  plugin cannot ship script into the owner's session.
- Until the host is up, every plugin page and the Plugins page say the host is not reachable;
  Settings and the session still work.

## Alternatives considered

- **An HTTP framework** (axum, actix, tiny_http): tokio and hyper are banned (hard rule 6), and
  a blocking framework adds size for routing that is twenty `match` arms.
- **A password** instead of a login link: one more secret for the owner to keep; the account
  that can run `paseka-api login` is already the owner.
- **A GET login URL** that sets the cookie: a messenger's link preview would spend the token.
- **The API in `paseka-core`'s `paseka-plugins`**: the host is the plugins' supervisor and
  talks only to local processes; an HTTP surface with sessions is a different trust boundary and
  a different budget.
