# ADR-0191: The Google source connectors: Gmail read-only through the broker, and the shared HTTPS client `paseka-https`

Status: accepted
Date: 2026-12-17
Affects: crates/connector-google, crates/https, crates/plugin-garmin, crates/stash,
  crates/channels, dep:paseka-contracts, dep:serde_json, dep:rustix, dep:listenfd,
  dep:paseka-https, dep:paseka-stash, dep:rustls, dep:webpki-roots, Cargo.toml, Cargo.lock,
  ci/budgets.sh, ci/connectors_run.py, .github/workflows/ci.yml
Relates to: ADR-0056 (C11, the runner, the broker of section 5.3 and the stash key of section
5.4), ADR-0159 (the registry's `google` connector, section 6), ADR-0189 (the core's goals, which
read a connector's archive source, section 10), ADR-0151 (the garmin plugin's HTTPS client over
the broker), ADR-0072 (library crates), ADR-0015 and ADR-0185 (rustls with aws-lc-rs and the
bundled roots)

## Context

The core's goals read the owner's sources from the archive (ADR-0189 section 10), and Gmail is the
first source they need. The owner already grants Google once on the dashboard (ADR-0159 section
6): the stash holds the Web application client `GOOGLE_OAUTH_CLIENT` and the grant
`GOOGLE_OAUTH_TOKEN`, with the scope `gmail.modify` among others. Since ADR-0056 section 5.4 the
runner writes the secrets of `connectors.<name>.secrets` into a key file of each run and removes
it after the run, so a C11 connector can use that grant without a key file of the owner's.

The pieces such a connector needs exist in three places: the garmin plugin has an HTTP/1.1 client
with kept-alive connections and TLS over sockets from the broker (`crates/plugin-garmin/src/net.rs`,
ADR-0151); `paseka-stash` holds the registry entry `google` (token host, token path, services and
their scopes) and parses the client and the grant; `paseka-channels` refreshes the grant for the
connector check with ureq (ADR-0015). The Calendar connector comes next and needs the same pieces.

`gmail.modify` lets its holder send, change, trash and delete mail. A source connector must only
read it.

## Decision

### 1. Home and network

The new module crate `crates/connector-google` (`paseka-connector-google`, class 2, contract C11)
holds every Google source connector. Its library has the pieces they share: `google` (the
registry entry, the run's key, the token refresh), `broker` (the dial through the broker),
`guard` (the read-only guard), `stdio` (the C11 lines), and the Gmail reader `gmail` with its
MIME reader `mime`. Each connector is a binary of the crate: this change adds
`paseka-connector-gmail`; Calendar adds its own binary beside it.

A connector reaches the network only through the runner's broker (ADR-0056 section 5.3): fd 3
named `broker` in `LISTEN_FDNAMES`, one `BrokerRequest` line `{"connect":"host:443"}` per
connection, the connected socket back over `SCM_RIGHTS`, and TLS 1.3 or 1.2 on top with rustls,
aws-lc-rs and the bundled webpki roots. A run opens one connection to the token host and one to
`gmail.googleapis.com`, each kept alive for every request to its host, well within the 32 a run
gets.

### 2. What is shared, what is copied

- **The HTTPS client** moves from the garmin plugin into the new library crate `crates/https`
  (`paseka-https`, class `lib`, users `paseka-plugin-garmin` and `paseka-connector-google`): the
  `Https` trait, the `Client` over a `Dial` with its kept-alive connection, the request head and
  the response parser (`Content-Length` and chunked), and the rustls configuration. Its `request`
  gains a body for the token `POST`. The library opens no socket (ADR-0072): each module's `Dial`
  gets the socket from its broker and hands it to `paseka_https::tls`. The garmin plugin links it
  instead of its own copy and drops its direct `rustls` and `webpki-roots`.
- **The token refresh** uses `paseka-stash`: the registry entry `google` (host, token path,
  service scopes, secret names), `oauth::Client` and `oauth::Grant`, and the new
  `oauth::refresh_form`, the `refresh_token` form that `paseka-channels`' connector check now
  builds with it too. `paseka-stash` lists `paseka-connector-google` among its users.
- **Not reused: ureq.** `paseka-channels`' ureq client resolves and connects by itself; it cannot
  take a socket from the broker, and `paseka-channels` is a module the connector may not link.
- **Copied:** the broker request (about 40 lines: the `BrokerRequest` line, `recvmsg` of the
  reply and its `SCM_RIGHTS` fd) from the garmin plugin, and the `listenfd` take of fd 3 from
  `connector-test`. Both open sockets, which no library may (ADR-0072), and modules never link
  each other; the C11 wire fixes their shape, so the copies cannot drift apart silently. The
  standard base64 is the crate's own short module, as in the other modules.

### 3. The `gmail` manifest

```json
{
  "name": "gmail",
  "version": "0.0.1",
  "contract": "0.3.1",
  "transport": "stdio",
  "command": ["paseka-connector-gmail"],
  "schedule": {"every": 900},
  "source": {"addresses": ["oauth2.googleapis.com:443", "gmail.googleapis.com:443"]},
  "key": "google"
}
```

The owner's record names the grant's secrets: `[connectors.gmail] secrets =
"GOOGLE_OAUTH_CLIENT,GOOGLE_OAUTH_TOKEN"`. The key file holds one `NAME=<JSON string>` line per
secret; the connector JSON-decodes the value after the first `=`.

### 4. A run

1. The `Request` line; a missing field or a `limit` of 0 is `bad_request`.
2. The key: both secrets from the key file, the client and the grant parsed by `paseka-stash`;
   no key file, an unreadable one, a missing secret, a value that is not a JSON string, or one
   that is not a client or a grant is `key_unreadable`. A grant without the scope of `gmail` is
   `auth_failed` before any connection.
3. The refresh: `POST /token` at `oauth2.googleapis.com` with the client and the refresh token.
   HTTP 429, a 5xx or a transport failure is `source_unavailable`; another refusal is
   `auth_failed` with Google's `error` word; an answer whose `scope` no longer holds `gmail` is
   `auth_failed`.
4. The list: `GET /gmail/v1/users/me/messages?maxResults=500&q=<search>[&pageToken=]`, newest
   first, page after page until the cursor's message or the last page. The search is
   `after:<cursor seconds - 1>`, or `newer_than:30d` on a first run.
5. Oldest first, at most `limit` of them: `GET /gmail/v1/users/me/messages/<id>?format=raw`, then
   its `item` line and a `checkpoint` at its cursor. The rest waits for the next run.
6. `done` with the last cursor, or without one when nothing was new.

A Gmail answer outside 2xx ends the run with `rate_limited` for HTTP 429 or Google's status
`RESOURCE_EXHAUSTED`, `auth_failed` for 401 and 403, `source_unavailable` otherwise; the message
names the call, the HTTP status and Google's status word only. No error, stderr line or run record
carries a secret, the access token, Google's own message text or anything of a message.

### 5. Cursor and item

The cursor is `<internalDate in ms>:<message id>` of the last message put. A cut run resumes
after its last checkpoint: the next list stops at that message, so nothing is put twice, and the
archive's `(source, external_id)` drops a double if one comes. `after:` has a resolution of a
second, so the search starts a second early and the id comparison does the rest. A stored cursor
that is not `<ms>:<hex id>` is `bad_cursor`.

An item is:

| Field | Value |
|---|---|
| `external_id` | the message id |
| `at` | `internalDate` in seconds |
| `who` | the `From` header, its encoded words decoded |
| `kind` | `message/rfc822` |
| `text` | the subject, an empty line and the plain-text body: the first `text/plain` part that is not an attachment, quoted-printable or base64 decoded, UTF-8, US-ASCII or ISO-8859-1 to text; Gmail's `snippet` when the message has no such part |
| `bytes_b64` | the original message as Gmail's `raw` gives it |

### 6. Read-only in one place

`guard::ReadOnly` wraps every connection of a run, and every request passes through it. It lets
through only `POST` to the registry's token host and path, and `GET` to `gmail.googleapis.com` on
the path `/gmail/v1/users/me/messages` or `/gmail/v1/users/me/messages/<hex id>`, any query. It
refuses every other method, host or path before a connection is dialed or a byte written: sending,
drafts, import, modify, trash, untrash, delete, batch calls, labels, filters and settings. The
grant's scope stays `gmail.modify`, which the owner already gave; the guard, not the scope, keeps
the connector read-only. Calendar adds its own read paths to the guard.

### 7. The test switch

The feature `loopback-http` of `paseka-connector-google`, off in every release build, adds the
argument `--loopback 127.0.0.1:PORT`: every host is asked from the broker as that loopback
address and spoken to in plain HTTP, so the tests and `ci/connectors_run.py` drive the binary
against a fake Google through a real or fake broker. Without the feature the argument is
`bad_request`. It is an argument, not an environment variable, because the runner's unit does not
pass the environment on.

### 8. Budget

`paseka-connector-gmail`, the static musl release binary, is at most 3,145,728 B (3 MiB):
rustls with aws-lc-rs and its roots, as in `paseka-web`'s 2,752,512 B, plus `serde_json` and the
MIME reader, without the SQLite of the garmin plugin's 3.5 MiB. Section `paseka-connector-gmail`
of `ci/budgets.sh` measures it in job `budgets-1`; budgets-2 already writes its 10 notices. A run
has no RSS or wake-up row: it is not resident, and its unit's `MemoryMax` bounds it (ADR-0056
section 8).

### 9. Tests

- `crates/connector-google/tests/gmail.rs` drives the binary over C11 stdio against a fake Google
  REST server (token endpoint and Gmail) through a fake broker on fd 3: a first run over list
  pages, the item fields, a rerun with nothing new, the `limit` bound with a resumed run, and the
  `error` line of each failure of section 4.
- `crates/connector-google/tests/guard.rs` proves the guard: send, modify, trash, delete and
  label calls refused with nothing dialed or written; the token refresh and Gmail reads passed.
- The builders of both live only in `crates/connector-google/tests/common/mod.rs`.
- `ci/connectors_run.py broker` (job `systemd-units (connectors)`) runs the binary under the
  runner in a real `systemd-run --user` unit with Landlock, its key written from a synthetic
  stash by `connectors.gmail.secrets`, against a fake Google that the broker reaches under an
  owner `allow`, and checks that the key file is gone after the run.

### 10. Not in this change

Release and install wiring (`ci/release.sh` packing the binary and the manifest,
`deploy/install.sh --connector gmail`) follows in its own change.

## Consequences

- The owner turns Gmail on with `enabled` and `[connectors.gmail] secrets`, once the release
  carries the connector; no new consent and no new secret.
- The garmin plugin's HTTP code now lives in `paseka-https`; a fix there reaches both modules.
- Calendar adds a binary, its reader and its guard paths to `paseka-connector-google`, and
  reuses the key, the refresh, the broker dial and `paseka-https` unchanged.
