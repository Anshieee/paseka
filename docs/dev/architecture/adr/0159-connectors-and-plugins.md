# ADR-0159: Connectors and plugins: a connector is the owner's access to one external service, a plugin is a product function

Status: accepted
Date: 2026-12-02
Affects: crates/stash, crates/channels, crates/core, crates/api, crates/engine, crates/contracts, contract:C12, contract:C9
Amended by: ADR-0172 (a leftover `engine.web_env_file` or `telegram.stt_env_file` gets the unknown-key line, without its own text); ADR-0177 (section 1: a plugin gets credentials per run through its connector; section 6: a package declares its connector in `[connector]`)
Amended by: ADR-0160 (section 2: the `source` capability; section 6: the registry; Q7: garmin is a
package of class `connector`).
Amended by: ADR-0191 (section 4: rights are per caller, and the broker that holds a grant
enforces them; section 6: the registry declares each service's operations with their tags, and
`paseka-connectors-https` is the one binary of `paseka-core` with TLS).
Relates to: ADR-0056 and ADR-0059 (source connectors, C11), ADR-0126 and ADR-0129 (product plugins, C12), ADR-0151 (garmin, a source plugin with the network broker and /secret), ADR-0154 (plugin distribution), ADR-0128 (the stash, /secret), ADR-0093 (remote MCP servers with OAuth), ADR-0015 (the web helper, Exa), ADR-0035 (speech to text, Groq), ADR-0057 and ADR-0118 (backups)

## Context

The table is the state before this record: the keys of Exa and Groq are in the stash now (section
4), Garmin is a connector (ADR-0160), and of the remote MCP servers of ADR-0093 nothing is built.

- The owner, 2026-12-02 (msg 15535, 15537): split the extensions into **plugins** and **connectors**. The connectors he sees: Google (mail, calendar, drive and more), Exa, GitHub, Groq (free speech to text for a server too small for a local model), Cloudflare (free backups, maybe a site). Google today takes a developer project and an own OAuth app per user, and no faster way is known.
- What exists. Every external service has its own path, with its own config keys and its own way to hold the key:

| Service | Today | Key | Where it is decided |
|---|---|---|---|
| Exa | `engine.web_helper` (paseka-web), tools `web_search`, `web_extract` | `engine.web_env_file` (EXA_API_KEY) | ADR-0015, ADR-0016 |
| Groq | `telegram.stt_*`, a channel service before the turn | `telegram.stt_env_file` (GROQ_API_KEY) | ADR-0035 |
| Garmin | the source plugin `garmin`, C12 `rights.network` through the broker | the stash, /secret `GARMIN_API_KEY` | ADR-0151 |
| Any source to the archive | C11 connector, `[connectors.<name>]`, the runner `paseka-connectors` | `connectors.<name>.key_file` | ADR-0056, ADR-0059 |
| Remote MCP (OAuth) | `paseka-mcp-remote`, `engine.mcp.<server>.oauth.*` | its own OAuth state | ADR-0093 |
| Backups off the host | restic repositories of `paseka-backup`; not chosen | per repository | ADR-0057, ADR-0118 |
| GitHub | nothing in the product; on the reference host the agent uses `gh` and two stash tokens | stash | none |
| Google | nothing in the product; the reference deployment (Hermes) holds one OAuth client (desktop type) and one token with the scopes calendar, gmail.modify, gmail.send, spreadsheets, drive | files in the Hermes profile | none |
| Cloudflare | nothing in the product; the reference host has an rclone `r2` remote (S3) | rclone config | none |

- So "connector" today means only "a source that fills the archive" (C11), and a source can also be a plugin (garmin). Nothing names the shared part: an account at a service, its credential, what it may reach, and whether it still works.

## Decision (proposed)

### 1. Two words

- **Connector**: the owner's access to one external service. It is: the service, the account, the credential in the stash (an API key, or an OAuth client and token), the scopes or rights granted, the network hosts, and a health check (`paseka doctor` and the dashboard show whether it works and when the credential ends). A connector does nothing alone; it gives **capabilities**.
- **Plugin**: a product function for the owner with its own data, logic and dashboard tab (nutrition, finances, activity, garmin's sport view). A plugin may use connectors; it does not hold credentials itself.

### 2. Capabilities of a connector

A connector declares one or more of:

| Capability | Meaning | Examples |
|---|---|---|
| `tools` | typed tools for the agent's turns | Exa search and extract; GitHub issues and PRs; Gmail send; Calendar events; Cloudflare DNS |
| `source` | scheduled pull of raw items into the archive (C11) | Gmail, Calendar, Drive, GitHub notifications, Garmin |
| `storage` | a target for backups or files | Cloudflare R2, Google Drive |
| `service` | a model-free service used by the core | Groq speech to text |

The existing paths become the first connectors without changing their behaviour: `exa` (tools), `groq` (service), and C11 stays the contract of the `source` capability.

(Amended by ADR-0160: a `source` connector sends either C11 items into the archive or the standard
C12 data types to the plugins that consume them; a data connector is a package of class
`connector` with `[[provides]]`, and Garmin is the first.)

### 3. One connector per account, not per product of a vendor

Google is **one** connector with one OAuth client; mail, calendar, drive and sheets are scopes switched on in it. The developer project and the OAuth client are made once, at the first Google capability; each further one is a re-consent with a wider scope, not a new setup. Same for Cloudflare: one API token, R2 and DNS as its rights.

### 4. Credentials only in the stash

Every connector credential is entered with /secret and read through the stash. The env-files of `engine.web_env_file` and `telegram.stt_env_file` are migrated into it. A process gets its own credential only (ADR-0056 section 5). A connector is universal: its rights belong to its caller (background, assistant or plugin), not to the connector, and the broker that holds an OAuth grant checks each call against the operations the registry declares and the caller's policy before it adds the token; the connector's code never holds the grant (ADR-0191 sections 1 to 3).

### 5. Health and expiry

Each connector has a check (one cheap call) and, when known, the credential's end date. The dashboard shows it; the agent warns a week before the end and when a check fails, the same way for Garmin's key, Google's refresh token and a GitHub token.

### 6. The registry and the doctor's live check

- **Where.** The registry is the module `connectors` of the library `paseka-stash` (ADR-0128,
  ADR-0072): a constant table `CONNECTORS` with `find(name)`. The stash's users are exactly the
  processes that hold or read connector credentials, `paseka-core` (the plugin host and
  `paseka doctor`), `paseka-engine` and `paseka-channels` (the writer of /secret), so each reads
  the one table without a new crate or dependency.
- **An entry** holds: `name` (the doctor's check name, later the settings' key), `title_en` and
  `title_ru`, `capabilities` (section 2: `tools`, `source`, `storage`, `service`), `secrets` (the
  stash names of its credential; the first is the one a header check sends, or an OAuth entry's
  client), `hosts` (`host:port`, as C12 `rights.network` writes them; the check calls the first)
  and `check`, one of two kinds. A header check: `what` (the call in the owner's words), `method`,
  `path`, and the header that carries the secret with the text before it, `body`, a JSON body
  sent as `application/json`, empty for none, and `accept`, the `Accept` header (`*/*` unless the
  service names its own); a 2xx answer passes and nothing of the answer is read or shown. An
  OAuth check: `what`, `authorize` (the consent page the owner's browser opens), `token_path` (the
  token endpoint on the first host), `grant` (the stash name of the grant paseka writes, the
  refresh token and the granted scopes as the JSON object `{"refresh_token", "scope"}`, `scope`
  space-separated as the token endpoint names it), `services`, each a name, an English title, a
  Russian title in the locale file `crates/stash/src/guides/<name>-services.ru.txt` and one scope,
  and `credential` (what the owner sends with /secret under the client's name, which a refused
  client's todo names: for Google the JSON of a Web application OAuth client; a header check's
  todo names a key that works). Every check sends the
  `User-Agent` `paseka-tg/<identity>`. An entry may also hold a `guide`: how the owner gets the credential, a short ordered list of
  steps in English and in Russian with the `https://` links each step opens. The Russian text lives
  in the locale file `crates/stash/src/guides/<name>.ru.txt` (ADR-0155) and the English one beside
  it, one step per line; the links stay in the table.
- **The first entry** is `garmin`: capability `source`, secret `GARMIN_API_KEY`, host
  `personal.connectapi.garmin.com:443`, check `POST` of Garmin's key-for-token path with
  `Authorization: ApiKey <key>`, the call the garmin plugin makes first (ADR-0151).
- **`exa`** follows: capability `tools`, secret `EXA_API_KEY`, host `api.exa.ai:443`, check
  `POST /contents` with `x-api-key: <key>` and the body `{"urls":["https://exa.ai"]}`: the
  contents of one page with no text, highlights or summary, the cheapest call Exa prices (at most
  $1 per 1,000 pages, so $0.001 per check); Exa lists no free authenticated call.
- **`groq`** follows: capability `service`, secret `GROQ_API_KEY`, host `api.groq.com:443`, check
  `GET /openai/v1/models` with `Authorization: Bearer <key>`, the model list, which costs nothing.
- **`github`** follows (Q5, Q8 step 2): capability `tools`, secret `GITHUB_TOKEN`, host
  `api.github.com:443`, check `GET /user` with `Authorization: Bearer <token>`, which a
  fine-grained and a classic personal access token both accept, and `Accept:
  application/vnd.github+json`; GitHub refuses a request without a `User-Agent`. No other GitHub
  host or call. Its guide names the two kinds and where each is made, a
  fine-grained token at `https://github.com/settings/personal-access-tokens/new`, limited to the
  repositories and permissions chosen, and a classic one at `https://github.com/settings/tokens/new`,
  whose ticked scopes apply to every repository the account reaches; says the assistant can do on
  GitHub exactly what the token allows, so the owner grants what they want it to do; asks for an
  expiry date; and ends with `/secret GITHUB_TOKEN`. It recommends no permission set. There are no
  typed GitHub tools and no GitHub App (Q6): the agent writes `{{secret:GITHUB_TOKEN}}` where a
  command of its general tools needs the token (ADR-0128).
- **`cloudflare`** follows (Q6, Q8 step 2): capability `tools`, secret `CLOUDFLARE_API_TOKEN`, host
  `api.cloudflare.com:443`, check `GET /client/v4/user/tokens/verify` with `Authorization: Bearer
  <token>` and `Accept: application/json`, which any user API token may call whatever it grants and
  which costs nothing. No other Cloudflare host or call. Amended 2026-12-04 (hotfix): an
  account-owned token (prefix `cfat_`) verifies only at its account's path, so the check of such a
  token is `GET /client/v4/accounts?per_page=50` and then `GET
  /client/v4/accounts/{account_id}/tokens/verify` of the one account the list holds (an account token reaches only its own; the R2 setup already requires one account); a
  user token (`cfut_`) keeps the user path, and a token without a prefix, made before Cloudflare
  prefixed its tokens, tries the user path and, refused there with a 4xx, the account path. Its
  guide recommends an account API token at `https://dash.cloudflare.com/?to=/:account/api-tokens`
  (Manage Account, Account API Tokens), as it belongs to the account and not to a person, and says
  a user API token from My Profile works as well; that the assistant can do on Cloudflare exactly what the token allows (DNS,
  sites and anything else granted), so the owner grants what they want it to do; to include Account,
  Workers R2 Storage, Edit for backups to R2, the permission the R2 backup target needs; to limit
  the token to the accounts and zones meant and set an expiry date if wanted; and ends with
  `/secret CLOUDFLARE_API_TOKEN`. It recommends no other permission set. There are no typed
  Cloudflare tools (Q6): the agent writes `{{secret:CLOUDFLARE_API_TOKEN}}` where a command of its
  general tools needs the token.
- **`google`** is last (sections 3 and 5, Q2, Q3, Q8 step 3): capability `tools`, secrets
  `GOOGLE_OAUTH_CLIENT` (the owner's OAuth client) and `GOOGLE_OAUTH_TOKEN` (the grant), hosts
  `oauth2.googleapis.com:443` and `accounts.google.com:443`, an OAuth check with the consent page
  `https://accounts.google.com/o/oauth2/v2/auth`, the token endpoint `/token` and the services in
  this order: `gmail` (`https://www.googleapis.com/auth/gmail.modify`), `calendar`
  (`.../auth/calendar`), `drive` (`.../auth/drive`), `sheets` (`.../auth/spreadsheets`), `docs`
  (`.../auth/documents`), `contacts` (`.../auth/contacts`) and `tasks` (`.../auth/tasks`). The
  client is the JSON Google Cloud Console downloads for a client of type Web application, `{"web":
  {"client_id", "client_secret", ...}}`; a Desktop client or any other value fails the check with
  the line `GOOGLE_OAUTH_CLIENT is not the JSON of a Web application OAuth client from Google
  Cloud Console`, never its text. The check refreshes the grant: a form POST of `grant_type=
  refresh_token`, `client_id`, `client_secret` and `refresh_token` to the token endpoint. A 2xx
  answer is `connected: the token refresh at oauth2.googleapis.com answered HTTP 200` and its
  `scope` (with a `refresh_token`, when it names one) replaces the stored grant's; a 2xx without
  `scope` fails. Without a client it is not connected with a line
  telling to send `/secret GOOGLE_OAUTH_CLIENT`, with a client and no grant not connected with a
  line telling to tick a service on Settings, Connectors; a 400 or 401 whose `error` is
  `invalid_grant` (a revoked, expired or replaced grant) exits `UNGRANTED_EXIT` (6) with a line
  ending `invalid_grant`; no other text of a refused answer reaches a line. Its guide (Q2, Q3)
  says, in order: make a Google Cloud project (`https://console.cloud.google.com/projectcreate`);
  enable the Gmail, Google Calendar, Google Drive, Google Sheets, Google Docs, People and Google
  Tasks APIs (`https://console.cloud.google.com/apis/library/browse?filter=category:gsuite`); set
  up the consent screen on Google Auth Platform, Branding, with audience External
  (`https://console.developers.google.com/auth/branding`); publish it on Audience so its status is
  In production, not Testing, whose grants end after 7 days, without verification, which the
  owner's own app does not need (`.../auth/audience`); add the seven scopes on Data Access
  (`.../auth/scopes`), as Google's guide asks of an External app; make an OAuth client of type Web
  application with the redirect URI under Authorized redirect URIs (`.../auth/clients`), where the
  step's text holds the token `{redirect_uri}`, once and in the same step in both languages; send
  its JSON, downloaded at once since Google shows the secret in full only then, with `/secret
  GOOGLE_OAUTH_CLIENT`; and continue to Google, past its unverified-app warning (Advanced, then Go
  to ... (unsafe)), where the owner may select only this service or all the others wanted at once,
  which connect automatically.
- **The consent** (Q2): the plugin host's C12 client operation `connector_authorize` (C12 0.1.12,
  with `connector`, `dashboard`, `api.url`, and `session`, the sha256 of the session's token)
  answers `ConnectorAuthorization`: `url`, the consent page asking every service's scope at once
  with `access_type=offline`, `include_granted_scopes=true`, `prompt=consent`, `response_type=code`,
  the redirect URI `<api.url>/api/connectors/google/callback` and a `state` of 256 random bits from
  `ring`, or, without a usable client, `todo`. The host keeps each state in memory for 10 minutes,
  bound to its session, at most 16 at once. `connector_grant` (with `connector`, `session`, `state`
  and `code`) spends a state once whatever the outcome; an unknown, spent, expired or another
  session's state stores nothing and answers `ConnectorGrant` with `reason` `state`. Else the host
  runs `paseka-tg connector-grant google` with the state's redirect URI, a line feed and the code
  on its stdin, which exchanges the code by a form POST of `grant_type=authorization_code`, `code`,
  the client's id and secret and the redirect URI, and on a 2xx answer with a `refresh_token` and a
  `scope` stores the grant and prints `connected: the code exchange at oauth2.googleapis.com
  answered HTTP 200`, exit 0; otherwise it stores nothing and exits as the check does (4 without a
  client, `reason` `client`; any other, `reason` `exchange`). `paseka-api` passes them through as
  `POST /api/connectors/<name>/authorize` and `GET /api/connectors/<name>/callback`, both with a
  session. Google's redirect to the callback is a cross-site navigation, which carries no
  `SameSite=Strict` cookie, so a callback without the cookie answers one page that reloads the
  same URL from the dashboard's origin with `paseka_bounced=1`; without the cookie then, the
  outcome is `session`. Google's `error` gives `denied` without asking the host. Every outcome is a
  303 to `/#/settings/connectors?connector=<name>&outcome=granted`, or `outcome=refused&reason=`
  with `denied`, `state`, `client`, `exchange`, `session` or `unavailable` (the host did not
  answer). No code, token or secret is in a URL paseka builds after the exchange, a log line
  (`paseka-api` logs the path without its query) or an answer; the code and the client secret
  travel only on a pipe and in the token call's body.
- The R2 backup target (Q6): saving `CLOUDFLARE_API_TOKEN` with /secret sets up the bucket of the
  host and the stash entry `CLOUDFLARE_R2_BACKUP`, which `paseka-backup` reads as its repository
  `r2` ([ADR-0163](0163-cloudflare-r2-backup-target.md)).
- **Their keys only from the stash.** `engine.web_env_file` (and `PASEKA_ENGINE_WEB_ENV_FILE`) and
  `telegram.stt_env_file` leave C9 in the breaking C9 0.31.0; nothing reads an env-file of either
  key. The engine passes `paseka-web` the stash directory of its config in the request on stdin,
  never the key, and the helper reads only `EXA_API_KEY` from it at each call; without it a web
  tool answers `EXA_API_KEY is not in the stash: ask the owner to send the bot /secret EXA_API_KEY
  with a key from https://exa.ai`, in place of the reference's text naming an environment
  variable, which paseka never reads; the engine starts as before. `paseka-tg` builds its
  transcriber whenever the config has a stash directory; each voice note reads only `GROQ_API_KEY`
  from the stash, and without it the note reaches the agent as its file and a note, as without a
  transcriber. `engine.web_base_url`, `telegram.stt_base_url` and `telegram.stt_model` keep their
  meaning.
- **A leftover key is refused, never read.** The C9 decoder `paseka_contracts::config`, which
  every binary reads `paseka.toml` with, refuses a file holding `engine.web_env_file` or
  `telegram.stt_env_file` as any unknown key, with one line naming it (ADR-0172; the line no
  longer names the stash entry to send). `paseka-engine` and
  `paseka-tg` do not start, and `paseka doctor` prints that line in its `FAIL sockets` and exits 1.
- **Who runs the check.** `paseka-tg connector NAME [--config PATH]` (ADR-0032's binary, which
  already links ureq with rustls and the stash): it reads the stash of the config, prints `not
  connected: no <SECRET> in the stash` (an OAuth entry's line also says what to do) and exits
  `NOT_CONNECTED_EXIT` (4) without the secret,
  prints `connected: <what> at <host> answered HTTP <status>` and exits 0 on a 2xx answer, else
  writes one stderr line with the status or the transport error and exits `UNAVAILABLE_EXIT` (5)
  for HTTP 429, a 5xx or a transport error, `CONFIG_EXIT` (3) for stash settings it cannot use,
  `UNGRANTED_EXIT` (6) for an OAuth grant the service refused, and 1 for any other status (401 or
  403 for a refused key), an unusable client or an unreadable stash. The secret goes only into the
  check's request, never into an output or error. `paseka-core` links no TLS
  stack outside `paseka-connectors-https`, the holder of a connector run's grant (ADR-0191
  section 4); it runs the subcommand from its own directory, as the doctor's bot check runs
  `paseka-tg getme`, within 25 s, below the plugin host's 30 s client deadline.
- **The verdict.** One function of `paseka-core` turns the exit status into the state
  `not_connected` (4), `connected` (0) or `failing` with its todo: send the bot /secret with the
  secret's name and the credential to send (1), consent again on Settings, Connectors (6), check
  again later (5), fix the stash settings in `paseka.toml` (3), install
  the release so that `paseka-tg` is beside `paseka` (missing, not runnable, no answer within the
  bound, any other end).
- **Its callers.** `paseka doctor` prints one line per entry after the bot line: `ok <name>`
  when connected or not connected, else `FAIL <name>` with the todo, which makes doctor exit 1.
  The plugin host answers the C12 client operation `connectors` (C12 0.1.8) with one
  `ConnectorEntry` per entry in registry order: `name`, `title` in the request's `lang`,
  `capabilities`, `secret` (the stash name, never its value), `state`, `observed` (the
  subcommand's line), with `failing` `todo`, for an entry with a guide, `guide` (C12 0.1.11,
  additive): its steps in the request's `lang`, each a `ConnectorGuideStep` of `text` and, when it
  opens pages, `links`, and for an OAuth entry (C12 0.1.12, additive) `services`, each a
  `ConnectorService` of `name`, `title` in the request's `lang` and `granted` by the stored grant's
  scopes, and, when the request names `dashboard`, `redirect_uri`, the exact callback URL the owner
  registers with the OAuth client; it runs the checks of one request at once with
  the config it was started with, so the answer waits at most the bound of one check.
  `paseka-api` passes it through as `GET /api/connectors` with `dashboard` set to `api.url`, with a
  session like every `/api/` route but `login`, a host refusal keeping its code. Settings, Connectors shows an entry's guide
  as numbered steps with their links on a `not_connected` and on a `failing` row, above the
  `/secret` line and the todo.
- **The dashboard of an OAuth entry** (Q2, Q3): a row with `services` shows one checkbox per
  service in their order, checked exactly when `granted`, and no `/secret` line, its state and
  check line as on any row. A press of any checkbox leaves every box as `granted` says (revoking is
  not offered) and opens the guide under them once, which sends one `POST
  /api/connectors/<name>/authorize`; the step with `{redirect_uri}` shows the entry's
  `redirect_uri` there with a copy button. The guide's last step gets the consent part: with the
  answer's `url` a "Continue to Google" button that opens it in the same tab, so the callback
  returns to the dashboard; with its `todo` that todo in the button's place; on a failure a line
  inside the guide. Beside it is one self-contained element, an HTML and CSS illustration of
  Google's "Google hasn't verified this app" screen with its words and layout, Advanced and the
  "Go to ... (unsafe)" link it reveals, no image or logo of Google's, captioned in both languages
  as an illustration and not a screenshot, so a real screenshot can replace it; after it the note
  that this is the owner's own app, made in the steps above, so continuing is safe. The hash
  router takes a query after `?`: `#/settings/connectors?connector=<name>&outcome=...` draws
  Connectors with one line above the list, `granted` saying the checkboxes show what was granted,
  each `reason` its own line of what to do next (`state`: the consent took over 10 minutes or came
  from another tab, press a checkbox again) and an unknown one a general line; "Check again" keeps
  it.
- **Test switch.** Under the cargo feature `connector-loopback-http` of `paseka-channels`, never
  in a release build, `PASEKA_CONNECTOR_TEST_URL` names an `http://` loopback address that
  replaces `https://<host>` of every check.

## Open questions for the owner

- Q1. **Answered (owner, msg 15539): any access to an external service is a connector**, not only what brings data in; the four capabilities stand.
- Q2. **Answered (owner, msg 15541):** the dashboard shows one checkbox per Google service. Any checkbox opens the setup guide; at the step where Google lists the access to grant, the guide says "you can grant only X, or at once every other service you want, and they connect automatically". Every service whose scope was granted turns on by itself; a later checkbox reuses the same client and asks only for the missing scope.
- Q3. **Answered (owner, msg 15543): "In production", unverified.** Google issues a 7-day refresh token to an external app in "Testing" (developers.google.com/identity/protocols/oauth2), so Testing is unusable. Each owner makes their own app and is its only user, so the unverified-app user cap does not bite. The guide shows the "Google hasn't verified this app" screen with a screenshot and says it is expected: it is the owner's own app.
- Q4. **Answered (owner, msg 15545): Groq is an optional fallback.** When the host's own speech model fits, setup does not offer Groq; the owner can still add it from the connector settings, and then it serves when the local model fails. When no local model fits, setup offers Groq.
- Q5. **Answered (owner, msg 15547): a token through /secret**, fine-grained or classic PAT as the owner chooses; the guide explains both. No GitHub App.
- Q6. **Answered (owner, msg 15553): one Cloudflare connector with one token; no dedicated tools.** The agent takes the token from the stash and does what a task needs (DNS, a site) with its general tools. Connecting it sets up the R2 backup target automatically. In general a connector with an API key needs no typed tools to be useful: it hands the agent its credential.
- Q7. **Answered (owner, msg 15571): migrate now.** The first connectors sprint turns Garmin into a connector used by the activity plugin, and moves the Exa and Groq keys into the stash; no mixed old and new scheme.
- Q8. **Answered (owner, msg 15575): build order.** (1) The base: the connector registry, keys in the stash, the `doctor` and settings check; Exa, Groq and Garmin move onto it (Q7). (2) GitHub and Cloudflare: full connectors (manifest, token guide, live check) without typed tools (Q6); Cloudflare also sets up the R2 backup target. (3) Google with the checkbox wizard (Q2, Q3).

## Amendment of 2026-12-08: connectors in the manifest (ADR-0177)

- Section 1's "it does not hold credentials itself" now reads: a plugin keeps no credential in its
  store; it receives, for one run, the values of the secrets its `rights.secrets` names, and each
  of those is a secret of its package's connector (ADR-0177 sections 3 and 5).
- Section 6: a package declares its connector in a `[connector]` table (secrets, hosts, check,
  guide), and the host enters it into the registry at install; the compiled table `CONNECTORS`
  stays only for the built-in connectors (ADR-0177 section 5).
