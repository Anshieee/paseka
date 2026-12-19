# AGENTS.md — `paseka-priv`

The privileged helper (ADR-0073): `paseka-priv serve` runs as root from the system unit
`deploy/systemd/system/paseka-priv.service` and executes only the commands of the policy
`/etc/paseka/priv.toml` for the uids it lists; `paseka-priv list` and `paseka-priv run <id> [<arg>]` are
its client, which the engine's `terminal` tool runs in place of `sudo`.

Read the root `AGENTS.md` first. Rules specific to this crate:

- Nothing from the client reaches the child but one `{arg}` value equal to an entry of the
  command's `arg` list in the policy and, for a `stdout = "caller"` command, the client's stdout
  descriptor (ADR-0118 section 12.1). No shell, no glob, no client environment: the child's
  environment is exactly `child::ENV`, cwd `/`, stdin `/dev/null`, its own process group.
- A `"caller"` command's stdout is the descriptor the client passed, a pipe or a regular file open
  for writing, else `bad_stdout` before it runs; `serve` never reads that output, so its memory
  does not grow with it, and `max_output_bytes` caps its stderr only. A `"capture"` command (the
  default) closes a passed descriptor.
- The policy file and its directory must be owned by the daemon's own euid (root in the unit) and
  not writable by group or others; `policy::check_owner` takes the owner as an argument so the
  tests run as a normal user. Every `argv[0]` is absolute; a `<PLACEHOLDER>` left is refused.
- The wire is module-internal (ADR-0073 section 7), documented in `src/wire.rs`: one JSON request
  line of at most 4 KiB per connection, for `run` with the client's stdout as one `SCM_RIGHTS`
  descriptor, a JSON header line back, then for `run` the raw stdout (none for `"caller"`) and
  stderr bytes. No other module may speak it; if one must, it becomes a contract first.
- Every call, allowed or refused, writes one audit line (`src/audit.rs`) to the audit file and to
  stderr before the reply. No audit file, no command: `audit_failed`.
- One command at a time (`busy`), at most `serve::MAX_CONNECTIONS` connections handled at once.
  The main thread blocks in `accept`: 0 wake-ups idle, checked by `ci/budgets.sh`.
- Client exit codes: the child's (128 + signal when killed), 77 refused, 69 daemon unreachable,
  2 usage. The help text is what the model sees: keep it short.
- Dependencies are `serde_json` and `rustix` (ADR-0073), `paseka-contracts` for the build identity
  alone (ADR-0109) and `paseka-toml-subset`, the reader of the policy's TOML (ADR-0119); a new one
  needs an ADR. `policy.rs` holds the policy's checks, no TOML parsing.
- Released static in `ci/release.sh`; `deploy/install.sh` checks its sum but never installs it.
  The owner installs it as root to `/usr/local/lib/paseka/paseka-priv` (runbook
  `docs/dev/runbooks/mvp-pilot-cutover.md` part 5.2), never into the paseka account's home.
- Check: as the root `AGENTS.md`, "Commands", says.
