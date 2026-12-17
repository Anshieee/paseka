# AGENTS.md: `paseka-stash`

Stash level 1 (ADR-0128): the one-time form protocol v1 of the owner's secrets (`form`), the
encrypted store at rest (`store`), the `{{secret:NAME}}` references (`placeholders`,
`substitute`), the connector registry (`connectors`, ADR-0159 section 6), an OAuth connector's
client, grant, consent page and form encoding (`oauth`) and the R2 backup target (`r2`,
ADR-0163): its stash entry, bucket name, derived S3 keys and the one encoder and decoder of its
value.

Read the root `AGENTS.md` first. Rules specific to this crate:

- It is a library crate (class `"lib"`, ADR-0072): no workspace dependency, no binary; it reads no
  environment or `paseka.toml`, spawns nothing and opens no socket. It reads and writes files only
  under the directory its caller hands `Store::new`; `default_dir` takes the variables as
  arguments. Its users are `paseka-channels` (the one writer), `paseka-engine` and `paseka-core` (readers;
  `paseka-plugins` passes a plugin the secrets its `rights.secrets` names, ADR-0151) and
  `paseka-backup` (reads `CLOUDFLARE_R2_BACKUP`, ADR-0163) and `paseka-connector-google` (the
  registry's `google` entry and the OAuth client and grant of a run's key, ADR-0191); a new user
  needs an ADR. `cargo xtask arch` enforces this.
- Crypto is `ring` 0.17 only (ECDH P-256, HKDF-SHA256, AES-256-GCM, SHA-256 of the R2 keys, the
  random bits of a consent's `state`); no other crypto crate.
- The form protocol must match `docs/stash/seal.mjs` byte for byte: a change of either changes
  both, bumps the version and is checked by `tests/node.rs`, which runs the page's module under
  Node (it fails without `node` when `CI` is set).
- `docs/stash/` is live: GitHub Pages serves `docs/` of `main`, so a merge changes the `/secret` form
  of every install since v0.1.0-alpha.5 at once, whatever its release (the default `stash.form_url`).
  Never move it. The page refuses a link of another protocol version than its own, so it must go on
  taking version 1, which every release since v0.1.0-alpha.9 sends (ADR-0173).
- A value never appears in an error, a `Debug` output or a file in clear; errors name files and
  secret names only.
- `connectors` is data only: one constant entry per connector (name, titles, capabilities,
  secret names, hosts, check: a header call or an OAuth refresh with its services, optional
  guide) and the exit statuses of `paseka-tg connector NAME`. It runs no check; that subcommand
  does. A guide's steps are `src/guides/<name>.en.txt` and the locale file
  `src/guides/<name>.ru.txt`, one step per line, with the links of each step in the entry; an
  OAuth entry's Russian service titles are the locale file `src/guides/<name>-services.ru.txt`,
  one `service = title` line each. A new
  connector is a new entry here, decided in its ADR.
- Check: as the root `AGENTS.md`, "Commands", says.
