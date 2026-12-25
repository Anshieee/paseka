# ADR-0128: Stash level 1, the owner's secrets through a one-time Telegram form

Status: accepted
Date: 2026-11-30
Affects: crates/stash, crates/channels, crates/engine, dep:paseka-stash, dep:ring, dep:serde_json, contract:C9, deploy/systemd/system/paseka-engine.service.d/20-home-allowlist.conf, .github/workflows/ci.yml, docs/stash
Relates to: ADR-0015 (TLS only in `paseka-web`, ring), ADR-0072 (library crates), ADR-0111 (the system engine's drop-ins), ADR-0118 (backup of the state directory)

## Context

The owner's words: "A place to type passwords so they are not in plain text in Telegram, on the
server or in the model's conversation. A link, you enter a name, a comment and the value, and
after that the bot can use them: it fills the value in itself, it does not look at it. At this
level we trust the bot fully. Biometrics and protection from injections are level 2."

Today a password reaches the assistant only by being typed into the chat: it stays in Telegram's
history, in the engine's journal and transcripts, in the model's context and in every backup of
them. Level 2 (a separate product with its own approval and injection defences) is designed in
the repository `pasekahq/paseka-stash` and is not part of this decision.

The install this must work on is a friend's clean VM: no domain, no inbound HTTPS, the bot is
the only channel to the owner. This is an owner-designed addition, not a port: the reference
agent has no such store.

## Decision

### 1. Transport: a Mini App on GitHub Pages, its result sealed to the server

| Option | Why not, or why |
|---|---|
| A form served by the server over HTTPS | Needs a domain and a certificate, or a self-signed one Telegram's Mini App refuses; opens an inbound port. |
| HTTPS on the IP address | No public CA certifies a bare IP for this; same inbound port. |
| A tunnel (a hosted reverse proxy) | A third party in the path of the value and an account to manage on a VM that has none. |
| A form that POSTs to the server | Same inbound port and TLS problem; the page could not reach a VM behind NAT. |
| **A static Telegram Mini App on GitHub Pages, its result sealed end to end to a one-time key of the server and returned through `Telegram.WebApp.sendData`** | No inbound port, no TLS or domain on the server, no new account. Telegram and GitHub carry only ciphertext. |

`sendData` works only from a `web_app` button of a reply keyboard, so `/secret` answers with one,
and the payload is limited to 4096 bytes, which bounds a value to 2048 bytes. The page is
`docs/stash/index.html` with `docs/stash/seal.mjs` and its Russian texts `docs/stash/ru.mjs`, published by GitHub Pages from `main` `/docs`
(`docs/.nojekyll`); the repository admin enables Pages separately. Its default URL is
`https://pasekahq.github.io/paseka/stash/`; `stash.form_url` names another `https://` copy.

### 2. The library crate `paseka-stash`

`crates/stash`, package `paseka-stash`, class `"lib"` (ADR-0072), users `paseka-channels` (the one
writer) and `paseka-engine` (a reader). It depends on `ring` 0.17 (already in the lockfile for the
TLS of `paseka-tg` and `paseka-web`, ADR-0015) and `serde_json`; no other crypto crate. It reads
and writes files only under the directory its caller hands it, reads no environment or config
and opens no socket.

### 3. The form protocol v1

- A link: `token` = 16 random bytes, base64url without padding (22 characters); a fresh
  `ring::agreement::EphemeralPrivateKey` on ECDH P-256, its public key uncompressed (65 bytes),
  base64url without padding. The form URL is `{form_url}?v=1&t={token}&k={server_pub}&l={ru|en}`
  (`&` instead of `?` when `form_url` has a query). At most five links wait, each for 15 minutes,
  in memory only; a sixth drops the oldest, a restart drops all.
- The page makes its own ephemeral P-256 key; `shared` = the ECDH x-coordinate (32 bytes,
  WebCrypto `deriveBits(..., 256)`); `key` = HKDF-SHA256(ikm = `shared`, salt = the 16 raw token
  bytes, info = ASCII `paseka-stash-form v1`, 32 bytes); `nonce` = 12 random bytes; `ct` =
  AES-256-GCM(`key`, `nonce`, plaintext = the UTF-8 JSON `{"name","comment","value"}`, additional
  data = the ASCII bytes of the 22-character token), the 16-byte tag appended.
- The payload `sendData` delivers, at most 4096 bytes:
  `{"v":1,"t":"<token>","k":"<page public key>","n":"<nonce>","c":"<ct>"}`, every binary field
  base64url without padding.
- The server looks up the token and takes its key out: a link is spent by its first payload,
  opened or not. A payload over 4096 bytes, not JSON or not of version 1 spends none. It agrees
  with `agree_ephemeral`, derives with `ring::hkdf` (`Salt::new(HKDF_SHA256, raw token)
  .extract(shared).expand(&[info], &AES_256_GCM)`), opens, parses and checks: a name of 1 to 64
  Unicode letters, digits, `_`, `.`, `-`; a comment of at most 200 characters, may be empty; a
  value of 1 to 2048 bytes of UTF-8, newlines allowed (a key file).
- `paseka_stash::form::seal` is the page's half in Rust for the tests; `crates/stash/tests/node.rs`
  runs `seal.mjs` itself under Node and opens its payload with the library, so the two stay equal.

### 4. The store at rest

Directory `<dir>` (made 0700) with `<dir>/key` (32 random bytes, 0600, made by the first write,
never replaced while sealed values exist) and `<dir>/secrets.json` (0600, written to a temporary
file, flushed, renamed and the directory flushed):
`{"v":1,"secrets":[{"name","comment","updated","nonce","ct"}]}`, `updated` in unix seconds, each
value AES-256-GCM under the key with additional data `paseka-stash v1\0` followed by the name.
Operations: put (add or replace by name), delete, list (name, comment, updated; never values),
get by name, and all names with values for substitution and redaction. Every read takes the
files afresh, so the engine sees what `paseka-tg` last renamed into place.

`<dir>` is `stash.dir`, else `paseka/telegram/stash` under `$XDG_STATE_HOME`, else under
`$HOME/.local/state`; `paseka-tg` and `paseka-engine` resolve it the same way. In every profile
that is `$HOME/.local/state/paseka/telegram/stash` of the account: the user units of `paseka-tg`
and the engine see `$HOME` and set no `XDG_STATE_HOME`; the system engine of profile `system`
runs with `User=` the account, whose `HOME` systemd sets. It lies under the state directory
`paseka-tg` may already write (`ReadWritePaths=%S/paseka/telegram`), and the system engine's
sandbox drop-in 20 binds it read-only like the attachments beside it. The backup's built-in
manifest takes all of `$XDG_STATE_HOME/paseka` (ADR-0118), so the stash is backed up with no
change: the key and the sealed values together.

### 5. The honest limit

The key lies beside the store on the same host. Level 1 keeps the values out of plain-text
files, out of a grep of the disk or a backup, out of Telegram's history, the engine's journal,
its transcripts and the model's context. It does not stop root, anyone who reads the account's
files, a backup restored with its key, or the assistant itself: a command the model writes can
print a variable or write the value somewhere and read it back in pieces, and redaction only
catches the stored values as they are. Level 1 trusts the bot fully, as the owner asked.

### 6. The Telegram channel

In the owner's private chat only, answered by `paseka-tg` itself, never sent to the engine, the
inbox or a journal (but for the system event below). The replies are in the install language
`engine.language`; when the file does not set it, in the language of the owner's Telegram client
(`from.language_code`, Russian for `ru`, else English), since an install made before the key
existed has none:

- `/secret`: a link and a reply in that language with a `ReplyKeyboardMarkup` of one
  button `{"text": "🔐 …", "web_app": {"url": <form URL>}}`, `one_time_keyboard` and
  `resize_keyboard` true.
- A message with `web_app_data`: handled before any other message kind. Opened and stored, the
  reply names the secret, says the assistant sees only its name and comment and how it is used
  (`{{secret:NAME}}`), with `reply_markup: {"remove_keyboard": true}`. An unknown, expired or used
  link, a damaged payload or a failed check stores nothing and asks for `/secret` again. Such a
  message is never coalesced, recorded as owner text or logged with its data; a log line names at
  most the secret's name.
- `/secrets`: names and comments. `/secret_delete NAME`: deletes one.
- After a secret is saved, replaced or deleted, and after the owner's reply, `paseka-tg` submits
  an internal turn (a system event, as the reaction wake-up is) to the owner's session: "the
  owner saved the secret NAME with the comment C; use `{{secret:NAME}}`; answer `NO_REPLY` if
  there is nothing to say" (or "deleted"). So the assistant knows of the secret at once without
  the owner retelling it, and it decides whether to say anything. The event carries the name and
  the comment only, never the value or the payload (the owner's decision, 2026-11-30).

Replies are plain text without a parse mode. `paseka-tg` registers no bot commands
(`setMyCommands`), so none is added.

### 7. The engine

- A tool `secrets_list`, registered after `memory` in every turn: names, comments, update times
  and the reference of each, never a value. Its description tells the model that the owner adds
  a secret with `/secret`, to use `{{secret:NAME}}`, and never to ask for a password in the chat.
- Substitution only when a tool runs, in `Registry::execute` and `Registry::detach` (the
  background job of ADR-0102), so the model's arguments, the journal and the transcripts keep the
  reference. In `terminal`'s `command` each `{{secret:NAME}}` becomes `${PASEKA_SECRET_<i>}` (one
  variable per name) and the values reach only that command's process in its environment; the
  terminal runs `bash -c` per call, so no shell keeps them and any value is quoted right inside
  double quotes. The tool description of `secrets_list` says to put the reference in double quotes
  or unquoted, never in single quotes. In `write_file`'s `content` and `patch`'s `old_string`,
  `new_string` and `patch` it becomes the raw value. A reference to an unknown name refuses the
  call before anything runs, naming the known ones. An input field the registry uses to hand the
  values to the terminal is dropped when the model writes it.
- Redaction at one point for every tool result, built-in, MCP or detached: each stored value of
  at least 4 bytes, as it is and as a JSON string writes it (with and without non-ASCII escapes),
  and each line of at least 8 bytes of a multi-line value, becomes `{{secret:NAME}}`. The terminal
  also masks the values it was given in its output and its spill file.
- The engine only reads the store. `ring` is now in the engine's normal dependency graph for
  AES-256-GCM; the TLS crates are not, and the CI check of ADR-0015 section 2 keeps refusing
  `ureq`, `rustls` and `webpki-roots` (it no longer names `ring`), as `ci/budgets.sh` keeps
  refusing rustls code in the binary. The engine's 4 MiB size budget is unchanged.

### 8. Config

C9 0.23.0 adds the optional section `[stash]` with `dir` and `form_url` (both strings); no key
holds a secret. `form_url` must be an `https://` URL, as Telegram requires of a Mini App.

## Consequences

- The owner sends `/secret`, fills the form, and tells the assistant to use the secret by its
  name; the value never passes through the chat or the model.
- A new form protocol version changes `seal.mjs` and the library together; `tests/node.rs` fails
  when they disagree.
- Level 2 (`pasekahq/paseka-stash`) replaces the key beside the store by keys the owner unlocks
  (biometrics, approval per use) and adds defences against a model steered by injected text,
  which level 1 does not have.
