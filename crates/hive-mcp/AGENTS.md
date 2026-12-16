# AGENTS.md — `paseka-hive-mcp`

The hive's typed tools for the engine (ADR-0071): `hive_create`, `hive_list`, `hive_show`,
`hive_steer`, `hive_cancel`, `hive_resolve` (a disputed card's decision, ADR-0095), `hive_reminder` (claim, send or
withdraw a due reminder or watchdog alert, ADR-0101) and `hive_cooldown_clear` (lift a vendor's or executor's
cooldown, `hive.py cooldown clear`, ADR-0071 amendment), `hive_register_turn` (the engine registers a turn it
detached as a `turn` card, `hive.py register-turn`, ADR-0140 section 4), `hive_turn_ended` (the engine's notice
that such a turn ended, `hive.py turn-ended`, same section), `hive_accept_review` (a judge after
creation, `hive.py accept-review`), `hive_ask` (a head's question to the owner on its card, `hive.py ask`) and
`hive_answer` (the owner's answer back to that card, `hive.py answer`, both ADR-0140 section 11) of C2, and the read-only snapshots `hive_inspect`, `hive_health` and `hive_file`
(ADR-0086), served over MCP Streamable HTTP on a loopback address
(`[hive_mcp]` of C9), each call run as the hive's CLI. The engine reaches it as one
`[engine.mcp.<name>]` with the bearer header in its env-file and gets no path of the hive.

Read the root `AGENTS.md` first. Rules specific to this crate:

- The tools' shapes are C2: inputs decode into the generated `paseka_contracts::generated::c2`
  types, outputs are built from them. `tools::input_schemas` must equal the C2 definitions
  (`tools::tests::served_schemas_are_the_c2_definitions`); change C2 first, then the code.
- Never add a field that names a script, an executor, a model, a panel, a delivery, a tag or a
  path, and never pass `--created-by` or `--by` from an input: ADR-0071 section 7. The timing
  fields of ADR-0082 (`not_before`, `every`, `cron`, `tz`, `until`, `max_runs`, `recheck_*`) are
  the one exception: the hive schedules, paseka has no scheduler of its own (ADR-0016), and every
  result still goes to the owner inbox. `hive_create`'s `reminder` and `hive_reminder`'s `text` are the owner's
  words and go verbatim, untrimmed, within the hive's 32768 bytes (ADR-0101). A new hive flag needs the ADR amended and a test that an
  option-like value stays a value. `hive_file`'s `path` is the one path an input names (ADR-0086
  section 3): relative, no `..`, read-only, checked here and again by the CLI. The filter
  `created_by` of `hive_list` goes as `--creator`, never as `--created-by`.
- `hive_create`'s `urgent: true` goes as `--urgent` (ADR-0103), refused here as by the hive with a
  `kind` other than `owner_task`, a series or a reminder. Who may set it is not this server's
  decision: the engine's `owner-urgent` policy refuses it outside a top-level owner turn.
  `hive_health`'s text names the slots and the urgent lane's headroom above them.
- `hive_create`'s `via` goes as `--via=NAME` (ADR-0157), refused here off C2's pattern and on a reminder; the hive
  refuses a name its config does not define.
- `hive_create`'s `privileged: true` goes as `--privileged` (ADR-0182), refused here on a reminder; the hive refuses
  it from a creator other than the owner or the secretary, so this server's actor decides.
- `hive_register_turn` passes every field as one `--flag=value` word and the server's actor as
  `--created-by`; its `turn_id` is a C6 `TurnId`. It names no executor: the hive puts a `turn` card on
  its `engine` executor itself. `hive_turn_ended`'s `turn_id`, a C6 `TurnId` too, goes after `--` with no actor.
  `hive_accept_review`'s card and criteria go after `--`, as do `hive_ask`'s card and
  question and `hive_answer`'s card and text, with the server's actor as `--by`.
- `hive_cooldown_clear`'s `name` is a vendor or executor name (`^[a-z0-9][a-z0-9_-]*$`, at most 64), so never an
  option; it goes after `--`, its `reason` as `--reason=<reason>`, the server's actor as `--by`.
- A refusal is the tool error with the CLI's own words: exit 2 `hive: <text>`, for `hive_reminder`
  also exit 1 `hive: reminder send failed: <text>`, and for `hive_turn_ended` also exit 3 (the turn's
  run already ended), become `<text>`.
- The CLI runs as an argv vector (values as `--flag=value`, positionals after `--`), never a
  shell, with the environment cleared to `hive::KEPT_ENV` and `HIVE_CONFIG`, one run at a time,
  within `hive_mcp.timeout` and the stdout and stderr caps.
- Nothing is logged but the tool, the card id, the outcome and the time; never the token or a
  field value.
- It does not import, link or ship anything of `hive-py/` (ADR-0068 section 1.3);
  `tests/real_hive.rs` runs the real CLI on a scratch store, `tests/engine_client.rs` the real
  `paseka-engine` client. `paseka-hive-mcp-fake-hive` is the tests' stand-in for the CLI; it is not
  released.
- Dependencies are the ones ADR-0071 names: `paseka-contracts` and `serde_json`. No HTTP or MCP
  crate; a new one needs an ADR.
- Check: `python3 -m ci.broad_check` from the repository root.
