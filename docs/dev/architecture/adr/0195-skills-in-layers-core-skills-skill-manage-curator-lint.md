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

### 2. The agent's own skills: `skill_manage`

`skill_manage` (`crates/core/src/plugins/skill_manage.rs`) ports `tools/skill_manager_tool.py`:
actions `create`, `edit`, `patch`, `delete`, `write_file` and `remove_file` with the reference's
schema and argument shapes, its dispatcher's texts, its validation (`_validate_name`,
`_validate_category`, `_validate_frontmatter` with the 60-character description of a new skill,
`_validate_content_size`, `_validate_file_path` with `ALLOWED_SUBDIRS`, `MAX_SKILL_FILE_BYTES`),
`_find_skill`, `_add_description_prompt_preview` and `_attach_lint_findings`: the lint of section
4 is attached to a created skill as `lint_warnings` and `lint_hint`, advice that never refuses,
as the reference attaches its linter's findings to `create` only. The hard frontmatter checks are
the lint's errors of the same rules and texts. The answer is the reference's JSON (`success`,
`message`, `error`, `path` relative to the skills directory, ...).

It writes only the agent's own layer: a name or category `core` or `plugin-<name>`, a skill found
in either layer (one text: "Skill 'x' belongs to the core layer, which is read-only; create your
own skill instead."), a path that resolves into either layer or out of the skills directory
through a link, and a new skill whose name any skill of any layer already holds (the reference's
collision check) are refused. Where an own skill and a core or plugin skill share a name, the own
one is the one written. A file is written whole through a temporary file and a rename with mode
0644; directories are made as usual. `delete` moves the skill directory to
`<skills_dir>/.archive/<name>-<unix time>/` (`-2`, `-3`, ... when that exists), which no scan of
the engine or the lint enters, with the curator's note `.curator.json` (section 3; reason
`deleted`, the time, the former path and `absorbed_into` when given), removes the category directory it leaves empty, and never deletes a
file; `absorbed_into` is checked as the reference checks it.

The tool is served by the plugin host on its MCP face beside the core goals' tools, listed and
called only while `engine.skills_dir` is set, since the host already writes the directory and the
engine binary has no room for the port; it reaches the model as `mcp__plugins__skill_manage`.

Deviations from `tools/skill_manager_tool.py`:

- The fuzzy matcher of `patch` (`tools/fuzzy_match.py`, nine strategies, about 1,200 lines, ported
  for the engine's `patch` in `crates/engine/src/tools/fuzzy.rs`, which the core cannot link) is
  two strategies here: the exact match, then a match of whole lines compared without their
  surrounding whitespace, replaced without re-indenting; the texts of a non-unique match, of
  identical strings and of no match are the reference's, without its closest-lines hint (the
  answer carries the file's first 500 characters, as there).
- `delete` archives instead of deleting (above); the reference deletes outside its curator.
- `SKILL.md` and `<any>/SKILL.md` as `file_path` name the skill's own `SKILL.md`; the reference
  joins the second form under the skill directory.
- The not-found text names no profile, and the schema's description names no product path,
  pinning or curator command: it says that new skills go into the agent's own skills and that
  `core/` and `plugin-*/` are read-only.
- Not ported: the org mirror and its auto-propose, profiles, the background-review guards and
  read-before-write marks, the pinned guard, the write approval gate, the audit ledger, the usage
  telemetry, the sync push, the prompt cache clear (the engine scans skills each session) and the
  security scanner (off by default there).

The hint to save a skill is offered only with the tool (ADR-0020 section 6): `prompt::core::Offered`
has `skills` when `engine.mcp_servers` names the plugin host's server `plugins` and
`engine.skills_dir` is set. Then the memory guidance ends with the sentence of the reference's
`MEMORY_GUIDANCE` that ADR-0020 left out and the first paragraph of its `SKILLS_GUIDANCE` (in
English in both install languages, as the other guidance texts without a locale; the reference
joins the two guidance texts in one block), and the skills index, when on, carries its sentence
`If a skill has issues, fix it with skill_manage(action='patch').` The reference's nudge after a
turn of at least ten tool iterations without `skill_manage` (`creation_nudge_interval`, 10) is
stateless here: when a top-level owner turn starts and the tool is offered, the engine counts the
assistant messages with tool calls after the last user message of the loaded history that is
not a tool result (the owner's message; a steer or a policy's continuation inside the turn ends
the count early, so the hint errs on the side of silence); ten or more, none of them calling a
tool whose name ends in `skill_manage`, add one line to the turn's ephemeral context, never
journaled (`skills::nudge`), instead of the reference's background review fork, which would
spend a model call of its own per nudge. The reference counts iterations across turns until
`skill_manage` resets the counter; here only the previous turn counts.

### 3. The skills' curator

`crates/core/src/plugins/skill_curator.rs` ports the deterministic part of `agent/curator.py`
(`apply_automatic_transitions` with `DEFAULT_STALE_AFTER_DAYS` 30 and
`DEFAULT_ARCHIVE_AFTER_DAYS` 90, the state file, the run report) and what it needs of
`tools/skill_usage.py` (the last activity, the archive, the restore). The reference's
model-driven consolidation stays out: it is off by default there too.

- **Uses.** `skill_view` of the engine appends `<unix seconds>\t<name>\n` to
  `<engine.skills_dir>/.usage.log` (append, created 0600) after it served a skill's `SKILL.md`,
  the name the frontmatter's; a failure is ignored and never fails the tool. It is the engine's
  only part (about a hundred bytes of the release binary). Deviation from
  `_skill_view_with_bump`: a view of a linked file and the repeat-view stub are not counted, and
  the reference's separate view, use and patch counters are this one line (a linked file is read
  after its `SKILL.md`, so the last activity differs by minutes at most).
- **Scope.** One pass looks at every directory of `engine.skills_dir` with a `SKILL.md`, never
  under a dot directory (`.archive/` among them) or through a symbolic link, never inside another
  skill. Those under `core/` and `plugin-<name>/` are counted for the metrics and their names
  known to the lint; only the others, the agent's own, are ever changed.
- **Last activity** of an own skill: the newest of its last line in the usage log, the mtime of
  its `SKILL.md` (the reference's `created_at` and `last_patched_at`) and the curator's first
  night. Not used for 30 days, it is reported stale; for 90 days, it moves into
  `.archive/<directory name>-<unix seconds>/` (a counter appended when taken) with a note
  `.curator.json`: the reason `unused`, when, its last activity and where it was. The
  reference's states `active`, `stale` and `archived` are not stored: stale is recomputed each
  night, archived is the directory's place. There is no pin and no cron protection: the
  reference's pins live in its usage file and its cron jobs name skills; paseka has neither.
- **First night.** As `should_run_now` seeds `last_run_at` instead of running, the first night
  only records itself in the state; since every own skill's clock starts at the latest then, no
  skill written before the usage log existed is archived for want of uses.
- **Duplicates** (paseka's own, the reference leaves them to the model's consolidation): two own
  skills with the same name, or the same body after the frontmatter, are joined: the one with the
  newer last activity stays, the other moves into the archive with the note's reason `duplicate`
  and `absorbed_into` its directory. No text is merged.
- **Broken.** `skill_lint::lint_skill` with every skill name of every layer and the tools of
  `skill_curator::PASEKA_TOOLS` (the words of a tool family in the sources of the engine, the
  hive's tools server and the plugin host, kept equal to them by `tests/skills_lint.rs`, so the
  curator knows what CI knows) and of every installed plugin package. An own skill with an error
  is reported with its rule ids and never changed.
- **Never deletes.** A skill only moves; to restore one, move its directory back to the note's
  `from` (the reference's `restore_skill` does that move). The usage log alone loses lines: each
  pass drops those older than 90 days and malformed ones (a temporary file and a rename), so it
  never grows without bound; a line the engine appends between the read and the rename is lost.
- **Outputs**, in `plugins.state`: one JSON line per pass in `skills-curator.jsonl` (`time`,
  `trigger`, skills per layer, `uses_30d` with its total and the count of each own skill, and the
  counts `stale`, `archived`, `duplicates_joined`, `broken`), the last pass's report
  `skills-curator.report` (the reference's run report, one file), the state
  `skills-curator.state` (its first night, the last logical day of its nightly pass) and the lock
  `skills-curator.lock` of a pass that changes something. The host says one stderr line of
  counts per pass.
- **When.** The plugin host's loop runs it once a logical day (`engine.timezone`,
  `engine.day_start`) at 05:00 local time, after the night gardener's 03:30 timer, its delay and
  its run, or at the loop's next pass that day when the host was down then; its next time is one
  of the deadlines the loop sleeps until. Not the reference's seven-day interval: a pass is a walk
  of one directory, and a daily one keeps the stale list and the metrics current. Without
  `engine.skills_dir` it never runs. `paseka-plugins skills-curate [--dry-run] [--config PATH]`
  runs a pass by hand and prints its report, whatever the day; `--dry-run` moves and writes
  nothing.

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

- After the upgrade that brings the curator, the agent's own skills keep their place for at
  least 90 days from its first night, and are reported stale no sooner than 30 days after it.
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
