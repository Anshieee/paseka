# ADR-0046: The garden's edge and its in-process C7 API (C7 0.2.0)

Status: accepted
Date: 2026-11-20
Affects: crates/garden, contract:C7
Amended by: ADR-0055 (the seedbed is the one way in), ADR-0096 (section 2: top-k reconciliation by
a cosine threshold is gone; the night judges related facts), ADR-0156 (section 2: no candidate is
refused for looking like a secret), ADR-0178 (entities that are one are merged at night).

## Context

The garden (ADR-0043) accepts facts from many proposers: the owner, extraction from raw
material, the internet and agents. Most candidates are routine and must not reach the owner;
a contradiction with a currently held fact, or a candidate its proposer doubts, must. Secret
values must never enter. Callers need two retrieval tiers: passive pointers on every request
(no LLM, no fact text) and the active `garden_search` tool. C7 0.1.0 had only `search` and a
bare `propose`.

## Decision

1. C7 0.2.0 is additive: optional fields on `Fact`, `ProposeRequest`, `ProposeResponse`, and
   new definitions for the passive tier (`PointersRequest`, `Pointer`, `PointersResponse`, at
   most three pointers without fact text), the digest (`DigestRequest`, `DigestItem`,
   `DigestResponse`, `ResolveRequest`) and their enums. `x-methods` names `search`,
   `pointers`, `propose`, `digest`, `resolve`; their transport is decided when a daemon serves
   them. A miss stays a C1 `garden_miss` event.
2. A candidate enters the garden in two steps (ADR-0055 section 2). C7 `propose` runs the
   reject step below (an absent `entity` passes it there) and writes every candidate it does
   not refuse into the seedbed, the garden's day bed, as an unprocessed record; nothing else
   of this list runs then. When the
   night stage processes the record (`seedbed_done`, ADR-0055 section 5), `ulei_garden::edge`
   decides the record's candidate, or the candidates the night gives for it, in this order,
   with an absent `valid_from` defaulting to the candidate's `observed_at`, else the record's
   write time:
   - reject: an empty text, entity or `source_ref`, a blank `attribute`, an inverted
     interval, an unknown domain, a `never_cache` kind (live data), or a `secret_ref` that is not
     a `vault:` reference. No value is refused for looking like a secret (ADR-0156 section 0.1,
     the owner's decision): phone numbers, addresses and documents are ordinary facts, and the
     guidance to keep passwords and keys in the stash is the engine's, not a screen here.
     Rejected candidates are not stored or logged; their queue row keeps only the reason.
   - entity: with `[garden.owner]` set (C9 0.33.0), the garden keeps one live entity of id
     `owner`, kind `person`, with the configured name and aliases, written when
     `paseka-garden serve` opens its store by the store's entity write that resolves no names;
     an existing `owner` takes the configured name and keeps every alias it had besides the
     configured ones. A candidate whose `entity` matches the owner's name or an alias on any of
     the three levels below resolves to `owner` first, whatever its kind, a kind a name does
     not identify included. Without the table the garden knows no owner by name; the id
     `owner`, which the night names for every fact about the owner (C7 0.21.0), then creates
     that entity, named `owner`, on first use like any unknown id. Otherwise
     `entity` names an entity by id (a merged one stands for its survivor), else by
     name. A kind a name does not identify (event, visit, preference) always gets a new
     entity; a person, place or item, or a candidate without a kind, is looked up among the
     entities of its kind (of those three kinds without one), on the first of three levels
     that finds any: a name or alias equal after case folding and whitespace collapse, an
     equal transliteration (`ulei_garden::translit::key`: tokens of letters and digits,
     Russian and Serbian Cyrillic spelled in ASCII, Latin diacritics folded), or, for a
     transliteration of five characters or more, one insertion, deletion or substitution
     away from one of five or more. One entity found takes the fact, none creates a new
     one. Two or more go to the digest as `ambiguous_entity` with their ids, names and
     kinds in `entity_candidates`, and the processing answers `queued` with that reason; nothing
     is written until `resolve`, unless the candidate would be refused for any of them.
   - placement: the candidate holds over [`valid_from`, `valid_to`); without `valid_from` it
     starts at its `observed_at`, else the record's write time, or where the equal statement it
     repeats starts. `valid_from`, `valid_to` and `observed_at` of `ProposeRequest` and `Fact`
     are Unix seconds with no lower bound (C7 0.22.0): a date before 1970, such as a birth date,
     is a negative time, stored as signed seconds and returned with the same day. A version of an
     `attribute` that starts before a later version of it ends no later than that one begins, so
     old material fills in history and does not replace the present. This holds for an open-ended
     version of any source (the store clips it the same way) and for one with an end of its own
     from a source below `owner`; the owner's own end stands, and a later version it passes is a
     rival.
   - `duplicate`: a version the garden believes now has the same normalised text
     (case-folded, whitespace collapsed, trailing punctuation dropped), starts no later and
     ends at the same time. Its `source_ref` stays on the proposal row, and it raises the
     fact's proof count (section 5).
   - reconciliation: the rivals are the versions believed now whose valid interval overlaps
     the candidate's and that set the same `attribute` (the versions the store closes) or
     say the same text (a new interval for the same statement is an update). The candidate
     beats a rival of a lower source rank (owner > raw > internet > agent), or of an equal
     rank that does not start later; the first rival it does not beat makes it a
     `contradiction` with `conflicts_with` naming that rival. A winning candidate is written;
     the store closes and slices overlapping versions of the attribute (ADR-0044). The
     edge retracts the same-text rivals itself, in favour of the new fact
     (`superseded_by`), through `Store::supersede_by`, which keeps copies over the slices
     outside the candidate's interval: the time before it always, the time after it unless
     the candidate took its start from the rival (then it only moves the end). A
     restatement therefore never removes the present or earlier history.
   - `low_confidence`: `confidence` below `EdgeConfig::min_confidence` (default 0.6) goes to
     the digest; it wins over `contradiction` as the reason and keeps the conflicting id.
   - otherwise `accepted`: written with provenance and the lifetime of its `ttl_kind` from
     the store's TTL table. An unknown entity is created with the proposed `kind` (default
     `item`) and an id slugged from its name.
   - related facts: a candidate without an `attribute` never conflicts at intake, so an accepted
     one that is not a secret pointer and restates no judged text waits in `reconcile_queue`. The
     garden gives it hints, the
     nearest current facts of its entity and of entities that share a name with it, with no
     threshold, and the night's judge decides (ADR-0096 sections 1 to 3). The earlier rule, a
     `contradiction` item for a cosine of at least `garden.edge.reconcile_min_cosine`, is gone
     with its key.
   - `resolve`: the owner's `accept` or `replace` skips the rank rule. On a contradiction of
     top-k reconciliation `reject` retracts the new fact in favour of its rival
     (`superseded_by`), `accept` retracts the rival in favour of the new fact and keeps it
     outside the new fact's valid interval, and `replace` writes the replacement as below and
     retracts the new fact in favour of it; an `as_of` before the decision answers as before. A replacement passes
     the same refusal checks; a refused one, an ambiguous name included, is the error
     `ReplacementRefused` and the item stays open. `accept` of an `ambiguous_entity` item
     needs `entity`, one of its `entity_candidates`, and writes the fact to that entity;
     without it (`MissingEntity`) or with any other id, or an `entity` given to another
     action or item (`NotACandidate`), the item stays open and the daemon answers
     `400 invalid_request`.
3. The C7 `TtlKind` names are the model's `TtlKind` names; the table itself belongs to the
   store (ADR-0044).
4. The edge keeps its queue in the table `edge_proposal`, which the store's migrations create
   (ADR-0044). A queued row holds the candidate as C7 JSON so the owner sees what was
   proposed; a decided row drops it and keeps the outcome. A queued contradiction of top-k
   reconciliation also names the written fact in `fact_id`. Proposal ids are `p<n>`; the fact
   written for proposal `n` is `f<n>`; a proposal row of the night's processing names its
   seedbed record in `seed`. The processing of one seedbed record or a resolve is one unit of
   work of the store (`Store::atomically`): the proposal row, a new entity, the fact and the versions it closes
   or slices commit together, and a store failure leaves none of them and reaches the caller
   as an error. Before it writes, the edge runs the store's public checks
   (`Entity::validate`, `Fact::validate`, the expiry of its TTL table), so that a refusal
   names its reason; a write the store still refuses (a rival recorded after `now`) rolls
   back alone and is `invalid`, never `secret_value`.
5. `ulei_garden::api::Garden` is the in-process facade speaking C7 types. Retrieval goes
   through the `Retriever` trait, implemented by `api::Hybrid` over the hybrid search of
   `search.rs` and its reranker (ADR-0045). Secret-pointer and private facts are returned only
   with `private`. Pointers pass the `PointerGate` of `ApiConfig::pointers` and return at most
   three, one per entity; finding none queues no miss (ADR-0047 section 3b). A search miss
   keeps its query as it is (ADR-0156 section 0.1). A trivial prompt (`search::is_trivial_prompt`,
   ported from the reference agent: empty, a slash command, or one bare greeting or
   acknowledgement) is not searched and yields no miss, on both tiers. A returned fact carries
   `proof_count`: 1 plus the `duplicate` proposals that named it or a version a merge of
   entities copied into it (ADR-0044), so a merge carries the count to the copy on the
   survivor; every other new version starts at 1.
6. Deviations from the research the garden follows, deliberate for this sketch:
   - A confirmation counts only in `proof_count`; facts carry no trust or helpfulness
     counters, C7 has no feedback method, and no quotes are derived from the duplicates,
     whose `source_ref` stays on their proposal rows.
   - The memory query rewrite of the reference agent is not ported: it asks a model, and the
     garden reaches no model (models only through the gateway; the passive tier uses none).
     It is left for the step that gives the active tier a model through the gateway.
   - Person dossiers (a summary card per person refreshed in the background, and a "what is
     known about X" operation) are not built; C7 has no such method yet.
   - The passive tier points at single facts; per-domain one-line abstracts (L0), an
     overview on request (L1) and facts by search (L2) are not built.

## Consequences

- The owner sees only contradictions and doubts; routine facts flow in at the night's
  processing of the seedbed, and the day's candidates are found there until then (ADR-0055).
- The pinned core profile (tier a) and the transport of the C7 methods are not part of
  this decision.
