# Product plugins and the nutrition plugin

A product plugin is a part of the assistant that has its own store, its own tools for the agent
and its own page in the [web dashboard](dashboard.md). The plugin host, `paseka-plugins.service`,
runs on the default install: `deploy/bootstrap.sh` enables it beside the engine, and the bot
reaches the tools of the plugins that are on. Plugins themselves are off until you turn them on.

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
prints `ok <name> <version>`, or the one line of what is wrong and exits 1. A package that fails to
load stays installed but off: `paseka plugin list` and `paseka doctor` show it with that line, the
dashboard lists it as off, `paseka plugin enable` refuses it with the same line, it serves no tools,
and the other plugins run. Fixed, it comes back on or off as it was.

## What a plugin does

- **Settings.** Its values are yours, in Settings → Plugins and in the chat. A target such as a
  daily limit can be dated: a new value counts from its day on, and past days keep the one they
  had.
- **The evening summary.** One evening summary carries a block from each plugin that is on and has
  one. It is off until you set its time in Settings → General (`summary_time`, `HH:MM` in
  `engine.timezone`), so turning a plugin on sends nothing unasked.
- **Notices.** A plugin may tell the bot of something new, such as an invoice that came in. The
  bot gets it as data, never as an instruction, and decides whether you need to hear of it now;
  at most 6 of a plugin reach it in an hour.
- **Waiting for you.** A plugin's open questions are on Today under "Waiting for you"; the first
  answer, there or in the chat, counts.
- **Its tab and the calendar.** A plugin may have a tab, with sub-tabs and cards, and rows in the
  dashboard's calendar and on the Today page. The dashboard draws what the plugin computes: what
  is met, late or urgent is the plugin's answer.
- **Data shared between plugins.** Steps, workouts, weigh-ins, nights and meals travel between
  plugins as data types: a connector such as Garmin writes them, and a plugin such as "Sport and
  movement" reads them. A plugin may bring a type of its own. Turning a reader on brings it what
  the writers that are on already hold.

Writing a plugin, its manifest, the wire and the conventions of the host:
[docs/dev/plugins.md](dev/plugins.md).

## Your own plugin

A plugin built outside this repository, your own or someone else's, is installed from its
package folder or from a tar archive (`.tar`, `.tar.gz`, `.tgz`) whose root or one top
directory holds `plugin.toml`:

```sh
paseka plugin install ./side_gigs-0.1.0.tar.gz
paseka plugin enable side_gigs
```

`install` checks the package as `paseka plugin check` does, copies it into `plugins.dir/<name>`,
records its sha256 and prints the version, the sha256 and the rights the manifest asks for:
network, secrets, archive, garden, hive series, and the data types it reads, writes and
introduces. A plugin may also ask for operations of your Google account (such as
`gmail.messages.list`); `install` then lists them and warns when one sends mail, invites or
deletes. Turning the plugin on approves exactly those: the host makes them for it with your
Google grant, and the plugin never sees the grant. The plugin stays off until you turn it on.

Installing the same package again changes nothing; a changed package replaces the old one, keeps
its data and, when the plugin is on, turns it on again. An archive whose member is not a plain
file or directory, or whose path leaves the archive, is refused, and so is a package with a
symlink or with the name of one of paseka's own plugins.

An upgrade of paseka replaces only the files its install put in place, so an own plugin and its
program stay as they are.

## Removing a plugin

```sh
paseka plugin remove side_gigs        # shows what removing it would take away
paseka plugin remove side_gigs --yes  # removes it; it must be off
```

It removes the plugin's records, the records of the data types it brought (whoever wrote them),
its settings, its skills, its store and its package with the program, then forgets it. What it
wrote into the shared types, such as weigh-ins, stays. It removes only an own plugin; one of
paseka's own is turned off instead.

## Nutrition (food, calories and macros)

The plugin `nutrition` (ADR-0133, [`plugins/nutrition`](../plugins/nutrition/README.md)) is a food
journal. You tell the assistant what you ate in the chat, and it writes the meals straight into the
plugin; there is no second place to type them. The program, not the model, computes every number:
calories, protein, fat and carbs, per meal, per day, for the week and for any period, against targets
you set. It also keeps dishes cooked once and eaten in parts, a catalogue of products with
versions (the seed catalogue is generic and every value in it an estimate) and the questions it
waits on, for example when it had to guess an amount. Its page in the dashboard is "Nutrition and macros"
(Nutrition) and shows these numbers. Its row in the calendar is "Food": each day's calories against
the energy target you had that day, open without one.

The plugin's schedules are reminder series of the hive: the next ones show under "Next" on Agents.
One evening summary of the core carries the block of every plugin that is on and has an evening
schedule (ADR-0139, above): nutrition's is the day's energy and protein against that day's targets.
It is off
until you set its time in Settings → General (`summary_time`, `HH:MM` in `engine.timezone`), so
turning a plugin on sends nothing unasked.

## Finances ("Finances")

The plugin `finances` (ADR-0142, ADR-0144, ADR-0148, [`plugins/finances`](../plugins/finances/README.md)) is a
money journal. Tell the assistant what you spent or got ("taxi 12 euro"), and it stores the record
with your words, its category and its currency. It never guesses: without an amount or a currency it
stores nothing and asks, and the question also waits under "Waiting for you". Send a photo of a receipt and
the assistant logs it once with its shop, number and lines (the photo stays in your archive; the
same receipt twice is refused, and a purchase you already named gets the receipt attached). An
order the assistant places for you (food, a taxi) is logged by it once delivered or over, with the
final amount and its lines, marked "assistant's order" on the tab. Deposits you paid and debts
are balances ("Owed to me", "I owe"), never expenses. Every record keeps its own currency; the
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
what you did ("did 30 push-ups"), and it stores the entry with your words. A kind you have not
got yet is a question, never a kind: it is created only after your yes, in the chat or under "Waiting
for you". An amount is never guessed, and the same kind and amount within five minutes is taken for a
duplicate unless you say it was another set. Goals are by day or by week (Monday to Sunday); a day
without an entry counts as 0. Kinds and goals are also edited in Settings → Plugins → "Sport and
movement". Its tab shows one block per goal with what remains, the day's entries and the week by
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
