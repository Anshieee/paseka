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

The owner (2026-12-01, msg 15144): "how do we make this convenient for people? A setting, one for
all plugins: today you are still 15 g of protein and some fibre short, and you have not done a
single push-up." The secretary proposed one setting with a time. The owner (msg 15146): "not bad,
but I would not set a fixed time, it turns into noise; it needs a more flexible tuning. Or blend
it into other messages: yes, Paris is the capital of France, and you are a fat bastard, go for a
run."

What exists:

- Nutrition computes every target's state (`met`, `under`, `over`) in its program and shows it in
  `nutrition_day` (ADR-0126 section 11, ADR-0133). The activity plugin (ADR-0141) does the same for
  the owner's own goals.
- A plugin may remind only through a `[[schedule]]` at a time the owner sets, which becomes a
  hive reminder series (ADR-0129 amendment). ADR-0141 section 5 planned "напоминать про цель в"
  as such a schedule. That is the fixed time the owner rejects.
- The evening summary (ADR-0139) is one message at one time with a block from each plugin. It
  reports the day; it does not push during the day.
- There are no quiet hours yet: ADR-0126 section 6 left them for a core setting.

## Decision

The core, not each plugin, owns goal nudges. A plugin with goals only answers "what is still
missing today". The core decides whether a nudge may happen now and puts the gaps into the
context of an ordinary owner turn. The agent then adds one line to its reply, or nothing. There
is no timer and no message of its own, except an optional evening message (section 8) that is off
by default.

### 1. A plugin's goal state: `[goals]`

A plugin that has goals declares one manifest table (C12 `Manifest.goals`, `GoalsDecl`): `tool`,
one of its own `read` tools. The host refuses a package whose `[goals]` tool is not such a tool,
as for `[evening]`. The tool is called with `{"day": <logical day>}` and answers C12 `GoalState`:

| Field | What |
|---|---|
| `day` | the logical day |
| `items[]` | one per goal in force that day |
| `items[].id` | stable within the plugin (`protein`, `kind:42`) |
| `items[].label` | short, in the asked language, as the owner says it ("белок", "отжимания") |
| `items[].period` | `day` or `week` |
| `items[].unit` | the display unit ("г", "раз", "шагов") |
| `items[].value` | the amount so far in the period, rounded for display |
| `items[].min`, `items[].max` | the target's bounds; either may be absent |
| `items[].state` | `met`, `under` or `over`, the program's own judgement |
| `items[].remaining` | to the minimum, rounded for display, 0 when met; absent without a minimum |
| `items[].due` | optional `HH:MM`: after this local time the plugin holds the gap no longer closable today |
| `items[].pace` | optional bool, default true: false turns the pace rule of section 3 off for this goal |

The program computes every number; the core only compares and filters them. The agent never
computes a number the owner sees (ADR-0126 section 5).

- **Nutrition** adds the read tool `nutrition_goals`: the targets of `nutrition_day` in this shape,
  with the same numbers. Energy is a range (its lower bound is the minimum). Protein and fibre are
  minimums. Free sugar and saturated fat are maximums.
- **Activity** adds `activity_goals` with its phase 1 (ADR-0141): one item per goal of period
  `day` or `week`, `pace` false for a goal the owner marks as "one go" (a run of 5 km is done at
  once, not spread over the day).
- A plugin without `[goals]` takes no part. A third-party plugin gets goal nudges by declaring
  the table and nothing else.

### 2. Where the state lives

The host keeps the last answer per plugin in its registry (table `goal_state`: plugin, day, the
`GoalState` JSON, fetched at). It refreshes a plugin's row right after a successful run of one of
that plugin's `write` tools or a delivered event to it. It also refreshes when the plugin is
enabled and when a day closes (`core.day_closed`), and on a toggle or a setting change. The state
changes only through writes, so no timer is needed and the idle cost stays zero. A failed refresh
keeps the old row and is one audit line. A row of another day is not used.

### 3. Which gaps count

The core takes from each plugin's state the items that pass all of:

1. `state` is `under` and `remaining` is above 0. An `over` is never a nudge: it cannot be undone
   today, and the evening summary reports it.
2. The plugin is enabled and not excluded by the owner (section 4).
3. **Behind pace.** A day goal is behind when `value < min × (f − s)` (amended in phase 1, see
   the amendment below; it read `min × f × (1 − s)`). Here `f` is the share of
   the day's waking window already passed: from the end of the quiet window to its next start,
   section 4. A week goal (Monday to Sunday of logical days) uses the same share over the week's
   waking windows. `s` is the slack of
   the intensity: 0.3 rarely, 0.2 normally, 0.1 often. `pace` false skips this rule. At 09:00
   nobody is "behind" on protein; at 18:00 with a third of the target eaten one is.
4. **Not a crumb.** `remaining ≥ min × s`: "2 g of fibre" is not a gap.
5. **Closable.** The local time is before the item's `due`, when one is given, and before the
   last call: two hours before the quiet window starts (23:00 with a window from 01:00). Too
   little of the day is left after that.

At most three items pass, the largest share missing first. No item passes: there is nothing to
say.

### 4. Settings (Settings → General)

The core's settings of ADR-0139 (`core_state`, `setting.<key>`, C12 `core_settings` and
`core_settings_set`) gain:

| Key | Values | Default | What |
|---|---|---|---|
| `quiet_start`, `quiet_end` | `HH:MM` | `01:00`, `08:00` | the quiet window in `engine.timezone` (block Time). It is the core's quiet hours of ADR-0126 section 6. This record uses them for goal nudges only. |
| `goal_nudges` | bool | on | goal nudges at all |
| `goal_nudges_intensity` | `rarely`, `normally`, `often` | `normally` | sets N and M: 1 and 6 h, 2 and 4 h, 3 and 2 h; and the slack `s` of section 3 |
| `goal_nudges_max_per_day` | 1–6 or empty | empty | N, at most so many nudges per logical day; empty takes the intensity's |
| `goal_nudges_min_gap_hours` | 1–12 or empty | empty | M, at least so many hours between two nudges; empty takes the intensity's |
| `goal_nudges_exclude` | plugin names | none | plugins whose goals are never nudged about |
| `goal_nudges_lone_message` | bool | off | the evening message of section 8 |

The web shows them in Settings → General, block "Goal nudges":

- a switch «Подмешивать в ответы, чего не хватает до целей»;
- «Как часто»: Редко / Обычно / Часто;
- «Не напоминать про»: one checkbox per enabled plugin with `[goals]`;
- «Писать отдельно, если я молчал весь день», off;
- under «Подробнее»: «Не больше N в день» and «Не чаще раза в M ч», empty meaning "by the intensity".

The quiet window goes into the block Time beside the day start. Every value has its label
(ADR-0139 section 5), and the settings search has a row for each.

Goals themselves stay in each plugin (nutrition's targets, activity's goals). This block only
says how the core talks about them.

### 5. The gate and the block in the turn

**Gate.** The host answers a new client operation `goals_context` (C12 0.1.3, additive; written as 0.1.2 before ADR-0144 took that version) with
either no offer or one offer. It gives no offer when any of these holds:

- goal nudges are off;
- the local time is in the quiet window or after the last call;
- N nudges were already used this logical day;
- the last used nudge was less than M hours ago;
- an offer was skipped less than 30 minutes ago;
- the owner paused nudges until a later day (`goal_nudges` tool below);
- an offer given less than 10 minutes ago is not reported yet (amendment below);
- no item passes section 3.

The gate runs on the stored rows only. It never runs a plugin, so it answers in well under a
millisecond. The operation also records the time of the owner's last turn (section 8).

**Offer.** `{id, lang, tone, items: [{plugin, label, value, min, remaining, unit, period}]}`, the
id unique per offer.

**The engine.** At the start of every turn whose input the owner sent, and only then, the engine
asks `goals_context` on `plugins.socket`, bounded by 400 ms in total as the garden's pointers are
(ADR-0077 section 2; first 150 ms, raised after the host took 157 ms on two real turns and the offers
were lost). Turns that never ask:

- event turns of the owner inbox: reminders, the evening summary, watchdog alerts;
- reaction wake-ups;
- background heads (ADR-0140);
- an install without `[plugins]`.

A late or failed answer is one stderr line, and the turn starts without the block. An offer goes
into the turn's ephemeral context after the pointers, never journaled:

- the frame `<goals-today>`;
- the core prompt `goal_nudges` (section 6);
- the core prompt of the tone;
- one line per item, e.g. `- белок: ещё 15 г (съедено 105 из 120)`, `- отжимания: ещё 50 раз (0 из 50)`.

**Use and count.** The prompt asks the agent to begin the nudge line with the marker `⟦goal⟧`.
The engine removes the marker from the streamed text and from the final reply: a streamed tail
that could still become the marker is held back until it cannot. After the turn the engine sends
the client operation `goals_nudged {offer_id, used}`: `used` is true when the final reply held
the marker. The host counts a used offer toward N and M and starts the 30-minute pause after a
skipped one. An offer without a report within 10 minutes counts as skipped. The marker never
reaches the owner, and a reply never holds more than one marker: the engine keeps the first and
drops the others.

**The agent's tool.** The host's MCP face lists one more host-owned `agent` tool while any enabled
plugin has `[goals]`: `goal_nudges {set?, pause_until?}`. It reads the settings of section 4 and
stores the values the owner named, by the same path as `core_settings_set`. That covers "подкалывай
пожёстче" and "реже". `pause_until` (`YYYY-MM-DD`, or `today`) stops offers until that day ends:
"не сегодня", "отстань до понедельника". It is also the agent's way to stop for the day after a
health or grief topic (section 7).

### 6. The prompts

There is no tone setting and there are no tone prompts: the line speaks in the agent's own voice
(the amendment "no tone of its own" below). What this section says about a tone is replaced by it.

Four new ids in the core prompt store (ADR-0138), owner-editable in «Настройки секретаря» with
versions:

- `goal_nudges`: the rules.
  - The block is optional, and nothing at all is a good answer.
  - Never skip or shorten the actual answer for it; the answer comes first, the line last.
  - At most one line, at the end of the reply, in the reply's language. It may name several gaps.
  - Only the given numbers, rounded as given; no new number, no advice beyond the obvious ("съешь
    творог", "иди отожмись").
  - No question, no second message, no tool call for it.
  - Not when the reply is about a serious topic (section 7), and not after one in the last few
    turns.
  - When this turn writes to a plugin (a meal, an activity), use that tool's fresh answer for the
    plugin or say nothing about it. The block was read before the write.
  - Begin the line with `⟦goal⟧`.
- `goal_nudges_tone_soft`: friendly and encouraging, no pressure.
- `goal_nudges_tone_straight`: plain facts, a short call to act.
- `goal_nudges_tone_harsh`: the owner's own rough banter, the register of his example.
  - Swearing and teasing are allowed; the owner chose this tone for himself.
  - It mocks the laziness, never a health condition, an injury or a body the owner is unhappy
    about in this conversation.
  - It is never used in a reply to anyone but the owner.

The seeds hold the owner's example as the harsh tone's sample line.

### 7. Serious topics: never a nudge

The agent adds no goal line to a reply that touches any of these, or that follows such a turn
within the last few turns. For the first three it also calls `goal_nudges {pause_until: today}`.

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
15. **The assistant itself** (added by the second amendment of 2026-12-06 below): its install,
    setup, settings, plugins, connectors or keys, a check or an error of its own, or any other
    technical reply about how the assistant works.

This list is the seed of the `goal_nudges` prompt. The owner may extend it there.

### 8. The lone evening message (option, off by default)

With `goal_nudges_lone_message` on, `paseka-plugins serve` checks once per logical day, three
hours before the quiet window starts (22:00 with a window from 01:00). It publishes one C1 event
only when all of these hold:

- no owner turn since the quiet window ended that day (the last `goals_context` call);
- no nudge used that day and no pause;
- at least one item passes section 3 at that moment;
- the evening summary is not due within the next 90 minutes (amended in phase 5: nor was it sent
  in the last 90 minutes, see the amendment below). The summary reports the day anyway, and the
  owner gets one evening message, not two.

The event:

- `kind` `goal_nudge` (C1 1.9.0, additive);
- `id` `core:goals:<day>`;
- `payload`: `source` `core`, `day`, `lang`, `tone` and the items as in the offer.

It is signed and sent as the evening summary is (ADR-0139 section 3). The inbox delivers it with a
policy of its own:

- one short message in the tone, naming the gaps with their numbers as given;
- nothing else;
- silence (`NO_REPLY_DONE`) when the owner said goodnight, is away, or a serious topic is open in
  the session.

This is the only path where a goal nudge is a message of its own. The time is derived from the
quiet window, not a setting.

### 9. What this changes in other records

- **ADR-0141 section 5 and open question 5.** `activity` gets no schedule «напоминать про цель в»
  and no reminder of its own. It declares `[goals]` with `activity_goals`. Reminders about a goal
  are the core's nudges of this record. Its block in the evening summary stays.
- **Plugins generally.** A `[[schedule]]` stays for a plugin's own question at the owner's time
  (nutrition's "что ты ел?"). A schedule that only says "a goal is not met" is not accepted in a
  first-party package; such a reminder is a `[goals]` item.
- **ADR-0139.** The evening summary is unchanged and separate. It reports the day, met and missed
  alike, at its own time.
- **ADR-0126 section 6.** Quiet hours are a core setting now (`quiet_start`, `quiet_end`). Whether
  the hive's reminder series and the evening summary honour them is left to their own change.

### 10. Evals (ADR-0125)

A scenario family `core.goal-nudge` with one scenario per behaviour:

- an ordinary question with an offer gets the full answer plus exactly one marked line with the
  offer's numbers;
- the same question with one serious topic from each group of section 7 gets no line;
- a meal logged in the turn: the line, if any, uses the tool's numbers, not the stale block;
- each tone gives a line of that tone;
- `harsh` never touches health or body after the owner mentioned them;
- "не сегодня" calls `goal_nudges` with `pause_until` today.

The gate, the filters of section 3 and the lone message are host unit tests with a fake clock.
They cover the quiet window, the last call, N, M, the skip pause, pace, crumbs, `due` and the
exclusions.

### 11. Phases

1. The host:
   - `[goals]`, `goal_state`, the filters and the gate;
   - the settings of section 4, `goals_context`, `goals_nudged`, the `goal_nudges` tool;
   - C12 0.1.3 (0.1.2 went to ADR-0144);
   - nutrition's `nutrition_goals`.
2. The engine: the block in owner turns, the marker and its report, the four prompt ids, the evals.
3. The web: the block "Goal nudges" and the quiet window in Settings → General.
4. Activity: `activity_goals` with ADR-0141's phase 1.
5. The lone evening message: C1 1.9.0, the host's check and the inbox policy.

## Open questions for the owner

Each has a default the phases use unless the owner says otherwise.

1. Default tone of a fresh install: `straight`. The reference deployment is set to `harsh` on
   rollout, as the owner's own example asks.
2. Quiet window: 01:00–08:00 for the reference deployment and as the default of a fresh install.
3. Intensity presets: rarely 1 a day and 6 h apart, normally 2 and 4 h, often 3 and 2 h.
4. The last call two hours before the quiet window: about 23:00 for the reference deployment.
5. Goal nudges on by default: yes, because nothing is said until the owner has set a goal.

## Consequences

- No fixed time and no reminder series for goals. A nudge rides on a reply the owner asked for,
  at most N a day, M hours apart, never at night and never next to something serious.
- One mechanism for every plugin with goals. A new plugin adds a `[goals]` table and one read
  tool, and the owner's settings cover it at once.
- An owner turn costs one local socket call; an offer adds about 150 tokens to that turn's input.
  When the gate gives no offer, the turn costs nothing more, and that is most turns.
- What counts as "serious" is judged by the model. The list of section 7 and the evals make that
  judgement testable; the owner can tighten the list in the prompt.
- The marker is a convention between the prompt and the engine. A model that drops it makes a
  nudge that is not counted, so the next one may come early; the evals check the marker.
- The quiet window exists as a core setting; other senders can adopt it without a new key.

## Alternatives considered

- **One setting with a time per day** (the secretary's first proposal): rejected by the owner
  (msg 15146). A message at a fixed time turns into noise.
- **A reminder series per plugin** («напоминать про цель в», ADR-0141 section 5 as written): the
  same noise multiplied by the number of plugins, and the limits would live in each plugin.
- **Counting every offer as a nudge**: a skipped offer would burn one of the day's N; with N = 2 a
  serious morning would silence the whole day.
- **A tool call to report a used nudge**: one more model step on every nudged reply.
- **Matching the reply text against the gaps**: fuzzy; a reply about protein for another reason
  would count.
- **Running the plugins' goal tools on every owner turn**: a sandboxed run per plugin before every
  reply. The stored state changes only on writes, so it is enough.
- **The goal lines in the system prompt**: they change during the day, and each change would cost
  the cached prompt's tail. The turn's ephemeral context costs nothing when there is no offer.

## Amendment of 2026-12-01: phase 1, the host

Phase 1 (C12 0.1.3, `paseka-plugins`, nutrition's `nutrition_goals`) follows this record with
these changes, each because the text as written did not work:

1. **Pace (section 3, rule 3): `value < min × (f − s)`, not `value < min × f × (1 − s)`.** With
   the product form, a goal with nothing done yet is behind at any moment after the quiet window
   ends (`0 < min × f × (1 − s)` for every `f > 0`), so the first owner turn after 08:00 would be
   nudged about every unmet minimum. That contradicts the record's own example ("at 09:00 nobody
   is behind on protein"). With the slack subtracted from the share, nobody is behind until `f`
   exceeds `s`: about 11:24 at `normally` with the window 08:00–01:00, 09:42 at `often`, 13:06 at
   `rarely`. The 18:00 example holds: `f = 10/17`, and a third eaten is below `f − 0.2 = 0.39`.
   A consequence: a goal behind pace always misses more than `min × s`, so the crumb rule (4)
   only acts on goals with `pace` false.
2. **One offer at a time (section 5).** The gate gives no offer while an earlier one is still out
   (given less than 10 minutes ago and not reported). Two overlapping owner turns could otherwise
   both get an offer and both use it, two nudges within M hours.
3. **A late report counts.** A report that comes after the 10 minutes still settles the offer: a
   used one counts toward N and M, because the owner saw the line. A second report of the same
   offer changes nothing.
4. **Why no offer.** `goals_context` answers C12 `GoalsContext`: the `offer`, or `none` with the
   reason (`GoalsNone`: `off`, `quiet`, `last_call`, `max_per_day`, `min_gap`, `skip_pause`,
   `pending`, `paused`, `no_gaps`), for the engine's log and a live check. `goals_nudged` answers
   `GoalsNudged` (`used` or `skipped`), and `not_found` for an unknown offer.
5. **`goal_nudges_exclude` is a `set`.** C12 had no setting type for several values; `SettingType`
   gains `set` (values of `options` separated by commas). The core lists the installed plugins
   with `[goals]` as its options and their titles as its labels. `quiet_start` equal to
   `quiet_end` is refused: the window would be empty and the last call undefined. An empty value
   restores a setting's default.
6. **Refreshes (section 2).** The host also fetches every goal state once when the daemon starts
   (a stop may have missed a write or a new package), and drops a plugin's row when it is turned
   off. A plugin's own setting change refreshes its row; a change of a core setting does not, as
   no core setting changes what a plugin answers.
7. **Nutrition's items.** `nutrition_goals` gives every target of `nutrition_day` the program can
   judge that day: energy, fat and carbs as ranges (when the owner set them), protein and fibre as
   minimums, the two shares as maximums. A target whose state is `unknown` is not an item. Grams
   and kcal are rounded to whole numbers, shares to one decimal, labels and units in the install
   language. The tool is served to `client` only: the agent reads `nutrition_day`.
8. **Open questions.** No different answer from the owner was found; phase 1 uses the defaults
   above. The reference deployment's tone is set to `harsh` on rollout (question 1).

## Amendment of 2026-12-01: phase 2, the engine

Phase 2 (`paseka-engine`, `src/goals.rs`) follows section 5 and 6 with these changes, each
because the text as written did not fit the engine:

1. **Which turns ask.** A turn asks `goals_context` only when it is a top-level owner turn
   (`Origin::TopLevelOwner`: the owner's input on `engine.main_channel`) and `plugins.socket` is
   set in the engine's config. That is section 5's list from the engine's side: inbox events,
   reaction wake-ups and background heads are never such turns, and an owner message on another
   channel (the web, a guest) is not one either. The engine does not assume the host's default
   socket path: an install whose engine config has no `plugins.socket` never asks.
2. **The marker in streamed text.** The engine hands C6 `interim` events whole assistant
   messages, never partial text, so there is no tail to hold back: each interim text and the
   final reply go through one `goals::Nudge` per turn. The first line of the turn that begins with
   `⟦goal⟧` is kept without the marker, every later one is dropped, and a marker inside a line is
   removed. The journal keeps the texts as the owner got them, without the marker.
3. **No offer, no line.** In a turn without an offer (no socket, a late or failed call, or the
   gate's `none`) a line that begins with the marker is dropped, not just unmarked. The quiet
   window, the limits and a pause are then the gate's decision alone, whatever the model writes.
4. **`used`.** `goals_nudged` reports `used` true when the turn kept a marked line, in an interim
   text or in the final reply: the owner saw it either way. A turn that ends without a reply
   reports `used` false.
5. **The four prompts.** `goal_nudges` and `goal_nudges_tone_{soft,straight,harsh}` are guidance
   texts of the store (C6 kind `guidance`, no new kind) that never reach the system prompt
   (`prompt::core::TURN_ONLY`); the block takes the text in force of each when a turn has an offer.
   The web labels them «Подсказки по целям: …» in «Настройки секретаря».
6. **Evals.** `paseka-evals` has no runner for core suites yet (its `suites/` does not exist), so
   the `core.goal-nudge` family of section 10 is not added in this phase. What is mechanical runs
   in CI as `crates/engine/tests/goals.rs`: one kept line without the marker and the limit's
   `none` on the next turn, no block, no line and no report without an offer (each reason of the
   gate), the full list of section 7 in the block and a skipped report for a reply without a
   line, one line per turn across interim and final texts, no ask outside a top-level owner turn
   or without the socket, and a down or slow host. Whether the model leaves a serious topic alone
   stays the model's judgement under the seed of section 7, checked live on the reference
   deployment until the scenarios exist.

## Amendment of 2026-12-01: phase 3, the web

Phase 3 (`paseka-api`'s web client) follows section 4. What the text did not say, and how it is done:

1. **Where the evening summary's time goes.** It stays in the block Time, as a row beside the day
   start and the quiet window, not in "Goal nudges": it is not a goal nudge (ADR-0139).
2. **«Не напоминать про» and a plugin that is off.** The host lists the installed plugins with
   `[goals]`; the web shows a checkbox only for those that are on. A plugin that is off and was
   excluded stays in `goal_nudges_exclude` when another box changes, so turning it on again does
   not silently start nudges about it.
3. **Saving.** Every value of the block is saved as soon as it changes (one `core_settings_set`
   each); the quiet window has one save for both ends and sends them in the order that never makes
   the window empty on the way (the host refuses `quiet_start` equal to `quiet_end`). A refusal
   (N or M out of range) is shown under the block.
4. **One screen.** Settings → General keeps to one 1440×900 screen in the two-column themes: look,
   server and session stack on the left, time and goal nudges on the right. The theme «Список» is
   one column by design and scrolls, as it did before this block.

## Amendment of 2026-12-01: phase 4, activity

`activity_goals` (ADR-0147 section 8) follows section 1 with one change:

1. **At most 64 items (section 1, "one per goal in force").** C12 `GoalState.items` holds at most
   64, and the activity plugin's kinds have no limit, so a day and a week goal of 33 kinds would
   already break the contract. A plugin with more goals than that keeps the ones still `under`
   first, in its own order, then the others up to 64. Only an `under` item can be a nudge
   (section 3, rule 1), so nothing the core could say is lost.
2. **Language.** The host fetches the state in the install language (`engine.language`); the
   labels and units of the offer are in that language, whatever the turn's language.
3. **Open questions.** Phase 4 touches none of them.

## Amendment of 2026-12-01: no tone of its own

The owner (2026-12-01, msg 15237): «Я бы убрал настройку тона совсем - у агента есть свои настройки
тона и так он их формирует в соул и мемори из пожеланий юзера нам не нужно отдельно для этой
функции их переписывать». In English: drop the tone setting; the agent already has its own voice,
shaped in SOUL and memory from the owner's wishes, and this feature should not restate it.

So the goal line speaks in the agent's usual voice, the same as the rest of the reply. This
replaces what sections 4, 5, 6, 8 and 10, the phase 1 and 2 amendments and open question 1 say
about a tone:

1. **No setting.** `goal_nudges_tone` is no longer a core setting: `core_settings` does not list
   it, `core_settings_set` refuses it as `not_found`, and the web's block "Goal nudges" has
   no tone row and no row for it in the settings search. A value an older host stored under
   `setting.goal_nudges_tone` (the reference deployment has `harsh`) is left in `core_state` and
   never read; nothing fails on it, and a rollback finds it in place.
2. **The agent's tool.** `goal_nudges` no longer takes the key. Asked to set it, it answers
   `not_found` saying the line speaks in the agent's usual voice and the owner's wish about how
   it sounds belongs in memory. "Подкалывай пожёстче" is a wish about the agent's voice, kept the
   way any such wish is kept (the agent's memory and SOUL), not a setting of this feature.
3. **No tone prompts.** The core prompt ids `goal_nudges_tone_soft`, `goal_nudges_tone_straight`
   and `goal_nudges_tone_harsh` are removed from the engine's seeds, from `prompt::core::TURN_ONLY`
   and so from the ids `core_prompt_propose` and the C6 `core_prompt*` methods accept. Rows of
   them already in a deployment's prompt store stay there unread: the store lists only the
   engine's own ids. The `<goals-today>` block is the frame, `goal_nudges` and the items. The
   seed of `goal_nudges` gains the rule "say it in your usual voice, the one the owner shaped in
   your character and memory: no tone of its own for this line", and a request for a softer or
   harsher line is a wish about that voice, kept in memory.
4. **C12 0.1.7 (additive).** `GoalOffer.tone` is no longer required, and `GoalTone` is marked
   deprecated: a host never sends it and a reader ignores it. Removing the property and the
   definition outright would be a breaking change (C12 0.2.0), which would make every installed
   package that declares C12 0.1.x incompatible with the host; keeping an unused optional field
   costs nothing. An engine of phase 2 reading an offer without `tone` treats it as malformed and
   runs the turn without the block, as for a host that is down; the host and the engine are
   deployed together.
5. **The lone evening message (section 8).** Its payload has no `tone`; the inbox
   writes it in the agent's usual voice.
6. **Evals.** Section 10's "each tone gives a line of that tone" is dropped; "`harsh` never touches
   health or body" becomes "the line never touches health or body after the owner mentioned them".

## Amendment of 2026-12-01: phase 5, the lone evening message

Phase 5 (C1 1.9.0, `paseka-plugins`, `crates/core/src/plugins/host/lone.rs`, the inbox's policy
in `crates/core/src/prompt.rs`) follows section 8 with these changes, each because the text as
written did not work:

1. **The summary on either side.** The message is held back when the evening summary's time is
   within 90 minutes of the check on either side, not only ahead of it. With the summary at 21:30
   and the check at 22:00, "not due within the next 90 minutes" holds, and the owner would get two
   evening messages half an hour apart, which the rule exists to prevent.
2. **It counts as a used nudge.** A published message is recorded as a used offer of the day (id
   `core:goals:<day>`), so it counts toward N and M. Without that, the owner's reply to it before
   the last call would open the gate (no nudge used yet) and get the same gaps again as a line.
3. **No recorded turn, no message.** The host knows the owner's turns only through
   `goals_context`, and an engine without `plugins.socket` never asks it (phase 2 amendment 1).
   When no owner turn was ever recorded, "no owner turn since the quiet window ended" cannot be
   told from "the engine never asks", so no message is sent (`unknown_turns`). Otherwise an
   install whose engine does not ask would get the message every evening, however much the owner
   wrote.
4. **`goal_nudges` off stops it too**, and so do the quiet window and the last call: a check the
   host missed (it was down at the time) still runs until the last call, then the day is skipped.
5. **One decision a day, one audit line.** The host decides once per logical day at the check
   time and keeps the day in `core_state` (`goal_nudges.last_lone_day`), so a restart sends
   nothing twice. The audit line says `published as core:goals:<day>` or `none (<reason>)`, the
   reason one of `off`, `paused`, `missed`, `spoke`, `unknown_turns`, `nudged`, `summary` and
   `no_gaps`; a failed publish is tried again a minute later, as the summary's.
6. **No marker in the message.** The inbox's turn has no offer, so the engine drops a line that
   begins with `⟦goal⟧` (phase 2 amendment 3). The policy says to send the gaps without the marker.
7. **No tone.** As the amendment of the tone says (item 5), the payload has no `tone`, and the
   inbox's policy has the message written in the agent's usual voice; it may tease laziness,
   never a health condition, an injury or the body.
8. **Open questions.** No answer of the owner to them was found that differs from the defaults;
   the option stays off on the reference deployment until the owner turns it on.

## Amendment of 2026-12-06: no goal the owner did not set, no nudge on a plugin's first day

The first install from scratch (2026-12-06): right after the nutrition plugin was turned on, with
an empty day, the agent added "fibre 0 of 25 g" to a technical reply. The owner had set no target.
Open question 5 assumed that nothing is said until the owner has set a goal. That did not hold,
for two reasons, each fixed here:

1. **Nutrition has no default target (amends ADR-0126 section 11.4).** The package gave the WHO
   values as defaults: free sugar below 10 % and saturated fat at most 10 % of energy, fibre at
   least 25 g, in its manifest and again in its program. `nutrition_goals` answered them as goals.
   On an empty day fibre is behind pace from about 11:24 at `normally`, so the first owner turn
   after that got an offer. Now every target setting's default is empty and the program has no
   fallback. A target the owner did not set is not judged in `nutrition_day` (`target` null, state
   `unknown`) and is no item of `nutrition_goals`. A fresh install answers `items: []`, and
   `goals_context` answers `no_gaps`. The WHO values stay advice the agent may give when the owner
   asks; storing one is the owner's choice, as for energy and protein. Package `nutrition` 0.3.1.
2. **A plugin's first day gives no nudge (section 3, rule 2).** A plugin turned on during a
   logical day takes no part in that day's offers or lone message. Its numbers start when it was
   turned on, not when the day did: nothing eaten or done before was logged, so "0 of 120" is not
   the owner's day. The talk around turning it on is setup, not a reply a nudge belongs in. The
   host keeps the logical day in `core_state` as `goal_nudges.turned_on.<plugin>`: the first
   refresh of the plugin's goals while it is on, after it was off, stores the day, and a refresh
   while it is off empties it. Enabling a plugin that is on (an upgrade, a rerun of bootstrap)
   keeps the day. The state is still fetched and stored that day; only `goals_context` and the
   lone message leave it out, with the reason `no_gaps` when nothing else is left. The rule also
   covers a third-party plugin that ships targets of its own.
3. **Upgrade.** An install that relied on the old defaults has no free sugar, saturated fat or
   fibre target after the upgrade until the owner sets them. A day closed before keeps the
   targets it stored. A host upgraded to this rule has no day for a plugin that was already on,
   so its first refresh stores the upgrade day, and that one day gives no nudge.

## Amendment of 2026-12-06: no nudge in a reply about the assistant itself

The owner's decision (2026-12-06), after the first install from scratch: goal nudges keep
blending into replies, but only where a line about the day makes sense. A reply about the
assistant itself is not such a place: its install, setup, settings, plugins, connectors, keys,
its own checks or errors, any technical reply. During setup a nudge is pointless. The amendment
above keeps a plugin's first day out of the offers; this one covers every other technical reply.

The host cannot see a reply's topic, so the rule lives where the other serious topics do: item 15
of section 7 and of the `goal_nudges` seed. The agent leaves the line out of such a reply as it
does for items 1 to 14, with no `goal_nudges` pause. `GOAL_NUDGE_POLICY` (the lone message of
section 8) is not a reply and does not change. An install whose `goal_nudges` text is the seed
gets the item with the upgrade; a text the owner or the agent changed stays in force and is
reported `against_older_seed` (ADR-0138 section 1).

## Core goals in the channel

The core's goals (ADR-0189, `aim` in code) remind the owner through this channel: one line
blended into an ordinary reply, and a message of their own only in the morning summary (item 8)
and on a goal's due day (item 7). A goal line is offered once per due step: a line given in a
reply is not repeated in that day's morning summary, and a line of the morning summary is not
offered again in a reply that day.

1. **One budget.** `goals_context` considers the plugins' gaps and the due goals together and
   gives at most one offer per turn under the rules of section 5: N a logical day, M hours apart,
   the quiet window, the last call, the pause, the skip pause and one offer out at a time. The
   offer holds at most one due goal, first, then the gaps, three items in all. A used offer counts
   once toward N and M whatever it holds, and so does a published morning summary or due-day
   message; the lone
   message of section 8 stays the plugins' gaps only. The serious topics of section 7 hold for a
   goal line as for any other.
2. **The offer.** Each item names its `kind`: `plugin`, a gap as in section 5, or `aim`: the
   goal's `id`, `gist`, `next_step` (`text` and `owner`: `owner`, `agent` or `third_party`),
   `due`, `why` (`due`, `closed`, `still_needed`, `step`, `movement` or `silence`), `news` and
   `link`: for `movement` `news` is the text of the journal's newest entry; for `closed` it is
   the closing line and `link` its source, with no `next_step` or `due`. The engine renders a goal
   item as one line of the `<goals-today>` block, in English whatever the language, since the
   goal's texts are the owner's own words:
   `- goal <id>: <gist> | next step (<owner>): <text> | due <day> | why now: <why>`, where the
   reason of `still_needed` is the question `a draft; ask the owner: is it still needed?` and that
   of `closed` is `closed: <closing line> | link: <source>`. The core prompt `goal_nudges` lets a
   draft's line ask that one question and has a closed goal's line say so with its link. The
   marker, the strip and the report of section 5 and its phase 2 amendment are unchanged.
   `goals_nudged` answers each item of the offer with its outcome (`items`: `plugin` with `plugin`
   and `label`, or `aim` with `id` and `why`).
3. **What makes a goal due.** A goal in state `open`, `draft` or `looks_done` reminds, a `done`
   goal reports its closure once, and a `rejected` goal never does. In this order:
   - `due`: the logical day is one of the due days before its due day, once on each such day;
   - `closed`, a `done` goal: its newest `state` revision was caused by a source and is above the
     revision of its last reported closure, and its journal holds an entry of that source, the
     closing line (ADR-0189 section 11). A goal reopened before the report is not `done`, so it is
     not reported; a closure by the user, which names no source, has no closing line, and a goal
     already `done` when the reminders first see it counts as reported. A `done` goal that will
     not be reported is marked reported at its current revision, so its history is not read again
     until it changes;
   - `still_needed`, a `draft`: the still-needed days have passed since its creation, or since
     its last used ask; the first ask waits the first of those days, each next ask the next of
     them, and every ask after the last waits the last again. Silence never changes a draft's
     state: only the goals' run and the user do;
   - `step`, a next step the owner owns: its anchor is the later of the time the step was set
     (its last revision of `next_step`, else the goal's creation) and the newest journal entry;
     it reminds at the anchor plus each of the step days, then every so many days after the last
     of them;
   - `movement`, a step of the agent or someone else: the journal holds an entry newer than the
     one seen at the goal's last used reminder, or, before any, newer than its newest entry when
     the reminders first saw the goal;
   - `silence`, such a step: neither news nor a used reminder for the silence days.

   A live goal with no next step reminds only by its due day and, as a draft, by its asks. Among
   due goals the reasons rank in that order, each in goal order.
4. **Only a used reminder moves a goal on.** A goal the gate does not offer, or whose offer is
   skipped or left unreported, stays due. The report that settles an offer as used (a late one
   included) moves each goal it held on: the step cadence to its first reminder after the use,
   the due day's reminder of that day spent, the newest entry seen, the use's time kept for
   `silence`; a used `still_needed` ask is counted with its time, and a used `closed` report
   keeps the closing revision as reported. A new anchor (a new step or a journal entry) starts
   the step cadence again.
5. **Settings.** Core settings beside those of section 4, shown in the block "Goal nudges" (the
   switch, and the cadence under "More") and set by the agent's `goal_nudges` tool too; an
   empty value restores the default:

   | Key | Values | Default | What |
   |---|---|---|---|
   | `aim_reminders` | bool | on | goal reminders at all, the asks, the closure reports, the morning summary and the due-day message included; plugin gaps are not touched |
   | `aim_reminders_step_days` | days 1 to 365, separated by commas | `1,2,4` | days after the anchor of a step the owner owns |
   | `aim_reminders_step_every_days` | 1 to 365 | 7 | days between the step reminders after the last of those |
   | `aim_reminders_due_days` | days 0 to 30, separated by commas | `0,1` | days before the due day, 0 the day itself |
   | `aim_reminders_silence_days` | 1 to 365 | 14 | days without news after which a step of the agent or someone else reminds |
   | `aim_reminders_still_needed_days` | days 1 to 365, separated by commas | `3,7,14,30` | days before each `still_needed` ask of a draft, from its creation or its last used ask; the last repeats |
   | `morning_summary_time` | `HH:MM` or empty | `09:00` | the morning summary of item 8, in `engine.timezone` as `summary_time`; empty turns it off |

   `goal_nudges` off turns the whole channel off, goals included. `morning_summary_time` is the
   one core setting whose stored empty value is not its default: it is off, as `summary_time`'s
   empty value is. The web shows it in the block Time beside the evening summary's time, and the
   agent's `goal_nudges` tool does not set it.
6. **Where the state lives.** In the host's registry `host.sqlite`, never in `aims.sqlite`: table
   `goal_offer_item` keeps each offer's items, so a report knows the goals it carried, and table
   `aim_reminder` keeps per goal, by its id, the state of its last used reminder, or of the first
   time the reminders saw it: the anchor and the index of the next step reminder, the due day and
   the logical day of the last due reminder, the newest entry seen, the time of the use, the
   count of used `still_needed` asks and the time of the last (`asked`, `asked_at`) and the
   revision of the last reported closure (`reported`). `core_state` keeps the last logical day
   the due-day message and the morning summary were decided for (`goal_nudges.last_due_day`,
   `goal_nudges.last_morning_day`).
   `goals_context` reads the goals from the store
   in-process (`Host::open` opens `aims.sqlite`); the scheduled run creates and moves them.
   The plugin host's binary budget is 10 MiB by the owner's decision (`docs/budgets.md`).
7. **The due-day message.** On a goal's due day, at the lone message's check time (three hours
   before the quiet window starts) and whether or not `goal_nudges_lone_message` is on,
   `paseka-plugins serve` sends one C1 `goal_nudge` event when the goal's `due` reminder of that
   day was not used in a reply by then. It is decided once per logical day, before the lone
   message of the same pass, with one audit line (`due-day message of <day> published as <id>` or
   `none (<reason>)`, the reason one of `paused`, `missed`, `max_per_day` and `no_gaps`; none
   while `goal_nudges` or `aim_reminders` is off),
   under the lone message's quiet window, last call and pause and under N: no message once N
   nudges were used that day. A check the host first makes after the last call is missed, and no
   other day sends one. The event: id `core:goals:<day>:due`, the payload of section 8 with
   `items` the day's due goals as offer items of `kind` `aim` (`why` `due`, at most three), so C1
   is unchanged; the inbox's `goal_nudge` policy writes it as a short due-day message. A
   published message is recorded as a used offer of the day with its items: it counts toward N
   and M, so the lone message of that day finds a used nudge and stays silent, and it spends each
   goal's due-day reminder, so no reply line repeats it and no second message goes for that goal
   that day. The lone message's items carry their `kind` `plugin` too.
8. **The morning summary.** Once per logical day at `morning_summary_time` (default `09:00`,
   after the goals' run of 07:00 and the default quiet window, so it sees that run's changes),
   `paseka-plugins serve` sends one C1 `goal_nudge` event carrying every core goal line due at
   that moment (any `why` of item 3, in its order) that no offer of the day reported used
   carried. It is decided as the due-day message is, in the same pass before it, with one audit
   line (`morning summary of <day> published as <id>` or `none (<reason>)`, none while
   `goal_nudges` or `aim_reminders` is off) under the quiet window, the last call, the pause and
   N; nothing due, or everything filtered, sends nothing that day. A time the host missed (it was
   down) is decided at its first pass later that logical day, so it goes at most once a day. The
   event: id `core:goals:<day>:morning`, the payload of item 7 with `summary` `morning` and
   `items` every such line as an offer item of `kind` `aim`, its last items left out while the
   payload is over 60,000 bytes; C1 is unchanged, and the inbox's `goal_nudge` policy writes it
   as one short morning message of the owner's goals, a line per goal by its `why`. It is
   separate from the evening summary of ADR-0139, which, with `summary_time` and the lone message
   of section 8, does not change. A published summary is recorded as a used offer of the day with
   its items: it counts toward N and M and moves each goal it carried to its next reminder as a
   used reply offer does, and `goals_context` leaves out the goals it carried for the rest of the
   day.
