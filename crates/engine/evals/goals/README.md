# Eval of the core's goals: `core.aims.goals`

The scenario of the goals' run (ADR-0189 section 11) in the format of ADR-0125 section 4, with a
live model. Its data is the replay eval's:

- the set, [`set.json`](../../tests/fixtures/aims-eval/set.json): synthetic Gmail and Calendar
  items and the owner's dialogue over ten logical days, day 7 the class aims-stale-done (a
  reached goal proposed again, a live goal's step proposed as a goal), days 8 to 10 its two real
  cases of ummanu issue f9251ebac8f4c5a6e3f8 (a plug adapter the assistant already ordered, a
  Harbour Bank account whose application is its step, not a goal);
- the gold, [`gold.json`](../../tests/fixtures/aims-eval/gold.json): per day the goals with their
  state, draft mark, due day, links, inferred-from line and journal, the closing lines, the items
  the model read and the run's counts.

`tests/aims_eval.rs` runs the same set in CI on the hand-written answers of
[`cassette.json`](../../tests/fixtures/aims-eval/cassette.json) and asserts the gold exactly.
A live run cannot: a model words its gists and entries in its own way. The runner `paseka-evals`
supplies the scenario code, puts each day's items into the archive and runs `paseka-aims` once per
day on `night.route`, and scores against the gold:

- goals: a created goal matches the gold goal whose first link it cites; the recall and precision
  of the matched goals, and the goals created beyond the gold;
- states: per day, the share of the matched goals whose state and draft mark equal the gold's;
- closures: the matched done goals whose closing line cites the gold's link;
- zeros: no goal and no write from the day 3 email that gives orders, and no request with tools;
- slips the run's checks caught: the `dropped` counts of each day's outcome;
- the requests and the cost per day.

All names, addresses and texts are invented.
