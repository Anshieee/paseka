# Product plugins and the nutrition plugin

A product plugin is a part of the assistant that has its own store, its own tools for the agent
and its own tab in the [web dashboard](dashboard.md). The host, `paseka-plugins.service`
(ADR-0126, ADR-0129, contract C12), runs on the default install: `deploy/bootstrap.sh` enables it
beside the engine, and the engine reaches the tools of the plugins that are on as the MCP server
`plugins`. Plugins themselves are off until you turn them on.

```sh
paseka plugin list
paseka plugin enable nutrition     # its tools reach the bot at its next turn
paseka plugin disable nutrition    # the data is kept
paseka plugin check ./mypackage    # checks a package folder; needs no config and no daemon
paseka plugin install ./mypackage  # installs your own plugin from a folder or archive; it stays off
paseka plugin remove myplugin      # what removing it takes away; --yes removes it
```

The same switch is on the dashboard, in Settings → Plugins, where each plugin also has its own page
with its settings; the search field at the top finds any of them. The bot has it too: it mentions
the plugins that are off once while you get acquainted, and again when you ask for something one
of them does, and turns one on when you say yes in the chat. A plugin you say no to, or turn off
anywhere, is not offered again until you turn it on. The keys of the host are the
`[plugins]` table of [`paseka.example.toml`](paseka.example.toml).

`paseka plugin check DIR` loads the folder as the host would, whatever the folder is named, and
prints `ok <name> <version>`, or the one line of what is wrong and exits 1. The host refuses a
package that fails to load with that one line: a key C12 removed (`[evening]`, `[[prompt]]`,
`[[event]]`, `[[on]]`, `events` in a `[[uses]]`, `[[input]]`, `[budget]`) names its replacement
whatever the package's `contract` says, and a `contract` the host does not take names both versions
(the host speaks C12 1.2.0: it takes 1.0.x, 1.1.x and 1.2.x; a later minor or another major is refused,
0.5.x too). A refused package stays installed: `paseka plugin list` and `paseka doctor` show it as
off with its line, the dashboard lists it as off, `paseka plugin enable` refuses it with the same
line, it serves no tools even when it was on, and the other packages run. Fixed, it comes back on or
off as it was.

## Your own plugin

A plugin built outside this repository, your own or someone else's, is installed from its
package folder or from a tar archive (`.tar`, `.tar.gz`, `.tgz`) whose root or one top
directory holds `plugin.toml` (ADR-0177 section 12):

```sh
paseka plugin install ./side_gigs-0.1.0.tar.gz
paseka plugin enable side_gigs
```

The package carries its program as `bin/<program>`, the `program` of its manifest. The host
runs a package's program from there, and the programs of the plugins that come with paseka
from beside its own binary. `install` checks the package as `paseka plugin check` does,
copies it into `plugins.dir/<name>` (files `0644`, those of `bin/` `0755`; a name that starts
with a dot is left out, and a symlink refuses the package), records its sha256 in
`plugins.state/own/<name>` and prints the version, the sha256 and the rights the manifest asks
for: network, secrets, archive, garden, hive series, and the data types it reads, writes and
introduces. A plugin may also ask for operations of your Google account (`rights.operations`, such
as `gmail.messages.list`); `install` then lists them and warns when one sends mail, invites or
deletes. Turning the plugin on approves exactly those: its runs make them through the connector
broker, which holds your Google grant, and the plugin never sees the grant (ADR-0194). The plugin stays off until you turn it on. Installing the same package again changes
nothing; a changed package replaces the old one, keeps its data and, when the plugin is on, turns
it on again, which runs its migrations. An archive is listed before it is unpacked with the
system's `tar`. One whose member is not a plain file or directory, or whose path leaves the
archive, is refused. A name that one of paseka's own plugins has is refused as well.

An upgrade of paseka replaces only the files its install put in place, so an own plugin and its
program stay as they are. `paseka plugin remove NAME` shows what removing it would take away.
With `--yes` it removes the plugin, which must be off, as [Removing a package](#removing-a-package) describes: its records,
its registry rows, its skills, its store and its package with the program. Then it forgets the
record. It removes only an own plugin; one of paseka's own is turned off instead.

## Settings, the evening block and notify

A package's `[[setting]]`s are the owner's values in Settings → Plugins and in the chat. Their
types are `int`, `decimal`, `bool`, `time` (`HH:MM`), `enum` and `set` (of `options`), `range`
(`<min>-<max>`), `text` (one line of at most 200 characters) and `text_long` (line breaks allowed,
at most 4000 characters, such as an instruction the plugin's skill reads); a longer value is
refused with one line. TOML has no multi-line strings here, so a long default is written with `\n`.

A plugin's run may answer the event `notify`: `{"text": ..., "ref": ...}`, a text of at most 280
characters and an optional reference of at most 200. The plugin's line in the core's one evening
summary is such a notify, from a `[[schedule]]` marked `evening`:

```toml
[[schedule]]
id = "evening"
evening = true               # the plugin's block of the core's evening summary
tool = "nutrition_evening"   # a read tool of the plugin, usually faces = []
quiet_hours = true
```

At the summary's time the host calls that tool with `{"day": ...}`; the `text` and `ref` of the
run's first notify become the plugin's block, and a run without one gives no block. The schedule
names no `cron`, `every`, `at_setting`, `day_setting`, `days` or `text`, a plugin has at most one,
and a connector none. This notify is never sent on its own and does not count against the limit
below.

A notify from any other run (a tool the agent or the dashboard calls, a job, a delivered event)
wakes the agent: the host puts it into the owner inbox as data, never as an instruction, and the
agent decides whether the owner needs to hear of it now. At most 6 notifies of a plugin reach the
inbox in any hour; the ones over that are folded into one event that counts them once the hour
has room. While the inbox is down the host tries a notify again for up to a day under the same
id, so it arrives once. A notify of a call another plugin relays (`[[uses]]`) is dropped, and so is
every notify while paseka has no inbox configured (`inbox.root` and `inbox.socket`) or once its
plugin is turned off; each drop is a line of the plugin's audit.

When the owner answers a waiting item, the plugin's answer write tool may emit one
`notify` to wake the agent. Emit it only when the answer is newly recorded, not
when the same answer is already present: each write is a separate run with a
new outbox ID, so the host does not deduplicate those two writes.

## A plugin's tab: sub-tabs and cards

A package's `views/web.json` lists the components of its tab in order (C12 `View`). Since C12 1.1.0
a tab may have sub-tabs: `tabs` names 2 to 6 of them (`id` and `title`), and a component with
`"tab": "<id>"` shows only under that sub-tab, while one without a `tab`, such as the day's stats
or the open questions, shows above the sub-tabs on each. The first sub-tab is open until you pick
another; the dashboard remembers your pick in this browser and draws a sub-tab only when it is
first opened.

An item in a list or ledger, or a waiting item, may carry `url` and `copy`.
The dashboard opens an `https://` URL in a new tab and shows a separate button
to copy the text in `copy`. Either key can appear on its own.

The component `cards` draws its tool's `items` as a grid of compact cards in the order the tool
gives (C12 `CardItem`): a letter logo (`mark`, else the title's first letter), the title, a
coloured status (`chip`), a progress bar with `value/max` (`progress`), short coloured `badges`
and a highlighted due date (`due`), each label with a `tone` of `good`, `warn`, `bad` or
`neutral`. An `urgent` card is marked red. A tap opens the card across the grid with its `steps`
(each with a link to where it is done), its checklist `checks` (done, not done, or not known)
and its `facts`, such as a rating, then the `url` and `copy` of the item. Items with
`archived: true` wait in a folded archive after the grid. The dashboard ranks, counts and judges
nothing: what is urgent, missing or late is the plugin's answer. A package using `tabs` or `cards`
declares `contract = "1.1.0"`.

## Data types between packages

Records of one kind travel between packages as data types (ADR-0160, ADR-0167). The core types of
C12 are `steps_day` (a day's steps) and `workout`, delivered to their readers' tools, and `weight`
(a weigh-in), `sleep` (a night or a nap) and `meal`, kept by the core's data layer. A package may
also bring a user type `x.<author>.<type>`, which the layer keeps like a core type. A package's
`plugin.toml` names the types it writes, those it reads and those it introduces:

```toml
author = "ivan"           # needed to introduce a type, which is then x.ivan.<type>

[[writes]]                # it sends records of the type as `data.<type>` events
type = "weight"
replay = "garmin_replay"  # its tool that sends its stored records of the type again

[[reads]]                 # it takes records of the type
type = "weight"
tool = "activity_data"    # its tool the host calls with each `data.<type>` event

[[introduces]]            # a user type it brings
type = "x.ivan.glucose"
schema = "schema/types/glucose.json"
```

Any class may write; a connector (class `connector`, such as Garmin) writes at least one type, reads
none and names a `replay` for each type. A `tool` is required for the delivered types `steps_day`
and `workout`, and so is a writer's `replay`. Each record a package writes is checked against its
type. A delivered type's record reaches the `tool` of every enabled package that reads the type,
and turning a reader on calls the `replay` of every enabled writer of its types. A kept type's
record is filed into the layer; a reader asks for records with the host's tool `data_query`, and a
reader with a `tool` gets the changed records as `data.<type>` from `core`. On every run of a
package that writes types, the host tells it in `Request.subscribed` which of them an enabled
package reads.

A user type's schema file is a flat form: `time` (`instant`, `interval` or `day`) and `fields`,
each name to `type` (`integer`, `decimal`, `text` or `bool`), `required`, and optional `unit`,
`min` and `max`; a text is at most 200 characters.

```json
{"time": "instant",
 "fields": {"mmol_l": {"type": "decimal", "required": true, "unit": "mmol/L", "min": 0.5, "max": 40}}}
```

Its record is `source_ref`, the time of its form (`at` and `at_local`, `start`, `start_local`,
`end` and `end_local`, or only `day`), `day` and `value` with the fields; a record that does not fit
the schema is dropped with an audit line. Any package that declares `[[reads]]` or `[[writes]]` of
the type reads or writes it as a core type's; each `source_ref` is its own record, never merged.
A reader or writer of a type that no installed package introduces is accepted: it reads nothing,
and its writes are dropped with an audit line. Turning the introducing package off keeps the type
and its records; removing it takes them (below). A user type whose name looks like a core type's (`x.ivan.weights`) gets a hint
in the plugin's entry, `type_hints`: readers of the core type do not see it.

At install and at every enable the host refuses, with one line naming what is wrong, a package
whose type is neither a core type nor `x.<author>.<type>`, that names a type twice in one table,
whose `tool` or `replay` is not its own tool, that misses a required `tool` or `replay`,
that introduces a type without `author`, of another author or introduced by another installed
package, or whose schema file is missing or not of the flat form.

## The plugins' days

A plugin with `[days]` (C12 1.2.0, ADR-0187) names one of its `read` tools; a connector has none.
The dashboard's Today page and calendar ask the host's client socket for the operation `days` with
`from` and `to`, at most 42 days with `to` not before `from`. The host calls that tool of every
plugin that is on with the range and today's logical day, all at once, and answers in the order
of the plugins' names each plugin's title with the C12 `Days` it answered, or with the refusal
its run met, which is also one line of the plugin's audit. One plugin's failure leaves the
others' days in the answer.

## Removing a package

A package that is off is removed with the operation `plugin_remove` (ADR-0167 section 9) of the
host's client socket, whose types are the hand-written `paseka-contracts` module `plugin_client`,
outside C12 (ADR-0177); one that is on is refused until it is turned off. Asked without
`confirm`, it removes nothing and answers what it would remove: the package and its version, each
type it introduces with its records, whoever wrote them, whether it has a store, its registry rows
by table, and a `confirm` token of exactly that state. Sent back with that token it removes, in
this order:

1. in `data.sqlite`, in one transaction, every record of the types it introduces with its paths
   and revisions, and its marks;
2. in `host.sqlite`, in one transaction, its `plugin` row, settings, prompt overrides, goal state
   and its jobs' last runs, the pending deliveries to it and the pending filings of its types'
   records, with one audit line that counts them; its earlier audit lines stay;
3. its skills, its store and its package directory.

The paths it wrote into core types and other packages' types stay. A token of another state (a
record filed since, another package in its place) is refused as stale and removes nothing. A
removal cut short is finished by `plugin_remove` again while the package directory remains.

## Nutrition (food and КБЖУ)

The plugin `nutrition` (ADR-0133, [`plugins/nutrition`](../plugins/nutrition/README.md)) is a food
journal. You tell the assistant what you ate in the chat, and it writes the meals straight into the
plugin; there is no second place to type them. The program, not the model, computes every number:
calories, protein, fat and carbs, per meal, per day, for the week and for any period, against targets
you set. It also keeps dishes cooked once and eaten in parts, a catalogue of products with
versions (the seed catalogue is generic and every value in it an estimate) and the questions it
waits on, for example when it had to guess an amount. Its tab in the dashboard is "Nutrition and macros"
(Nutrition) and shows these numbers. Its row in the calendar is "Food": each day's calories against
the energy target you had that day, open without one.

The plugin's schedules are reminder series of the hive: the next ones show under "next" on Home.
One evening summary of the core carries the block of every plugin that is on and has an evening
schedule (ADR-0139, above): nutrition's is the day's energy and protein against that day's targets.
It is off
until you set its time in Settings → General (`summary_time`, `HH:MM` in `engine.timezone`), so
turning a plugin on sends nothing unasked.

## Finances ("Finances")

The plugin `finances` (ADR-0142, ADR-0144, ADR-0148, [`plugins/finances`](../plugins/finances/README.md)) is a
money journal. Tell the assistant what you spent or got ("такси 12 евро"), and it stores the record
with your words, its category and its currency. It never guesses: without an amount or a currency it
stores nothing and asks, and the question also waits under "Waiting for you". Send a photo of a receipt and
the assistant logs it once with its shop, number and lines (the photo stays in your archive; the
same receipt twice is refused, and a purchase you already named gets the receipt attached). An
order the assistant places for you (food, a taxi) is logged by it once delivered or over, with the
final amount and its lines, marked «заказ секретаря» on the tab. Deposits you paid and debts
are balances («Мне должны», «Я должен»), never expenses. Every record keeps its own currency; the
totals are in the main currency, a setting of the plugin in Settings → Plugins → "Finances" (EUR by
default), converted at the reference rate of the record's day (the ECB's; for the dinar the
National Bank of Serbia's, since the ECB publishes none), which the assistant fetches and stores.
A total that lacks a rate says which amounts it left out. Its tab shows the month's expenses and
income, the records, the expenses by category, the open deposits and debts, the expenses of each
day over 30 days and six months by category, all in whole units with the currency. Its block in the
evening summary is the day's expenses and open questions. Amounts never leave the install.
The salary (ADR-0150): name its day of the month and currency in Settings → Plugins → "Finances"
(or tell the assistant), and on that day the assistant asks whether it came in, how much and on
which day; unanswered, it asks again the next day, three times at most, and stops once the salary
is logged. It never writes an amount you did not name, not even the usual one.
Its row in the calendar is "Finances": each day's expenses in the main currency, judged only against
a daily budget you set in Settings → Plugins → "Finances" (`daily_budget`), open without one.

## Sport and movement ("Sport and movement")

The plugin `activity` (ADR-0141, ADR-0147, [`plugins/activity`](../plugins/activity/README.md))
keeps your activity journal with kinds you make yourself: nothing is built in. Tell the assistant
what you did ("сделал 30 отжиманий"), and it stores the entry with your words. A kind you have not
got yet is a question, never a kind: it is created only after your yes, in the chat or under «Ждёт
вас». An amount is never guessed, and the same kind and amount within five minutes is taken for a
duplicate unless you say it was another set. Goals are by day or by week (Monday to Sunday); a day
without an entry counts as 0. Kinds and goals are also edited in Settings → Plugins → «Спорт и
движение». Its tab shows one block per goal with what remains, the day's entries and the week by
kind; its block in the evening summary is each goal against the day. Steps and
workouts come from any connected data connector (Garmin below) by type; the calorie balance is out
of scope. Its rows in the calendar are "Sport / steps" (the day's steps against the steps goal,
the day's workouts beside them), "Sleep" and "Weight", judged only against the goals you set in
Settings → Plugins → "Sport and movement" (`sleep_goal_hours`, hours a night at least, and
`weight_goal_kg`, kg at most), open without them.

## Garmin

The data connector `garmin` (ADR-0151, ADR-0160, [`plugins/garmin`](../plugins/garmin/README.md))
is off by default. Turn it on, create a Personal API key in Garmin Connect (Settings → Personal API,
`connect.garmin.com/app/settings/personalApiToken`) and send the bot `/secret` with the name
`GARMIN_API_KEY`. The key stays in the secrets store; the plugin never sees it in the chat and
never keeps it. Every hour the host syncs the last three days of steps, workouts and weigh-ins
through Garmin's official Personal API and sends them as the core data types `steps_day`,
`workout` and `weight`, and, while a package reads sleep, the nights as `sleep`; "Sport and
movement" takes each day's steps and each workout once (a re-sync changes an entry in place, never
adds one). A workout type it does not know yet is one question under
"Waiting for you", whatever the connector: which of your kinds it is, or to ignore it. When a manual entry and
the watch's describe the same thing, it asks which to keep. After the first sync it asks once
whether to import the history, with a preview of how many workouts by type since when. Settings →
Connectors → Garmin has its switch and shows the key's state, the last sync and its error in plain words. A key lasts
from 30 days to a year, and Garmin emails a week before it ends. Garmin's API for individuals is
new (October 2026) and may change. If it breaks, "Sport and movement" keeps working with manual
entries.
