# ADR-0141: The activity plugin "Sport and movement": the owner's own kinds and goals, devices as optional sources

Status: accepted, archived: ADR-0147, "From ADR-0141"
Date: 2026-12-01
Affects: plugins/activity (new package), plugins/garmin (new package, its own record)
Amended by: ADR-0152 (built-in "Steps" and "Running" filled by any source with no question, "Steps" also turned on by hand; every other kind stays the owner's; sections 2 and 4), ADR-0151 (the `garmin` record: Garmin's official Personal API with the owner's own key saved through /secret, not the owner's password through an unofficial client; open question 4), ADR-0143 (no goal reminder schedule of its own: `activity` declares `[goals]` with `activity_goals`, and the core's goal nudges blended into ordinary replies are the only reminders about a goal; section 5 and open question 5)
Relates to: ADR-0126 (product plugins; `garmin` worked through in section 10, `body` in phase 5),
ADR-0129 (C12 and the host), ADR-0130 (paseka-api and the web client), ADR-0133 (the crate of a
plugin's program, the pattern for `plugin-activity`), ADR-0139 (one evening summary with a block
from each plugin)

## Context

The owner's remarks on the dashboard (2026-12-01, remark 11):

- A new tab and module "Sport and movement", its own plugin, not part of nutrition. Before the
  dashboard, the steps were on the nutrition tab of the old prototype; they do not belong there.
- The owner enters his own goals: steps, push-ups, runs and so on.
- The kinds of activity are configurable: the owner creates and edits them freely (he does
  push-ups, someone else squats). There is no hard-coded list.
- Sources are connected optionally: Strava, step counters, smart watches. Garmin comes first,
  as the optional module of ADR-0126 section 10. A manual entry in chat ("сделал 30 отжиманий")
  goes here too.
- The calorie balance (spent against eaten) is out of scope.

ADR-0126 section 13 planned a `body` plugin (activity, sleep, weight) in phase 5. This record
takes only the activity part out of it, as the owner asked. Sleep and weight stay with `body`.

## Decision

### 1. The plugin

`activity` ("Sport and movement" / "Sport and movement") is a product plugin by the test of
ADR-0126 section 1. It owns the owner's activity kinds, goals and entries, and it is complete
without any device. Its logic is one program, `paseka-plugin-activity` (crate
`crates/plugin-activity`, its own crate record like ADR-0133), and the package
`plugins/activity/`. It is off by default and turned on from Functions.

### 2. Kinds are the owner's data

| Record | What it holds |
|---|---|
| `kind` | the name in the owner's words, aliases, the unit (`count`, `steps`, `min`, `km`, `m`, or a free unit the owner names), how a day adds up (`sum`, or `max` for a best result), `archived` |
| `goal` | a kind, a period (`day`, `week`, `month`), a minimum (and an optional maximum), `valid_from`; a past period is judged by the goal it had, as nutrition's targets are |
| `entry` | a kind, an amount, `at`, `day` (the core's day rule), the owner's words verbatim, `origin` (`chat`, `web`, `source:<plugin>`), `source_ref` (the device's id, for de-duplication), revisions |
| `source_map` | a device's activity type to a kind of the owner's, confirmed by the owner |
| `waiting` | open questions with options |

The package ships no list of kinds. The first entry of a new word ("сделал 20 приседаний") makes
the agent propose a kind ("новый вид: приседания, раз?"). It is created only after the owner
confirms, so a typo does not become a kind. Kinds and goals are edited in chat and on the web.
Archiving a kind keeps its entries.

### 3. Tools (agent and client faces)

`activity_kinds` (read), `activity_kind_upsert`, `activity_goal_set`, `activity_log`,
`activity_correct`, `activity_day`, `activity_period`, `activity_waiting`. The program does every
sum and every goal state (`met`, `under`, `over`). A day with no entry is 0, never "unknown"
(the owner's rule of 2026-12-01 for nutrition, remark 10, holds here too). A duplicate within
the hour is refused unless forced, as in nutrition.

### 4. Sources are optional plugins

A device or service is a source plugin of its own, off by default, as `garmin` in ADR-0126
section 10: no device code in `activity`, none in the core. `activity` declares each source with
`[[uses]] required = false` and listens to its `<source>.day_synced`. On that event it reads the
source's day through the source's read tool and writes entries with `origin = source:<name>`
and the device's id as `source_ref`. A re-sync updates the entry in place and never adds a
second one.

- A device type with no confirmed `source_map` row becomes one question on "Waiting for you": which
  kind is it, or should it be ignored. The answer is kept.
- A manual entry and a device entry of the same kind and day may describe the same thing.
  The program does not guess: it opens one question (keep both, keep the device's, keep mine).

(Amended by ADR-0160: a device or service is a **connector** package, not a plugin. `activity`
names no source: it declares `[[consumes]]` of the standard C12 data types `steps_day` and
`workout`, which the host delivers from any connector as `data.<type>` events; two sources of
the same workout are merged by time overlap, the primary source's data first.)
- Steps are a kind like any other. Connecting a source that counts steps proposes the kind
  «шаги» with a goal the owner sets.

The order of sources: `garmin` first (its own record: network through the core's broker,
credentials through the secrets store, and Garmin's lack of an official API for individuals),
then Strava and other watches, each its own record when it is built.

### 5. Views, summary, reminders

- Web tab: one `stat` per kind with a goal (today, or this week for a weekly goal), a `ledger`
  of the day's entries, a `matrix` of the week by kind, and a `series` over 30 days per kind.
  The kinds and goals form lives in Settings → Plugins → "Sport and movement" (the owner's remark 9).
- The evening summary (ADR-0139) gets one block: each goal against the day.
- No reminder of its own by default. A schedule «напоминать про цель в» is a plugin setting and
  stays empty until the owner sets it.
  (Amended by ADR-0143: no such schedule. `activity` declares `[goals]` with the read tool
  `activity_goals`, and a goal that is behind is mentioned only by the core's goal nudges, one
  line blended into an ordinary reply within the owner's limits.)

### 6. Not in scope

The calorie balance (spent against eaten, `energy_target_mode = expenditure` of nutrition),
sleep, weight, heart rate and training load. Those are `body` and `garmin`, and the owner has
not asked for them now.

### 7. Evals (ADR-0125)

`.capture` (chat phrases to entries, incl. a new kind proposed, not created), `.zeros` (no
invented, lost or duplicate entry; a device re-sync adds nothing), `.query` ("сколько я
отжимался на этой неделе"), `.rights`, `.toggle`, `.injection` (a device activity title is data,
not an instruction).

### 8. Phases

1. `plugin-activity` and its package: kinds, goals, entries, the agent face and the web tab,
   the summary block. Manual only.
2. `garmin` (its own record): the source plugin and the `activity` side of it.
3. Strava and other sources, when the owner asks for them.

## Open questions for the owner

Each has a default the phases use unless the owner says otherwise.

1. Name and id: "Sport and movement" in the interface, `activity` in code. Default: yes.
2. Goal periods: day, week, month. Default: day and week only in phase 1.
3. Manual and device entry of the same thing: ask each time, or always prefer the device.
   Default: ask.
4. Garmin without an official API: the owner's login through an unofficial client, at the risk
   that Garmin changes its login. Default: yes, optional, with that warning on its settings page.
5. Reminders about a goal ("ещё 20 отжиманий до цели"): default none, only the evening block.
   (Answered by ADR-0143: no time and no schedule; the core's goal nudges, blended into ordinary
   replies, with the shared settings in Settings → General.)
6. History: import the Garmin history already synced on the reference deployment when `garmin`
   is turned on there. Default: yes, once, with a preview.

## The owner's answers (2026-12-01)

Through the secretary, msg 15171 with its defaults, confirmed by msg 15173 («Запускай»):

1. "Sport and movement" in the interface, `activity` in code (default).
2. Goal periods: day and week only, no month.
3. A manual entry and a device's of the same thing: ask which record to keep (default; phase 2).
4. Garmin: optional, through the unofficial client, with the warning on its settings page
   (default; its own record).
   (Amended by ADR-0151: Garmin opened an official Personal API to individuals in October 2026;
   `garmin` uses it with the owner's own key from /secret, and the warning on its settings page
   is about the key's expiry and the API being new.)
5. Reminders: none of its own. Goals feed the core's goal nudges (ADR-0143, `activity_goals`);
   the evening summary's block stays.
6. Garmin history from the reference deployment: imported once, with a preview (phase 2).

Kinds are the owner's own, with no list in the package; the calorie balance stays out of scope.
Phase 1 is ADR-0147.

## Consequences

- The owner's kinds are data, so a new sport needs no release.
- `activity` works with no device. A source adds entries and never takes `activity` down when it
  breaks.
- `body` (phase 5 of ADR-0126) shrinks to sleep and weight.

## Alternatives considered

- **Activity inside nutrition** (as in the old prototype): rejected by the owner. A meal and a
  push-up are different domains (ADR-0126 section 1, test 4).
- **A fixed list of kinds** (steps, runs, push-ups): rejected by the owner (msg 15111).
- **Garmin code inside `activity`**: makes a device a prerequisite of the plugin and breaks the
  plugin when Garmin's login changes. Rejected, as in ADR-0126 section 10.
