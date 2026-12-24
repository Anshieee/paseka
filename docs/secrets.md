# Secrets the assistant uses without seeing them

Stash level 1 ([ADR-0128](dev/architecture/adr/0128-stash-level-1.md)) keeps passwords, tokens
and keys out of the chat, the engine's journal and the model's context:

1. Send `/secret` to the bot. It answers with a button `🔐 Add a secret` (in the install's language);
   the link works once, for 15 minutes. Open it in Telegram on a **phone or in Telegram
   Desktop**; the form does not work from **Telegram Web**, so a secret cannot be saved there.
2. The button opens a form (a static page on GitHub Pages, `stash.form_url` names another): a
   name such as `github_token`, an optional comment, and the value, multi-line for a key file.
   The value is encrypted on the phone to a one-time key of your server and comes back through
   Telegram, which only carries the ciphertext. The bot answers that the secret is saved,
   and the assistant is told only its name and comment, never the value.
3. Ask the assistant to use it by name ("push with my github_token"). It writes
   `{{secret:github_token}}` where the value belongs; the value is filled in only when the command
   runs or the file is written, and any value in a tool's output comes back to the model as its
   `{{secret:NAME}}`.

`/secrets` lists the names and comments, `/secret_delete NAME` deletes one. The store is
`$HOME/.local/state/paseka/telegram/stash` (or `stash.dir`): `secrets.json` with every value
encrypted under the key file beside it, both 0600, and backed up with the rest of the state. The
key lies on the same host: this keeps values out of plain-text files, backups read as text, the
chat and the model, but it does not stop root or the assistant itself, which level 1 trusts.

The keys of the connectors are stash entries too ([connectors](connectors.md#the-connector-registry)):
send `/secret EXA_API_KEY` for web search, `/secret GROQ_API_KEY` for speech to text,
`/secret GARMIN_API_KEY` for Garmin, `/secret GITHUB_TOKEN` with a GitHub personal access token
for GitHub, which the assistant then uses as `{{secret:GITHUB_TOKEN}}`, and
`/secret CLOUDFLARE_API_TOKEN` with a Cloudflare API token, an account's or a user's, for Cloudflare, which it uses as
`{{secret:CLOUDFLARE_API_TOKEN}}`. Saving that token also sets up R2 backups: the bot makes the
bucket `paseka-<host>` in the token's one account and saves the stash entry `CLOUDFLARE_R2_BACKUP`
(comment "R2 backup target, set up from CLOUDFLARE_API_TOKEN"), the JSON of the S3 endpoint, the
bucket and the S3 keys derived from the token, and its answer says "R2 backups: bucket <bucket>
ready" or why not; `/secret_delete CLOUDFLARE_API_TOKEN` deletes that entry too
([ADR-0163](dev/architecture/adr/0163-cloudflare-r2-backup-target.md)). Google takes two entries:
`/secret GOOGLE_OAUTH_CLIENT` with the JSON of the owner's Web application OAuth client from Google
Cloud Console, and `GOOGLE_OAUTH_TOKEN` (comment "OAuth refresh token and granted scopes, written by
paseka"), the refresh token and granted scopes that paseka writes after the consent on Settings,
Connectors and updates at each check ([connectors](connectors.md#the-connector-registry)).
`paseka doctor` then shows `ok exa`, `ok groq`, `ok garmin`, `ok github`, `ok cloudflare` and `ok
google` with a passing check. `paseka.toml` holds no key or env-file of a key: a file that
still names an env-file of the Exa or Groq key is refused by every paseka binary, `paseka doctor`
included, with a line naming the line to delete and the stash entry to send.

## Limits of level 1

- **Converted values are not masked.** A value coming back in a tool's output is replaced by its
  `{{secret:NAME}}` only as it is (and as a JSON string writes it; each line of at least 8 bytes of a
  multi-line value too). A converted form, such as base64, hex, URL-encoding, a hash, a reversed or
  partial value, is not recognised and reaches the model as it is. Do not ask the assistant to
  transform or print a secret. A value shorter than 4 bytes is not masked at all.
- In a command, put `{{secret:NAME}}` unquoted or in double quotes, never in single quotes.
- It trusts the host: the key file lies beside the store, and root or the assistant itself can read
  both (see above).
- A value is at most 2048 bytes (Telegram limits the form's answer to 4096 bytes).
- No guest gate is needed on the bot's path: `telegram.guest_gate_url` and `guest_gate_token_file`
  are optional and the secret form works without them ([install](install.md)).
