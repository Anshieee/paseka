# ADR-0151: The garmin source plugin: Garmin's Personal API with the owner's key from /secret, the network through the core's broker

Status: accepted
Date: 2026-12-01
Affects: crates/plugin-garmin, plugins/garmin, crates/core, crates/stash, contract:C12, dep:paseka-contracts, dep:serde_json, dep:rusqlite, dep:rustix, dep:rustls, dep:webpki-roots, dep:paseka-stash, Cargo.toml, Cargo.lock, ci/release.sh, ci/budgets.sh, deploy/install.sh, docs/dev/architecture/module-map.md
Amended by: ADR-0177 (sections 2 and 3: a subdomain mask and the own plugin's `*` in `rights.network`; `rights.secrets` an explicit list referring to the package's connector)
Relates to: ADR-0141 (the activity plugin; section 4, sources are optional plugins, and phase 2),
ADR-0147 (the activity crate), ADR-0126 (product plugins; section 10, `garmin` worked through),
ADR-0129 (C12 and the host), ADR-0056 (the connectors' network broker, section 5.3), ADR-0128
(the stash and /secret), ADR-0015 (rustls with ring and bundled roots), ADR-0133 (a plugin's
crate, the pattern)

Amended by ADR-0160: `garmin` becomes a package of class `connector` (0.2.0) that sends the
standard data types `steps_day` and `workout` as `data.<type>` events and replays them on request;
`garmin.day_synced`, `garmin_day` and `garmin_activities_day` are removed (sections 6 and 7 below
describe the state before it).

## Context

ADR-0141 phase 2 asks for the first source of "Sport and movement": the owner's Garmin watch, as a
plugin of its own that is off by default (ADR-0126 section 10). The owner's goal (2026-12-01): he
turns `garmin` on, logs in with his own credentials through /secret, and the steps and workouts
from the watch appear in "Sport and movement" by themselves, without doubles. Without `garmin` the
module works as before.

The plan of 2026-12-01 assumed that Garmin has **no official API for individuals**. On that
assumption the plugin would log in with the owner's password through an unofficial client (the
reference deployment's hourly script uses `python-garminconnect` 0.3.16: the iOS app's SSO login,
DI OAuth tokens, a browser TLS fingerprint against Cloudflare), with the risk that Garmin changes
its login. A check of the facts on 2026-12-01 changed that premise:

- Garmin's developer site now offers a **Personal** tier of the Connect Developer Program "for
  developers, hobbyists, data enthusiasts, and individuals" to read their own data
  (developer.garmin.com/gc-developer-program/personal/personal-faq, personal-api; reopened in
  October 2026). The owner creates a key himself in Garmin Connect
  (connect.garmin.com/app/settings/personalApiToken): there is no application and no approval.
  He chooses its life: 30 days, 90 days, 180 days or a year. Garmin emails a week before it
  ends, and it can be deleted at any time.
- The key is exchanged for a bearer token: `POST
  https://personal.connectapi.garmin.com/personalapitoken-service/personal-api/personal-api-key/token`
  with `Authorization: ApiKey <key>`. The token lives 24 hours and has no refresh token. The data
  are plain GETs on the same host, with the same service paths the unofficial client reads:
  `/usersummary-service/stats/steps/daily/{from}/{to}` and
  `/activitylist-service/activities/search/activities` (Garmin's own reference client,
  github.com/garmin/connect-personal-api-python, Apache-2.0). Health and activity data, pull
  only. "It is not intended for commercial applications serving multiple end users": a
  self-hosted Paseka reads its one owner's data with that owner's key.
- Checked from the reference deployment: the token endpoint answers 401 to a wrong key, and a
  data path answers 403 to a token of the unofficial login, so the host is live and separate.
  The same paths on `connectapi.garmin.com` answer the unofficial token with the shapes mapped
  below (`calendarDate`, `totalSteps`; `activityId`, `activityType.typeKey`, `startTimeLocal`,
  `duration`, `distance`).

The core had three gaps for any source plugin. A plugin's run had no network: `paseka-plugins
exec` gives no TCP connect (ADR-0129), and the broker of ADR-0129 section 4 was not built for
plugins. Nothing passed a plugin a secret. A `[[schedule]]` with only `every` made nothing.

## Decision

1. **Garmin's Personal API, the owner's own key.** `garmin` reads only
   `personal.connectapi.garmin.com:443`, with the key the owner creates in Garmin Connect and
   saves with **/secret** under the name `GARMIN_API_KEY`. That is the owner's "own login through
   /secret": no password is asked, kept or sent anywhere, there is no MFA or captcha, and the
   plugin depends on no browser fingerprint. The unofficial password login is rejected (see the
   alternatives). The risk that remains is said on the plugin's settings page. The key expires, so
   the owner saves a new one with /secret. The API for individuals is new and may change; a broken
   sync shows its error there, and "Sport and movement" keeps its manual entries.
2. **The network through the core's broker (C12 0.1.6).** For a plugin whose `rights.network`
   lists hosts, the host starts, for each run that is not a relayed call, the connectors' broker
   (ADR-0056 section 5.3: `broker::Broker` under a `Policy` of the listed `host:port` entries,
   public addresses only, at most 32 connections) on `broker.sock` in the plugin's state
   directory, and passes its path as `Request.broker`. The program writes C11 `BrokerRequest`
   lines and receives each connected socket by `SCM_RIGHTS`. Landlock still denies its own TCP
   connects, so the manifest's list is the plugin's whole reach. The socket lives as long as the
   run, under the plugin's lock.
3. **The secret through the stash (C12 0.1.6).** `rights.secrets` names the stash secrets a
   plugin may get. The host (`paseka-core`, a new reader of `paseka-stash`, ADR-0072; `stash.dir`
   or the stash's default, as the engine resolves it) reads their values on each run that is not a
   relayed call and passes those that exist in `Request.secrets`. The plugin never stores the key.
   It keeps only the 24-hour token in its store. It never writes the key into an answer, an event
   or a log, and it refuses a key with a line break before building a header. A relayed call
   (`on_behalf_of`, the read tools `activity` calls) gets neither the broker nor a secret.
   Neither does a package that declares C12 before 0.1.6 (nutrition declares 0.1.3 and lists a
   network host): its program was built before these fields and refuses a request with a field it
   does not know (`deny_unknown_fields`). A deployment that upgrades the host before a plugin's
   program therefore keeps that plugin working.
4. **Jobs (C12 0.1.6).** A `[[schedule]]` with `every` and `tool` and no `cron`, `at_setting` or
   `text` is a job. The daemon's loop calls the plugin's `write` tool with face `host` once per
   interval (at least `15m`, checked at install) while the plugin is on, and records the time in
   `core_state` before the run, so a failing source is tried once per interval, never in a loop.
   A job makes no hive series and tells the owner nothing. `garmin` declares `sync` every `1h`.
5. **The crate `crates/plugin-garmin`**, package and binary `paseka-plugin-garmin`, class 2,
   contracts C12 and C11 (the broker's lines). Dependencies: `paseka-contracts`, `serde_json`,
   `rusqlite` (bundled), `rustix` (`recvmsg` of the socket), `rustls` with ring and
   `webpki-roots` (the ADR-0015 stack). There is no HTTP client crate: three kinds of request with
   `Connection: close`, parsed by a small HTTP/1.1 reader (length or chunks). Its budget is
   3.5 MiB (`ci/budgets.sh`).
6. **The store and the tools.** `day` (Garmin's calendar day: steps, distance, the device's goal),
   `activity` (Garmin's id, type key, title, local start, the owner's logical day by `day_start`,
   duration, distance, steps, kcal), `token`, `sync` (last try, last success, the trouble as a code
   and one line) and `waiting`. Tools:
   - `garmin_sync` (write; the job, and «sync now» from the chat or the web): the last 3 days, at
     most 14. A changed day emits one `garmin.day_synced {day}`; an unchanged re-sync emits
     nothing.
   - `garmin_day` and `garmin_activities_day` (read; the contract `activity` uses, ADR-0141
     section 4). A day without data is `null`, never 0. A workout's title is data.
   - `garmin_status` (read): the key's state, the last sync and its error in the owner's words,
     and what is stored. Settings → Plugins → Garmin shows it, with the expiry note.
   - `garmin_history` (write): `preview` (workouts by type since when, and the days of steps it
     would read; nothing stored) and `import` (every workout, and the steps of the setting
     `history_days`, 60 by default). The first sync that succeeds opens one question on "Waiting for you"
     (`garmin_waiting`) with that preview; "Import" imports. An import changes nothing twice.
   - `garmin_history` `import_files`: Garmin's JSON as the API answers it (workouts, and day
     files with `calendarDate` and `totalSteps`), put by the operator into `import/` of the
     plugin's state directory. It is stored as a sync stores it, without the network or the key.
     The reference deployment already holds the owner's history in that form from its hourly
     script, and the owner said yes to importing it at once (msg 15206), before his key exists.
7. **No doubles.** Each Garmin workout is one `activity` row by Garmin's id, and each day's steps
   one row by its date. `activity` imports them on `garmin.day_synced` with `source_ref`
   `garmin:activity:<id>` and `garmin:steps:<day>`. A re-sync or a re-import updates in place
   (ADR-0141 section 4; the activity side is recorded in ADR-0147, phase 2).

## Consequences

- Any later source plugin (Strava, other watches) gets the network, a secret and a periodic sync
  from the core without new core code. It declares its hosts, its secret names and a job.
- `paseka-plugins` links the stash's reader (ring AES-GCM), still within its budget.
- The owner never types a password for Garmin. A key he deletes in Garmin Connect stops the sync
  at the next token, and the settings page says so.
- On the reference deployment the unofficial hourly script can be retired once the plugin syncs.
  That is the owner's decision, not this record's.

## Alternatives considered

- **The owner's password through an unofficial client** (the card's premise; `python-garminconnect`
  or a Rust port of its login). Rejected: it keeps the password, breaks when Garmin changes its
  SSO or Cloudflare rules, needs a browser TLS fingerprint and an MFA flow, and Garmin now offers
  an official way for exactly this owner. It stays a documented fallback for an owner whose
  account cannot create a Personal API key; it is not built.
- **Direct TCP for the plugin with Landlock's port rule** (port 443 to any host). Rejected: the
  manifest could not limit the hosts.
- **The engine substituting `{{secret:NAME}}` into the plugin's MCP calls** (the stash's level-1
  path). Rejected: the hourly job has no agent turn, so the plugin would have to keep the key.
- **Reading the reference deployment's synced files** (the hourly script's JSON). Rejected as the
  product path: it is one deployment's script, not something other owners have.

## Amendment of 2026-12-08: the rights (ADR-0177)

- Section 2: an entry of `rights.network` may also be `*.domain:port`; `*:443` is allowed only to
  an own plugin, with a warning at install, and never in the index (ADR-0177 section 4).
- Section 3: `rights.secrets` is an explicit list of names, never `*`, each a secret of the
  package's own `[connector]` or of a built-in registry entry; a secret the stash lacks makes the
  install say "send /secret NAME" (ADR-0177 sections 3 and 5).
- Section 4: the floor of a job's interval is 10 minutes for an own plugin and 15 minutes for a
  plugin from the index, checked at install (ADR-0177 section 15).
