# ADR-0185: The night's queue over the whole archive: stock, screen, labels, six criteria, quotas

Status: proposed (draft, not for merge)
Date: 2026-12-15
Affects: crates/engine, crates/memory, contract:C10, contract:C9

## Context

The night of ADR-0078 walks the sources `night.sources` names, one after the other, session by
session from each source's cursor, until the budget ends. Measured on two real archives under a
budget of 3 million input tokens (the baseline of paseka-evals `garden-baseline/`, release
v0.1.1-nightly.20261215), it took 0.14% of one archive and 10.9% of the other, never left the
first source of the first, skipped a whole source of the second whose `external_id` has no
separator (`no_session`), and did not see the sources the configuration did not list at all; a
third to a half of the facts it grew were passing states (the push-ups of a day, the status of a
pull request, a test server rented for an hour). The owner asked for a gardener that finds
everything the archive holds by itself, every source and not a configured list, looks at every
byte that may matter at least once, and chooses what matters on its own:

> the gardener selects what is important itself; it finds everything in the archive on disk and
> from the connectors (all sources, not a list from the config), and skips nothing: every byte
> that may be useful is at least looked at (translated from the owner's message 20075).

## Decision

A prototype behind one value: `night.sources = "*"` has stage c run the queue
(`night/inventory.rs`, `night/stages/queue.rs`); any other value keeps the walk of ADR-0078.

1. **Stock of the whole archive.** C10 gains `sources` (every source with its entries and last
   `seq`) and `list`'s `lengths` (each entry's whole text length), C10 0.8.0, additive. The night
   lists every entry of every source with the head of its text (400 characters) and puts it in
   a group by the shape of its key: a numbered segment after a file name is a slice of that
   file; a path ending in a file name is a document, grouped by its folder whatever the source,
   so the copies of one file meet; any other id with a `/` is a message of the session before
   its last `/`, grouped by the conversation before the session's first `/` or by its source;
   an id with neither is a message of its source's one dialogue (the legacy dialogue whose ids
   have no separator). Every entry lands in exactly one group: the stock covers the archive whole.
2. **Screen without the model.** The same item a second time (its SHA-256), the slices of a file
   whose whole text the stock holds with the same head, service roles (`tool`, `system`,
   session rows), scheduled sessions (`cron_`), hidden tool directories, installed code and code
   files, binary media types, texts without characters and mail of notification addresses are
   screened, each counted by its reason.
3. **Labels.** The model sees each group with kept text once, as a card of its key, size, the
   owner's share, its span and three short samples, forty groups a call, the likeliest first,
   within 12% of the extraction budget: what the group is, its kind, and four marks from 0 to
   3: personal, first-hand, written by the owner, lasting. It does not dig.
4. **Six criteria and quotas.** A group's score is the weighted mean of author (the owner's
   share, by role, by the `me` mark of a chat export or by the label), first-hand, personal,
   freshness, density (kept over all) and duplicates (unique over all), times the label's
   lasting value. The budget left after the labels is shared among the groups by the square of
   their score, a group's share at most its text, the surplus passed on. Then the night always
   sends the next unit of the group whose spend with that unit is the smallest share of its
   quota (ties by rank), so the spend follows the quotas; a group whose next unit passes its
   quota waits until every group's does. The units that ask to remember something about the
   owner go first, within 15% of the budget. A group's units go in the bit-reversed order
   of their times, so that any first share of them spreads over the group's whole span.
5. **Units and extraction.** A unit is a run of a session's messages of at most 10,000 estimated
   tokens, a whole document (a chat export read as one line per message), a 40,000-byte part of
   a longer text document read by range, or a run of a file's slices. The prompt `QUEUE_SYSTEM`
   adds two marks to ADR-0078's candidates: `about: moment`, a passing state, screened before the
   garden like `assistant`, and `retold`, a fact from a retelling, proposed with `source_kind`
   `agent`; so is every fact of a group the label calls a retelling.
6. **The rest is a queue.** The run writes `queue.json` (every group by rank with its counts,
   label, score, quota and spend), `queue-units.tsv` (every unit left, in the order a later night
   takes it), `entries.tsv` (what became of every entry: sent, partial, pending, failed or its
   screen) and appends each unit done to `queue-done.txt`, which the next night reads; a group is
   found again by its key, so new entries join their group without cutting the old ones anew.

7. **Parallel calls and packs (v1.1).** Stage c keeps up to `night.concurrency` extraction calls
   in flight (C9 0.34.0, default 4, 1 to 16), each on a group no other call in flight holds, so
   a group's units still go one after the other. Every call reserves its estimated input from
   the one `max_usd` before it starts and gives the reservation back when it answers: no call
   starts that the budget left after the calls in flight does not allow, and when one does not
   fit the night lets the calls in flight finish and stops. The parallel callers only call the
   model; reading the archive, proposing to the garden, `seedbed_done`, `forest_put` and the
   queue's files stay on the night's one thread, so the garden keeps one writer: an exact
   duplicate of two callers meets the edge's own check at `propose`, a near one the judge of
   stage d after the extraction (ADR-0096). A unit under 2,500 estimated tokens is sent with the
   next small units of its group of the same source, up to 8,000 estimated tokens and 16 units a
   call, each opened by an unnumbered line `Unit: ...`, so the system prompt is paid once per
   pack rather than per unit; every unit of a pack the transcript holds whole is done, a later
   one the transcript cut stays in the queue. A failure of stage a or c (the gateway out of
   quota, say) no longer skips the judges: stages d and e still run on their own budgets over
   what the run proposed before it, and the run then reports the failure. Measured, a night that
   ran out of the subscription's quota mid-extraction had left every fact it accepted unjudged
   (`judge_calls` 0 in the garden's health).

## Consequences

- The measure against the baseline is in the card's report (paseka-evals `garden-baseline/`,
  same archives, same gold sets, same 3 million input tokens).
- Out of scope of the prototype: the later nights that work through the queue in the
  background and a budget from the owner's plan (issue:7e91f030e098fe656b11); a dry run of the
  queue; mail bodies and attachments beyond their text.
- The stock reads every text's head once per run: on an archive of half a million entries that is
  about 1,000 `list` pages.
