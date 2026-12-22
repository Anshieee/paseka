# ADR-0181: Spaces, fact visibility by provenance, guest turns and agents of other people (the contract with paseka-gate)

Status: accepted, partly built
Date: 2026-12-12
Affects: crates/garden, contract:C7
Built: step 1 of section 12 (see "Step 1 as built"). Steps 2 to 4 are a plan: no turn has a
principal yet, and the engine asks the garden with no view.
Takes over: ADR-0004 (the last section).
Relates to: ADR-0004 (the split of the A2A gate into a product and glue, C5), ADR-0083 (the gate's protocol updates in the owner's chat), ADR-0051 (memory layers: journal, archive, forest), ADR-0077 (the engine sees the garden), ADR-0046 and ADR-0047 (C7, `private`, sensitivity), ADR-0081 (provenance of facts), ADR-0096 (the judge of new facts and its supersede rule), ADR-0178 (night merges of entities), ADR-0128 (the stash), ADR-0022 (turn origin); paseka-gate ADR 0002 (no approve tool), 0006 (trust levels T0 to T3, shelves), 0011 (peer-turn protection levels), 0013 (tenant address and keys), 0017 (conversation trust), 0018 (source registry), 0020 (pairing and verified peers)

## Context

Today the assistant serves one person, its owner. The engine's turns are the owner's turns
(ADR-0022), the garden's facts are the owner's facts, and their `Sensitivity` (`Public`,
`Private`, `Secret`, ADR-0047) tells the owner's runtimes apart, not other people. Other people
reach the owner only through the guest gate's own lane, with a preview and the owner's consent
for every message (ADR-0004, ADR-0083). The bot takes part in no chat but the owner's.

The owner wants the bot to talk with other people and with their agents: in a private chat with
one person, in a group the bot was added to, and agent to agent. The owner decided how in a
discussion of 2026-12-12; this record fixes those decisions as architecture, splits the work
between `paseka` and `pasekahq/paseka-gate`, and states the contract between them. Section 12
records how build step 1 is built in the garden; each later build step gets its own ADR where
it changes a crate, a contract or a dependency.

Two risks shape every rule here. A guest must never learn what the owner did not let them learn,
and the model running a guest's turn is assumed to be taken over by that guest (paseka-gate
ADR 0002: every agent is untrusted). So the rules are enforced by what the guest's turn can
reach at all, never by what its prompt tells the model.

Names in the examples (Alice, Bob, Carol) are placeholders.

## Decision

### 1. A space is a chat the bot is in

A **space** is one chat in which the bot is a participant: a private chat with one person, or a
group. Its identity is the channel and the channel's chat id (`telegram` and a chat id, or
`peer` and a peer thread of the gate's protocol, section 10). The owner's own private chat with
the bot is the owner's space and stays what it is today.

Everyone who writes in a space is a **principal** of one of four kinds:

- `owner`: the owner, recognised as today (`telegram.owner_ids`);
- `known`: a person the gate recognises (section 11) by a channel identity, such as a Telegram
  user id, or by an agent key bound to them. A known person is tied to their **person card**, an
  entity of the garden, and carries a trust level and personal settings: what they may learn and
  what they may ask the bot to do;
- `agent`: an agent acting for a known person (section 10);
- `stranger`: anyone else. A stranger gets one common template: the bot takes their message,
  answers within the template and knows nothing about the owner in that turn. No garden view,
  no archive, no tools beyond the reply (section 7).

### 2. The person card is the owner's notes

A person card is what the owner knows and noted about a person: an entity of the garden with its
facts, as today. It is never shown to that person, neither whole nor in part by its being a
card. What reaches the person's space is an **excerpt**: only facts that pass the visibility rule
of section 5 for that person, which is the part fit to talk with them about. The card's other
facts, its aliases and the owner's notes about the person stay owner-only even when they are
about the person themself.

### 3. Membership in a chat, as in Telegram

For every pair of a person and a chat with the bot, the engine keeps **membership intervals**:
from the time the person was added to (or first seen in) the chat to the time they left, open
while they are in it. A member has access to the content of a group from the moment they were
added; after leaving they keep access to what was posted while they were in it, as a Telegram
member keeps the history they saw. Rejoining opens a new interval; the gap stays invisible.

A person's own space (their private chat with the bot) is their **personal context**: what was
said in that private chat, and everything of the groups with the bot they are in or were in,
over their membership intervals there. Groups without the bot add nothing (section 8).

Intervals come from the channel's own events (members added and leaving, the first message
seen) and never from message text. A chat whose membership the bot cannot establish (the
channel does not report joins, the bot was added with history already in place) is treated as
having a stranger in it (section 9).

### 4. No overload: raw stays raw, the context gets facts

The correspondence of every space goes to the archive as raw items, as the owner's does
(ADR-0051): immutable, with metadata naming the channel, the chat, the sender and the time. A
turn's context gets what the garden compressed out of it, the facts, plus the live tail of the
space's own session. No space's turn reads raw history of other chats into its context. The
archive's metadata is what makes the visibility of section 5 computable, so a chat item without
chat and time metadata is owner-only.

### 5. One garden; spaces are views, visibility follows provenance

There is one garden, the owner's. A space is a **view** of it, a filter, never a copy: no fact
is duplicated per person or per chat.

Every fact keeps the set of its **sources**, each a `source_ref` that resolves to a chat and a
message of a chat with the bot (directly, or through the archive item's metadata, as
`archive:<id>` resolves today, ADR-0081). A source is **visible to a person** when its message
was posted in a chat with the bot while that person was a member of it (section 3). A fact is
visible to a person when **all** of its sources are visible to them. One source the person did
not see hides the fact.

So a fact Alice and the bot learnt in a group where Bob was not yet a member is visible to Alice
and not to Bob; a fact confirmed both in that group and in the owner's private chat is visible to
nobody but the owner.

Two further rules keep a view honest:

- `Sensitivity` stays and only narrows: a `Private` or `Secret` fact (ADR-0047, ADR-0128) is never
  in any view but the owner's, whatever its sources.
- A fact superseded by a newer fact (ADR-0096) is not current in a view that cannot see the
  newer one either: that view shows neither, so it never presents a stale statement as current
  and never reveals the newer content. Entity names and aliases follow the same rule as facts; a
  view shows an entity name only when a visible source attests it.

A fact's `Provenance` (`crates/garden`) keeps one `source_ref` and a `proof_count`; the store
keeps the set of its sources beside it (section 12, step 1 as built). Facts written before the
set existed keep their one source, which resolves to no chat with the bot for every existing
fact, so they stay owner-only: no migration widens anything.

### 6. Merges keep the narrower visibility

Whenever the garden derives a fact from others (extraction that joins several messages, the
judge of new facts, ADR-0096; the night gardener's stages, ADR-0078; merges of entities,
ADR-0178), the derived fact's sources are the union of the sources of what it came from, so its
visibility is the **intersection** of their visibilities.

Facts with different visibility are **not merged** into one: the gardener links them with a
reference instead (the same statement, seen in two contexts), and each keeps its own sources.
The supersede rule of ADR-0096 does not retract a fact in favour of one with a different
visibility; it links them, and section 5 decides per view which one is current. A merge of two
entities (ADR-0178) moves facts with their sources untouched, so it changes no fact's visibility.

### 7. The filter lives in storage and search; a guest turn has no owner tools

The view is applied **inside the garden**, in the store's queries, before ranking: a search, a
pointer lookup, a profile render or any other C7 read made for a view physically cannot return a
row outside it. The filter is not a step of the engine on results it already received.

A guest turn (any turn whose principal is not `owner`) runs with a **reduced tool set** chosen by
the engine from the principal, never from the prompt or the model's arguments:

- no tool to the owner's garden view, the archive (`archive_search`), the owner's sessions
  (`session_search`), mail, the stash, the hive, connectors, plugins or the web;
- the garden only through a search bound to the space's view, where the view is not an argument
  the model can set;
- no owner core profile (ADR-0077); a guest profile, if any, is rendered from the view;
- its own journal session per space, so nothing of the owner's sessions is in its context;
- outbound only as a reply in its space, released by the gate's rules (section 11).

Security comes from capabilities, not from instructions: a guest turn that obeys an injected
instruction still has nothing to call. This is the gate's protection level L3 and L2 thinking
(paseka-gate ADR 0011) applied inside the engine.

A **leak test on synthetic data** is part of the first build step and of CI: a synthetic garden
and archive with private chats, groups with members joining and leaving, owner uploads and
owner-only facts; for every principal it asserts that no C7 read path returns a fact outside
the visibility of sections 5 and 6, that merges produce the intersection, and that a guest turn's
tool list contains none of the owner's tools. No owner data is used (AGENTS.md hard rule 7).

### 8. Private by default; sharing is explicit

Everything is private to the owner unless section 5 says otherwise. A person sees only what was
born in a chat where both the bot and that person were. Everything the owner brought in
themself (uploads, documents, exports, imported histories, connectors' data, histories of
groups without the bot, facts from the internet or proposed by an agent) is shared with nobody
automatically, only by an **explicit grant** of the owner: a garden record that makes one fact,
or the facts of one entity or section, visible to one person. A grant is written only from an
owner turn; a guest turn cannot reach it.

Personal settings that describe how to deal with a person (how to address them, what they are
working on with the owner) are facts of the garden too, with the visibility "this person" by a
grant, so they reach that person's space and nobody else's. The enforceable part of the settings
(what the person may learn and ask, section 11) belongs to the gate and only narrows the view.

Sending documents to another agent stays the gate's shelves (paseka-gate ADR 0006); a garden
grant is for facts in a conversation.

### 9. Groups

In a group, the view is the **intersection** of the views of all its current members: a fact is
usable only if every member may see it. A member the bot cannot identify, or a group whose
membership it cannot establish (section 3), counts as a stranger, whose view is empty: the bot
then works only with the group's live conversation.

Commands that change something (the owner's calendar, the garden, settings, the hive) or cost
money are taken in a group only from the owner or from members the owner named for it (a flag of
the principal, section 11). Everyone else gets talk only.

### 10. Agents of other people (A2A)

An agent of another person gets **its person's space**: access is tied to the person, not to the
channel, as in the gate's peer protocol, where a peer is a tenant address and its key, not a
transport (paseka-gate ADR 0013).

- **Binding**: the person confirms their agent themself, from their own private chat with the
  bot, by the agent's key (the gate's pairing, paseka-gate ADR 0020). The agent signs its
  requests with that key. An agent without a binding is a stranger.
- **Visibility**: an agent sees at most what its person sees. The person or the owner can make it
  stricter, down to ready answers only (such as "free on Tuesday 15:00 to 17:00"), the gate's
  templates and structured answers (T1, paseka-gate ADR 0006).
- **Binding actions** (the owner's calendar, money, promises in the owner's name) need the
  owner's confirmation through the gate (preview, consent, single release; paseka-gate ADR 0002),
  even when the agent's own person is the one asking.
- **The channel is secondary**: the same principal and the same view whether the agent writes
  through Telegram or the gate's HTTP peer protocol.

### 11. The split between paseka and paseka-gate, and their contract

**paseka** owns: spaces, membership intervals, visibility by provenance (sections 3, 5), the
merge rule (section 6), the view filter in the garden (section 7), grants (section 8), the group
intersection (section 9) and the reduced guest turn in the engine.

**paseka-gate** owns: recognising people and agents, binding an agent to its person, trust
levels, personal settings (what a person may learn, what they may ask), and the owner's
confirmation of binding actions, together with what it owns already: preview, consent, single
release, ledger, replay protection, the source registry (paseka-gate ADR 0018).

**The contract.** For every incoming message outside the owner's space, the channel asks the gate
who sent it; the gate answers with a **principal**; the engine builds the view from it and runs
the turn. The principal is data the gate asserts, never text of the message and never an
argument of the model. Its shape, to be fixed in C5 (today a draft, ADR-0004):

| Field | Meaning |
|---|---|
| `v` | `1` |
| `space` | `{channel, chat, kind}`: `telegram` or `peer`, the opaque chat or thread id, `direct` or `group` |
| `kind` | `owner`, `known`, `agent` or `stranger` |
| `person` | for `known` and `agent`: the gate's stable subject id and the garden entity id of the person card; absent for `stranger` |
| `agent` | for `agent`: the bound key id and the subject it acts for |
| `trust` | the gate's trust level (`T0` to `T3`, `conversation`), as the gate defines it |
| `answers_only` | `true` when the principal gets ready answers only (section 10) |
| `may_command` | `true` when the principal may give commands that change something or cost money (section 9); never for `agent` without the owner's confirmation per action |
| `limits` | narrowing only: garden sections or entities this principal must not see, and the kinds of requests it may make |
| `members` | for `group`: the principals of the members the gate recognised, and whether the membership is complete |
| `issued_at` | when the gate answered; the engine uses a principal for one turn only |

Rules of the contract:

- The gate decides **who**; the engine decides **what is visible**. The engine computes the view
  from `person`, `members` and its own membership intervals; nothing in the principal can widen
  it beyond sections 5 and 8. `limits` and `answers_only` only narrow.
- A missing, late, malformed or unauthenticated answer of the gate makes the turn a `stranger`
  turn. The call is local and authenticated by its transport, as the gate calls of ADR-0083 are.
- A reply in a space leaves by the gate's release rules for that principal and trust level; this
  record changes none of them. The gate's source registry still screens what leaves, so a fact the
  view let through can still be held by the owner's `Never` for that peer.
- A binding action requested in a guest turn becomes a draft the gate previews to the owner; the
  guest turn gets no tool that performs it directly.

A change of C5 comes with its own ADR and a version bump in `contracts/` (AGENTS.md hard rule 3);
until then this section is the agreed shape.

### 12. Build order

1. Garden: the set of sources per fact, membership intervals, grants, the view filter in the
   store, the merge rule; the synthetic leak test of section 7 (this record, `crates/garden`,
   C7; step 1 as built, below).
2. Channels and archive: spaces outside the owner's chat, membership events, chat metadata on
   archive items (ADR for `crates/channels`, C10).
3. Engine: the guest turn with its reduced tool set and a session per space (ADR for
   `crates/engine`).
4. Gate: the principal in C5, recognition, binding of agents, trust and settings (ADRs in
   `pasekahq/paseka-gate`, then the pin and the vendored C5 here, ADR-0004).

#### Step 1 as built

The garden's store (`crates/garden`) keeps four tables beside `facts`, three from schema
version 19 and the links from version 21, and two checks over them; C7 reads apply the
visibility check, the writes that would join facts apply the merge rule, and a test proves both.

- Sources (`fact_sources`): one row per source of a fact version, with its `source_ref`, its
  `observed_at` and an optional space: the channel, the chat id and the time the message was
  posted there. The writer resolves the space when it writes the fact, from the channel's or
  the archive item's metadata, never from message text. A source without a space resolves to
  no chat with the bot, so it is owner-only. Every fact version has at least one source, its
  own `facts.source_ref` among them: the existing write path (`Store::insert_fact`) writes that
  one source without a space in the fact's unit of work, `Store::insert_sourced_fact` writes
  the sources its writer resolved, and a closed copy of a version (a slice, an entity merge's
  move, a restore) takes the sources of its original. The upgrade to version 19 gives every
  existing fact its own `facts.source_ref` without a space, so every existing fact stays
  owner-only. The sources of duplicate proposals (`edge::PROOFS`) are not sources of the fact
  they confirm.
- Membership intervals (`memberships`): one row per interval of a person in a space, keyed by
  the garden entity id of the person card (the `person` of the principal, section 11) and the
  space, with `joined_at` and an optional `left_at`. An interval is half-open, from `joined_at`
  up to but not including `left_at`, and open while `left_at` is absent. A person has at most
  one open interval per space; a rejoin opens a new row (`Store::join_space`,
  `Store::leave_space`).
- Grants (`grants`): an owner's record naming one person and one target, a fact version or
  every fact of one entity (`Store::grant`). There is no grant of a section.
- Visibility (`Store::visible`): the one check of sections 5 and 8, for a fact version and a
  viewer, the owner or a person entity id. Nobody sees a fact waiting for the night's judge
  (ADR-0096 section 1); the owner sees every other fact. A person sees such a fact only
  when it is `Public` and either each of its sources has a space whose posted time falls inside
  one of that person's intervals in that space, or a grant names the fact or its entity for
  that person. A fact without sources is owner-only.
- The view filter of section 7 (C7 0.19.0): `search` and `pointers` take an optional `view`, the
  person's entity id, which the engine sets from the principal (section 11) and the garden trusts
  from its caller on the socket; without it they read for the owner. The rule's SQL sits inside
  every candidate query, the lexical one and the one over stored vectors, and the resident
  matrix scores only the facts the view sees, read by one query, so a fact outside the view is
  never a candidate and the top `k` are taken among visible facts. Seedbed records and passages
  have no sources and reach no person. Every other C7 method is owner-only: its input is closed
  and refuses a `view` as `invalid_request`.
- The read part of the leak test (`crates/garden/tests/visibility.rs`): on a synthetic garden
  with an owner-only fact, private chats, a group a person leaves and rejoins, a private and a
  secret fact, a fact grant and an entity grant, a passage and an unprocessed record, `search`
  (lexical and dense, now and as of a past time, with and without private facts) and `pointers`
  return to each person, an unknown one among them, only facts `Store::visible` lets them see
  and no record, and to the owner every fact and record; every other method refuses a
  `view` and writes nothing.
- The merge rule of section 6 (`Store::same_visibility`): two fact versions have the same
  visibility when their sensitivity is one and the same people, of those with a membership or a
  grant, see both by the check above; the owner does not count. Every write that would join two
  facts asks it, and where it fails it writes a link instead (`fact_links`, an unordered pair
  with the relation that would have joined them and its time, `Store::links`), each fact keeping
  its own sources: the judge's `duplicate` merges nothing and its `supersedes` retracts nothing,
  both `not_applied` with the note `different visibility: linked` and a `change_id` that
  `reconcile_undo` reverses by removing the link; a proposal that duplicates a current fact
  without an attribute is written as its own fact, linked, and is no proof of it; an entity
  merge moves a clashing pair of facts of one attribute with both current and links them, where
  a pair of the same visibility still refuses the merge until one is superseded (ADR-0178). With
  the same visibility the judge's merged duplicate adds the new fact's sources to the kept one,
  so its visibility is the intersection. A link changes no visibility and no C7 read returns it.
  The upgrade to version 21 creates the links empty.
- The merge part of the leak test (`crates/garden/tests/visibility.rs`): on a synthetic garden
  with a group, a private chat and owner-only facts, the judge's duplicate and supersede across
  visibility link the two and leave each as seen before, the undo removes the link, a duplicate
  within one group keeps one fact with both sources, a duplicate proposal from an owner-only
  source writes a linked fact and no proof, and an entity merge keeps a clashing pair linked and
  moves every fact with its sources and visibility; after all of them `search` and `pointers`
  still return to each person only facts `Store::visible` lets them see.

## Consequences

- No fact can reach another person by a path this record does not name: the default is the
  owner only, and the only ways out are a shared chat with the bot and the owner's explicit grant.
- Visibility is computed, not stored per person, so membership changes and new grants apply at
  once, and there is one garden to keep, back up and reconcile.
- The garden's store and C7 grow a view argument and a source set per fact; the night gardener
  and the judge must respect section 6, which may leave near-duplicate facts linked rather than
  merged when they come from different chats.
- A guest turn is a different engine profile, not the owner's turn with a different prompt; the
  owner's tools are absent from it, not refused.
- The gate becomes the one place that says who someone is; paseka never recognises a guest by
  itself, and an unreachable gate degrades every guest to a stranger.
- Existing installs change nothing until the build steps land: today's facts stay owner-only and
  the bot keeps answering only its owner.

## Rules carried over from retired ADRs

The sections named below are those of the retired record, so an old reference still finds its rule.

### From ADR-0004: Split of the A2A gate into a product and glue (step G)

- The A2A gate is a class-1 product with its own repository, `pasekahq/paseka-gate`: the wire
  profile, preview, consent and single release, the ledger, replay protection and the guest
  sandbox. What ties it to one owner's assistant belongs here, as glue: C1 in place of its copy of
  the inbox, C7 in place of a private search, the owner's channel in place of its Telegram facade.
  That step (G) is not done: `crates/glue` is an empty shell, and `paseka-tg` passes the owner's
  gate buttons and commands on itself (ADR-0083).
- Until then `contracts/c5-gate.openapi.json` is a draft derived from the gate's wire document;
  after it, C5 is a vendored copy pinned in `ecosystem.lock`, with an ADR that has `Affects:
  lock:guest-gate`.
- The gate stays Python, security code with a running product, and talks to this repository only
  over the wire.
