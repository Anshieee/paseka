# AGENTS.md — `paseka-channels`

Owner channels (Telegram first): ingress, coalescing, delivery.

Read the root `AGENTS.md` first. Rules specific to this crate:

- Bot tokens and chat ids come from config, never from code.
- `paseka.toml` is read only through `paseka_contracts::config`; this crate holds no TOML reader.
- Outbound HTTPS must stay synchronous and small (no tokio/reqwest; see ADR-0001).
- Talk to other modules only through `paseka-contracts` and the wire; a new dependency needs an ADR.
- The owner's guest-gate traffic (ADR-0083) is classified in `ingress::guest` on the raw update,
  before the ingress, by the rules of the reference's `guest-gate-ingress` plugin; the call runs
  on `tg::guest_gate`'s worker thread, never on the loop thread. Log only the update id, the
  category and the outcome; never the text, the gate's URL or its token.
- `notify` (ADR-0097) is the direct path to the owner: Bot API `sendMessage` only, never a C6
  or C1 call, plain text without a parse mode. `paseka-tg notify` stays a thin wrapper of
  `notify::notify` and never changes the daemon's start line; its stderr line and the errors
  carry neither the text nor the token.
- `alert` (ADR-0097 section 5) is the uncertain alerter: per run one C1 `uncertain` call and at
  most one `notify::notify`, never a C6 call or another C1 method; a notice carries neither a
  payload nor the message of a C1 error. It is the last resort (ADR-0135): the inbox hands every
  `uncertain` event to the agent, so a notice counts, in one sentence without any event's id,
  kind, source or time, only a handoff (`inbox:uncertain:`) that is `uncertain` itself and events
  still `uncertain` `AGENT_SECS` after they were stored, worded in `engine.language`. Its state file is written atomically and a failed send
  leaves it as it was. `paseka-tg uncertain` stays a thin wrapper of `alert::Alerter::run`, started
  by `paseka-uncertain.timer`.
- `paseka-tg getme` reads only the Bot API client keys (`tg::load_bot`) and makes one `getMe`; it
  prints `@<username>`, its stderr line carries the redacted error, never the token. `paseka
  doctor` runs it for its bot check.
- `paseka-tg connector NAME` (`connector.rs`, ADR-0159 section 6) reads only the `stash` keys
  (`tg::load_stash`) and runs the check of the registry entry `NAME` of `paseka-stash` with its
  secret: exit 0 and the observation on stdout, `NOT_CONNECTED_EXIT` and the not-connected line
  without the secret; else one stderr line: `UNAVAILABLE_EXIT` with HTTP 429, a 5xx or the
  transport error of `bot_api::transport`, `CONFIG_EXIT` for unusable stash settings, exit 1 with
  any other status (401 or 403 for a refused key) or an unreadable stash. The secret goes only
  into the check's header. An OAuth entry (`oauth.rs`) is checked by a form POST refreshing its
  stored grant with its client, keeping the scopes the answer names in the grant, and exits
  `UNGRANTED_EXIT` on a 400 or 401 `invalid_grant`; `paseka-tg connector-grant NAME` reads the
  redirect URI, a line feed and the code on stdin, exchanges the code by a form POST and stores
  the grant, with the same exits. The client secret, refresh token and code go only into a request body.
  `paseka doctor` and the plugin host's `connectors` run the check for each connector, the
  plugin host's `connector_grant` the exchange. The feature `connector-loopback-http` is a test
  switch only: an `http://` loopback base URL from `PASEKA_CONNECTOR_TEST_URL`.
- The stash (`tg::stash`, ADR-0128) is an owner-designed addition, not a port: `/secret`,
  `/secrets`, `/secret_delete` and every owner message with `web_app_data` become
  `Output::Stash` in the ingress, before any other handling, and `Link` answers them on the loop
  thread through `paseka-stash`, never through C6 or C1; only after a save, a replacement or a
  deletion it queues an internal turn (a system event with the secret's name and comment, never
  its value) on C6. The replies are in `engine.language`, else in the owner's Telegram client's
  language. Such a message is never coalesced,
  recorded as owner text or logged with its data; a log line names at most a secret's name.
  Replies are plain text (`Outbox::plain`) with the reply keyboard of the form button or its
  removal. Saving `CLOUDFLARE_API_TOKEN` runs the R2 setup of `tg::r2` (ADR-0163) after the
  write and before the answer: Cloudflare's verify, account list and bucket calls with the agent
  and test switch of `connector.rs`, the entry `CLOUDFLARE_R2_BACKUP`, one outcome line in the
  answer and the event from the locale files `tg/r2.en.txt` and `tg/r2.ru.txt`; deleting the token
  deletes the entry. Tests: `tests/stash.rs`, `tests/r2.rs`.
- `/dashboard` (`tg::dashboard`, ADR-0130 section 12) is an owner-designed addition, not a port:
  the ingress makes it `Output::Dashboard`, never a turn, and `Link` runs the `paseka-api login`
  beside the binary on a thread of its own and replies with its link, adding the tunnel or
  `api.url` hint for a link on this machine's own address. Words in `tg/dashboard.en.txt` and
  `tg/dashboard.ru.txt`. The unit gives it `%S/paseka/api` writable and `PASEKA_API_STATE`.
- `uds` is the one client of the modules' Unix-socket HTTP wire; the C1 and C6 clients build on it.
- A turn or command whose C6 call finds the engine away (`c6::Error::engine_away`: no socket, a
  refused or closed connection, the drain's error: C6 code `stopping`, or `internal` whose
  message starts with `c6::STOPPING`, kept for compatibility with v0.1.0-alpha.9) is held by
  `tg::Link`'s `engine` thread in arrival order and handed over once the engine is back, within
  `tg::Hold`; past it, or at the channel's stop, it gets `FailureReply::EngineRestarting`
  (ADR-0033, amendments of 2026-12-06). A queued turn whose `turn_events` answers the drain's
  error was handed back unstarted: its chat's reader gives it back to that thread
  (`tg::link::Back`), which holds it in its arrival order and submits it again, with `new` when
  its first submission had it. Every other failure keeps its reply. The log names a held job by
  message and chat, never by its text.
- Check: `python3 -m ci.broad_check` from the repository root.
