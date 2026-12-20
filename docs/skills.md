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
