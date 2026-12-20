# ADR-0138: The core's prompt texts live in a store with versions; the code keeps only the seed

Status: accepted
Date: 2026-11-30
Affects: crates/engine, crates/api, contract:C6, dep:rustix
Relates to: ADR-0020 (the system prompt), ADR-0054 (the core tier), ADR-0130 (paseka-api and the Advanced page), ADR-0129 (the plugins' prompt overrides), ADR-0108 (SQLite writers)

## Context

The owner (2026-11-30): the Advanced page shows no real prompts; the texts are hard-coded in the
engine. The code should keep only the seed, the initial texts; the texts themselves should live in
a database; the page should show the prompts in force and let the owner edit them, without a
confirmation, because owners do not confirm their own edits; a confirmation of the owner is needed
only when the bot, the agent, changes a prompt; with a history of versions and a way back to the
seed.

The plugins' prompts already have their owner overrides in the plugin host (ADR-0129, C12
`prompts`, `prompt_set`, `prompt_restore`). The core's texts are the six safeguards and
meta-skills of ADR-0054 and the three guidance texts of ADR-0020 section 1
(`TASK_COMPLETION_GUIDANCE`, `PARALLEL_TOOL_CALL_GUIDANCE`, `MEMORY_GUIDANCE`). This is an
owner-designed addition, not a port.

## Decision

### 1. The prompts and their seeds

The core's prompts are eleven ids: the six of ADR-0054 (`no_unasked_messages`,
`no_unfiled_promises`, `no_irreversible_deletion`, `search`, `terminal_and_files`,
`task_delegation`) and five guidance texts, `task_completion`, `background_work` (ADR-0140
section 8, its seed in `engine.language`), `parallel_tool_calls`, `memory_guidance` and
`goal_nudges` (ADR-0143 section 6). The seed of an id is the text the code ships, after the
settings of ADR-0054 section 2 (`engine.core.<id>.file`, the task board of `task_delegation`); the
guidance ids have no `engine.core` settings. SOUL.md, MEMORY.md and USER.md stay files of the
brain; the frames of the memory blocks, the skills index, the host block and the started line stay
code.

### 2. The store

`prompts.sqlite3` beside the journal (`engine.journal`'s directory), its own SQLite file in WAL
mode, so that an engine of an earlier build, which does not know it, runs on the same journal
unchanged (rollback). Table `versions`: id, version (1, 2, ... per id), text, author (`seed`,
`owner`, `agent`), at (Unix seconds), status (`confirmed`, `pending`, `rejected`), seed (the seed
version current when the version was made), `restored_from`, `reason` (the agent's) and
`decided_at`; table `active`: the version in force per id. Versions are never deleted.

- **Seed sync**, before every read: a seed text that differs from the id's latest seed version
  (or no seed version yet) adds a seed version. When the version in force is a seed version, the
  new seed version is in force; when it is the owner's or a confirmed agent's, it stays in force
  and is reported `against_older_seed` (as a plugin's `made_against_older_factory`). On a fresh
  store every id gets its seed in force, so the prompt of a new session is byte for byte the one
  the code built before this record.
- **Owner edit** (`core_prompt_set`): a confirmed `owner` version, in force at once. A text equal
  to the text in force changes nothing.
- **Agent proposal** (tool `core_prompt_propose`): a `pending` `agent` version with the agent's
  reason; it is not in force. At most three are pending per id.
- **Decision** (`core_prompt_decide`): the owner confirms a pending version, which is then in
  force, or rejects it.
- **Restore** (`core_prompt_restore`): without a version, the latest seed version is in force
  again and follows the seed from then on; with a confirmed version, a new `owner` version copying
  its text (`restored_from`) is in force.

Every operation opens its own connection with a 5 s busy timeout and one immediate transaction
(writes are a few a day; the one-writer rule of ADR-0108 is the journal's).

### 3. The system prompt

The prompt of a new session (ADR-0020 section 1) takes the text in force of each id instead of
the seed; a disabled id (`engine.core.<id>.enabled = false`) stays out as before. The prompt is
built once per session and stored, so a change reaches the sessions started after it, as an edit
of SOUL.md does, and the cached prefix (ADR-0020 section 5) of a running session never changes. A
store that cannot be opened or read is one stderr line, and the prompt is built from the seeds:
a broken store never stops a turn.

### 4. C6 0.17.0, additive

`core_prompts` (`Empty`) answers `CorePrompts`, every id with its kind, whether it is enabled, the
text and version in force with author and time, the seed text and version, `against_older_seed`
and its pending versions; `core_prompt` (`CorePromptRequest`) answers `CorePromptHistory`, the
prompt and every version newest first; `core_prompt_set`, `core_prompt_restore` and
`core_prompt_decide` change it and answer the same. An unknown id is `not_found`, an invalid
request (a blank text, a text over 20,000 characters, a version that is not pending or not
confirmed) `bad_request`, a store failure `internal`. The C6 socket is the owner's (same uid,
`SO_PEERCRED`); the engine does not tell its callers apart.

### 5. The agent

The tool `core_prompt_propose` (`id`, `text`, `reason`) records a pending version and tells the
model that it is not in force until the owner confirms it on the dashboard, and to tell the owner
in the chat what it proposed and why. The engine has no tool that confirms, edits or restores a
core prompt. This is a rule for the model, not a wall: the engine's terminal runs as the owner's
user and could reach the socket or the file as any program of the owner can.

### 6. paseka-api and the page

`paseka-api` reads `engine.c6_socket` (C9, unchanged) and speaks C6 to the engine: one request per
connection, `SO_PEERCRED` of the engine checked against its own uid before it sends a byte, which
is why it links `rustix` (`net`, already a workspace dependency). Routes:

| Route | C6 |
|---|---|
| `GET /api/core-prompts` | `core_prompts` |
| `GET /api/core-prompts/<id>` | `core_prompt` |
| `PUT /api/core-prompts/<id>` `{"text"}` | `core_prompt_set` |
| `POST /api/core-prompts/<id>/restore` `{"version"?}` | `core_prompt_restore` |
| `POST /api/core-prompts/<id>/decide` `{"version", "confirm"}` | `core_prompt_decide` |

An engine error maps to 404 (`not_found`), 400 (`bad_request`) or 502; no socket set or no answer
is 503 `unavailable`. `GET /api/session` says whether the engine is configured
(`core_prompts`), and `GET /api/home` adds the pending versions as `prompt_proposals`, which the
client shows under "Waiting for you" with a link to the prompt. The Advanced page lists the
core's prompts above the plugins' ones; a core prompt's page shows the owner's warning verbatim,
the text in force with Save, "back to the seed", a line diff against the seed, the pending
versions with their reason, a diff against the text in force and Confirm and Reject, and the
folded history with "use this version" on each confirmed version.

### 7. Amendment of 2026-12-20: the owner-channel rules

The owner (2026-12-20) asked for five to seven lines of rules on talking to the owner that hold in
every turn. They are a twelfth id, `owner_channel`, a guidance text right after the safeguards and
meta-skills, its seed in `engine.language` (the Russian one in the locale file
`crates/engine/src/prompt/owner_channel.ru.md`): decide each turn whether to answer at all, and
when nothing needs saying answer exactly `NO_REPLY`, the channel's marker of intentional silence;
answer briefly and start with the result; when nothing is needed from the owner, a reaction on the
message instead of text; silence about technical events; a password, token, key or code only
through `/secret`. It does not repeat `no_unasked_messages` (nothing to other people without a
direct command) or the stash tool's description, and names no optional tool (ADR-0020 section 6):
the reaction is set with the reaction tool the turn has. As every guidance text it has no
`engine.core` settings and is edited on the Advanced page.

## Consequences

- The owner edits the core in the web without touching `paseka.toml` or the code; an update of
  the code changes a prompt the owner never edited and keeps one the owner edited, flagged.
- The engine writes a second SQLite file; `paseka-backup` takes it with the engine's state
  directory.
- The confirmation of an agent's proposal is in the web only; a button in the Telegram chat is a
  later change of the channel.

## Alternatives

- **The tables in the journal** (schema version 11): an engine of the previous build refuses a
  journal of a higher version, so a rollback of the engine would need a restore of the journal.
- **The core's prompts in the plugin host**: the engine would ask another daemon for its system
  prompt at every new session; the host is not on the owner turn's path (ADR-0103).
- **A confirmation key for the owner's own edits**: the owner ruled it out for their own edits;
  the web session is already the owner's login (ADR-0130 section 3).
