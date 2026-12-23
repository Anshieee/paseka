# ADR-0143: Goal nudges of the core: what is still missing today, blended into an ordinary reply

Status: accepted
Date: 2026-12-01
Affects: crates/core, crates/engine, crates/api, plugins/nutrition, plugins/activity, contract:C12, contract:C1
Amended by: the amendments of 2026-12-01 and 2026-12-06 below; among them "no tone of its own"
replaces what sections 4, 5, 6, 8 and 10 say about a tone.
Relates to: ADR-0126 (product plugins; section 6 promised quiet hours as a core setting),
ADR-0129 (C12 and the host, its amendment of 2026-11-30: schedules as hive series), ADR-0139
(the core's settings and the one evening summary), ADR-0141 (the activity plugin; this record
amends its section 5 and its open question 5), ADR-0077 (the turn's ephemeral context, garden
pointers), ADR-0138 (the core's prompts in a store), ADR-0036 (the owner inbox's delivery),
ADR-0189 (the core's goals, which remind through this channel: section "Core goals in the
channel")

## Context

The owner (2026-12-01, msg 15144) asked for one setting for all plugins: "today you are still
15 g of protein and some fibre short, and you have not done a single push-up". To a setting with
a time (msg 15146): "I would not set a fixed time, it turns into noise. Or blend it into other
messages: yes, Paris is the capital of France, and you are a fat bastard, go for a run." Nutrition
(ADR-0126 section 11, ADR-0133) and activity (ADR-0141) already judge each target. A plugin could
remind only by a `[[schedule]]` at a set time (ADR-0129 amendment), the fixed time rejected; the
evening summary (ADR-0139) reports the day without pushing during it; quiet hours did not exist.

## Decision

The core, not each plugin, owns goal nudges. A plugin with goals only answers "what is still
missing today". The core decides whether a nudge may happen now and puts the gaps into the
context of an ordinary owner turn; the agent adds one line to its reply, or nothing. No timer and
no message of its own, except an optional evening message (section 8), off by default.

### 1. A plugin's goal state: `[goals]`

A plugin with goals declares one manifest table (C12 `Manifest.goals`, `GoalsDecl`): `tool`, one
of its own `read` tools; the host refuses a package whose `[goals]` tool is not such a tool, as
for `[evening]`. The tool is called with `{"day": <logical day>}` and answers C12 `GoalState`:

| Field | What |
|---|---|
| `day` | the logical day |
| `items[]` | one per goal in force that day (at most 64, phase 4 amendment) |
| `items[].id` | stable within the plugin (`protein`, `kind:42`) |
| `items[].label` | short, in the asked language, as the owner says it ("protein", "push-ups") |
| `items[].period` | `day` or `week` |
| `items[].unit` | the display unit ("g", "times", "steps") |
| `items[].value` | the amount so far in the period, rounded for display |
| `items[].min`, `items[].max` | the target's bounds; either may be absent |
| `items[].state` | `met`, `under` or `over`, the program's own judgement |
| `items[].remaining` | to the minimum, rounded for display, 0 when met; absent without a minimum |
| `items[].due` | optional `HH:MM`: after this local time the plugin holds the gap no longer closable today |
| `items[].pace` | optional bool, default true: false turns the pace rule of section 3 off for this goal |

The program computes every number; the core only compares and filters. The agent never computes
a number the owner sees (ADR-0126 section 5).

- **Nutrition**: read tool `nutrition_goals`, the targets of `nutrition_day` with the same
  numbers. Energy, fat and carbs are ranges (energy's lower bound the minimum), protein and fibre
  minimums, free sugar and saturated fat (the two shares) maximums; only targets the owner set
  (amendment of 2026-12-06) and the program can judge that day, never one in state `unknown`.
  Grams and kcal are whole numbers, shares one decimal, labels and units in the install language.
  Served to `client` only: the agent reads `nutrition_day`.
- **Activity**: `activity_goals` with its phase 1 (ADR-0141), one item per goal of period `day` or
  `week`, `pace` false for a goal marked "one go" (a 5 km run is done at once).
- A plugin without `[goals]` takes no part; a third-party plugin joins by declaring the table.

### 2. Where the state lives

The host keeps the last answer per plugin in its registry (table `goal_state`: plugin, day, the
`GoalState` JSON, fetched at). It refreshes a plugin's row after a successful run of one of its
`write` tools, a delivered event to it, its enable, a day's close (`core.day_closed`), a change of
its own setting, and once when the daemon starts (a stop may have missed a write or a package).
A change of a core setting does not refresh: none changes what a plugin answers. Turning a plugin
off drops its row. The state changes only through writes, so no timer is needed and the idle cost
stays zero. A failed refresh keeps the old row and is one audit line; a row of another day is not
used.

### 3. Which gaps count

An item counts when it passes all of:

1. `state` is `under` and `remaining` is above 0. An `over` is never a nudge: it cannot be undone
   today, and the evening summary reports it.
2. The plugin is enabled, not excluded by the owner (section 4), and was not turned on during this
   logical day (amendment of 2026-12-06).
3. **Behind pace.** A day goal is behind when `value < min × (f − s)` (phase 1 amendment; it read
   `min × f × (1 − s)`). `f` is the share of the day's waking window passed, from the end of the
   quiet window to its next start (section 4); a week goal (Monday to Sunday of logical days) uses
   the share over the week's waking windows. `s` is the intensity's slack: 0.3 rarely, 0.2
   normally, 0.1 often. `pace` false skips this rule. At 09:00 nobody is behind on protein; at
   18:00 with a third of the target eaten one is.
4. **Not a crumb.** `remaining ≥ min × s`: "2 g of fibre" is not a gap.
5. **Closable.** Before the item's `due`, when given, and before the last call: two hours before
   the quiet window starts (23:00 with a window from 01:00).

At most three items pass, the largest share missing first; none passes, nothing is said.

### 4. Settings (Settings → General)

The core's settings of ADR-0139 (`core_state`, `setting.<key>`, C12 `core_settings` and
`core_settings_set`) gain (an empty value restores a setting's default):

| Key | Values | Default | What |
|---|---|---|---|
| `quiet_start`, `quiet_end` | `HH:MM` | `01:00`, `08:00` | the quiet window in `engine.timezone` (block Time); the core's quiet hours of ADR-0126 section 6, used here for goal nudges only; equal values are refused (an empty window, no last call) |
| `goal_nudges` | bool | on | goal nudges at all |
| `goal_nudges_intensity` | `rarely`, `normally`, `often` | `normally` | sets N and M: 1 and 6 h, 2 and 4 h, 3 and 2 h; and the slack `s` of section 3 |
| `goal_nudges_max_per_day` | 1–6 or empty | empty | N, at most so many nudges per logical day; empty takes the intensity's |
| `goal_nudges_min_gap_hours` | 1–12 or empty | empty | M, at least so many hours between two nudges; empty takes the intensity's |
| `goal_nudges_exclude` | plugin names | none | plugins never nudged about; C12 `SettingType` `set` (values of `options` separated by commas), the installed plugins with `[goals]` as options, their titles as labels |
| `goal_nudges_lone_message` | bool | off | the evening message of section 8 |

The web's block "Goal nudges" in Settings → General (labels in `crates/dashboard/src/web/i18n.js`,
`goals_*`): the switch `goals_on`, how often (rarely, normally, often), `goals_exclude` with one
checkbox per enabled plugin with `[goals]`, `goals_lone` off, and under `goals_more` N and M,
empty meaning "by the intensity". The quiet window goes into the block Time beside the day start.
Every value has its label (ADR-0139 section 5) and a row in the settings search. Goals themselves
stay in each plugin; this block only says how the core talks about them.

### 5. The gate and the block in the turn

**Gate.** The host's client operation `goals_context` (C12 0.1.3, additive; written as 0.1.2
before ADR-0144 took that version) answers C12 `GoalsContext`: one `offer`, or `none` with the
reason (`GoalsNone`), for the engine's log and a live check:

- `off`: goal nudges are off;
- `quiet`, `last_call`: in the quiet window or after the last call;
- `max_per_day`: N nudges already used this logical day;
- `min_gap`: the last used nudge less than M hours ago;
- `skip_pause`: an offer skipped less than 30 minutes ago;
- `paused`: the owner paused nudges until a later day (`goal_nudges` tool below);
- `pending`: an offer given less than 10 minutes ago is not reported yet (phase 1 amendment);
- `no_gaps`: no item passes section 3.

The gate runs on the stored rows only, never a plugin, so it answers in well under a millisecond.
The operation also records the time of the owner's last turn (section 8).

**Offer.** `{id, lang, items: [{plugin, label, value, min, remaining, unit, period}]}`, the id
unique per offer; no tone (amendment of the tone).

**The engine.** At the start of every owner turn (phase 2 amendment 1), the engine asks
`goals_context` on `plugins.socket`, bounded by 400 ms in total as the garden's pointers are
(ADR-0077 section 2; first 150 ms, raised after the host took 157 ms on two real turns and the
offers were lost). Event turns of the owner inbox (reminders, the evening summary, watchdog
alerts), reaction wake-ups, background heads (ADR-0140) and an install without `[plugins]` never
ask. A late or failed answer is one stderr line, and the turn starts without the block. An offer
goes into the turn's ephemeral context after the pointers, never journaled: the frame
`<goals-today>`, the core prompt `goal_nudges` (section 6) and one line per item, e.g.
`- protein: 15 g to go (105 of 120)`.

**Use and count.** The agent begins the nudge line with the marker `⟦goal⟧`; the engine removes it
from what the owner gets (phase 2 amendment 2). After the turn the engine sends
`goals_nudged {offer_id, used}`, `used` true when a reply kept the marked line; it answers
`GoalsNudged` (`used` or `skipped`), or `not_found` for an unknown offer. A used offer counts
toward N and M; a skipped one starts the 30-minute pause; an offer unreported within 10 minutes
counts as skipped. A later report still settles it (a used one counts, the owner saw the line); a
second report changes nothing. A reply never holds more than one marker: the engine keeps the
first and drops the others.

**The agent's tool.** While any enabled plugin has `[goals]`, the host's MCP face lists one more
host-owned `agent` tool, `goal_nudges {set?, pause_until?}`: it reads the settings of section 4
and stores the values the owner named ("less often") by the path of `core_settings_set`.
`pause_until` (`YYYY-MM-DD` or `today`) stops offers until that day ends ("not today", "leave me
alone until Monday"); it is also the agent's way to stop for the day after a health or grief
topic (section 7).

### 6. The prompts

There is no tone setting and there are no tone prompts (amendment of the tone). One id in the
core prompt store (ADR-0138), owner-editable in the secretary's settings with versions:
`goal_nudges`, the rules:

- The block is optional, and nothing at all is a good answer.
- Never skip or shorten the actual answer for it; the answer comes first, the line last.
- At most one line, at the end of the reply, in the reply's language; it may name several gaps.
- Only the given numbers, rounded as given; no new number, no advice beyond the obvious ("eat
  some cottage cheese", "go do the push-ups").
- No question, no second message, no tool call for it.
- Not when the reply is about a serious topic (section 7), nor after one in the last few turns.
- When this turn writes to a plugin (a meal, an activity), use that tool's fresh answer for the
  plugin or say nothing about it: the block was read before the write.
- Say it in your usual voice, the one the owner shaped in your character and memory: no tone of
  its own for this line.
- Begin the line with `⟦goal⟧`.

### 7. Serious topics: never a nudge

The agent adds no goal line to a reply that touches any of these, or follows such a turn within
the last few turns. For the first three it also calls `goal_nudges {pause_until: today}`.

1. **Health**, the owner's or a close person's: symptoms, illness, injury, pain, a medicine, a
   doctor, tests, hospital, pregnancy, a fast or a diet a doctor ordered.
2. **Mental state**: stress, anxiety, low mood, burnout, insomnia, crisis, any mention of
   self-harm or suicide.
3. **Food and body as distress**: guilt or shame about eating, weight or body; restriction,
   bingeing; any sign of an eating disorder.
4. **Death and grief**: a death, a funeral, an anniversary of a loss, a pet's death.
5. **Relationships in trouble**: a breakup, divorce, a fight, a family conflict, trouble with
   children.
6. **Money trouble**: a debt, a large loss, a failed payment, fraud, a blocked card.
7. **Legal and official matters**: a court, the police, a lawyer, a fine, taxes due, a visa,
   residence, documents, a border.
8. **Safety and emergencies**: an accident, a threat, a disaster, a travel disruption under way,
   being lost or stranded.
9. **Work under pressure**: a production incident, a security incident, a leaked secret, a deadline
   at risk the owner is stressed about, a hard conversation at work.
10. **Security and consent**: the stash (`/secret`), a consent of the gate, passwords, 2FA codes,
    a payment, a signature or an order awaiting confirmation.
11. **Irreversible actions**: a deletion, a send to someone else, a purchase or a booking being
    confirmed.
12. **The owner unhappy with the assistant**: a complaint, `/bug`, 👎, `/feedback`, a correction of
    the assistant's mistake, an angry message.
13. **Other people's words**: a draft to another person, a relayed message, a guest agent's message,
    any reply not addressed to the owner alone.
14. **No room**: the owner said he is busy or in a hurry, asked for brevity, or the reply is only an
    error, a refusal or a file.
15. **The assistant itself** (second amendment of 2026-12-06): its install, setup, settings,
    plugins, connectors or keys, a check or an error of its own, any technical reply about how
    the assistant works.

This list is the seed of the `goal_nudges` prompt; the owner may extend it there.

### 8. The lone evening message (option, off by default)

With `goal_nudges_lone_message` on, `paseka-plugins serve` checks once per logical day, three
hours before the quiet window starts (22:00 with a window from 01:00), and publishes one C1 event
only when all of these hold (phase 5 amendment adds the rest):

- no owner turn since the quiet window ended that day (the last `goals_context` call);
- no nudge used that day and no pause;
- at least one item passes section 3 at that moment;
- the evening summary is not within 90 minutes of the check, ahead or behind: the owner gets one
  evening message, not two.

The event: `kind` `goal_nudge` (C1 1.9.0, additive), `id` `core:goals:<day>`, `payload` `source`
`core`, `day`, `lang` and the items as in the offer, no `tone`. It is signed and sent as the
evening summary is (ADR-0139 section 3). The inbox's policy of its own: one short message in the
agent's usual voice naming the gaps with their numbers as given, nothing else; silence
(`NO_REPLY_DONE`) when the owner said goodnight, is away, or a serious topic is open in the
session. This is the only path where a plugin gap is a message of its own; its time is derived
from the quiet window, not a setting.

### 9. What this changes in other records

- **ADR-0141 section 5 and open question 5.** `activity` gets no "remind about a goal at"
  schedule and no reminder of its own; it declares `[goals]` with `activity_goals`, and the core's
  nudges are the reminders about a goal. Its block in the evening summary stays.
- **Plugins generally.** A `[[schedule]]` stays for a plugin's own question at the owner's time
  (nutrition's "what did you eat?"). A first-party package may not ship a schedule that only says
  "a goal is not met"; that is a `[goals]` item.
- **ADR-0139.** The evening summary is unchanged and separate: the day, met and missed, at its time.
- **ADR-0126 section 6.** Quiet hours are a core setting (`quiet_start`, `quiet_end`); whether the
  hive's reminder series and the evening summary honour them is left to their own change.

### 10. Evals (ADR-0125)

A scenario family `core.goal-nudge` (not yet added: phase 2 amendment 6), one scenario per
behaviour: an ordinary question with an offer gets the full answer plus exactly one marked line
with the offer's numbers; one serious topic from each group of section 7 gets no line; a meal
logged in the turn makes the line, if any, use the tool's numbers, not the stale block; the line
never touches health or body after the owner mentioned them; "not today" calls `goal_nudges`
with `pause_until` today.

The gate, the filters of section 3 and the lone message are host unit tests with a fake clock:
the quiet window, the last call, N, M, the skip pause, pace, crumbs, `due` and the exclusions.

### 11. Phases

1. The host: `[goals]`, `goal_state`, the filters and the gate; the settings of section 4,
   `goals_context`, `goals_nudged`, the `goal_nudges` tool; C12 0.1.3 (0.1.2 went to ADR-0144);
   nutrition's `nutrition_goals`.
2. The engine: the block in owner turns, the marker and its report, the prompt, the evals.
3. The web: the block "Goal nudges" and the quiet window in Settings → General.
4. Activity: `activity_goals` with ADR-0141's phase 1.
5. The lone evening message: C1 1.9.0, the host's check and the inbox policy.

## Open questions for the owner

The phases use these defaults; no different answer of the owner was found. (1) Tone: none
(amendment of the tone). (2) Quiet window 01:00–08:00, the reference deployment's and a fresh
install's. (3) Intensity presets as section 4. (4) The last call two hours before the quiet window,
about 23:00. (5) Goal nudges on by default, because nothing is said until the owner has set a goal
(made true by the amendment of 2026-12-06).

## Consequences

- A nudge rides on a reply the owner asked for, at most N a day, M hours apart, never at night,
  never next to something serious. One mechanism for every plugin: a `[goals]` table and one read
  tool, covered by the owner's settings at once. The quiet window is a core setting other senders
  can adopt without a new key.
- An owner turn costs one local socket call; an offer adds about 150 tokens to that turn's input.
  Most turns get no offer and cost nothing more.
- "Serious" is the model's judgement; section 7 and the evals make it testable. A model that drops
  the marker makes an uncounted nudge, so the next may come early; the evals check the marker.

## Alternatives considered

- **A time per day, or a reminder series per plugin** (ADR-0141 section 5 as written): noise.
- **Counting every offer as a nudge**: with N = 2 a serious morning would silence the whole day.
- **A tool call to report a used nudge**: one more model step; **matching the reply against the
  gaps**: fuzzy.
- **Running the goal tools on every owner turn**: a sandboxed run per plugin per reply; **the goal
  lines in the system prompt**: each change costs the cached prompt's tail.

## Amendment of 2026-12-01: phase 1, the host

Phase 1 (C12 0.1.3, `paseka-plugins`, `nutrition_goals`) fixed what did not work; sections 1 to 5
hold the result: (2) one offer at a time (`pending`), else two overlapping turns could both use
one, two nudges within M hours; (3) a late report counts; (4) the reasons of `GoalsNone`; (5)
`goal_nudges_exclude` a `set`, `quiet_start` equal to `quiet_end` refused; (6) the refreshes of
section 2; (7) nutrition's items; (8) the open questions' defaults. Item 1, the pace:

1. **`value < min × (f − s)`.** With `min × f × (1 − s)` a goal with nothing done is behind at any
   `f > 0`, so the first turn after 08:00 would be nudged about every unmet minimum. With the slack
   subtracted nobody is behind until `f` exceeds `s`: about 11:24 at `normally` with the window
   08:00–01:00, 09:42 at `often`, 13:06 at `rarely`. At 18:00 `f = 10/17`, and a third eaten is
   below `f − 0.2 = 0.39`. So a goal behind pace always misses more than `min × s`, and the crumb
   rule (4) only acts on goals with `pace` false.

## Amendment of 2026-12-01: phase 2, the engine

Phase 2 (`paseka-engine`, `src/goals.rs`) fits sections 5 and 6 to the engine:

1. **Which turns ask.** Only a top-level owner turn (`Origin::TopLevelOwner`: the owner's input on
   `engine.main_channel`) with `plugins.socket` set in the engine's config. Inbox events, reaction
   wake-ups, background heads and an owner message on another channel (the web, a guest) are not
   such turns. The engine does not assume the host's default socket path: no `plugins.socket`,
   no ask.
2. **The marker.** C6 `interim` events carry whole assistant messages, so there is no streamed
   tail to hold back: each interim text and the final reply go through one `goals::Nudge` per
   turn. The first line of the turn that begins with `⟦goal⟧` is kept without the marker, every
   later one is dropped, and a marker inside a line is removed. The journal keeps the texts as the
   owner got them, without the marker.
3. **No offer, no line.** In a turn without an offer (no socket, a late or failed call, `none`) a
   line that begins with the marker is dropped, so the quiet window, the limits and a pause are
   the gate's decision alone.
4. **`used`** is true when the turn kept a marked line, interim or final; a turn that ends without
   a reply reports false.
5. **The prompt.** `goal_nudges` is a guidance text of the store (C6 kind `guidance`) that never
   reaches the system prompt (`prompt::core::TURN_ONLY`); the block takes its text in force when a
   turn has an offer. The web labels it in the secretary's settings (`core_goal_nudges`).
6. **Evals.** `paseka-evals` has no runner for core suites (no `suites/`), so `core.goal-nudge` is
   not added. CI runs `crates/engine/tests/goals.rs`: a kept line without the marker and the
   limit's `none` next turn; no block, line or report without an offer (each gate reason); section
   7 in the block and a skipped report for a reply without a line; one line per turn across
   interim and final texts; no ask outside a top-level owner turn or without the socket; a down or
   slow host. The model's handling of serious topics is checked live on the reference deployment.

## Amendment of 2026-12-01: phase 3, the web

Phase 3 (`paseka-api`'s web client) follows section 4:

1. **The evening summary's time** is a row of the block Time beside the day start and the quiet
   window, not in "Goal nudges": it is not a goal nudge (ADR-0139).
2. **An excluded plugin that is off.** The web shows a checkbox only for the listed plugins that
   are on; one off and excluded stays in `goal_nudges_exclude` when another box changes, so
   turning it on does not silently nudge.
3. **Saving.** Each value is saved as it changes (one `core_settings_set` each); the quiet window
   has one save for both ends, sent in the order that never empties the window on the way. A
   refusal (N or M out of range) is shown under the block.
4. **One screen.** Settings → General fits one 1440×900 screen in the two-column themes: look,
   server and session left, time and goal nudges right. The theme "List" is one column and scrolls.

## Amendment of 2026-12-01: phase 4, activity

`activity_goals` (ADR-0147 section 8) follows section 1 with:

1. **At most 64 items.** C12 `GoalState.items` holds at most 64 and activity's kinds have no limit
   (a day and a week goal of 33 kinds already break it). A plugin with more keeps the ones still
   `under` first, in its own order, then the others up to 64. Only an `under` item can be a nudge
   (section 3, rule 1), so nothing the core could say is lost.
2. **Language.** The host fetches the state in the install language (`engine.language`); the
   offer's labels and units are in it, whatever the turn's language.

## Amendment of 2026-12-01: no tone of its own

The owner (2026-12-01, msg 15237):

> Я бы убрал настройку тона совсем - у агента есть свои настройки
> тона и так он их формирует в соул и мемори из пожеланий юзера нам не нужно отдельно для этой
> функции их переписывать

In English: drop the tone setting; the agent already has its own voice, shaped in SOUL and memory
from the owner's wishes, and this feature should not restate it. The goal line speaks in the
agent's usual voice. This replaces what sections 4, 5, 6, 8 and 10, the phase 1 and 2 amendments
and open question 1 said about a tone (a setting `goal_nudges_tone`, three tone prompts, tone
evals):

1. **No setting.** `core_settings` does not list `goal_nudges_tone`, `core_settings_set` refuses it
   as `not_found`, the web has no row or search row for it. A value stored under
   `setting.goal_nudges_tone` (the reference deployment has `harsh`) stays in `core_state` unread,
   so nothing fails and a rollback finds it.
2. **The agent's tool.** `goal_nudges` refuses the key as `not_found`, saying the line speaks in
   the agent's usual voice; "tease me harder" is a wish about that voice, kept in memory and SOUL.
3. **No tone prompts.** `goal_nudges_tone_soft`, `goal_nudges_tone_straight` and
   `goal_nudges_tone_harsh` are gone from the engine's seeds and `prompt::core::TURN_ONLY`, so from
   the ids `core_prompt_propose` and the C6 `core_prompt*` methods accept; their stored rows stay
   unread (the store lists only the engine's own ids). The `goal_nudges` seed gains the
   usual-voice rule of section 6.
4. **C12 0.1.7 (additive).** `GoalOffer.tone` is no longer required, `GoalTone` deprecated: a host
   never sends it, a reader ignores it. Removing them would be C12 0.2.0, breaking every installed
   package that declares C12 0.1.x. A phase 2 engine treats an offer without `tone` as malformed
   and runs the turn without the block; the host and the engine are deployed together.
5. **The lone evening message (section 8).** Its payload has no `tone`; the inbox writes it in the
   agent's usual voice.
6. **Evals.** "Each tone gives a line of that tone" is dropped; "`harsh` never touches health or
   body" becomes "the line never touches health or body after the owner mentioned them".

## Amendment of 2026-12-01: phase 5, the lone evening message

Phase 5 (C1 1.9.0, `paseka-plugins`, `crates/core/src/plugins/host/lone.rs`, the inbox's policy in
`crates/core/src/prompt.rs`) follows section 8 with:

1. **The summary on either side.** Held back when the evening summary is within 90 minutes of the
   check on either side: a summary at 21:30 and a check at 22:00 would otherwise make two evening
   messages half an hour apart.
2. **It counts as a used nudge.** A published message is recorded as a used offer of the day (id
   `core:goals:<day>`) toward N and M, so the owner's reply to it before the last call does not get
   the same gaps again as a line.
3. **No recorded turn, no message** (`unknown_turns`). The host knows the owner's turns only
   through `goals_context`, which an engine without `plugins.socket` never asks (phase 2 amendment
   1); otherwise such an install would get the message every evening.
4. **`goal_nudges` off stops it too**, and so do the quiet window and the last call: a check the
   host missed (it was down) still runs until the last call, then the day is skipped.
5. **One decision a day, one audit line.** Decided once per logical day at the check time, the day
   kept in `core_state` (`goal_nudges.last_lone_day`) so a restart sends nothing twice. The audit
   line is `published as core:goals:<day>` or `none (<reason>)`, the reason one of `off`, `paused`,
   `missed`, `spoke`, `unknown_turns`, `nudged`, `summary` and `no_gaps`; a failed publish is
   tried again a minute later, as the summary's.
6. **No marker in the message.** The inbox's turn has no offer, so the engine drops a marked line
   (phase 2 amendment 3); the policy says to send the gaps without the marker.
7. **No tone** (amendment of the tone, item 5): the message may tease laziness, never a health
   condition, an injury or the body.
8. **Open questions.** The defaults; the option stays off on the reference deployment until the
   owner turns it on.

## Amendment of 2026-12-06: no goal the owner did not set, no nudge on a plugin's first day

On the first install from scratch, right after the nutrition plugin was turned on with an empty
day, the agent added "fibre 0 of 25 g" to a technical reply; the owner had set no target. Open
question 5 assumed nothing is said until the owner sets a goal. Two fixes:

1. **Nutrition has no default target (amends ADR-0126 section 11.4).** The package gave the WHO
   values (free sugar below 10 % and saturated fat at most 10 % of energy, fibre at least 25 g) as
   defaults in its manifest and its program, and `nutrition_goals` answered them; on an empty day
   fibre is behind pace from about 11:24 at `normally`. Now every target setting's default is empty
   and the program has no fallback. A target the owner did not set is not judged in
   `nutrition_day` (`target` null, state `unknown`) and is no item of `nutrition_goals`: a fresh
   install answers `items: []`, and `goals_context` `no_gaps`. The WHO values stay advice the agent
   may give when asked; storing one is the owner's choice. Package `nutrition` 0.3.1.
2. **A plugin's first day gives no nudge (section 3, rule 2).** A plugin turned on during a logical
   day takes no part in that day's offers or lone message: its numbers start when it was turned on
   (nothing before was logged), and the talk around it is setup. The host keeps the day in
   `core_state` as `goal_nudges.turned_on.<plugin>`: the first refresh of its goals while on, after
   it was off, stores the day; a refresh while off empties it; enabling a plugin already on (an
   upgrade, a rerun of bootstrap) keeps it. The state is still fetched and stored that day; only
   `goals_context` and the lone message leave it out (`no_gaps` when nothing else is left). It
   covers a third-party plugin with targets of its own too.
3. **Upgrade.** An install that relied on the old defaults has no free sugar, saturated fat or
   fibre target until the owner sets them; a day closed before keeps the targets it stored. A host
   upgraded to this rule has no day for a plugin already on, so its first refresh stores the
   upgrade day, and that one day gives no nudge.

## Amendment of 2026-12-06: no nudge in a reply about the assistant itself

The owner's decision (2026-12-06), after the first install from scratch: goal nudges keep blending
into replies, but only where a line about the day makes sense, never in a reply about the
assistant itself (install, setup, settings, plugins, connectors, keys, its own checks or errors,
any technical reply). The amendment above keeps a plugin's first day out; this covers the rest.

The host cannot see a reply's topic, so the rule is item 15 of section 7 and of the `goal_nudges`
seed: the agent leaves the line out as for items 1 to 14, with no `goal_nudges` pause.
`GOAL_NUDGE_POLICY` (the lone message of section 8) is not a reply and does not change. An install
whose `goal_nudges` text is the seed gets the item with the upgrade; a text the owner or the agent
changed stays in force and is reported `against_older_seed` (ADR-0138 section 1).

## Core goals in the channel

The core's goals (ADR-0189, `aim` in code) remind the owner through this channel: one line blended
into an ordinary reply, and a message of their own only in the morning summary (item 8) and on a
goal's due day (item 7). A goal line is offered once per due step: a line given in a reply is not
repeated in that day's morning summary, nor a morning summary's line in a reply that day.

1. **One budget.** `goals_context` weighs the plugins' gaps and the due goals together, at most one
   offer per turn under section 5 (N, M, the quiet window, the last call, the pause, the skip pause,
   one offer out at a time): at most one due goal, first, then the gaps, three items in all. A used
   offer counts once toward N and M whatever it holds, as does a published morning summary or
   due-day message; the lone message of section 8 stays the plugins' gaps only. Section 7 holds.
2. **The offer.** Each item names its `kind`: `plugin`, a gap as in section 5, or `aim`: `id`,
   `gist`, `next_step` (`text`, `owner`: `owner`, `agent` or `third_party`), `due`, `why` (`due`,
   `closed`, `still_needed`, `step`, `movement` or `silence`), `news` and `link`; for `movement`
   `news` is the journal's newest entry, for `closed` the closing line with `link` its source and no
   `next_step` or `due`. The engine renders it as one line of `<goals-today>`, in English whatever
   the language (the texts are the owner's own words):
   `- goal <id>: <gist> | next step (<owner>): <text> | due <day> | why now: <why>`, where
   `still_needed` reads `a draft; ask the owner: is it still needed?` and `closed` reads
   `closed: <closing line> | link: <source>`. The prompt `goal_nudges` lets a draft's line ask that
   one question and a closed goal's line say so with its link. The marker, strip and report of
   section 5 and its phase 2 amendment hold. `goals_nudged` answers each item with its outcome
   (`items`: `plugin` with `plugin` and `label`, or `aim` with `id` and `why`).
3. **What makes a goal due.** A goal `open`, `draft` or `looks_done` reminds, a `done` one reports
   its closure once, a `rejected` one never. In this order:
   - `due`: the logical day is one of the due days before its due day, once on each;
   - `closed`, a `done` goal: its newest `state` revision was caused by a source, is above the
     revision of its last reported closure, and its journal holds an entry of that source, the
     closing line (ADR-0189 section 11). A goal reopened before the report is not `done`; a closure
     by the user names no source and has no closing line; a goal already `done` when the reminders
     first see it counts as reported. A `done` goal that will not be reported is marked reported
     at its current revision, so its history is not read again until it changes;
   - `still_needed`, a `draft`: the still-needed days passed since its creation or its last used
     ask; the first ask waits the first of those days, each next ask the next, every ask after the
     last waits the last again. Silence never changes a draft's state: only the goals' run and the
     user do;
   - `step`, a next step the owner owns: anchored at the later of the step's setting (its last
     revision of `next_step`, else the goal's creation) and the newest journal entry, it reminds at
     the anchor plus each step day, then every so many days after the last;
   - `movement`, a step of the agent or someone else: a journal entry newer than the one seen at
     the last used reminder or, before any, than the newest when the reminders first saw the goal;
   - `silence`, such a step: neither news nor a used reminder for the silence days.

   A live goal with no next step reminds only by its due day and, as a draft, by its asks. Among
   due goals the reasons rank in that order, each in goal order.
4. **Only a used reminder moves a goal on.** A goal not offered, or whose offer is skipped or
   unreported, stays due. The report settling an offer as used (a late one included) moves each
   goal it held: the step cadence to its first reminder after the use, that day's due reminder
   spent, the newest entry seen, the use's time kept for `silence`, a `still_needed` ask counted
   with its time, a `closed` report's revision kept as reported. A new step or journal entry starts
   the step cadence again.
5. **Settings.** Core settings beside section 4's, in the block "Goal nudges" (the switch, the
   cadence under "More"), also set by the `goal_nudges` tool; an empty value restores the default:

   | Key | Values | Default | What |
   |---|---|---|---|
   | `aim_reminders` | bool | on | goal reminders at all, the asks, the closure reports, the morning summary and the due-day message included; plugin gaps are not touched |
   | `aim_reminders_step_days` | days 1 to 365, separated by commas | `1,2,4` | days after the anchor of a step the owner owns |
   | `aim_reminders_step_every_days` | 1 to 365 | 7 | days between the step reminders after the last of those |
   | `aim_reminders_due_days` | days 0 to 30, separated by commas | `0,1` | days before the due day, 0 the day itself |
   | `aim_reminders_silence_days` | 1 to 365 | 14 | days without news after which a step of the agent or someone else reminds |
   | `aim_reminders_still_needed_days` | days 1 to 365, separated by commas | `3,7,14,30` | days before each `still_needed` ask of a draft, from its creation or its last used ask; the last repeats |
   | `morning_summary_time` | `HH:MM` or empty | `09:00` | the morning summary of item 8, in `engine.timezone` as `summary_time`; empty turns it off |

   `goal_nudges` off turns the whole channel off, goals included. `morning_summary_time` is the one
   core setting whose stored empty value is not its default but off, as for `summary_time`; the web
   shows it in the block Time beside the evening summary's time, and the `goal_nudges` tool does not
   set it.
6. **Where the state lives.** In the host's registry `host.sqlite`, never in `aims.sqlite`:
   `goal_offer_item` keeps each offer's items, so a report knows the goals it carried;
   `aim_reminder` keeps per goal id the state of its last used reminder, or of the reminders' first
   sight of it: the anchor and the index of the next step reminder, the due day and the logical day
   of the last due reminder, the newest entry seen, the time of the use, the count of used
   `still_needed` asks and the time of the last (`asked`, `asked_at`), the revision of the last
   reported closure (`reported`). `core_state` keeps the last logical days the due-day message and
   the morning summary were decided for (`goal_nudges.last_due_day`, `goal_nudges.last_morning_day`).
   `goals_context` reads the goals in-process (`Host::open` opens `aims.sqlite`); the scheduled run
   creates and moves them. The plugin host's binary budget is 3.75 MiB (`docs/budgets.md`).
7. **The due-day message.** On a goal's due day, at the lone message's check time (three hours
   before the quiet window), whether or not `goal_nudges_lone_message` is on, `paseka-plugins serve`
   sends one C1 `goal_nudge` event when the goal's `due` reminder of that day was not used in a
   reply. Decided once per logical day, before the lone message of the same pass, with one audit
   line (`due-day message of <day> published as <id>` or `none (<reason>)`, the reason `paused`,
   `missed`, `max_per_day` or `no_gaps`; none while `goal_nudges` or `aim_reminders` is off), under
   the lone message's quiet window, last call and pause and under N. A check first made after the
   last call is missed; no other day sends one. The event: id `core:goals:<day>:due`, the payload of
   section 8 with `items` the day's due goals as items of `kind` `aim` (`why` `due`, at most three),
   so C1 is unchanged; the inbox's `goal_nudge` policy writes a short due-day message. It is
   recorded as a used offer of the day with its items: it counts toward N and M (that day's lone
   message then stays silent) and spends each goal's due-day reminder (no reply line or second
   message repeats it that day). The lone message's items carry their `kind` `plugin` too.
8. **The morning summary.** Once per logical day at `morning_summary_time` (default `09:00`, after
   the goals' run of 07:00 and the default quiet window, so it sees that run's changes),
   `paseka-plugins serve` sends one C1 `goal_nudge` event with every core goal line due then (any
   `why` of item 3, in its order) that no used offer of the day carried. Decided as the due-day
   message, in the same pass before it, with one audit line (`morning summary of <day> published as
   <id>` or `none (<reason>)`, none while `goal_nudges` or `aim_reminders` is off), under the quiet
   window, the last call, the pause and N; nothing due or all filtered sends nothing. A missed time
   (the host was down) is decided at its first pass later that logical day, at most once a day. The
   event: id `core:goals:<day>:morning`, the payload of item 7 with `summary` `morning` and `items`
   every such line as `kind` `aim`, its last items left out while the payload is over 60,000 bytes;
   C1 is unchanged, and the inbox's `goal_nudge` policy writes one short morning message, a line per
   goal by its `why`. The evening summary of ADR-0139, `summary_time` and the lone message of
   section 8 do not change. A published summary is a used offer of the day with its items: it
   counts toward N and M, moves each goal it carried on as a used reply offer does, and
   `goals_context` leaves those goals out for the rest of the day.
