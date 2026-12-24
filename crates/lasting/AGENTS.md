# AGENTS.md: `paseka-lasting`

Whether an attribute of a person is lasting or changing by the words of its name (`nature`), and
the age past which a statement of a changing one is stale (`STALE_SECONDS`), ADR-0199.

Read the root `AGENTS.md` first. Rules specific to this crate:

- One rule for the night, which dates an old statement into the past, and the garden, which marks a
  current value not confirmed for long. A word moves between the lists only here.
- It is a library crate (class `"lib"`, ADR-0072): no dependency, no workspace crate, no binary, no
  input but the attribute's name. Only the modules in `users` of its `Cargo.toml` may depend on
  it; a new user needs an ADR. `cargo xtask arch` enforces this.
- Check: as the root `AGENTS.md`, "Commands", says.
