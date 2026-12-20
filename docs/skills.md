# Skills

A skill is a directory with a `SKILL.md`: when to use it and how. The assistant lists the skills
with `skills_list`, sees their names and descriptions in its prompt when `engine.skills_index` is
on, and loads the one a task needs with `skill_view`. They live in `engine.skills_dir`
(`~/.local/state/paseka/engine/brain/skills` by default), in three layers (ADR-0195):

| Layer | What | Who writes it |
|---|---|---|
| `core/` | the core's skills, shipped with every release | `paseka-plugins`, at each start; read-only (mode 0444) |
| `plugin-<name>/` | a plugin's skills | `paseka-plugins`, when the plugin is turned on or off |
| any other directory | the assistant's own skills | the assistant, and you |

The core's skills:

| Skill | For |
|---|---|
| `outbound-writing` | any text that goes to other people for you: no AI clichés, and nothing is sent without your command |
| `hive-tasks` | tasks, reminders and recurring checks on the hive |
| `mail-triage` | going through the inbox, summaries and reply drafts |
| `inbound-documents` | documents, scans and files you send: filing, reading, deadlines and obligations |
| `daily-briefings` | the morning and evening briefing |
| `grounded-search` | research with a source for every claim |

An upgrade rewrites `core/` to the new release's skills and removes a core skill the release no
longer ships; it never touches another file there. To change how the assistant does one of these
things, write your own skill beside them, or turn a core skill off by its name in
`engine.disabled_skills`.

## The nightly curator of the assistant's own skills

Once a night, at 05:00 local time (after the night gardener), `paseka-plugins` looks after the
assistant's own skills: every skill directory of `engine.skills_dir` outside `core/`,
`plugin-<name>/` and the hidden directories. It never touches the core's or a plugin's skills,
never edits a skill's text and never deletes anything.

- **Use.** Each time the assistant loads a skill with `skill_view`, the engine appends one line
  (the time and the skill's name) to `.usage.log` in the skills directory. A skill's last
  activity is the newest of its last use, the last change of its `SKILL.md` and the curator's
  first night.
- **Stale.** A skill with no activity for 30 days is listed as stale in the report.
- **Archived.** A skill with no activity for 90 days moves into `.archive/<name>-<time>/` in the
  skills directory, with a note `.curator.json` saying why, when, its last activity and where it
  was (`from`).
- **Duplicates.** Of two own skills with the same name, or the same text after the frontmatter,
  the one used more recently stays; the other moves into the archive with a note naming the one
  it was absorbed into.
- **Broken.** A skill that names a tool or a skill that does not exist, or a path in a home
  directory, is listed in the report with the rule it breaks; it is left as it is for you or the
  assistant to fix.

The first night after the upgrade that brings the curator only records itself: no skill is
reported stale sooner than 30 days, or archived sooner than 90 days, after it.

Where to look, in `plugins.state` (`~/.local/state/paseka/plugins` by default):

| File | What |
|---|---|
| `skills-curator.report` | the report of the last pass: each stale, archived, joined and broken skill |
| `skills-curator.jsonl` | one line per pass: the skills per layer, the uses of the last 30 days (in total and per own skill), and how many were stale, archived, joined and broken |
| `skills-curator.state` | the curator's first night and the last day it ran |

To see what a pass would do now, without changing anything:

```sh
paseka-plugins skills-curate --dry-run
```

Without `--dry-run` it runs a pass now. To restore an archived skill, move its directory back
to the place its note's `from` names (for example `mv .archive/notes-1767225600 notes` in the
skills directory) and remove the `.curator.json` note from it. The usage log keeps only its
last 90 days.

## Skills the assistant writes

When the plugin host runs (its MCP server `plugins` is in `engine.mcp_servers`) and
`engine.skills_dir` is set, the assistant has the tool `skill_manage`: it creates a skill of its
own, rewrites or patches one, adds or removes a file under the skill's `references/`,
`templates/`, `scripts/` or `assets/`, and deletes one. It writes only its own layer: a skill
under `core/` or a `plugin-<name>/` directory is never written, and a new skill may not take the
name of any existing one. A deleted skill is not removed: it moves to `.archive/<name>-<time>/`
in the skills directory, with the same `.curator.json` note the curator writes (reason
`deleted`), so you can move it back by hand as above.

After a task that took ten or more tool steps without saving anything, the assistant's next turn
reminds it that it may offer you to save the way it worked out as a skill; it asks you before it
creates or deletes one.
