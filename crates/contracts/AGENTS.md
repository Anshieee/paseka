# AGENTS.md — `paseka-contracts`

Generated wire types for C1 to C8 and C10 to C14, the `paseka.toml` key catalogue `c9::KEYS` (C9
generates no types and has no round trip) and the `CONTRACTS` table.

Read the root `AGENTS.md` first. Rules specific to this crate:

- Everything in `src/generated/` and `tests/fixtures.rs` is generated: run `cargo xtask gen-contracts`.
- Hand-written code here stays under 1,500 lines and is thin wire helpers plus the two decoders of
  C9, `config` (finds `paseka.toml` from the flag, `PASEKA_CONFIG`, `XDG_CONFIG_HOME` and `HOME`, reads
  it, checks it against `c9::KEYS`, gives the install language of `engine.language`) and `env_file` (reads an env-file the config names),
  and `BUILD_VERSION`, the build identity `PASEKA_BUILD_VERSION` at compile time (ADR-0109). These
  two decoders are the only code in the crate that reads a file or the environment at run time;
  nothing else in it holds logic. The other hand-written modules allowed are
  `src/plugin_client.rs`, the wire types of the plugin host's client socket, which are outside C12
  (ADR-0177 section 1); it holds types only; and `src/routes.rs`, the qb route aliases paseka's own
  code names, constants only, checked by `cargo xtask routes`.
- This crate depends on no workspace crate.
- Change a contract in `contracts/` (version, CHANGELOG, fixtures), then regenerate.
- Talk to other modules only through `paseka-contracts` and the wire; a new dependency needs an ADR.
- Check: as the root `AGENTS.md`, "Commands", says.
