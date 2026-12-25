# The web dashboard (`paseka-api`)

`paseka-api.service` serves the dashboard on `api.listen`, loopback `127.0.0.1:8760` by default
(ADR-0130). Sign in with a one-time link, valid ten minutes. Send `/dashboard` to the bot, or run
`paseka-api login` as the account that runs it:

```sh
systemctl --user enable --now paseka-api.service
paseka-api login          # prints http://127.0.0.1:8760/#/login/<token>
```

The bot answers `/dashboard` itself, only in the owner's private chat, by running `paseka-api
login` beside it; the model takes no part. The session cookie lasts 30 days.

## Reaching it from another device

The link uses `api.url`, the loopback address by default. To open the dashboard from a phone or
another computer, give it a public HTTPS address and set `api.url` to it; the link from
`/dashboard` then uses that address. Restart `paseka-api.service` after changing `api.url`: it
accepts requests only for that address and its own loopback one. Without a session the public
address shows only the sign-in page and the API refuses every request. A link works once, within
ten minutes, and the bot gives it only in the owner's private chat; its token (32 random bytes)
is after the `#`, which the browser never sends to a server. The session cookie is HttpOnly,
Secure and SameSite=Strict.

### Caddy (the hardening playbook's option)

The hardening playbook's `paseka_hardening_dashboard_public=true`
([deploy/ansible/README.md](../deploy/ansible/README.md#the-dashboards-public-address)) puts
Caddy, from the distribution's packages, in front of `127.0.0.1:8760`. The address is
`<the host's IPv4 with dashes>.sslip.io`, a name that resolves to that IPv4 with no account
anywhere, or the owner's own name in `paseka_hardening_dashboard_domain`. Caddy gets and renews
its certificate itself and redirects HTTP to HTTPS; the firewall opens 80 and 443 only for it.
The run names the address; set it:

```toml
# paseka.toml
[api]
url = "https://203-0-113-7.sslip.io"
```

[Install for agents](install-agent.md#41-a-public-address-the-default) has the command that sets
it on an installed server.

### Tailscale Funnel

With Tailscale already on the host, Funnel is such a proxy instead of Caddy. It gives the machine
a TLS address on the internet (ports 443, 8443 or 10000) without opening a port on the host:

```sh
sudo tailscale funnel --bg --https=8443 http://127.0.0.1:8760
```

```toml
# paseka.toml
[api]
url = "https://<machine>.<tailnet>.ts.net:8443"
```

`tailscale funnel status` shows the address. `tailscale serve` instead of `funnel` keeps the
dashboard inside the tailnet, for the owner's own devices.

### No public address: an SSH tunnel

An owner comfortable with ssh who wants no public address leaves `api.url` unset and opens a tunnel
from their computer first, `ssh -N -L 8760:127.0.0.1:8760 <server>`; the loopback link then works
in that computer's browser. The bot's reply says so when its link is a loopback one.

## Today, the calendar, Agents and Plugins

The dashboard has one dark look and its sections on top: Today with the count of what waits for
you, Goals, Agents, Plugins and Settings. The calendar opens from Today, a plugin's page from Plugins.

Today is your day: the date, the link to the calendar and one line (what is due today and tomorrow,
the questions waiting), then a row of tiles for today's food, steps, sleep and weight. A tile has the
value, the goal and a bar that is full at the goal's lower bound, or at the upper one when there is no
lower; it is green once the goal is met and never amber, because the day still runs. Without a goal
there is no bar, without a value yet a dash; a tile opens its plugin's page.

Below on the left is the calendar's table of the last 7 days, whatever week and layers the calendar
is set to show, and under it "Waiting for you"; on the right are today's meetings (nothing fills them
yet) and your goals. A narrower window has "Waiting for you" above the table and the meetings and goals
below it, on a phone all in one column. What cannot be read says so in its own block, and the rest of
the page stays.

The numbers come from the plugins: each plugin that keeps days answers, per day and per layer, met,
missed or no data, the goal of that day and two or three lines (the "plugin's days", ADR-0187).

The goals on Today are the assistant's record of your goals (ADR-0189 section 12): each live goal
whose next step is yours or that is due today or tomorrow, at most 20, those due first, then the
oldest next step. Each shows its gist, "today" or "tomorrow" when it is due then, "created
automatically, please check" for a goal the assistant drafted, its next step and whose it is, and
its last fact, a link when its source has a web address. The count of those due today or tomorrow
is the one line's "due". When the goals cannot be read, Today says so instead of showing none.

Goals shows every live goal by whose step it is: yours, the assistant's, waiting for others, without
a next step. Goals that look done stand above in a group of their own and ask you to confirm. In each
group the earliest due day comes first, then the newest goal. A goal shows its gist, its next step, its
due day, marked when it is overdue, today or tomorrow, and "created automatically, please check" for a
draft. Press its name to open it in place: when it closes, what happened, newest first with the older
facts behind "Show more", and its sources, a link when a source has a web address. The facts have no
dates.

"Done" and "Not needed" close a goal, after a question unless you confirm one that looks done; the page
cannot bring a closed goal back. An opened goal has a form for its gist, its due day and its next step
with whose it is; an empty day or step means none. After every change the goal is read again, so the
page shows what the server has; a refusal or a lost connection is said on the goal, with what you typed
kept in the form. Closed goals are read only when you turn on "Show closed goals". The page says when
older goals are not shown, and when the goals cannot be read, with a button to try again.

The calendar shows those layers (food, sport and steps, sleep, weight, finances, goals and deadlines,
important days) as a week matrix, green for met, amber for missed, grey for no data, with the total
and the average without today on the right, or as a month of coloured dots; a filter hides a layer,
the arrows and "Today" move. The week is the last 7 days by default; Settings → General → "Calendar
week" switches it to a week from Monday or from Sunday (kept in this browser). A past day opens its
page: each layer's record of the day, except the important days, with a link into its plugin on that
day. The layer of goals and deadlines holds your goals on their due days and your next steps on the
day they remind you, at most three lines a day, the third "+N more" when there are more; a day is
green once all its goals are done and amber once it passed with one not done.

Agents (ADR-0130 section 8) shows what the assistant is doing from the hive: the agents' board,
which opens from a cache at once and refreshes behind; a card's title opens the card, read only:
what it waits for, its rounds with each run, the gate and the judge's verdict, the steers and its
report.
Plugins lists what the bot can take care of, each plugin with its switch, developer ones apart.
"Open" on a plugin that is on leads to its page, drawn from its view spec
([product plugins](plugins.md), for example nutrition with calories, protein, fat and carbs).
The core prompts are edited in Settings → "Assistant settings", behind the warning: they are kept
in a store with the history of versions, the web edits them, and the assistant can only propose a
change (ADR-0138); a proposal waits on Today with the questions.
A past day's page (from the calendar) shows its summary: what happened to you that day from your
mail, chats and the plugins' data, its events with their sources and its people, written at night
or on the day's first opening and then kept (ADR-0188).

## Settings

Every setting lives in Settings (ADR-0130 section 10): General (this browser's language
and calendar week, time, goal nudges, server, session), Plugins (each plugin's switch and, on its
own page, its settings), Connectors, Models and subscriptions, and Assistant settings (the core prompts, behind the warning).
A plugin's page has a gear "Settings" that leads to its settings; the search field at the top finds
any setting, general or of a plugin, and a plugin setting found there can be saved in place.

Connectors (ADR-0159 section 6, ADR-0160 section 6) lists every connector of the registry in the
host's order with what it gives and the state its live check found: connected with the check's
line, not connected with the `/secret <NAME>` to send the bot, or failing with what to do and the
check's line. A connector whose entry has a guide (github, cloudflare) shows its numbered steps with the pages
they open above the `/secret` line or what to do, while it is not connected or failing; google's guide opens
when one of its services is pressed. The checks run on every visit and on "Check again" and may take up to half a minute.
A plugin package of class `connector` (garmin) is on neither Plugins nor Settings → Plugins: its
switch and its own settings are on its page, Settings → Connectors → its name.

A plugin's page has one order: the day bar, the day's summary (on Nutrition one line of calories and
protein, the other values small under it, red only when out of their target), the day's records,
the week Monday to Sunday, then the rest folded. A table shows its main columns (on Nutrition the
day, calories and protein) until "In detail"; every date names its month.

A plugin that reads data types (Sport and movement reads steps, workouts, weight and sleep) has a block
"Sources" at the top of its settings page: one line per installed connector package
that writes one of those types, with the same state words as Connectors, or "Off" while its switch is
off. "Connect" opens the connector's page; "Disconnect" asks first, then turns the package off and
keeps its key in the stash.

General → "Time" shows the zone and the day start (read-only, from `paseka.toml`), the quiet window,
the evening summary's time and the morning summary's time. The morning summary is one message a
day, at 09:00 unless changed, with the reminders of the owner's own goals that are due then; a line
already given in a reply that day is left out, and a line it gave is not offered in a reply again
that day. Nothing due sends nothing, and an empty time turns it off.

The block "Goal nudges" (ADR-0143 section 4) says how the assistant blends what is still missing
for the owner's goals into its replies: on or off, how often, which plugins with goals it never
nudges about (one checkbox per plugin that is on), the lone evening message, whether it reminds of
the next steps and due days of the owner's own goals, and under "More" the limits N a day and M
hours apart (empty means by how often) and when the owner's goals remind: days after the owner's
next step was set or moved, then every so many days, days before a due day, after how many silent
days a step of someone else reminds, and after how many days a draft goal asks whether it is still
needed. The nudge line has no tone setting: it speaks in the assistant's usual voice. Every value
is saved as soon as it is changed; the plugin host checks it and refuses what is out of range.
Plugin goals stay in each plugin's settings.

## Models and subscriptions

Settings → "Models and subscriptions" (ADR-0130 section 9) shows which model and effort each qb
route runs, on which ladder step, and the logins by name with their state and limits; key values
and credential files are never shown. It needs `qb.socket` in `paseka.toml` (the engine's key).
The logins' state and windows need `api.qbd_bearer_file`, which the root install sets to the
gateway's qbd bearer. With a qbd it did not set up, put the bearer of a `[[clients]]` entry of qbd's
config in a file only this account reads and set the key to it (`api.qbd_socket` if qbd is not at
`/run/qb/qb.sock`).

The first row is the conversation, with the model it really runs on: the engine's, as the owner's
`/model` set it, read over its C6 socket (`engine.c6_socket` and `engine.owner_session`); the page
says when it differs from `engine.default_route`. Choosing a model there is the owner's
`/model <alias> --global` (ADR-0130 section 11): the next message runs on it, and so do new
conversations and the engine after a restart. Set `api.models_edit = false` to make the page
read-only. The other rows are changed in qb's own settings, not from the page: qb's config edit
would move the comments of its file. Give a route the install's keys do not name its words with
`[api.routes.<alias>]` `name = "..."` and `note = "..."`.
