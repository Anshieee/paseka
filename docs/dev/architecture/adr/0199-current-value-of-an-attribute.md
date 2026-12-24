# ADR-0199: The current value of a person's attribute, when it was last stated, and which attributes last

Status: accepted
Date: 2026-12-24
Affects: crates/garden, crates/engine, crates/lasting, dep:paseka-lasting, contract:C7
Relates to: ADR-0178 section 10 (`people` and the owner's mark), ADR-0096 (the night's judge, its duplicates and contradictions), ADR-0186 section 8 (the ageing of an old statement), ADR-0181 (facts of different visibility stay apart), ADR-0072 (library crates)

## Context

A person may hold several current facts of one attribute: a merge of two entities keeps two facts
of different visibility, and an attribute may take several values. No reader said which of them is
the value now, nor whether anyone confirmed it lately. The time a value was last said was lost: a
repeat the edge found was a `duplicate` row without a time, and the entity merge that moved the
fact left that row on the old version. The words that tell a lasting attribute from a changing one
were private to the night, which the garden may not link.

## Decision

1. **Two reads.** C7 `person` answers one person's whole card and `person_facts` their facts in
   pages (0.26.0, additive). Both show what the owner's readers see: facts the garden believes,
   past the night's judge, not expired and not secret. A contradiction that names a secret fact, or
   whose candidate is a secret pointer, is left out. Nothing is written, closed or deleted.
2. **The current value** is chosen at the read among the current facts of the attribute, by the
   first of these that differs: a source of the rank `raw` or higher before a lower one; the newest
   `stated_at`; the higher source rank; the later `valid_from`; the later `recorded_at`; the lesser
   id. So a fresh word of a trusted source wins over an old word of the owner, and a guess of the
   agent never wins over either. The other candidates are named beside it.
3. **`stated_at`** is the newest time any source said the value: the `observed_at` of the fact's
   sources and the time of each duplicate of it. `edge_proposal.said_at` (schema 23) keeps that
   time: the candidate's `observed_at`, else the time its seedbed record was written, else the
   clock; for a duplicate of the night's judge, the `stated_at` of the fact it closed. A row
   written before the column has none and counts for nothing. The times of the versions a fact
   carries on count too: the one it is a copy of, and each one with the same text that gave way to
   it. So a merge of entities, its undo and a restatement keep them.
4. **Lasting and changing.** The library crate `crates/lasting`, package `paseka-lasting`, holds the
   words and the age; its `users` are `paseka-engine` and `paseka-garden`. An attribute is judged by
   the whole words of its name. A lasting word (`birth`, `origin`, `education`, `citizenship` and
   the like) makes it lasting whatever else it holds, so `birth_city` and `country_of_origin` are
   lasting. Else a changing word (`city`, `employer`, `role` and the like) makes it changing. Else
   `name` or `surname` makes it lasting, so `full_name` is and `employer_name` is not. Else the
   name does not tell, and each user decides: the night asks the fact's type (ADR-0186 section 8).
5. **The label `unconfirmed`** stands on a value whose `stated_at` is more than two years ago (730.5
   days, the library's one constant, which the night's ageing uses too) unless its attribute is
   lasting. An attribute whose name does not tell gets the label. It is a label only: no pass ages
   a fact by it and `search` does not change.
6. **Bounds.** Each answer is at most 512 KiB. A list of the card that does not fit is cut under its
   `_cut` flag; the contradictions get their share before the attributes, since only the card
   shows them by person. A page of `person_facts` holds at least one fact until the end, because a
   fact of more than 64 KiB is answered with its texts cut, so a walk always moves on.

## Consequences

- The value is never stored, so a new fact, an undo or a changed word list shows at the next read.
- A merge the judge made and the owner undid leaves the merged source on the kept fact, as
  `reconcile_undo` does, so its `stated_at` stays.
