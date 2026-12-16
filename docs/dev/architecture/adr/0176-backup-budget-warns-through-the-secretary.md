# ADR-0176: The backup's nightly budget is a warning the secretary passes on in its next reply

Status: accepted
Date: 2026-12-07
Affects: crates/backup, crates/core, contract:c1, dep:hmac, Cargo.lock, deploy/systemd/paseka-backup.service, ci/backup_run.py, docs/dev/architecture/adr/0118-paseka-backup-one-backup-of-the-modules.md, docs/runbooks/backup-restore.md
Amends: ADR-0118 (sections 4.2, 6 and 11)
Relates to: ADR-0036 (the delivery loop), ADR-0047 (section 5, the garden signs its events), ADR-0139 and ADR-0143 (kinds with a policy of their own)

## Context

`paseka-backup` has no limit on what a night adds. On the reference host the night of 2026-12-06
to 2026-12-07 stored 1076 MiB of packed data for about 60 MiB of real growth. It took 73 minutes
and added 10,205 new files. Nothing reported it: the run succeeded, and the cost showed only in a
manual `restic diff` the next day. Copying the hive's store as rows (ADR-0118 section 7.5) and
replicating the core's stores (section 16) remove the causes found that night. Nothing yet catches
the next cause.

A failed run already alerts at once through the unit's `OnFailure=paseka-alert@` (ADR-0097
section 6), at about 05:00 after the 04:30 timer. On 2026-12-07 the owner decided that going
over a limit is not a failure. The snapshot is good and nothing has to happen at night. The
secretary should mention it the next time it talks to the owner.

There is no morning pass in paseka. An event of the owner inbox (C1) is delivered as soon as the
delivery loop can claim it, and the agent takes a turn on it. What the agent does with that turn
is decided by the policy of the event's kind (`crates/core/src/prompt.rs`). `reminder_fallback`
already asks it to keep the event as context, send nothing and answer `NO_REPLY_DONE`. The answer
acks the event `silent` and leaves it in the session's history.

## Decision

1. **`[budget]` in `backup.toml`**, optional, every key optional. A key that is absent is no
   limit; without the table there is no budget:

   | Key | Type | Rule |
   |---|---|---|
   | `max_added_packed` | integer | MiB, at least 1: what one `restic backup` of the run may add, restic's `data_added_packed`; `data_added` with restic 0.16, which has no packed figure |
   | `max_files_new` | integer | at least 1: the summary's `files_new` of one `restic backup` |
   | `max_duration` | string | a whole number above 0 of `s`, `m` or `h`, as in `[replication]`: the run from its start to the end of its last repository |

   While a limit is set, `plan` prints one line naming each limit and where a warning goes:
   `budget: added at most 300 MiB packed, at most 20000 new files, at most 30m; a night over it is
   a warning to the owner inbox <socket>`. When `paseka.toml` does not name the inbox, the line
   ends `a night over it fails the run: the owner inbox cannot be reached: <reason>` instead.

2. **The check** runs after every repository's `backup`, `copy`, `forget` and `check`, so it never
   holds back the snapshot or the retention. A limit is checked against each direct `restic backup`
   of the run (a `copy` adds nothing new) and against the run's duration. A night within every
   limit prints nothing. Each limit that a night went over prints one line, and the run's exit
   code is unchanged:
   `warning: budget over: <limit> <value> <unit> above <budget> <unit> (<repository>); most added:
   <path> <n> MiB, ...`. The repository is left out for the duration. The list names at most five
   paths by bytes added, largest first, of that repository's backup, or of the run's first backup
   for the duration; it is left out while `max_added_packed` is not set. A packed figure is shown
   in whole MiB rounded up, so a night one byte over shows a value above its budget.

3. **Attribution.** While `max_added_packed` is set, `restic backup` gets `--verbose=2`, which adds
   one JSON `verbose_status` message per file and directory. Each file's `data_size_in_repo` is
   counted under the deepest path of the run's list that holds it: a `dir` or `file` state, or a
   spool copy. A message outside every path counts under its own path, up to 64 such paths, then
   under `other`. Only these sums are kept, never the messages.

4. **The event.** A night over budget publishes one C1 event of the new kind `backup_warning` to the
   owner inbox. Its id is `backup:budget:<the first 16 characters of the first over-budget
   snapshot's id>`, or `backup:budget:run-<the run's start in Unix seconds>` when only the
   duration went over. Its `source_ts` is the time of the check. Its payload is the JSON object
   `{"source":"backup","host":<host>,"over":[{"limit":<key>,"value":<n>,"budget":<n>,"unit":"MiB"|"files"|"s","repository":<name or null>}],"top":[{"path":<path>,"added_mib":<n>}]}`,
   with `top` the list of the first line and `added_mib` to one decimal.
   It is signed as the garden signs its events: HMAC-SHA256 of the canonical JSON of the six
   fields, with the 32-byte, owner-only `producer.key` under `paseka.toml`'s `inbox.root`. It is
   posted to `inbox.socket`, `POST /v1/publish` over HTTP/1.1, with a 5 s deadline per read and
   write. A `200` naming the id prints `budget warning sent to the owner inbox as <id>`. Any other
   result is a failure of the run, and the unit's `paseka-alert@` then reports it. The same
   applies to a `paseka.toml` that names no `inbox.root` or `inbox.socket`, or a key that cannot
   be read; the failure line is `paseka-backup: budget: the warning cannot reach the owner inbox:
   <reason>`. Either way the owner hears of the night once.

5. **The policy.** The core gives `backup_warning` a policy of its own:

   > This is the nightly backup's budget warning, NOT a task result and NOT a message from the
   > owner: the backup finished and its snapshot is kept, but the night went over a limit the
   > owner set. It is not urgent: send nothing now and return exactly NO_REPLY_DONE. In your next
   > reply to the owner, add one or two short sentences: which limit, the value against the
   > budget, and the path that added most. Say it once; do not repeat it in later replies.

   The reference agent has no backup, so the kind and its policy are additions of this product,
   as the evening summary (ADR-0139) and the goal nudge (ADR-0143) are.

   The core's `unit_failed` (ADR-0097 section 6) is a second producer of this pattern: a kind of
   its own signed with the same producer key, published by `paseka-inbox unit-failed` through the
   plugin host's publisher `inbox::publish_event`, and a policy of its own that first lets the
   agent look into the failure and fix it, then, when it could not, says it once in the next reply.

6. **Dependency.** `paseka-backup` adds `hmac`, which the workspace already holds for the core and
   the garden. The client is a synchronous `UnixStream` request with no new crate, as the garden's
   is.

7. **Not decided here:** the spec's `amplified` marking, `last-run.json` and the dashboard tile.

## Consequences

- A night over budget costs one agent turn at about 05:00 that sends nothing. If the owner writes
  nothing that day, the secretary says nothing; the journal and the event's row still record it.
- An inbox that is down turns the warning into the failure alert the owner had before this
  decision, so no night over budget goes unreported.
- C1 1.10.0 adds the kind (additive); the backup reads two more keys of `paseka.toml`.
- With `max_added_packed` set, restic prints one message per file. The run reads them as a stream,
  so its memory does not grow with the number of files.
