# ADR-0187: Plugin days: the Today page, the shared calendar and one contract they read

Status: accepted
Date: 2026-12-17
Affects: contract:C12, crates/core, crates/api, crates/plugin-nutrition, crates/plugin-activity, crates/plugin-finances
Amended by: ADR-0190 (the core answers the layer `important` from the garden's dated facts)

## Context

The dashboard's home is the agents' board: what the hive queued, did and failed (ADR-0130
section 8). The owner wants it to show their own day instead, as in the
mockups of 2026-12-17 (issue #966): under a one-line summary the day's tiles
(food, steps, sleep, weight) coloured against their goals, the place of the goals (#668),
"Waiting for you" and the day's meetings; beside it a shared calendar, a week matrix whose rows
are layers (food, sport and steps, sleep, weight, finances, goals and deadlines, important days)
and whose columns are days, coloured green for met, amber for missed and grey for no data, with
the sum and the average without today on the right, and a month grid of coloured dots. The
agents' board moves to its own section "Agents". Desktop only for now. The owner's decisions:

> the default week is the last 7 days (rolling); a setting switches it to a calendar week from
> Monday or from Sunday; the agents' work leaves the home page for an "Agents" section
> (translated from the owner's decisions of 2026-12-17, issue #966).

Each plugin already judges its own day: nutrition and activity answer `[goals]` (ADR-0143) and a
week `matrix` of their own tab (ADR-0130 section 12), finances its month. But the `[goals]`
answer is kept for today only, holds no "no data", and the matrices differ per plugin: nothing
answers "this day, this layer: met, missed or no data" for any range of days, and the dashboard
must compute nothing of a plugin's domain (`crates/api/AGENTS.md`).

## Decision

1. **One contract, the plugin's days (C12 1.2.0, a day's goal 1.4.0, both additive).** A plugin
   declares `[days] tool = "<read tool>"`. The host calls the tool with `{"from", "to", "today"}`,
   at most 42 days (a month grid of six weeks), and the tool answers `Days`: up to 8 `DayLayer`s,
   each a stable `id` (`food`, `steps`, `sleep`, `weight`, `money`, `goals`, `important` or its
   own), a label and unit in the asked language, one `DayCell` per day and an optional `DayTotal`. A
   cell is a `DayState` (`met`, `missed`, `no_data`, or `open`: recorded but not judged, because the
   layer has no goal set or the day is not over), an optional value with its display `text`, an
   optional `goal` and up to three short `lines` of the day's summary. The goal (`DayGoal`) is the
   one in force on that day, by which the state is judged: a lower bound, an upper bound or both, in
   the layer's unit and rounded as the value is, and its display `text`. Every day up to today on
   which a goal is in force carries it, a day without data included; otherwise it is absent. The
   total is of the finished days only (today and later left out): the sum where a sum means
   something, the mean, and how many days were met of those judged. The plugin computes every number
   and every judgement; the matrix, the month grid, the Today tiles and the day page read only this.
2. **The host fans out (`plugins.socket` op `days`).** The client op `days` with `from` and `to`
   calls the `[days]` tool of every enabled plugin, in name order, with the logical `today`,
   checks each answer against C12 `Days` and returns `{"plugins": [...]}`: per plugin its name,
   title and either `days` or the `refusal` it met. A plugin's failure is its entry's refusal,
   never the whole answer's. A range of more than 42 days, or `to` before `from`, is refused
   `invalid`.
3. **The plugins.** Nutrition answers the layer `food` (kcal against its kcal goal, lines with
   protein and meals); activity `steps` (steps against the steps goal, workouts in the lines),
   `sleep` (against the new optional setting `sleep_goal_hours`) and `weight` (against the new
   optional setting `weight_goal_kg`, a ceiling); finances `money` (the day's spending against
   the new optional setting `daily_budget`). A layer without its goal set is `open` on a day with
   data, never judged by a default the owner did not choose. Each of these five layers names its
   goal; the core's own layers `goals` and `important` have none.
4. **The dashboard.** `GET /api/days?from=&to=` asks the host's `days` and passes its answer
   unchanged. The dashboard draws a day's bar from the value and the goal's bound and takes the
   colour from the state only: rounding may put a missed value on its bound.
   The sections are on top: Today, Agents, Plugins and Settings; the calendar is linked
   from Today and a plugin's page from Plugins. Today (`#/`) is the date, the one-line summary, the four
   tiles of today's cells, the week matrix of the seven days ending today, "Waiting for you", today's
   meetings (an empty state until a calendar connector exists) and the goals of `GET /api/home`
   (ADR-0189). A tile shows the value, the goal's text and a bar, full at the goal's lower bound, else
   at its upper one; without a goal or a value it has no bar. Today is running, so a tile is green for
   `met` and never amber. The tiles and the matrix read one answer; the week setting and the layer
   filter are the calendar's own and do not change Today. From 1100 px the matrix and the questions are
   on the left, the meetings and the goals on the right; below that "Waiting for you" comes before the
   matrix. A refused plugin, a failed `days`, refused questions and refused goals are each a line of
   their own that leaves the other blocks. Calendar (`#/calendar/week/<day>`,
   `#/calendar/month/<YYYY-MM>`) is the matrix and the month grid with a layer filter, arrows and
   "Today"; a past day opens the day page (`#/day/<day>`), which shows each layer's cell and lines with a link into the plugin's tab on
   that day. Agents (`#/agents`) is the former board, with "done today" and "next". The week's
   start is a setting of the browser (`paseka.week`): `rolling` (default, the 7 days ending
   today), `monday` or `sunday`; the client computes only dates, never a plugin's number.
5. **Goals and important days ride the same contract.** The goals of #668 and the important days
   of the garden's timeline are separate work; their layers are `goals` and `important` of this
   contract, so they appear in the matrix, the month grid and the day page once a plugin or the
   core answers them, with no change of the dashboard. Until then the dashboard shows their rows
   empty, and its tests draw them from synthetic answers.

## Consequences

- A plugin gains a calendar row by one read tool; the dashboard never learns its domain.
- The host's `days` runs up to one process per enabled plugin per page; a month is one call per
  plugin, not one per day.
- The board's routes `#/board` and `#/board/<id>` keep working; `#/board` now lands on Agents.
- The day summary written by an agent (what happened to the owner that day, from mail, chats,
  the calendar and the plugins' lines) is a separate decision with its own store and night job.
