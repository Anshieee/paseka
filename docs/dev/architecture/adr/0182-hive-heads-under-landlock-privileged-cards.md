# ADR-0182: Hive heads run under Landlock and without privilege escalation; a privileged card opts out

Status: accepted
Date: 2026-12-12
Affects: hive-py, crates/hive-mcp, crates/api, contract:C2
Relates to: ADR-0068 (the Python hive), ADR-0069 (user namespaces off in user units on Ubuntu 24.04), ADR-0064 (Landlock in the connector launcher), ADR-0071 (the hive's MCP tools)

## Context

- Every hive head runs as the owner's account and could list every card's workspace. One recursive `grep` over
  the workspaces root held the disk for 23 minutes.
- Masking the root with systemd's `TemporaryFileSystem=` and `BindPaths=` needs an unprivileged user namespace,
  which Ubuntu 24.04 refuses to a user unit (ADR-0069 case (b)); the unit then fails with exit 226.
- Landlock needs no namespace and no privilege: an unprivileged process restricts itself and its children,
  provided it sets no_new_privs. no_new_privs also ends `sudo` for the head.

## Decision

1. Every head of a card that is not privileged runs isolated while `[head_isolation] enabled` is true, the
   default. The runner starts it through the stdlib exec shim `hive-py/hive/isolate.py` (`ctypes`, no new
   package), which sets no_new_privs, restricts itself with a Landlock ruleset and execs the head. It covers both
   vendors and both launchers; a script card runs without it.
2. The ruleset handles `LANDLOCK_ACCESS_FS_READ_DIR` only. Reading and writing files stay as they are, so a
   head reads another card's file by its exact path.
3. Listing is granted beneath every directory present at the head's start at each level from `/` down to the
   workspaces root, except the root and its ancestors, and beneath the card's own directory and the head's
   working directory. A head therefore cannot list the root's ancestors, nor a directory created beside one of
   them after its start.
4. `hive.py tick` and `daemon` probe Landlock (ABI 1 or later) at start while isolation is on and exit 1 with one
   line naming the kernel or LSM cause and the switch before any claim. The hive never falls back silently.
5. One opt-out per card: C2 0.12.0 adds the optional boolean `privileged` to `HiveCreateInput`, default false
   (`hive.py create --privileged`). Only the owner (`owner_actor`) or the secretary sets it, and only at create;
   a cron, watch or system creator is refused. A privileged card's heads run with neither no_new_privs nor the
   ruleset, the board labels the card, and each head start journals one `privileged_head` event. A series rule's
   runs inherit it. There is no other switch that gives heads `sudo`.
6. An isolated head's prompt ends with one line: it runs without privilege escalation and reports a command that
   needs root as a blocker naming that command.
7. The store gains the column `cards.privileged` (`INTEGER NOT NULL DEFAULT 0`). `store.connect` adds it to a
   store of v0.1.0-alpha.9 that lacks only it.

## Consequences

- A head that ran `sudo` now fails; the owner creates such a card privileged.
- A head cannot list the root's ancestors, such as the hive's state directory, nor a sibling created after its
  start.
- A kernel without Landlock stops the hive at start until the owner enables it or turns isolation off.
