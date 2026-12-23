# Connectors

A connector brings the owner's data from an outside service into paseka, or gives the assistant a
key to one. Two kinds work side by side:

- **Source connectors**, such as Gmail and Calendar, run on a schedule in the runner
  `paseka-connectors.service` and put what they read into the memory archive. Each run is
  isolated: it reaches only the hosts its manifest names, writes only its own directory, and never
  sees the owner's Google grant.
- **Key connectors** of [the connector registry](#the-connector-registry), such as Garmin, Exa or
  GitHub, are a key in the [stash](secrets.md) that one part of paseka uses.

The runner's commands for the owner:

```sh
paseka-connectors list [--config PATH]        # what the runner connects
paseka-connectors run NAME [--config PATH]    # one run now
paseka-connectors reset NAME [--config PATH]  # forget the stored cursor: the next run starts over
```

`run` exits 0 when the run ended `ok` and 1 otherwise; `reset` refuses, exit 1, while a run of the
connector is in flight. How the runner schedules, isolates and records a run:
[docs/dev/connectors.md](dev/connectors.md).

## The released connectors: Gmail and Calendar

The release archive carries, besides the runner, its sibling `paseka-connectors-https` (the holder
of a run's grant, which the runner starts beside its own binary) and the custom connector wrapper
`paseka-connector-custom` among the binaries, and three connectors under `connectors/`: `gmail` and
`calendar` (ADR-0191) and `test`. `deploy/install.sh` installs every binary into `~/.local/bin` and
`gmail` and `calendar`, each its `connector.json` and its program, into
`${XDG_DATA_HOME:-~/.local/share}/paseka/connectors/<name>`; a later release that drops one removes
it there. `test` goes in only with `deploy/install.sh --connector test --dir DIR`, and
`--connector gmail` or `--connector calendar` with `--dir DIR` puts either into another directory.

Profile full of `deploy/bootstrap.sh` writes `[connectors]` into `paseka.toml` and enables
`paseka-connectors.service`; nothing in the file needs editing by hand:

```toml
[connectors]
dir = "~/.local/share/paseka/connectors"  # absolute in the file
state = "~/.local/state/paseka/connectors/state"
log = "~/.local/state/paseka/connectors/runs.jsonl"
run_dir = "$XDG_RUNTIME_DIR/paseka-connectors"
enabled = "gmail, calendar"

[connectors.gmail]
secrets = "GOOGLE_OAUTH_CLIENT,GOOGLE_OAUTH_TOKEN"

[connectors.calendar]
secrets = "GOOGLE_OAUTH_CLIENT,GOOGLE_OAUTH_TOKEN"
```

A rerun of `bootstrap.sh` over an older `paseka.toml` adds these keys and keeps every one the owner
set. Gmail and Calendar read once the stash holds the google grant: `GOOGLE_OAUTH_CLIENT` and the
`GOOGLE_OAUTH_TOKEN` the dashboard's Settings, Connectors writes when the owner consents (`google`
below), with the `gmail` and `calendar` services checked. Until then each of their runs, every 900
s, is refused `key_unreadable` naming the secret the stash lacks, before any unit starts; the first
run after the consent reads, with no restart. A scheduled run makes only `read` calls (ADR-0191
section 2). By hand, on a host without profile full, `deploy/install.sh --connector gmail --dir DIR
RELEASE_DIR` prints the same keys to set; a `paseka.toml` without `[connectors]` stops the runner
with exit 2 and `paseka-connectors: missing connectors.dir`. `paseka-connectors list` shows what
the runner connects:

```text
gmail stdio every 900s
calendar stdio every 900s
```

## Custom connectors

An own source can run as a custom connector of one of three kinds: `mcp`, an MCP server over
stdio, `cli`, a program that prints one JSON document, or `api`, an HTTPS source read with an API
key from the stash. A custom connector only reads: it runs no tool that may change the source, and
its first runs only explore what the source offers until the goals run writes how to read it. How
one is registered and explored: [docs/dev/connectors.md](dev/connectors.md#custom-connectors).

## The connector registry

A connector is the owner's access to one external service: its key in the stash, the hosts it
reaches and one cheap call that tells whether the key works (ADR-0159). The registry
`paseka_stash::connectors` lists them; `paseka doctor` prints one line per entry, the dashboard's
Settings, Connectors page shows one row per entry, both from `paseka-tg connector NAME`, which sends
the key only in the check's request and never prints it.

| Name | Gives | Stash entry | Check |
|---|---|---|---|
| `garmin` | `source`: the garmin plugin's pulls | `GARMIN_API_KEY` | `POST` of the key-for-token exchange at `personal.connectapi.garmin.com`, `Authorization: ApiKey <key>` |
| `exa` | `tools`: `web_search` and `web_extract` through `paseka-web` | `EXA_API_KEY` | `POST /contents` at `api.exa.ai` of one page with no text, highlights or summary, `x-api-key: <key>` |
| `groq` | `service`: speech to text of voice notes in `paseka-tg` | `GROQ_API_KEY` | `GET /openai/v1/models` at `api.groq.com`, `Authorization: Bearer <key>` |
| `github` | `tools`: the agent's general tools with `{{secret:GITHUB_TOKEN}}` | `GITHUB_TOKEN` | `GET /user` at `api.github.com`, `Authorization: Bearer <token>`, `Accept: application/vnd.github+json` |
| `cloudflare` | `tools`: the agent's general tools with `{{secret:CLOUDFLARE_API_TOKEN}}`; connecting it sets up R2 backups: the host's bucket and the stash entry `CLOUDFLARE_R2_BACKUP` that `paseka-backup` copies each night's snapshot to ([ADR-0163](dev/architecture/adr/0163-cloudflare-r2-backup-target.md)) | `CLOUDFLARE_API_TOKEN` | by the token's prefix: a user's token (`cfut_`) `GET /client/v4/user/tokens/verify`, an account's token (`cfat_`) `GET /client/v4/accounts?per_page=50` then `GET /client/v4/accounts/{account_id}/tokens/verify` of the one account the list holds (an account token reaches only its own; the R2 setup already requires one account), a token without a prefix the user path and, on a refusal there, the account path; at `api.cloudflare.com`, `Authorization: Bearer <token>`, `Accept: application/json` |
| `google` | `tools`: the services the owner's consent granted | `GOOGLE_OAUTH_CLIENT` (the owner's OAuth client), `GOOGLE_OAUTH_TOKEN` (the grant paseka writes) | form `POST /token` at `oauth2.googleapis.com` refreshing the grant: `grant_type=refresh_token`, the client's id and secret and the refresh token |

`google` is one connector with one OAuth client of the owner's own Google Cloud project, published
"In production" and unverified, and seven services, each one scope: `gmail`
(`https://www.googleapis.com/auth/gmail.modify`), `calendar` (`.../auth/calendar`), `drive`
(`.../auth/drive`), `sheets` (`.../auth/spreadsheets`), `docs` (`.../auth/documents`), `contacts`
(`.../auth/contacts`) and `tasks` (`.../auth/tasks`). The owner makes an OAuth client of type Web
application, registers the redirect URI the dashboard shows, `<api.url>/api/connectors/google/callback`
(`http://127.0.0.1:8760/...` through an SSH tunnel is allowed, Google exempts loopback addresses
from https), and sends the JSON Google Cloud Console downloads, `{"web": {"client_id",
"client_secret", ...}}`, with `/secret GOOGLE_OAUTH_CLIENT`; any other value fails the check with
what to send, never echoed. The consent goes through the dashboard, and Google's screen asks for
every service at once: tick the ones you want.

On the dashboard's Settings, Connectors page the `google` row shows one checkbox per service, on
exactly when its scope is granted, and no `/secret` line; revoking is not offered there. Pressing
any checkbox opens `google`'s guide under them. The guide takes the owner through making a Google
Cloud project, enabling the Gmail, Google Calendar, Google Drive, Google Sheets, Google Docs, People
and Google Tasks APIs, the consent screen with audience External published In production (in
Testing Google's grant ends after 7 days; verification is not needed for the owner's own app), the
seven scopes on its Data Access page, an OAuth client of type Web application whose authorized
redirect URI is the one shown in that step with a copy button, and sending its downloaded JSON
with `/secret GOOGLE_OAUTH_CLIENT`. Its last step says that on Google's screen the owner may select
only this service or every other one wanted at once, and they connect automatically; its button
"Continue to Google" opens the consent page. Beside it is an HTML illustration of Google's "Google
hasn't verified this app" screen, with Advanced and the "Go to ... (unsafe)" link it reveals,
captioned as an illustration and not a screenshot, and the note that the app is the owner's own,
so continuing is safe. Back from Google, the page shows one line above the list: granted, or what
went wrong and what to do next; "Check again" keeps it. When a check says "consent again", the
grant was refused or revoked: press a checkbox and consent once more.

The owner connects a key connector by sending the bot `/secret` with the stash entry's name and
the key. An
entry may carry a guide, the steps in English and Russian with the pages they open, which Settings,
Connectors shows on its row while it is not connected or failing (an entry with services, on a
checkbox's press). `github`'s guide explains both
kinds of personal access token: a fine-grained one, limited to the repositories and permissions
chosen, made at `https://github.com/settings/personal-access-tokens/new`, and a classic one, whose
ticked scopes apply to every repository the account reaches, made at
`https://github.com/settings/tokens/new`; the assistant can do on GitHub exactly what the token
allows. The owner grants what they want it to do, sets an expiry date and sends the token with
`/secret GITHUB_TOKEN`. `cloudflare`'s guide recommends an account API token made under Manage Account, Account API
Tokens at `https://dash.cloudflare.com/?to=/:account/api-tokens`, since it belongs to the account,
not to a person, and says a user API token from My Profile works as well; the assistant can do on Cloudflare exactly what the token allows (DNS, sites
and anything else granted), so the owner grants what they want it to do, includes Account, Workers
R2 Storage, Edit for backups to R2, limits the token to the accounts and zones they mean, may set an
expiry date and sends it with `/secret CLOUDFLARE_API_TOKEN`. No GitHub or Cloudflare tool reads
these tokens: the agent writes `{{secret:GITHUB_TOKEN}}` or `{{secret:CLOUDFLARE_API_TOKEN}}` where
a command needs one ([secrets](secrets.md)). Without `EXA_API_KEY` a web tool answers that the
owner should send `/secret EXA_API_KEY`; without `GROQ_API_KEY` a voice note reaches the agent as
its file and a note.

## The secretary's mail and calendar tools

Once `connectors.enabled` lists `gmail` (or `calendar`) and `connectors.run_dir` is set, the
secretary gets its mail tools (`mail_search`, `mail_read`, `mail_draft`, `mail_label`,
`mail_send`, `mail_trash`) or its calendar tools (`calendar_events`, `calendar_add`,
`calendar_delete`) in your own chats, with nothing more to grant. They reach Google only through
the runner, which holds your Google grant; the secretary never sees it. `paseka-connectors.service`
must be running: the tools otherwise answer that the runner is not running.

The secretary reads your mail and calendar, writes drafts, labels and events nobody else sees or
is told about on its own. Sending mail to people, moving a message to the trash and deleting an
event never happen without you: the secretary first shows you exactly what would go out (the
recipients, the subject and the whole text, or which message or event) and asks. Only your next
message in your own chat confirms it, within 15 minutes, and one confirmation sends that one thing
once; a changed text asks again.
