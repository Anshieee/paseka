# ADR-0178: The night merges entities of the garden that are one, judged by the model, reversibly

Status: accepted
Date: 2026-12-10
Affects: crates/garden, crates/engine, contract:C7, .github/workflows/gen.yml
Relates to: ADR-0046 (section 2, the edge resolves names and never picks one of two entities), ADR-0078 (the night gardener and its stages), ADR-0096 (the judge of new facts, its supersede rule, `reconcile_review` and `reconcile_undo`), ADR-0044 (the store and its schema)

## Context

The edge resolves a candidate's entity by its name and creates a new entity when none matches
(ADR-0046 section 2). One person or place then lives in the garden under two or more entities: a
diminutive and the full name, a Latin and a Cyrillic spelling, an inflected form, a typo. Their
facts are split, so search, the core profile and the judge of new facts (ADR-0096) each see half
of them. On 2026-12-10 the owner asked that the garden find such entities and merge them by
itself, with the merges listed and reversible, as the judge of new facts does.

The store already merges and unmerges (schema 18): `Store::merge_entities` writes a journal row
that `Store::unmerge` reverses, and `merge_verdicts` keeps every verdict on a pair.

## Decision

1. **Candidates** (built). `merge::candidates` pairs entities of one kind, people, places and
   items, that are not merged away: every token of the shorter of two of their names or aliases
   matches a distinct token of the other (equal, equal transliteration, equal Russian stem, one
   full given name of the word list, or the edge's one-edit rule), or one is among the nearest
   entities of the other by the mean vector of its current facts under the embedder's model.
   Name pairs come first, then pairs with more current facts. A pair with any verdict is never
   offered again. Namesakes with other surnames are not paired.

2. **The judge** (built, `crates/engine/src/night/merge_judge.rs`). A model sees both sides of a
   pair, name, aliases and at most 20 newest current facts each, and answers `same`, `different`
   or `unsure` with a one-line reason. The prompt's version is `merge-v1`; the judge's label is
   the model id and that version.

3. **Applying a verdict** (built, C7 `merge_take` and `merge_done`). `merge_take` reads only: the
   candidates outside the judged pairs, with the dense signal of the model of the daemon's ready
   helper (none while no helper is ready), each side with at most 20 current non-secret facts,
   newest first. Its answer stays under the night client's body limit of 1 MiB whatever the
   facts: a pair takes at most 128 KiB of JSON, losing the oldest facts of its larger side until
   it fits, and is left out when it does not fit without facts; the page ends before the pair
   that would take it over 768 KiB, so it may hold fewer pairs than `limit`. `merge_done` checks
   every item before it applies any: an unknown entity is `not_found`; a pair of one entity, of two
   kinds without `into_kind`, with an `into_kind` that neither entity has or that would merge the
   owner's entity away, or with an empty reason is `invalid_request`. Then each item is one unit of
   work:
   - a pair with an entity merged away is `stale`, and nothing is recorded;
   - every other verdict is a row of `merge_verdicts` with the judge, the reason and the prompt
     version, the last word of the judge's label;
   - `different` and `unsure` are `recorded`;
   - `same` merges a pair of one kind into the owner's entity when one side is it, else into the
     entity with more current facts, on a tie the smaller id, and a pair of two kinds into the
     entity of `into_kind`, whatever the fact counts, with the origin `night`, the judge and the
     reason, and is `merged` with the journal row and the survivor;
   - a pair of two kinds is `refused` with the reason, and nothing is retracted, when an attribute
     of another entity names the entity merged away where only its kind fits (a preference's
     `holder` and a visit's `with` take people, a visit's `place` a place) or when that entity is
     a place of the bed or has one merged into it;
   - a pair of current facts of one attribute over overlapping validity with different
     visibility (ADR-0181 section 6) does not refuse the merge: both stay current, linked;
   - a merge the store refuses because both entities hold current facts of one attribute over
     overlapping validity with the same visibility resolves each such pair first by the rank
     order of the supersede rule of the judge of new facts (ADR-0096 section 2,
     `judge::outranks`): the higher source rank wins, then the later `valid_from`, then the later
     recording, then the survivor's fact. The dated supersede of an open-ended fact needs a
     judge's verdict and does not apply here. The loser is retracted as stage d retracts it,
     kept outside the winner's valid interval, with a `reconcile_judgement` row (relation and
     outcome `supersedes`, basis `lexical`, a note naming the merge), so `reconcile_review`
     lists it and `reconcile_undo` reverses it; an undo writes the fact back on the entity its
     own entity was merged into. The merge is then retried once. A second refusal is `refused`
     with the store's message, and the retractions stay.
   A `merge_done` that merged or retracted renders the core profile and wakes the worker. The
   daemon's binary budget is 5,242,880 B: the owner raised it for the split of an entity
   (section 10) and later garden work.

4. **The journal and unmerge** (built, schema 18). Every merge is a journal row with what an
   unmerge needs; an unmerge makes `from` live again with its names, facts and references and
   records the verdict `different` of the judge `owner` on the pair, so it is not offered again.
   The row's kind is that of `from`, which keeps its row and kind, so an unmerge of two kinds
   restores it too. `Store::merge_entities` merges one kind only; `Store::merge_across_kinds` is
   the one way to merge two, for `merge_done`, the owner's namesakes and the apply of section 10.
   The owner's entity (`[garden.owner]`) is never merged away: a merge asked with it as `from`
   merges the other entity into it, and one of two kinds is refused.

5. **The owner's review** (built). C7 `merge_review` lists the merges, newest first, in pages of
   at most 50 (`before`, `next`), each a `MergeChange` with both entities' ids and stored names,
   the kind merged away, `into_kind` when the survivor is of another, `by`, the judge, the reason,
   `state` `applied` or `undone` and `undone_at`; `merge_undo` reverses one through `Store::unmerge`
   with `by` `owner` and answers it as it now stands. An agent reads the list with the engine's tool
   `garden_review` and `list: merges`, beside the judge's changes of ADR-0096 (`list: changes`, the
   default), only when the owner asks; no agent tool undoes a merge.

6. **The night stage** (built, stage e, `crates/engine/src/night/stages/merge.rs`).
   `paseka-engine night` runs it after stage d: it takes pages of `merge_take`, has the judge
   decide them in calls of at most 10 pairs and hands every verdict to `merge_done`. It spends up
   to `night.judge_max_usd` of its own, counted apart from stage d's and from the budget of
   stages a and c (ADR-0078 section 6). An answer over the night client's body limit, in this
   stage or any other, ends only that stage: the run report gets an `over_limit` line naming the
   method, and the run goes on to its next stage and stops `done_with_failures`.

7. **A one-off pass** (built, `paseka-engine merge-pass`). It runs stage e's walk once against
   the garden its config names, meant for a copy of the store, with a report of every pair: a
   dry run, the default, judges and sends no `merge_done`; `--apply` also applies the verdicts.
   It spends up to `night.judge_max_usd`, counted apart.

8. **Nothing is pushed to the owner.** No C1 event and no message: merges are listed only on the
   owner's request. The counters a later card adds to `health` are anonymous: no names, no texts,
   no ids.

9. **Regeneration on pipeline branches.** Workflow `gen.yml` also runs `cargo xtask adr-index`
   after the module map, and a push that changes an ADR triggers it, so a worker never writes the
   ADR index by hand.

10. The owner's decision journal (built, schema 20, wider in 22, the splits in 24; amendment of
    2026-12-13). The owner's manual decisions live only as changes of the store, so a garden
    rebuilt from the archive loses them; the journal keeps them for a rebuild to apply again.
    - Table `decision_journal`: `id` (monotonic), `at`, `by`, `kind` and `payload`, a JSON
      object of stable keys. `kind` is `merge`, `unmerge`, `place_verdict`, `forget`,
      `person_important`, `answer`, `split` or `unsplit`; `answer`, an answer to a question of
      the gardener, is reserved. Triggers refuse every update and delete.
      A store of version 17, 18 or 19 takes the table empty at open; one of 20 or 21 keeps its
      rows.
    - The mark of an important person is a row of the table `important_people` on the entity it
      was set on. A person is important when they or an entity merged into them has a row, so a
      merge of either side keeps the mark and an undo gives it back to the side that had it.
      C7 `person_important` sets it, or clears it from the person and everything merged into
      them; C7 `people` lists the people with it, important first.
    - An entity that holds the facts of two, such as two people of one first name, is split: C7
      `split` (`Store::split`) moves the listed current facts to an existing entity of the same
      kind or to a new one, which may bear the same name. Each fact is closed and its copy
      written on the target with its sources, vectors, pin and place in the judge's queue. The
      names, the other facts and the mark of the entity stay, and so do the attributes of other
      entities that name it: the answer lists those entities. A split is refused, with nothing
      written, for a fact that is no current version about the entity, a target that is the
      entity, was merged away or is of another kind, a place of the places bed on either side, or
      facts that clash with facts of the target as in a merge, every pair named. Its row of the
      table `split_journal` keeps the pair out of `merge_take` until the split is undone.
    - C7 `split_undo` (`Store::unsplit`) writes the moved facts that still stand on the target back
      on the entity; those superseded since, and the target's own, stay. A target a split created
      that holds nothing else then stands for the entity, as one merged into it, so no reader
      answers it. An undo is refused for a split already undone, one with a side merged away
      since, or a moved fact that clashes with a fact the entity got since.
    - Owner decisions, each written in its own unit of work: `Store::merge_entities` when
      `asked_by` or `judge` is `owner` (the night judge's merges of one kind are left out, a
      rebuild derives them again); every merge of two kinds, whoever judged it, since `merge_take`
      offers no such pair and no rebuild derives it; every `Store::unmerge`, `by` as asked;
      `places::Bed::verdict` for a new verdict, `by` `owner` (a repeated `source_ref` writes
      nothing); `Store::forget` and its undo `Store::unforget`, `by` the owner's command
      (`provenance`); `people::set_important` for a mark that changes, `by` `owner`; every
      `Store::split` and `Store::unsplit`, whoever judged it, `by` as asked, since no rebuild
      derives a split.
    - Stable keys, never a row id or an entity id. An entity is `kind`, `name` as stored and
      `aliases` after the store's `norm`, sorted, each once. A merge and its unmerge carry `from`
      and `into`, each entity's names before the merge, and a merge of two kinds also the `judge`
      and `reason` of its origin. A place verdict carries `place` and `better_than`, each the
      entity key with the place's current `osm_id` and `location`: the inputs of the dedup rule of
      ADR-0080 section 6, by which an import finds a place again (one `osm_id` is one place
      whatever its name, else a similar name near its point, else its one equal name); and
      `verdict`, `note`, `said_at` and `source_ref`. A forget carries `refs`, `reason` (none for an
      undo) and `undo`. A mark carries `person`, the entity's key, and `important`. A split and its
      undo carry `from` and `into`; `created`, null or, for a new entity, its aliases as written
      and how many others of its name there were (`namesakes`); `reason`; and `facts`, each its
      `text` and `sources`, a source being its ref with `all`, true only when this split moved
      every fact the source gave the entity. It is false while the entity has a current fact of the
      source, when another split not undone moved a fact of it off the entity, and when another
      that moved only some of its facts brought one to the entity. An entity merged into it counts
      as it. A `c8:`, `archive:` or file ref is stable as given; a `seed:<seq>` ref also carries
      its record's `source_ref` and text, since a rebuild numbers records anew. A decision whose
      key cannot be built (an entity without a name, a record without a `source_ref` or text) is
      refused and writes nothing.
    - The export, `Store::export_decisions` and `paseka-garden decisions export STORE`, migrates an
      existing store: in one unit of work, in the order decided, it writes an entry for each owner
      merge of `merge_journal`, each unmerge (`by` as the owner's verdict `different` on the pair
      names it), each split and each undo of one, each live row of `seed_marks`, each ref of
      `forget_queue` other than `seed:` (one per ref, mark time and reason, `by` `owner`) and each
      row of `bed_verdict`. A decision an entry of the journal already covers is counted as
      present, so a second run writes nothing, and so is a decision journaled live: a merge or
      unmerge of the same two keys either way round, a verdict of the same `source_ref`, `said_at`
      and `verdict` about a place of the same kind and name whatever its `osm_id`, `location` and
      aliases, a forget of the same reason and `undo` holding the ref among its refs, as many
      splits or undos of the same payload. A mark and a merge of two kinds are always journaled
      live, so the export has none to write. A decision without a buildable key is counted and
      listed, never dropped. `Store::decisions` lists the journal in order.
    - The apply, `Store::apply_decisions` and `paseka-garden decisions apply --from OLD NEW`, ends
      a rebuild from the archive: it runs the export on `OLD`, then performs each entry of `OLD`'s
      journal again in `NEW`, in journal order, at the time of the run, through the owner function
      that recorded it, so `NEW` gets the same effects and its own entries. Each entry is one unit
      of work and ends `applied`, `present` (its effect already holds; nothing is written),
      `pending` (what it names is not in `NEW` yet; a later run applies it) or `refused` (the store
      refused it, or a key names more than one; the other entries go on). An entity key resolves to
      the one live entity of its kind whose name or an alias equals the key's name after `norm`. A
      place key resolves by the dedup rule it was built for: its `osm_id`, else a similar name
      within the same-place radius of its `location`, else its one equal name. A `c8:`, `archive:`
      or file ref is used as given, a `seed:` ref resolves to the one record of its `source_ref`
      and text. A merge of two kinds that a judge asked for settles clashes as `merge_done` does
      (section 3). A merge is present when both keys resolve to one entity, when `NEW` already
      holds as many owner merges (of two kinds: merges) between their kinds and names as `OLD`'s
      journal holds up to it, or, of two kinds, when `from` names no live entity but one merged
      into the entity `into` names; an unmerge likewise counts undone merges, and is pending while
      `NEW` holds no merge of the pair to undo; a verdict is present when its place has a verdict
      of its `source_ref`; a forget or its undo is present when `NEW`'s journal holds as many
      entries covering it, and an undo is pending until `NEW`'s journal holds a forget of each of
      its refs; a set or clear of a mark is present when `NEW`'s journal holds as many entries of
      the same `important` on a person of the same name, and a clear is pending while the person
      has no mark. A set whose key names the live person only by an alias goes on the one person of
      the key's name merged into them, so an undo of that merge takes the mark along; without
      exactly one it goes on the live person. `NEW`'s entry of a mark keeps `OLD`'s key, since the
      person may bear another name in `NEW`. A split moves every current fact the entity has in
      `NEW` from a source with `all`, whatever its words, and from another source only a fact of
      the same text (after `edge::normalise`); the others of that source are named by id in the
      report, and the entry counts as applied. It goes to the entity `into` names, or to a new one
      when it created one and `NEW` has no more others of the name than `namesakes`. Of several
      entities `from` names, it takes the one with facts to move. It is pending while an entity, a
      source or a fact to move is missing, and present when `NEW`'s journal holds as many entries
      of its payload or the facts are on `into` already. An undo is pending while `NEW` holds no
      split of its payload to undo. Both entries keep `OLD`'s payload. A second run therefore
      applies nothing. The command prints `applied <n> present <n> pending <n> refused <n>` and one
      line per entry applied in part, pending or refused with its id, kind and reason, no fact
      text: exit 0; a store failure exits 1, bad arguments or a missing store 2. Answers are not
      applied.
    - Not built: the `answer` entries, and a judge that proposes splits.

## Consequences

- The garden decides nothing about names by itself: every merge follows a judge's `same`, and
  every merge and retraction it makes is listed and reversible.
- A merge refused twice leaves its retractions in place, each reversible on its own; the pair is
  not offered again, as every judged pair.
- C7 0.15.0 gains the two methods, an additive change. Schema 20 adds the decision journal.
- C7 0.24.0 gains `people` and `person_important`, an additive change. Schema 22 adds
  `important_people` and the journal's new kinds.
- C7 0.25.0 gains `into_kind` of a judged pair and of a listed merge, an additive change. A judge or
  the owner can merge one thing stored as two entities of two kinds, reversibly and across a rebuild.
- C7 0.27.0 gains `split` and `split_undo`, an additive change. Schema 24 adds `split_journal`. An
  entity that mixes two people can be divided, reversibly and across a rebuild.
