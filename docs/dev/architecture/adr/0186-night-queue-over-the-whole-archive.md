# ADR-0186: The night's queue over the whole archive: stock, screen, labels, six criteria, quotas

Status: accepted
Date: 2026-12-15
Affects: crates/engine, crates/memory, crates/garden, contract:C10, contract:C9
Amended by: ADR-0199 (section 8: the words that make an attribute lasting or changing and the two years live in the library `paseka-lasting`)

## Context

The night of ADR-0078 sorts its history through the queue below. The baseline it is measured
against is a walk, which took the sources `night.sources` named one after the other, session by
session from each source's cursor, until the budget ended. Measured on two real archives under a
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

Stage c runs the queue (`night/inventory.rs`, `night/stages/queue.rs`) over the sources
`night.sources` names: every source of the archive for `"*"`, the listed ones for a list, which
bounds what a night reads and changes nothing else. The template of a new install sets `"*"`
(section 9).

1. **Stock of the archive.** C10 gains `sources` (every source with its entries and last
   `seq`) and `list`'s `lengths` (each entry's whole text length), C10 0.8.0, additive. The night
   takes the sources from `sources` for `"*"` and from `night.sources` for a list, in its order;
   no other source is listed, sent, counted or labelled. It lists every entry of each with the head
   of its text (400 characters) and puts it in a group by its key (`inventory::key`):
   - a mail (`kind` `message/rfc822`, whatever its source and id) is in the thread of its base
     subject: the first line of its text without reply and forward marks and bracketed tags,
     compared without case and outer spaces (RFC 5256 section 2.1), its first 300 bytes. A mail
     with an empty base subject is a session of its own by its id. A source's mail is one group.
     The archive gives no thread id, so the subject alone finds a thread: unrelated mails of one
     subject share it, a reply under a new subject leaves it, and a mail without a subject, whose
     text is its body alone, goes by the body's first line;
   - of the other entries, a numbered segment after a file name is a slice of that file; a path
     ending in a file name is a document, grouped by its folder whatever the source, so the
     copies of one file meet; any other id with a `/` is a message of the session before its last
     `/`, grouped by the conversation before the session's first `/` or by its source;
   - an id with neither is a calendar event when its `kind` is `application/json` and the first
     or second line of its text is `<start> to <end>` or `<start>`, each an RFC 3339 time or a
     date: it is in the session of its source and of the day its start names, as written there,
     not of its `at`, the time of its last update. When both lines read so, the second is the
     start and the first a title;
   - any other such id is a message of its source's one dialogue (the legacy dialogue whose ids
     have no separator).

   Every entry lands in exactly one group: the stock covers each source whole.
2. **Screen without the model.** The same item a second time (its SHA-256), the slices of a file
   whose whole text the stock holds with the same head, service roles (`tool`, `system`,
   session rows), scheduled sessions (`cron_`), hidden tool directories, installed code and code
   files, binary media types, texts without characters and mail of notification addresses are
   screened, each counted by its reason. An entry without `who` is a service record only when it
   is a chat message; a document, a mail and a calendar event without one are kept.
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
5. **Units and extraction.** A unit is a run of a session's messages (a chat session's, a mail
   thread's, a calendar day's) of at most 10,000 estimated tokens, a whole document (a chat export read as one line per message), a 40,000-byte part of
   a longer text document read by range, or a run of a file's slices. The prompt `QUEUE_SYSTEM`
   adds two marks to ADR-0078's candidates: `about: moment`, a passing state, screened before the
   garden like `assistant`, and `retold`, a fact from a retelling, proposed with `source_kind`
   `agent`; so is every fact of a group the label calls a retelling.
6. **The rest is a queue.** The run writes `queue.json` (every group by rank with its counts,
   label, score, quota and spend), `queue-units.tsv` (every unit left, in the order a later night
   takes it), `entries.tsv` (what became of every entry: sent, partial, pending, failed or its
   screen) and appends each unit done to `queue-done.txt` as `source<TAB>unit<TAB>seq`, the
   highest entry `seq` the unit covered, which the next night reads. A group is found again by its
   key and its units are cut again in the same order, so the entries a done unit covered stay
   done without cutting the old ones anew, and the entries it gained since (a session's later
   messages, a thread's new mail, a day's new events, a file's new slices) open a new part of it (`family#2`) that the
   next night queues. A line of two fields `source<TAB>unit` covers the unit's entries the archive
   stored by the time `queue-done.txt` was last written; the night that reads one writes the file
   anew in three fields, each such line of a source it takes stock of with the last `seq` the
   source held by then. Such a line of a source a list leaves out becomes
   `source<TAB>unit<TAB>@<time>`, that time in seconds since the epoch, and covers the same entries
   until a night takes stock of the source and gives it a `seq`. A night over `"*"` gives 0 to a
   line of a source the archive no longer names. The lines of the sources a list leaves out stay in
   `queue-done.txt`; the other three files hold the sources of the run alone.

   What the walk sent, the session-by-session pass over a list that a release before this section
   ran, is a floor under the queue. Where the state directory holds the walk's `cursor.json`, the
   floor covers a chat message with a session before the last `/` of its
   id when its `seq` is at most its source's `after`, its `who` is `user` or `assistant`, and no
   `retry` window that holds it names its session, or a part of it, as failed. Everything else
   before `after` is queued: files, mail, events, messages of an id without `/` and other people's
   turns.

   The floor takes no part in the cut: parts are cut and numbered over every kept entry, so a line
   of `queue-done.txt` means the same part with a floor, without one and after `after` moves. It
   then acts on each part no such line covers: the messages before the part's first entry it does
   not cover are left out, and the part sends that entry and everything after it, the owner's
   messages included. A part it covers whole is not sent. A part's estimated tokens are those of
   the entries it sends. The sessions of a window the walk left open are sent once more. The queue
   never writes `cursor.json`, and one that is not the walk's format fails the stage.

   Each source's counts name as `taken` the entries this run sent and as `earlier` those an
   earlier night or the walk covered; an entry with a unit still left is `not_reached`. A listed
   name the archive does not hold reads `empty`.

   `--dry-run` takes the same stock without the archive's pull and prints the pending units
   (`sessions`), their messages, their calls and what those cost, each call priced by the prompt
   it would send. It calls no model and writes nothing, and without a state directory nothing is
   done yet. Labels and quotas are not estimated: the groups are ranked without labels, and the
   budget stops nothing. `--limit-sessions` bounds the calls, as it does in a run.

7. **Parallel calls and packs (v1.1).** Stage c keeps up to `night.concurrency` extraction calls
   in flight (C9 0.34.0, default 4, 1 to 16), each on a group no other call in flight holds, so
   a group's units still go one after the other. Every call reserves its estimated input, and
   beside stage g its expected answer too, from
   the one budget of stages a and c (ADR-0078 section 6) before it starts and gives the
   reservation back when it answers: no call starts that the budget left after the calls in
   flight does not allow, and when one does not fit the night lets the calls in flight finish
   and stops. The parallel callers only call the model; reading the archive, proposing to the
   garden, `seedbed_done`, `forest_put` and the queue's files stay on the night's one thread, so
   the garden keeps one writer: an exact
   duplicate of two callers meets the edge's own check at `propose`, a near one the judge of
   stage d after the extraction (ADR-0096). A caller thread the OS refuses ends no night: the
   stage goes on with the callers already running, or calls the model on its own thread when
   none runs, and writes one report line `callers` with the callers asked for, those running and
   the OS error. A unit under 2,500 estimated tokens is sent with the next small units of its
   group of the same source, up to 8,000 estimated tokens and 16 units a call, each opened by
   an unnumbered line `Unit: ...`, so the system prompt is paid once per pack rather than per
   unit; every unit of a pack the transcript holds whole is done, a later one the transcript cut
   stays in the queue. A pack also holds no more units than `night.max_tokens` over 3,500
   (`PACK_ANSWER_TOKENS`), two at the default 8,192, and a pack whose answer hits `max_tokens`
   is not asked again as it was: its units go back in the queue and are sent one call each in
   the same run (hotfix of 2026-12-24, issue #1097). Measured on paseka-evals `gardener-schema`
   (418 synthetic sessions, 2 reps, route `small`), a unit's answer took a mean of 2,549 output
   tokens with its thinking, p95 3,466, so a pack of five needed about 12,700; packs as built
   before hit `max_tokens` in 109 of 188 calls, the second same call did not help, and 52% of
   the session runs were left without facts, against none sent alone. A failure of stage a or c (the gateway out of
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
     passes what the judge's `judge_max_usd` has left, the excess moves from the budget
     of stages a and c (ADR-0078 section 6) to the judge's, as far as the former has money left
     (beside stage g, money no call in flight reserved),
     so the extraction stops sooner rather than leave its facts unjudged, and a light night loses
     nothing. The garden's `reconcile_take` gives each dense hint its
     cosine to the new fact in `score` (0 for a lexical hint, as before); the night asks its
     judge only about the hints at 0.90 or closer (`judge_min_cosine`, measured on the e5
     encoder: the near-duplicates of the v1.1 gardens were 0.92 and over, different facts of one
     entity from 0.84 up) and hands a fact with no such hint to `reconcile_done` as compatible,
     with no call, under the label `cosine<0.90 <encoder>`. Once its budget is spent the walk
     goes on screening without calls. What it leaves stays in the garden's queue, out of every
     reader's sight.
   - *The backlog first.* A night judges the facts earlier nights left before any label or
     extraction call (`judge_backlog_first`): on the judge's budget, then on the extraction's,
     from which each call moves only what it cost over the judge's own. When neither has the
     money for the next call, the run sends no label or extraction call and stops as
     `spend_limit`; stages b, d and e still run. A call malformed twice and a fact an answer
     leaves undecided wait without holding the extraction back. Money only moves between the
     two budgets, so stages a, c and d together have the budget of stages a and c plus
     `judge_max_usd`; `judge_reserved` in the `total` counts all that moved, for the backlog and
     for the reserve.
   - *What a night defers.* A run with stage d reads the garden's `health` once after its last
     stage, however the stages ended, and reports `deferred`, the facts still in the queue
     (`reconcile.waiting` plus `reconcile.hinted`), in the `total` and, above 0, on the summary
     line. A failed read leaves it null, is named on the line and in `deferred_error`, and does
     not change the run's stop.
   - *A fact-level screen in the same call.* `QUEUE_SYSTEM` asks each candidate's `type`
     (milestone, work, relation, preference, state, event, place, decision, contact, other),
     `mine` (it concerns the owner or a close person) and `matters` (0 to 3, how much it will
     still matter a year after its line; a month before 2026-12-25), and a new `about: code` for what code, a script or a config does.
     A candidate with `mine` false, `matters` under 1 (under 2 for a retold one, proposed as
     `agent`) or `about` code never reaches the garden. A first variant with 2 and 3 cut 562 of
     1,300 candidates of one archive and its gold score with them (the card's report). The prompt names what not to write
     (announcements, lectures, other people's biographies from channels, one-off logistics) and
     asks first for the owner's preferences, decisions and relations to people.
     Amended 2026-12-25: old chats still left one-off trifles in the garden (a taxi offered in a
     flat chat, what someone fancied one evening), rated 1 or 2. The prompt now says that a unit
     may be years old and its plans, errands and choices of the day long past, asks for a
     preference only when the unit shows it lasts and for a tie only when the unit says what
     the person is to the owner, and that an important thing is often said in passing. Measured
     on paseka-evals `gardener-trivia` (70 synthetic chats, two nights an arm), the share of
     trivial facts fell from 22 to 23% to 3 to 4% on the tuning set and from 17 to 20% to 8 to 10%
     on the held-out one, with none of the 74 important things lost before or after. The floor
     of `matters` stays 1: with this prompt a floor of 2 dropped one to three more facts a night
     there, and on MemoryBench it would drop events the benchmark asks about.
   - *People.* For another person the prompt asks only significant facts, with a `valid_from`
     for a preference or state; and `close` when the unit shows the person matters to the
     owner. A person's preference or state older than the two years of ADR-0199 with no end given ends two years
     after it was stated (the garden keeps it as history), and its confidence halves every three
     years of age, not below the edge's 0.6. A person gets a card (an entity in the garden) at
     once when a first-hand fact of `matters` 3 marks them `close` (the model marked 97 of 98
     people close on any fact), else when `night.person_min_facts` facts about them gathered (C9 0.35.0,
     default 3); until then their facts wait in `people.json` of the state directory, a repeat
     in nearly the same words once (60% of the word stems and at least four in common), and every run counts them again at its end. The ledger keeps each
     person's proposed facts by type: the dossier's split. Duplicates and changes within a
     dossier then go to the judge like any other entity's.
   - *The owner's changing state.* A fact about the owner is lasting or a changing state by the
     words of its `attribute` (ADR-0199 section 4); where they do not tell, the type `preference`
     or `state` makes it a changing state. Any other fact is proposed as it is. A changing state is dated by its statement, not by
     its `valid_from`: the time of its message in stage c, and in stage a the proposal's
     `observed_at`, else the record's `written_at`. One stated over two years ago with no end
     given ends two years after the statement, or after its start when that is later, and keeps
     the start it was given; a given end stays. Its confidence falls with the statement's age as
     a person's does. The report counts the facts given an end in `owner_aged`, beside
     `people_aged`.
   - *Labels for every group.* Full cards of the groups of 300 tokens or more until 8% of the
     budget, then short cards (key, size, owner's share, years, one sample of 120 characters,
     80 a call) of every group left until 12%, then any group still without a label takes the
     label of the labelled group sharing the longest start of its key (two segments at least).
     When every unit left fits the budget no label call is made: labels only rank.

9. **The default and the migration (accepted at v1.2).** Measured by paseka-evals
   `garden-baseline/` (pasekahq/paseka-evals#36) on two real archives, same gold sets, same 3
   million input tokens, the share of 30 gold questions found (yes, partial a half):

   | | ADR-0078 walk | v1 | v1.1 | v1.2 |
   |---|---|---|---|---|
   | archive A | 0.50 | 0.57 | 0.65 | 0.68 |
   | archive B | 0.18 | — | 0.37 | 0.38 |

   v1.2, sections 1 to 8 as written here, is the best on both archives and is what this ADR
   accepts; later changes are measured on their own before they land. The template of a new
   install (`deploy/paseka.toml.in`, profile full) writes `sources = "*"`. An existing install
   keeps the list its `paseka.toml` names, since a rerun of `deploy/bootstrap.sh` keeps every key
   it finds. The list bounds the sources of the night and nothing else, so an owner who wants a
   source left alone leaves it out, and `sources = "*"` in `[night]` opens the rest. A
   `night.sources` left out still sorts no history.

   A host whose list the walk read does not send again what the floor of section 6 covers. After the
   upgrade its nights send, within the same budget of stages a and c, what the walk left out of
   the listed sources: files, mail, calendar events, messages of an id without `/`, and other people's turns,
   each with the part of its session from that turn on. The sessions of a window the walk left open
   are sent once more, and those that failed in a closed one are sent from that window. The C9 keys
   `night.separator` and `night.roles` have no effect: the key of an entry (section 1) and the
   screen (section 2) decide what is a session and who is kept.

## Consequences

- One path sorts the history whatever `night.sources` holds, so a listed source and the same source
  under `"*"` are read, screened, counted and estimated alike.
- The measure against the baseline is in section 9 and the report of the card that ran it
  (paseka-evals `garden-baseline/`, same archives, same gold sets, same 3 million input tokens).
- Out of scope: the later nights that work through the queue in the
  background and a budget from the owner's plan (issue:7e91f030e098fe656b11); mail bodies and
  attachments beyond their text.
- The stock reads every text's head of the sources it takes once per run: on an archive of half a
  million entries that is about 1,000 `list` pages. A unit's texts are read over runs of near
  `seq`s, so a thread or a day of a few entries far apart costs a page per run and none between
  them. A dry run also reads the text of every pending unit.
