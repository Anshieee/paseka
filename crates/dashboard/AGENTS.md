# AGENTS.md: `paseka-dashboard`

The files of the web dashboard (`src/web/`), embedded for `paseka-api` as raw deflate streams
(ADR-0196). What the client may do and how it is served: `crates/api/AGENTS.md`.

Read the root `AGENTS.md` first. Rules specific to this crate:

- The files are plain sources: vanilla JS and CSS, edited as they are. `build.rs` deflates each
  into `OUT_DIR` and fails on a file that gzip does not make smaller. A new file also needs its
  line in `ASSETS`, whose order is part of the client's version.
- It is a library crate (class `"lib"`, ADR-0072) with no dependency of its own; the build script
  uses `miniz_oxide`. Only the modules in `users` of its `Cargo.toml` may depend on it.
- Check: as the root `AGENTS.md`, "Commands", says; `node --check` on the JS files. The client's
  tests are in `crates/api/tests/`.
