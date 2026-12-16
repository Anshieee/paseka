# Retired ADRs

The records whose file is gone: their rule moved into another ADR, a contract, the code or an
`AGENTS.md`, or never came into force. A number listed here is taken and is never given to a new ADR;
`cargo xtask adr` checks it, and `INDEX.md` lists these rows below the records that have a file.
The last text of each is `git show <commit>:docs/dev/architecture/adr/<file>`, the commit and the
file as the last column names them. A retired ADR another one took over has a section "From
ADR-NNNN" there, which keeps the numbers of its old sections.

| ADR | Title | Its rule now | Last text |
|---|---|---|---|
| 0003 | qb stays a separate repository, pinned in ecosystem.lock | ADR-0038, "From ADR-0003" | `71cfaa33:0003-qb-separate-repository.md` |
| 0004 | Split of the A2A gate into a product and glue (step G) | ADR-0181, "From ADR-0004" | `71cfaa33:0004-gate-split.md` |
| 0006 | Strangler order and "Hermes patches only shrink" | ADR-0009 section 1; `AGENTS.md` hard rule 8 | `71cfaa33:0006-strangler-order.md` |
| 0010 | `ulei-engine` crate, its dependencies and budgets | ADR-0001, "From ADR-0010" | `71cfaa33:0010-engine-crate-dependencies-budgets.md` |
| 0011 | C4G, the contract of the qb model gateway | ADR-0038, "From ADR-0011" | `71cfaa33:0011-c4g-qb-gateway-draft-contract.md` |
| 0013 | `regex-lite` for the engine's `grep` tool | ADR-0016, "From ADR-0013" | `71cfaa33:0013-engine-search-tools-regex-lite.md` |
| 0021 | `ureq` and `ring` in `crates/engine` behind the `web` feature for the `ulei-web` helper | ADR-0015, "From ADR-0021" | `71cfaa33:0021-engine-web-helper-dependencies.md` |
| 0024 | `sha2` for the engine's tool-call guardrails | ADR-0016, "From ADR-0024" | `71cfaa33:0024-engine-tool-guardrails-sha2.md` |
| 0029 | signals of `ulei-engine run` through `signal-hook` | ADR-0170, "From ADR-0029" | `71cfaa33:0029-engine-run-signals-signal-hook.md` |
| 0030 | `signal-hook` declared in the workspace dependencies | the root `Cargo.toml`, `[workspace.dependencies]` | `71cfaa33:0030-signal-hook-workspace-dependency.md` |
| 0039 | request ids of the engine tagged per run of a turn (C8 0.6.0) | ADR-0038, "From ADR-0039" | `71cfaa33:0039-engine-tagged-request-ids.md` |
| 0041 | C9 0.1.0, the key catalogue of `ulei.toml` | ADR-0040, "From ADR-0041" | `71cfaa33:0041-c9-key-catalogue-of-ulei-toml.md` |
| 0043 | The garden and its retrieval as the crate `ulei-garden` | ADR-0044, "From ADR-0043" | `71cfaa33:0043-garden-crate.md` |
| 0048 | `rustix` in the garden crate for the daemon's peer uid | ADR-0047, "From ADR-0048" | `71cfaa33:0048-garden-rustix-peer-uid.md` |
| 0049 | `hmac` and `sha2` in the garden crate for the MAC of `garden_miss` | ADR-0047, "From ADR-0049" | `71cfaa33:0049-garden-hmac-sha2-for-garden-miss.md` |
| 0050 | The garden's real gold: the run outside the repository and its targets | ADR-0045, "From ADR-0050" | `71cfaa33:0050-garden-real-gold-procedure-and-targets.md` |
| 0053 | `ulei-engine` static size limit of 4 MiB | ADR-0027, "From ADR-0053" | `71cfaa33:0053-engine-static-size-4-mib.md` |
| 0058 | The archive contract C10 0.1.0 and the `[memory]` keys of C9 | C10 (`contracts/c10-archive.schema.json`) and ADR-0051 | `71cfaa33:0058-memory-archive-contract-c10.md` |
| 0059 | The connector contract C11 0.1.0 and the `[connectors]` keys of C9 | ADR-0056, "From ADR-0059" | `71cfaa33:0059-connector-contract-c11.md` |
| 0060 | `rusqlite`, `sha2`, `miniz_oxide` and `serde_json` in the memory crate for the archive store | ADR-0051, "From ADR-0060" | `71cfaa33:0060-memory-archive-store-dependencies.md` |
| 0061 | The crate `connector-test`, the stdio test connector of C11 | ADR-0056, "From ADR-0061" | `71cfaa33:0061-connector-test-crate.md` |
| 0062 | `rustix` and `serde_json` in the memory crate for the daemon's transport | ADR-0051, "From ADR-0062" | `71cfaa33:0062-memory-daemon-transport-dependencies.md` |
| 0063 | `rustix` in `connector-test` for the socket probes | ADR-0056, "From ADR-0063" | `71cfaa33:0063-connector-test-rustix.md` |
| 0064 | `landlock` in `core` for the connector launcher | ADR-0056, "From ADR-0064" | `71cfaa33:0064-connector-launcher-landlock.md` |
| 0065 | `listenfd` in `connector-test` for the broker's fd | ADR-0056, "From ADR-0065" | `71cfaa33:0065-connector-test-listenfd.md` |
| 0066 | `signal-hook` in `core` for `ulei-connectors serve` | ADR-0056 section 4 | `71cfaa33:0066-connector-serve-signal-hook.md` |
| 0067 | The crate `connector-mcp-example`, the MCP wrapper example of C11 | ADR-0056, "From ADR-0067" | `71cfaa33:0067-connector-mcp-example-crate.md` |
| 0081 | Garden provenance weight; the memory unit's limit | ADR-0045, "From ADR-0081" | `71cfaa33:0081-garden-provenance-weight-memory-unit-limit.md` |
| 0082 | Timed cards and series through the hive in `hive_create` | ADR-0071, "From ADR-0082" | `71cfaa33:0082-hive-mcp-timed-cards-and-series.md` |
| 0084 | the delivery loop wakes on every writer of the root, and an unreachable engine is logged | ADR-0036, "From ADR-0084" | `71cfaa33:0084-inbox-watch-for-library-writers.md` |
| 0085 | The owner's images reach the model as image blocks | ADR-0184, "From ADR-0085" | `71cfaa33:0085-owner-images-reach-the-model.md` |
| 0086 | Read-only snapshots of the hive: `hive_inspect`, `hive_health`, `hive_file` | ADR-0071, "From ADR-0086" | `71cfaa33:0086-hive-read-only-snapshots.md` |
| 0089 | never used | no such record was ever merged | none |
| 0090 | The fuzz crate of the encoder engine and the garden's helper pipe | ADR-0087, "From ADR-0090" | `71cfaa33:0090-encoder-assurance-fuzz-crate.md` |
| 0091 | Hardware profiles: four tiers, the profile manifest, the hardware probe, reference hosts and per-profile budgets | ADR-0087, "From ADR-0091" | `71cfaa33:0091-hardware-profiles.md` |
| 0095 | `hive_resolve`: the author's decision on a disputed card over MCP | ADR-0071, "From ADR-0095" | `71cfaa33:0095-hive-mcp-resolve-disputes.md` |
| 0098 | Engine proactive prune of old tool results | ADR-0025, "From ADR-0098" | `71cfaa33:0098-engine-proactive-tool-result-prune.md` |
| 0105 | never used | never merged (pull request #269); ADR-0117 has the decision taken instead | none |
| 0106 | Hive transitions (reserved) | never written: the number was reserved | `71cfaa33:0106-hive-transitions.md` |
| 0107 | The deadline of an owner turn's garden `pointers` is `garden.pointers_deadline_ms`, default 400 ms (C9 0.18.0) | ADR-0077, "From ADR-0107" | `71cfaa33:0107-configurable-garden-pointers-deadline.md` |
| 0110 | The window of a route without a setting is the default of the model qb pins to it | ADR-0025, "From ADR-0110" | `71cfaa33:0110-route-window-from-the-pinned-model.md` |
| 0111 | `deploy/install.sh --system` installs the engine's system unit with its drop-in templates | ADR-0117, "From ADR-0111" | `71cfaa33:0111-system-engine-dropins-installed.md` |
| 0112 | A pushed `v*` tag on `main` becomes a GitHub release built by the workflow `Release` | ADR-0153, "From ADR-0112" | `71cfaa33:0112-tag-release-workflow.md` |
| 0115 | A nightly local restic backup of the account's paseka and qb state, by a user timer | ADR-0118, "From ADR-0115" | `71cfaa33:0115-local-restic-backup.md` |
| 0120 | Releases carry keyless sigstore build provenance; releases published before it are signed after the fact | ADR-0153, "From ADR-0120" | `71cfaa33:0120-signed-releases.md` |
| 0122 | the crate `paseka-backup` with its config decoder and `plan` | ADR-0118, "From ADR-0122" | `71cfaa33:0122-backup-crate-config-and-plan.md` |
| 0123 | the spool and the database copies of `paseka-backup` | ADR-0118, "From ADR-0123" | `71cfaa33:0123-backup-spool-and-database-copies.md` |
| 0124 | `snapshots`, `restore` and `restore-test` of `paseka-backup` | ADR-0118, "From ADR-0124" | `71cfaa33:0124-backup-restore-and-restore-test.md` |
| 0132 | `paseka-tg` size: opt-level "z" for the package `paseka-channels` | ADR-0027, "From ADR-0132" | `71cfaa33:0132-channel-size-opt-level-z.md` |
| 0136 | `paseka-toml-subset` reads floats and every TOML form for `paseka doctor`'s qb gateway config | ADR-0119, "From ADR-0136" | `71cfaa33:0136-toml-subset-floats-for-the-qb-gateway-config.md` |
| 0149 | A running turn's journal home moves to a background child session | ADR-0140, "From ADR-0149" | `71cfaa33:0149-a-running-turn-moves-to-a-background-session.md` |
| 0154 | Plugin distribution: an archive per first-party plugin downloaded on enable, and later a plugin index for third-party authors | ADR-0177, "From ADR-0154" | `71cfaa33:0154-plugin-distribution.md` |
| 0164 | `paseka-tg` size: opt-level "z" for the package `rustls` | ADR-0027, "From ADR-0164" | `71cfaa33:0164-rustls-size-opt-level-z.md` |
| 0166 | `paseka-civil` is the library crate of the TZif reader and the civil calendar | ADR-0072, "From ADR-0166" | `71cfaa33:0166-civil-library-crate-tzif-reader.md` |
| 0168 | The engine's rough token estimate is calibrated on its own requests and charges thinking | ADR-0025, "From ADR-0168" | `71cfaa33:0168-engine-rough-token-estimate-calibrated-on-its-requests.md` |
| 0169 | A `garden_miss` is settled in the owner inbox without an agent turn | ADR-0036, "From ADR-0169" | `71cfaa33:0169-garden-miss-takes-no-agent-turn.md` |
| 0172 | No config keys or journal versions kept for older installs | ADR-0173, "From ADR-0172" | `71cfaa33:0172-no-config-keys-or-journal-versions-for-older-installs.md` |
| 0174 | never used | no such record was ever merged | none |
