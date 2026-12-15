# ADR-0139: One evening summary of the core, with a block from each plugin; labels of enum values

Status: accepted
Date: 2026-11-30
Affects: crates/core, crates/api, plugins/nutrition, contract:C1, contract:C12
Amended by: ADR-0177 (section 2: the block is a `[[schedule]]` with `evening = true`, not a table
`[evening]`), ADR-0143 (the core has quiet hours, used for goal nudges).
Relates to: ADR-0126 (product plugins, nutrition's evening summary), ADR-0129 (C12 and the host;
its amendment of 2026-11-30 makes each `[[schedule]]` a hive reminder series), ADR-0130 (paseka-api and the web client), ADR-0036
(the owner inbox's delivery into the session), ADR-0101 and ADR-0102 (policies of their own per
event kind)

## Context

The owner's remarks on the dashboard (2026-11-30):

- Remark 8: the nutrition tab has "Вечерняя сводка в", nutrition's `[[setting]] summary_time` and
  its `[[schedule]] evening-summary`. There must be one evening summary for the owner: its time in
  the core's settings, each module adding its own block to it (nutrition: the day's totals against
  the targets), not a message of its own. The module's tab keeps only its own question ("Спрашивать,
  что я ел, в"). If there is no common mechanism yet, the minimum: a core key `summary_time`, and
  nutrition builds its block for it.
- Remark 7: an `enum` setting shows its raw value (`fixed`). Every enum value is to be shown with
  a label in the interface's language. (An enum with one value is already hidden by the client.)
- Remark 9: where the plugins' settings live is not decided yet; this change moves none of them
  and adds no second copy.

Until the amendment of ADR-0129 of 2026-11-30 no `[[schedule]]` ran; since it, each plugin's
schedule whose time the owner set becomes a hive reminder series of that plugin. Nutrition's
`evening-summary` would be a second evening message beside every other plugin's: there was no
common summary to add a block to. This record makes the minimal one. It does not go through the
hive: the inbox exists on every install, the hive only where `[hive_mcp]` names its CLI, and the
summary's numbers are built at its time instead of fetched by the agent.

## Decision

### 1. The core setting `summary_time`

The core has settings of its own, kept by the plugin host in its registry (`core_state`, key
`setting.summary_time`), because the host already keeps the owner's settings and runs on the
owner's logical day. The first is `summary_time`, `HH:MM` in `engine.timezone`, empty by default:
off until the owner sets a time, as the plugins' own times since the ADR-0129 amendment, so that
turning a plugin on sends nothing unasked. C12 gains the client operations `core_settings` (a `SettingEntry`
list) and `core_settings_set` (`key`, `value`); `paseka-api` serves them as
`GET`/`POST /api/core-settings`. The web shows the setting in Settings → General, block Time, beside
the read-only zone and day start, with a line saying that it is one summary with a block from each
function; the settings search (ADR-0130 section 10) has a row for it in `generalSettings()`. A plugin
setting's labels of values (section 4) are searched as well.
`engine.timezone` and `engine.day_start` stay in `paseka.toml`.

### 2. A plugin's block: `[evening]`

Replaced by ADR-0177 section 1: the plugin declares one `[[schedule]]` with `evening = true` and a
`read` tool; at `summary_time` the host runs the tool, and the run's `notify` is the block.
Nutrition's tool is `nutrition_evening`. The first form:

A plugin that has something to say in the evening declares one table in its manifest (C12
`Manifest.evening`, `EveningBlock`): `tool`, one of its own `read` tools, and `text`, a line per
language. The host refuses a package whose `[evening]` tool is not such a tool. The plugin sends
no evening message of its own. Nutrition's `[evening]` is `nutrition_day`; its `summary_time`
setting and its `evening-summary` schedule are removed (the host stops a series made for it, as
for any schedule that went off), and its `ask_time` question stays in its tab and remains a hive
reminder series. The agent's `plugin_settings` can no longer set a nutrition `summary_time`; the
skill says the summary's time is the core's, set in the dashboard.

### 3. One event a day

`paseka-plugins serve`, in the loop that already closes days, looks at `summary_time` in the
logical day of now. At that time, once per logical day (`core_state` `last_summary_day`), it calls
the `[evening]` tool of every enabled plugin with `{"day": <logical day>}`, by name order, and
publishes one C1 event:

- `kind` `evening_summary` (new in C1 1.8.0), `id` `core:evening:<day>`, so a repeat is the same
  event; an id the inbox already holds counts as published;
- `payload` a JSON object: `source` `core`, `summary` `evening`, `day`, `lang` and `blocks`, each
  `plugin`, `title`, `text` and the tool's `result`, or `unavailable` with the refusal's message.
  A payload over 60 000 bytes drops the largest results first.

The packet is signed with the inbox's producer key, which the host reads from `inbox.root`
(read-only, owner-only as the inbox requires), and sent to C1 `publish` on `inbox.socket`. Without
both keys the host says so once and sends no summary. No enabled plugin with a block: nothing is
sent that day. Missed by more than three hours (the host was down): the day is skipped and
audited. A failed publish is tried again every minute within those three hours. A new
`summary_time` wakes the loop at once.

### 4. Delivery

The owner inbox delivers the event into the owner's session as every event (ADR-0036), with a
policy of its own for `evening_summary` (as ADR-0101 and ADR-0102 have for theirs): send the owner
one short message, the day and each block under its title with its numbers against the targets as
given, an unknown value unknown and not zero; no unasked advice or other topics; never a second
summary for the day; silence (`NO_REPLY_DONE`) when the owner said goodnight. The message goes
through the agent's usual reply to Telegram; the host never messages the owner itself.

### 5. Labels of enum values

C12 `Setting.option_labels` (`OptionLabels`, TOML `option_labels_en` and `option_labels_ru`) gives
one label per value of `options`, in order; the host answers them in the asked language as
`SettingEntry.option_labels`; the web shows the label and sends the value; a value without a label
is shown as itself. Nutrition labels `fixed` "Fixed range" / "Фиксированный диапазон". C12 goes to
0.1.1 (additive) and nutrition declares it.

## Consequences

- The owner gets one evening message whatever the number of plugins, at a time set in one place.
  A second plugin adds its block with an `[evening]` table and nothing else.
- The summary costs one agent turn a day when at least one plugin with a block is on.
- Quiet hours are not applied: the owner picks the time. The core's quiet hours (ADR-0143) are for
  goal nudges.
- The time is the owner's local `HH:MM` on the day's offset; on a DST change day the summary may
  come an hour early or late.
- The agent cannot set the core's `summary_time` yet; the owner sets it in the dashboard.
- An install where the host may not read `inbox.root` or reach `inbox.socket` sends no summary
  and says why on stderr; the packaged unit `paseka-plugins.service` reads the home read-only and
  may write `%t/paseka`, so both work there.
- Rolling back to an older host stops the summary and refuses nutrition's 0.1.1 manifest, which
  an older host does not know: roll the package back with the host.
