# ADR-0195: Skills in layers: the core's skills, the agent's own skills, their curator and their lint

Status: accepted
Date: 2026-12-20
Affects: crates/core, crates/engine, skills
Relates to: ADR-0016 (the engine's skill tools and what it leaves out), ADR-0020 (the system
prompt and its skills index), ADR-0078 (the night gardener), ADR-0129 (the plugins' skills),
ADR-0138 (the core's prompts)

## Context

The owner (2026-12-20) approved five pieces of work on skills:

1. the rules of talking to the owner in every turn (ADR-0138 section 7, done apart);
2. skills of the core: kept in this repository, installed with the release, read-only to the
   agent; six of them, generalised from the skills of a working deployment with everything
   personal taken out: proofreading outbound text, the hive (tasks, reminders, observations),
   mail, inbound documents and files, the morning and evening briefing, search with sources;
3. skills the agent writes itself: the reference's `skill_manage` (create, edit, check the
   format), a hint to save a skill after a hard task, and writes only into the agent's own skills,
   never into the core's or a plugin's;
4. a night curator of the agent's own skills, after the night gardener: it finds skills not used
   for long and skills that point to a tool, a path or a skill that does not exist, joins
   duplicates, moves what is not needed to an archive, deletes nothing, and writes its metrics
   (skills, uses, stale ones);
5. evals: a lint of the skills in CI without a model (frontmatter, the tools, paths and skills a
   skill names, size), and in paseka-evals an eval of choosing the right skill, or none.

The engine reads one skills directory, `engine.skills_dir` (ADR-0016); the plugin host already
copies each enabled plugin's skills into its `plugin-<name>/` there (ADR-0129). The reference
ships its own skills into the user's skills directory with `tools/skills_sync.py`, keeping a
user's edit of a shipped skill, and lets the agent write anywhere there with
`tools/skill_manager_tool.py`. The engine's release binary is within 9 KiB of its size budget
(ADR-0001), so new skills code in `paseka-engine` has to stay small.

## Decision

### 1. Layers, and the core's skills

`engine.skills_dir` holds three layers, all listed, indexed and viewed by the engine as before:

- `core/`, the core's skills: the files of `crates/core/src/plugins/core_skills/`, one directory
  per skill, built into `paseka-plugins` (`crates/core/src/plugins/core_skills.rs`,
  `include_str!` of each file, which `cargo xtask arch` allows only beside or below the source
  file; a test that the list is the tree) and written at each start of `paseka-plugins serve`, which starts
  before the engine. A file is written through a temporary file and a rename with mode 0444 when
  its bytes differ; `core/.paseka-core.manifest` lists what the host wrote, so a file a later
  release drops is removed, with the directories it leaves empty, and no other file of `core/` is
  ever touched. A failure is one stderr line and the host serves on. Nothing is packaged apart:
  the release's `paseka-plugins` carries the skills, so `deploy/install.sh` and the release's
  file list are unchanged.
- `plugin-<name>/`, a plugin's skills (ADR-0129).
- every other directory: the agent's own skills.

Deviation from `tools/skills_sync.py`: the shipped skills live in their own layer and are
rewritten whole on every start, without the reference's per-skill origin hash that keeps a user's
edit. The owner wants them read-only; an owner who wants another text writes an own skill, or
turns a core skill off with `engine.disabled_skills`. The plugin host, not the engine, writes
them, because it already writes `engine.skills_dir` (its unit has the directory in
`ReadWritePaths=`) and the engine binary has no room for it.

The six core skills are `outbound-writing`, `hive-tasks`, `mail-triage`, `inbound-documents`,
`daily-briefings` and `grounded-search`, in English (ADR-0155), each with `metadata.paseka.layer:
core`. They name only tools paseka has, defer to the event policies of the core (the evening
summary, reminders) and repeat no safeguard of the core tier.

### 2. The agent's own skills: `skill_manage` (next change)

`skill_manage` ports `tools/skill_manager_tool.py`: actions `create`, `edit`, `patch`,
`write_file` and `remove_file` with the reference's argument shapes, its validation
(`_validate_name`, `_validate_category`, `_validate_frontmatter`, `_validate_content_size`) and
its texts, the lint of section 4 attached to a successful write as the reference attaches its
linter's findings. It writes only the agent's own layer: a name or category `core` or
`plugin-<name>`, a path inside either layer, and a new skill whose name a core or plugin skill
already holds are refused with one error text the model sees. `delete` moves the skill into
`.archive/` (which no scan enters) instead of deleting it. The tool is served by the plugin host
on its MCP face, beside the core goals' tools, since the host already writes the directory and the
engine binary has no room for the port; its tool name reaches the model as the host's other tools
do. The hint to save a skill is the reference's `SKILLS_GUIDANCE` sentence and the sentence of
`MEMORY_GUIDANCE` that ADR-0020 left out, both offered only with the tool (ADR-0020 section 6),
and the reference's nudge after a turn of at least ten tool iterations without `skill_manage`
(`creation_nudge_interval`), as one line of the next owner turn's ephemeral context instead of
the reference's background review fork, which would spend a model call of its own per nudge.

### 3. The skills' curator (later change)

The curator ports the deterministic part of `agent/curator.py` (`apply_automatic_transitions`):
it runs once a night in the plugin host's loop, over the agent's own layer only. A skill whose
last use is older than 30 days (`DEFAULT_STALE_AFTER_DAYS`) is reported stale; older than 90
(`DEFAULT_ARCHIVE_AFTER_DAYS`), it moves into `.archive/` with a note of when and why. A skill
the lint of section 4 finds pointing to a missing tool, path or skill is reported. Two skills
with the same name, or the same text, are joined into the more used one and the other archived
with an `absorbed_into` note. It never deletes a file. Each run writes one metrics line (skills
per layer, uses in the last 30 days, stale, archived, broken) beside the host's state. Uses come
from one line per `skill_view` that the engine appends to a usage file of the skills directory,
the engine's only part of it. The reference's model-driven consolidation stays out: it is off by
default there too.

### 4. The lint

`crates/core/src/plugins/skill_lint.rs` ports `tools/skill_linter.py` and the hard checks of
`tools/skill_manager_tool.py`: errors for a missing or unclosed frontmatter, a missing `name` or
`description`, a malformed name, a name that is not its directory's, a description over 1024
characters, an empty body, a `SKILL.md` over 100,000 characters, a supporting file over 1 MiB and
a link to a missing file under `references/`, `templates/` or `assets/` (a warning in the
reference); warnings for a description over the index's 60 characters, marketing words, missing
`version`, `author`, `license` or metadata, a shell utility in backticks in prose, no "When to
use" section, a scaffolding file and an unknown platform. Its own checks, errors: a snake-case
word of a tool family (`hive_`, `mail_`, `garden_`, ...) that is no tool paseka provides, a
`load <name>` of a skill that does not exist, and a path in a home directory. CI runs it on every
skill the repository ships in `crates/core/tests/skills_lint.rs`, with the tools taken from the
sources of the engine, the hive's tools server, the plugin host and the plugins' manifests; no
model is called. The curator and `skill_manage` use the same functions.

### 5. The skill-choice eval

A sub-eval of pasekahq/paseka-evals: fictional owner requests, each with its right skill or
"none", the index of the checkout's core and plugin skills, the model's choice scored by precision
and recall. It calls a model only through the owner's subscription in the expensive-evals
workflow, and its records reach the site as the other evals' do.

## Consequences

- An install gets the six core skills at the first start of `paseka-plugins` after an upgrade,
  under `core/` of its skills directory; an install whose `engine.skills_dir` is unset gets none.
- A directory `core/` an agent made before this change keeps its files; the host adds its own
  beside them and from then on owns only the files of its manifest.
- A change to `crates/core/src/plugins/core_skills/` is a change of `paseka-plugins`' binary and
  runs the whole CI.

## Alternatives

- Ship the skills as release files placed by `deploy/install.sh` and linked into the skills
  directory by `deploy/bootstrap.sh`: more moving parts in two scripts and their tests, and a link
  a custom `engine.skills_dir` would miss.
- Have the engine write the core layer or serve `skill_manage`: it has no room in its budget.
- The reference's `skills.external_dirs`: a second directory every scan of the engine would have
  to learn, for what one more layer of the same directory gives.
