# ADR-0186: The night's queue over the whole archive: stock, screen, labels, six criteria, quotas

Status: proposed (draft, not for merge)
Date: 2026-12-15
Affects: crates/engine, crates/memory, crates/garden, contract:C10, contract:C9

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

8. **What lands in the garden, and the judge by load (v1.2).** Measured on v1.1, a third of one
   garden were near-duplicates (the judge's fixed share reached 420 of 2,300 accepted facts),
   the facts were often other people's matters or one-off logistics, the owner's preferences and
   ties to people were the weakest gold categories, and labels reached 1,240 of 1,846 groups
   with kept text. The owner decided (messages 20111 and 20113):
   - *The judge by load.* Every fact the garden accepts counts a reserve of 450 estimated judge
     tokens (`Settings::judge_reserve_tokens`); once the reserve of the run's accepted facts
     passes the judge's own `judge_max_usd`, the excess moves from the extraction's `max_usd` to
     the judge's budget, as far as the extraction has budget left, so the extraction stops
     sooner rather than leave its facts unjudged, and a light night loses nothing. The garden's `reconcile_take` gives each dense hint its
     cosine to the new fact in `score` (0 for a lexical hint, as before); the night asks its
     judge only about the hints at 0.90 or closer (`judge_min_cosine`, measured on the e5
     encoder: the near-duplicates of the v1.1 gardens were 0.92 and over, different facts of one
     entity from 0.84 up) and hands a fact with no such hint to `reconcile_done` as compatible,
     with no call, under the label `cosine<0.90 <encoder>`. Once its budget is spent the walk
     goes on screening without calls. What it leaves stays in the garden's queue, and the next
     night judges it first, before any extraction (`judge_backlog_first`).
   - *A fact-level screen in the same call.* `QUEUE_SYSTEM` asks each candidate's `type`
     (milestone, work, relation, preference, state, event, place, decision, contact, other),
     `mine` (it concerns the owner or a close person) and `matters` (0 to 3, how much it will
     still matter in a month), and a new `about: code` for what code, a script or a config does.
     A candidate with `mine` false, `matters` under 1 (under 2 for a retold one, proposed as
     `agent`) or `about` code never reaches the garden. A first variant with 2 and 3 cut 562 of
     1,300 candidates of one archive and its gold score with them (the card's report). The prompt names what not to write
     (announcements, lectures, other people's biographies from channels, one-off logistics) and
     asks first for the owner's preferences, decisions and relations to people.
   - *People.* For another person the prompt asks only significant facts, with a `valid_from`
     for a preference or state; and `close` when the unit shows the person matters to the
     owner. A person's preference or state older than two years with no end given ends two years
     after it was stated (the garden keeps it as history), and its confidence halves every three
     years of age, not below the edge's 0.6. A person gets a card (an entity in the garden) at
     once when a first-hand fact of `matters` 3 marks them `close` (the model marked 97 of 98
     people close on any fact), else when `night.person_min_facts` facts about them gathered (C9 0.35.0,
     default 3); until then their facts wait in `people.json` of the state directory, a repeat
     in nearly the same words once (60% of the word stems and at least four in common), and every run counts them again at its end. The ledger keeps each
     person's proposed facts by type: the dossier's split. Duplicates and changes within a
     dossier then go to the judge like any other entity's.
   - *Labels for every group.* Full cards of the groups of 300 tokens or more until 8% of the
     budget, then short cards (key, size, owner's share, years, one sample of 120 characters,
     80 a call) of every group left until 12%, then any group still without a label takes the
     label of the labelled group sharing the longest start of its key (two segments at least).
     When every unit left fits the budget no label call is made: labels only rank.
   - *Gardener v1.3 (card h_fe89537b).*
     - *States in slots.* A state of the owner or of a person in one of four slots (`residence`,
       `study`, `work`, `relationship`) is proposed with the slot as its single-valued
       `attribute`: the model's own names for them (`home_city`, `employer`, `partner`, ...) map
       to the slot, and a state, milestone, work, place or relation fact without an attribute
       takes its slot from its words ("lives in", "moved to", "works at", "is dating", and the
       Russian ones). The garden then closes the older state of a slot with the newer one (it
       gets `valid_to` and goes to history), in either order of arrival. A retold state without
       a date of its own takes no slot: a retelling dates it by when it was told and would close
       a later state. The prompt names the four slots and says a trip or stay is no residence.
     - *Repeats within a dossier.* A fact about a person with a card is dropped at propose when
       the card already states it in nearly the same words (the ledger's stem rule): against the
       facts the night proposed to the card (kept in the ledger as `said`) and against the
       garden's live facts of that person, found by a `search` for the fact's words
       (`no_miss`). The judge screens a person's facts at a cosine of 0.87 instead of 0.90
       (`judge_min_cosine_person`: on ten dossiers of one archive, eight of nine repeat pairs
       scored 0.90 and over and one 0.879), and its prompt (`judge-v5`) calls a retelling of the
       same meeting, tie, break-up, move or job of a person a duplicate.
       A fact with an attribute never enters the judge's queue, so a state a person's card
       already has in a slot, told again in other words, would close the earlier one and both
       would stay in the dossier (one as history): in the first measured night 7 of the 13
       repeat pairs of ten dossiers involved such a closed fact, while the judge called 19 of 22
       repeat pairs duplicates when asked about them. Only the first fact of a slot a person's
       card takes keeps the slot (the ledger keeps the card's `slots`); a later one is proposed
       without it, and the judge tells a retelling (a duplicate) from a change (a supersede).
       The owner's states keep their slots.
     - *A breadth-first queue.* The groups are no longer given thin quotas over the whole stock.
       A circle of the groups by rank, as many as the budget reaches with six units each (at
       least eight), is visited in turn, each visit sending its group's most valuable unit left;
       a group that runs out leaves and the next by rank joins. A unit's value: 0.4 a burst of
       volume (its text against the median of its group's, full at four times), 0.25 the owner's
       share of its lines, 0.2 freshness, 0.15 a milestone word in its head; each later part of
       a document is worth 0.85 of the one before. A document that several sources hold under
       one path (a chat-month in `brain` and in `legacy-library`) is sent once, the fuller copy
       or the one sent before; the others are duplicates in the stock. The merge judge's unspent
       share goes back to the extraction once stage e is through: stage c walks on over the stock
       kept from its first walk (a `tail` line), and stage d judges what it accepted.
   - *Gardener v1.4 (card h_6b5c1709).* Measured on v1.3, gold fell on both archives (0.38 to
     0.28 and 0.68 to 0.57); of the questions that fell, 9 of 18 asked for a state the slots
     had closed (a past home, a school, a partner), which the search never returned, and the
     curated retellings of one archive's notes (`life/work`) got 7 units where v1.2 sent 121.
     - *History in the answer.* The garden's `search` ranks every fact that started by its
       time, ended or not, in one pass four times `k` deep. The history among the best `k` (a
       fact that ended by then, of personal or general lifetime: not stale opening hours, a
       price or an expired copy) takes the places of the last current hits, after them, at most
       half of `k` (one of three, five of ten), with its `valid_to`; the current hits keep their
       order. A question no history answers among the best `k` gets the current facts alone, and
       one only history answers is still a miss. The engine's recall shows such a fact
       `from <date> to <date>`; `garden_search` already shows its `valid_to`. `as_of` still moves
       both axes to a time in the past.
     - *A move is a milestone.* A move, a wedding or a new job is an event of its day: a fact
       of type `milestone` or `event` takes no slot, even when the model named one, and "moved
       to" and its Russian forms no longer put a state in a slot. The prompt says so; the state a
       move starts ("lives in Riga") may still have one. One night had closed 52 of the owner's
       residence states, most of them moves.
     - *A share for the curated retellings.* After the units that ask to remember, the groups
       whose label calls them a personal, lasting retelling (first-hand at most 1, personal and
       lasting 2 or more; not a log, code or bot dialogue) are walked within 25% of the
       extraction budget, breadth-first by rank as the circle is (`curated_units` counts them);
       then the circle of every group by rank takes the rest. One unit of such notes rarely
       outweighs a chat's burst month, yet it holds many lasting facts per token.

## Consequences

- The measure against the baseline is in the card's report (paseka-evals `garden-baseline/`,
  same archives, same gold sets, same 3 million input tokens).
- Out of scope of the prototype: the later nights that work through the queue in the
  background and a budget from the owner's plan (issue:7e91f030e098fe656b11); a dry run of the
  queue; mail bodies and attachments beyond their text.
- The stock reads every text's head once per run: on an archive of half a million entries that is
  about 1,000 `list` pages.
