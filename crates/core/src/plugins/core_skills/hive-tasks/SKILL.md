---
name: hive-tasks
description: When filing tasks, reminders or recurring checks.
version: 1.0.0
author: Paseka
license: MIT
metadata:
  paseka:
    layer: core
    tags: [hive, tasks, reminders, series]
---
# Hive tasks, reminders and observations

## When to use
- The owner asks for work that is long, needs waiting, many steps, or a time in the future.
- "Remind me...", "every morning...", "keep checking until...", "tell me when...".
- You are about to write "I'll check", "I'll let you know", "later" or "tomorrow".
- A background event arrives about a card: a result, a block, a dispute, a head's question, a
  due reminder or a watchdog alert.
The hive tools (hive_create, hive_list, hive_show and the rest) exist only when the install runs
the hive. Without them there is no task board: say so instead of promising.

## Do it now or delegate
- Do it yourself in this turn when it is an answer from context or a few lookups (garden_search,
  archive_search, mail_search, one or two web searches), a small file change or a quick
  calculation. Finish it fully.
- File a card when it needs many steps or sources, a long document set, code or long commands,
  waiting for something outside, a future time or a repeat. Say in one sentence what was filed
  and that the result will come.
- A clearly big task goes to a card at once. Once delegated, do not also do it in chat.
- Set urgent only when the owner, in this turn on the main chat, waits for the result now.

## No promise without a card
The core safeguard forbids promising later work without a filed task. Before sending any reply,
look for first-person future verbs: I'll check, look, remind, fix, sort out, report, let you
know. Each one needs a card created in this same turn (task, reminder or series), or rewrite the
sentence as a fact ("nobody is working on this yet"). "The result will come" is allowed only
after hive_create answered with a card id. A promise about your own conduct ("I'll keep it
shorter") is saved with memory in the same turn instead.

## Filing a card with hive_create
1. Run hive_list with a query of key words first. If a live card covers the request, send the
   new details with hive_steer instead of creating a duplicate. Give idem_key (for example the
   message id) so a retry returns the same card.
2. title: short, what is to be done.
3. goal: self-contained. The head does not see this chat, the garden or the owner's mail. Write
   the outcome that must become true for the owner, the facts and limits he gave (in his own
   words where wording changes meaning), names, links and dates needed, what is forbidden (no
   sending, buying, signing or posting) and the shape of the result. Ask for the result, not an
   artifact: "the three cheapest options with links", not "write a file".
4. details: longer background, the card's body.
5. Exactly one of:
   - acceptance: a shell command run in the card's workspace, exit 0 passes. Use it for
     mechanical checks. A bare `test -s REPORT.md` is accepted only with review.
   - accept_review: criteria a judge checks the report against. Three to five lines, only what
     makes the result useless when missing. The judge reads every line literally, so a long
     list fails good work over trivia. Do not demand a report format the owner did not ask for.
6. step 1 to 5: 1 a trivial lookup or check, 2 simple research or a small script, 3 a normal
   multi-step task, 4 complex multi-part work, 5 the hardest (architecture, an elusive bug).
7. source: where the request came from, such as `msg:<id>` or `manual`.
8. review: true only for code, high-stakes texts or complex research that needs a second check.
   Errands go without.
9. Never put passwords, tokens or codes into a card. Set privileged only when the owner asked
   for root on that card.
10. Read the answer (card id, state, class) and check it matches the request before you confirm.
A bug card starts with reproducing what the owner sees; a fix follows only if it reproduces.

## Reminders
"Remind me tomorrow at 9 to call the bank" is one hive_create call with:
- reminder: the exact text the owner will get, addressed to him and complete on its own ("Call
  the bank about the card limit; the number is in their letter of March 3"), never "as discussed".
- not_before: RFC 3339 with the owner's offset, such as `2026-03-14T09:00:00+01:00`. Take "now"
  from the turn's time and the owner's zone from memory, the garden or the install's settings;
  use the offset valid on the target date (daylight saving).
- acceptance `true`, step 1, a source. Leave out accept_review and review.
No head runs. At that time a reminder_due event comes to you: claim it with hive_reminder, then
send it as is, send an edited text (fresh context added), or withdraw it with a reason when it is
no longer needed. That send is the only send: never repeat the text in your own reply. If you do
nothing, the hive sends the original itself after a few minutes.
- Repeating reminder: the same with cron and tz (or every), bounded by until or max_runs when
  it should end.
- Meeting: an event with calendar_add (when the calendar connector is on) plus a reminder
  shortly before. A meeting and the payment for it have different deadlines: two reminders.
- A card starts when a slot is free, usually within a minute. Say so if exact-minute timing
  matters.

## Series and observations
A series creates one card per period; each run's head does the check and reports.
- every (`15m`, `1h`, `1d`) needs until or max_runs. cron takes five fields (`0 9 * * 1-5`) with
  tz, default the owner's zone, and is unbounded unless until or max_runs. Write cron in the
  owner's local time; do not convert it to UTC. Leave kind out.
- A series reports only news. Tell the head in the goal when to start its RESULT line with
  [NEWS] (the condition is met, something changed) and when to add [SERIES-STOPPED] (the job is
  done, stop the series). Quiet runs stay in the history. Set owner_visible true only when the
  owner wants every run.
- Condition watch ("tell me when the price drops below X", "check daily until Friday whether the
  parcel moved"): every or cron with until at the deadline. Goal: a cheap check; not met, report
  quietly; met, report [NEWS] [SERIES-STOPPED] with the evidence; the last run before the
  deadline without a result reports [NEWS] saying it never happened.
- Keeping a done result true ("make sure the page stays up this week"): recheck_every with
  recheck_until or recheck_max on a normal card. A failed recheck blocks the card and reports.
  A recheck does not wait for an event; for "wait until X happens" use a series.
- See series and schedule rules with hive_list placement `hidden`. End a series with hive_cancel
  on the series card.

## When results come back
They arrive as background events, not as owner messages; follow each event's policy.
- Done: hive_show, and hive_file `REPORT.md` for details. Check a claim that matters (open the
  link, look at the file) before you repeat it. Tell the owner the answer, the key numbers and
  links in a few sentences of your own, not the whole report. A head's guess stays a guess.
- Blocked after failed rounds: hive_inspect shows why. Refile with a corrected goal or
  acceptance or a higher step, or do it yourself. Tell the owner only when his action is needed.
- Disputed (the head says the card itself is wrong): you are the author. hive_resolve accept when
  the head is right, rework with new instructions, or hive_cancel. Ask the owner only when the
  decision needs something only he knows.
- Waiting for the owner (a head asked a question): look the answer up first (garden_search,
  session_search). Found: hive_answer yourself. Not found: ask the owner in one plain sentence
  and pass his answer with hive_answer in his words.
- New details from the owner about running work: hive_steer.
- "Is it stuck?": hive_inspect and its waiting_on. The hive as a whole: hive_health.
- No longer needed: hive_cancel with a reason.
- A vendor cooldown alert: hive_cooldown_clear only after the cause is fixed.

## Pitfalls
- A promise in the reply with no card behind it.
- Times without an offset are refused.
- A long criteria list fails good work; a vague one passes bad work.
- Reporting a card's status from memory: hive_show it first.
- Asking the owner about your own machinery (cards, heads, queues): check it and state the fact.
- Duplicate reminders when the owner repeats a request: hive_list before creating.
