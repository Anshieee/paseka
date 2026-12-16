# ADR-0157: A hive card's own access path of its heads (`via`)

Status: accepted, archived: `hive-py/AGENTS.md`, `hive-py/config.example.toml` and C2 (`via`)
Date: 2026-12-01
Affects: hive-py, crates/hive-mcp, contract:C2
Relates to: ADR-0068 (the Python hive, its launcher contract of section 2.6 item 4, tags), ADR-0071 (the hive's MCP tools), ADR-0103 (admission and head classes)

## Context

- The hive runs every head on the subscription of its vendor. The owner wants one card, on
  their word, to run on another access path: a paid API key behind the local qb gateway, while
  every other card stays on the subscription. The owner, 2026-12-01:

> вот эту задачу через ключ

  ("this task through the key").
- The deployment once did this outside the hive with a launcher wrapper that switched every head
  to the key whenever the subscription was exhausted. It could not pick one card, and it fell
  back silently. It was removed when the hive moved to the subscription only.
- Tags (ADR-0068 section 2.6 item 4) bind a card to a qb login, but they need a qb pin that
  carries tags and a tag-aware launcher; neither is deployed.

## Decision

1. **Config `[via.<name>]`**, optional, checked at load: `vendor` (a configured head vendor,
   required), `env` (keys added to the heads' environment), `env_files` (key to absolute file
   path; the runner sets the key from the file's first line at launch, so no secret is in the
   run's job file; a missing or empty file fails the launch) and `models` (ladder model to the
   model the head is given, such as a gateway route). The name matches `^[a-z][a-z0-9_]{0,31}$`.
2. **Card field `via`**, nullable, set at create (`hive.py create --via NAME`, C2 `hive_create`
   `via`) and copied to a series' instances. An unknown name is refused, as is a via on a card
   that runs no head of the via's vendor (an external executor, a script, a reminder, an epic, a
   panel, an assignee of another vendor).
3. **No fallback.** A via card's heads (worker, reviewer, failover) run only on the via's vendor,
   with the via's environment and models. It has its own provider cooldown
   (`provider_cooldown:<vendor>-via-<name>`), and a failure on one path never cools down the
   other. The vendor's weekly-limit rule does not hold it, since it does not spend that
   subscription. It never runs on the plain vendor or another vendor. A card without `via` runs
   exactly as before.
4. Which login, routes and spending limits a via uses is the deployment's: the hive only hands
   the heads the configured environment. No path or address is in the code.

## Consequences

- C2 `hive_create` gains the optional string `via` (additive, minor bump).
- The store gains the nullable column `cards.via` (additive migration).
- A key that is out of credit or capped makes the via card's heads fail and its cooldown grow.
  The card waits on it, visibly, and never spends the subscription instead.
