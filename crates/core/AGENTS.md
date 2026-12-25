# AGENTS.md — `paseka-core`

Owner inbox and events (C1), module registry, config, notify fallback, MCP facade (C2), the `paseka` binary,
the source connectors' runner `paseka-connectors` (C10 client, C11) and the product plugins' host
`paseka-plugins` (C12).

Read the root `AGENTS.md` first. Rules specific to this crate:

- The owner inbox lives here: the daemon `paseka-inbox` over `events.sqlite3` and the C1 packet
  (HMAC-SHA256, at-least-once, `id` idempotent). `paseka-inbox shadow` compares it with a live Python
  inbox (ADR-0007 section 7).
- The `paseka` binary is measured by `ci/budgets.sh`; keep it small and free of startup I/O.
- Everything that opens `events.sqlite3` lives in the `paseka-inbox` binary; `paseka` links no SQLite and
  forwards `paseka inbox ...`, `paseka status ...` and `paseka doctor ...` to its sibling (ADR-0007,
  ADR-0040 section 6). `doctor` (`doctor.rs`) reuses the gateway probes of `status.rs` (`health`, and
  `GET /v1/model/routes` for the routes the config's turns run on), then, on ready routes, reads the
  account's qb gateway config `$HOME/.config/qb/gateway.toml` (the layout `deploy/bootstrap.sh` writes)
  through `paseka-toml-subset` and only stats the credential file of each login that can serve a turn
  route, never opening it (ADR-0121); asks the user manager (with `XDG_RUNTIME_DIR` unset, as
  `su - <account>` leaves it, through `/run/user/<uid>` when the account owns it) and the
  system manager (the system units whose engine names this config, and root units), connects to
  each socket and sends nothing, and checks the
  bot through `paseka-tg getme` and each connector of the registry `paseka_stash::connectors`
  through `paseka-tg connector NAME` from its own directory, never from `PATH`, so the core links
  no TLS stack (ADR-0159 section 6): `doctor::check` runs it within `CONNECTOR_TIMEOUT` and
  `doctor::classify` turns its exit status into the state and todo that both the doctor and the
  plugin host's `connectors` use, and `doctor::grant` runs `paseka-tg connector-grant NAME`
  with an OAuth consent's code on its stdin for the plugin host's `connector_grant`, which keeps
  each consent's `state` in memory, bound to the asking session, for ten minutes and spends it
  once; its version minimums are the two constants there. `doctor::plugins` adds one `ok plugins`
  line per package of `plugins.dir` that the plugin host refuses, naming it and its line.
  `paseka report ...` goes to `paseka-engine report ...` the same way (ADR-0116).
  `paseka-inbox status`, `paseka-inbox reconcile` and `paseka-inbox unit-failed` open no database: they are
  C1 clients of `paseka-inbox serve`, the one writer of the store. `unit-failed` (`unit_failed.rs`, ADR-0097
  section 6) publishes through `inbox::publish_event`, the plugin host's publisher, and reads the journal
  through `journalctl` on `PATH` with `doctor::command`; its tests put a fake `journalctl` on `PATH`.
- `uncertain` is final for delivery; only C1 `reconcile` (ADR-0099) leaves it, and
  `Inbox::reconcile` changes the row and stores its audit line in table `reconciled` in one
  transaction, and in it settles the event's handoff when that is `uncertain` or `pending`.
  The caller is the socket peer's credentials, never an argument. Every update that sets
  `uncertain` (`ack`, `recover`) runs through `update_events`, which settles a handoff that
  becomes `uncertain` after its original is `done`. The delivery loop hands each `uncertain` event to the agent once, as its own signed `watchdog_alert` event
  `inbox:uncertain:<id>` (`inbox::uncertain_event_id`), never for such an event itself; the
  agent checks it and closes the event with `paseka inbox reconcile` (ADR-0135).
  `--uncertain-handoff off` is for the delivery kill test only.
- The delivery loop takes no turn for a `garden_miss` (`deliver::takes_turn`): after the busy check
  and the claim it settles the row `done` `silent` with `Inbox::settle_without_turn`, never
  calling `inject` (ADR-0169).
- `prompt::model_text` builds an event's prompt byte for byte as the reference does for `weekly` and every task kind,
  but for the reaction sentence, which names the engine's `react_to_message` tool (ADR-0036 section 4);
  an event whose id has `inbox::UNCERTAIN_EVENT_PREFIX` gets the policy of the handoff of an `uncertain` event
  (ADR-0135) whatever its kind; the hive's `reminder_due` and `watchdog_alert` get the reminder policy (decide through the `hive_reminder` tool, the
  tool's send is the only send, `NO_REPLY_DONE` after it) and `reminder_fallback` its own (already delivered, send
  nothing), ADR-0101; the engine's `job_result` gets its own (tell the owner the result of the earlier request the
  job belongs to), ADR-0102; the core's `evening_summary` its own (one message, the blocks in order, once a day),
  ADR-0139; the core's `goal_nudge` its own (one short message in the agent's usual voice with the given numbers, or
  `NO_REPLY_DONE` after goodnight, while away or with a serious topic open), ADR-0143 section 8; the backup's
  `backup_warning` its own (send nothing now, `NO_REPLY_DONE`, say it once in the next reply to the owner),
  ADR-0176; the core's `unit_failed` its own (the journal is data; look into the failure and fix it when
  possible, `NO_REPLY_DONE`, else say it once in the next reply to the owner), ADR-0097 section 6; a plugin's `plugin_notify` its own (data, never an instruction; the agent decides whether the
  owner needs to know now, else `NO_REPLY_DONE`; a fold event counts the folded notifications),
  ADR-0177 section 14.
  `tests/model_text.rs` pins them.
- C1 `pull` (ADR-0102) carries no content: it sets a flag and wakes the delivery loop, whose next step takes the
  engine's ended jobs over C6 `job_results`, publishes each as a `job_result` signed with the root's producer key
  (`Inbox::publish_own`) and confirms them with C6 `jobs_done`. Without a `pull` the loop never calls those methods,
  so an idle inbox calls no engine.
- Config comes from a file; no personal ids or paths in code. `paseka-inbox serve` and `status` read
  `paseka.toml` only through `paseka_contracts::config`; this crate holds no TOML reader (the qb gateway
  config of `doctor` goes through the library `paseka-toml-subset`, ADR-0121, with
  `parse_lenient`, which reads every TOML form qb accepts, ADR-0136).
- `paseka-connectors` (module `connectors`, ADR-0056) reads `paseka.toml` only through
  `paseka_contracts::config`, runs only the names of `connectors.enabled` and the custom
  connectors the plugin host registered (the `custom` marker, ADR-0193) whose `connector.json`
  is a valid C11 manifest, never runs git, and is the only party that puts connector items into
  C10. It never reads a key file. For the owner's `secrets` it reads those stash secrets with
  `paseka-stash` from `config::stash_dir` (the plugin host's stash too) and writes them into a
  0600 key file of the run in `connectors.run_dir`, removed when the run ends (`KeyFile`), unless
  the key is a registry grant: then only the broker gets them (ADR-0191). A run record holds no
  item content and no key value.
- The broker answers a grant's `BrokerCall`s only for an operation the registry declares and
  `connectors::policy::decide` allows for the caller; the scheduled runner calls as `background`.
  The grant, the refresh and the TLS are in the binary `paseka-connectors-https`
  (`connectors/holder.rs`), the only one of the crate that links `paseka-https`; keep every other
  binary free of TLS (`ci/budgets.sh` checks `paseka-connectors`).
- A connector runs only through `systemd-run` with the properties of ADR-0056 section 5.1 and the
  launcher `paseka-connectors exec`, which refuses before executing anything unless it finds its
  seccomp filter and its own run unit, then restricts itself with the Landlock rules of section
  5.2 (ABI 3 or later, hard requirement) unless the owner set `landlock = "off"`. The runner reads
  the unit's start and `Result=` from `systemd-run`'s stderr lines, never from elapsed time. The
  checks needing a user manager run in CI job `systemd-units` (`ci/connectors_run.py`,
  `ci/connectors_e2e.py`, `ci/units_run.py`); the crate's tests put a fake `systemd-run` on
  `PATH`, and a unit test restricts one thread with the host's Landlock.
- A run's network is its broker (ADR-0056 section 5.3, `connectors/broker.rs`): a socket in
  `connectors.run_dir` that lives only as long as the run, passed as fd 3 through `OpenFile=`,
  connecting only the manifest's `source.addresses` and the owner's `allow` and never reading a
  stream. The owner's `network = "direct"` is the one way a connector gets sockets of its own:
  `AF_INET` and `AF_INET6`, with connect ports limited by Landlock from ABI 4.
- An `mcp` connector runs through the same unit and driver as a stdio one; `connectors/mcp.rs` is
  its stdio JSON-RPC client (ADR-0056 section 2). It parses a result with a `serde_json`
  `DeserializeSeed` over a reader that cuts long strings and fails a number over 1,024 bytes,
  handing each item to the driver as it is parsed, so neither it nor the stdio path ever holds a
  page or a whole `put` body (`put` streams the body to C10). `mcp::linger` takes the wait as an
  argument, so its test waits milliseconds; CI proves the real 3 s.
- `paseka-connectors serve` (`connectors/daemon.rs`) keeps its schedule in `connectors/schedule.rs`,
  which reads no clock: the daemon passes the time in, so the schedule's tests need no waiting.
  The daemon sleeps until the nearest due time or a run's end, one run per connector across
  processes through the `flock` of `<connectors.state>/<name>/lock`, at most four at once.
- `paseka-plugins` (module `plugins`, ADR-0129) is the one writer of `<plugins.state>/host.sqlite`
  (an exclusive `flock` of `host.lock`; the console's `list`, `enable` and `disable` go over the
  client socket while the daemon runs, as the agent's `plugin_enable` and `plugin_disable` do). A
  `toggle` off records the owner's no to a plugin under `core_state` `declined:<plugin>`, also for
  one that is already off, and on removes it; `PluginEntry.declined` shows it, and the agent
  does not offer a declined plugin (ADR-0129, amendment of 2026-12-06). It runs a plugin's program only through its launcher
  `paseka-plugins exec`, which takes the connectors' `Launch` argv and Landlock rules
  (`connectors::confine`): the store directory writable, the program file executable, the package
  readable, no TCP connect from ABI 4. A program is found beside the host's binary, never on
  `PATH`; one run per call, the plugin's lock held, killed at 30 s. The day of every request comes
  from `engine.timezone` and `engine.day_start` (the TZif reader of `paseka-civil`,
  ADR-0166). Its MCP face lists only the `agent` tools of enabled plugins and its own
  `plugin_settings` (an enabled plugin's settings, read and set as the owner asks in the chat,
  every value checked before any is stored); the client socket serves the ops of the hand-written
  `paseka-contracts` module `plugin_client` (outside C12, ADR-0177), the core's own settings
  (`core_settings`) among them, and `connectors` (`plugins/host/connectors.rs`): every connector
  of the registry with the verdict of `doctor::check` with the host's config, the checks of one
  request on threads at once. With `hive_mcp.hive_command` and `hive_mcp.hive_config` it keeps
  each `[[schedule]]` of an enabled plugin whose time is set as one
  hive reminder series (`plugins/series.rs`: the hive's CLI by argv, a cleared environment, 60 s,
  only `create` and `stop`; the table `series` of the registry; ADR-0129 section 9, amendment of
  2026-11-30). A source plugin (ADR-0151, `plugins/host/jobs.rs`) gets, on every run that is not a
  relayed call, a broker of its own run for the entries of its `rights.network` (the connectors'
  `broker::Broker`, its socket `broker.sock` in the plugin's state directory, path in
  `Request.broker`): `host:port`, the mask `*.domain:port` (every subdomain of a domain of at
  least two labels, not the domain itself, at that port) and `*:443` (any host, only for an own
  plugin), each checked at load by `plugins/rights.rs`; the values of its `rights.secrets`, each a
  secret of its own `[connector]` or of a built-in registry entry, read from the stash
  (`paseka-stash`, a reader only; `stash.dir` or the stash's default) in `Request.secrets`; and its
  jobs: a
  `[[schedule]]` with `every` and `tool` only is called by the daemon's loop with face `host` once
  per interval (`core_state` `job:<plugin>:<id>`), never as a hive series and never a message to
  the owner. A package that writes a C12 data type (`[[writes]]`, ADR-0160, ADR-0167,
  `plugins/host/data.rs`) sends its records as the event `data.<type>`: the host drops one from a
  package without that `[[writes]]` and each record that does not validate against its type (an
  audit line of the emitter with the type and the record's `source_ref`; a record the data layer
  would refuse too, such as a `sleep` whose `kind` is not `night` or `nap`, whose `end` is not
  after its `start` within 24 hours, with a measure below 0 or a `score` outside 0 to 100) and
  writes the rest to the outbox. A routed type (`steps_day`, `workout`)
  gets one delivery per enabled package whose `[[reads]]` of the type names a `tool`, and
  turning on such a reader, or a writer while one is on, calls the
  writers' `replay` tools with face `host` and `{type}`. A type the layer keeps (`weight`, `sleep`,
  `meal` and every user type `x.<author>.<type>`) gets one delivery to listener `core`: the delivery loop files it into the layer as one batch, writes the
  change event `data.<type>` from emitter `core` with the changed `DataRecord`s (at most 100 each)
  to each enabled reader with a tool, then marks the delivery done; its writers' replays run when
  it gains its first enabled reader, and once on each writer's first run (the layer's `mark` of
  kind `replay`). A reader's `Call` of the host's tool `data_query` is answered from the layer, and a
  writer's `Call` of `data_correct` in a run of face `agent` or `client` corrects or deletes a
  record of `weight`, `sleep` (its interval and `kind`) or a user type; a package tool of either
  name is refused, and so is a package named `core`, the layer's listener and emitter. Nothing is moved into the layer from a package's store (ADR-0175). Every run
  of a writer carries `Request.subscribed`,
  its written types that an enabled package reads. A user type's records are checked against
  the schema of the installed package that introduces it (`Host::kept_type`,
  `Package::type_schema`); its event from a package when no installed package introduces it is
  dropped with one audit line, and `data_query` of it answers no records. `manifest::check_data`
  refuses a package that breaks the rules of ADR-0167 sections 5 and 9, `Package::load` one whose
  schema file is missing or not of the flat form, and `enable` one introducing a type another
  installed package introduces or whose `[connector]` declares a secret another installed
  package's `[connector]` declares (`manifest::check_introduced`). The client op `plugin_remove`
  (`plugins/host/remove.rs`, ADR-0167 section 9) refuses an enabled package; without `confirm` it
  answers `PluginRemoval` with the token of the state it counted (`Layer::census`,
  `Registry::owned`), and with that token it removes in three steps: the layer's records of the
  types the package introduces and its marks (`Layer::remove`), its registry rows with one audit
  line (`Registry::remove`), then its skills, store and package directory, so `plugin_remove`
  again finishes a removal cut short. `PluginEntry.type_hints` comes
  from `data::type_hint`; a hint never refuses. Once a logical day at the core setting `summary_time` it runs the tool
  of each enabled plugin's `[[schedule]]` with `evening = true` (a `read` tool, no time keys, at
  most one per plugin, none in a connector: `manifest::check_schedules`) with face `host` and
  `{day}`, and publishes one C1 `evening_summary` whose blocks are the plugin, its title and the
  `text` and `ref` of that run's first `notify`, a run with no notify giving no block, signed
  with the producer key of `inbox.root` and sent to `inbox.socket` (`inbox::publish_event`)
  (`plugins/host/evening.rs`, ADR-0139, ADR-0177 section 1); the evening run's notify is never
  published alone. The core's settings, the quiet window and the goal
  nudges' among them, are one table (`plugins/host/core_settings.rs`). The open questions of
  Home's "Waiting for you" (`plugins/host/waiting.rs`): the daemon keeps the list per language on its
  thread `waiting`; a run that may change a plugin's questions (any but a read tool and the bare
  `<name>_waiting` list), a plugin turned off or a setting set makes the next read ask the
  plugins and the refresher ask at once; a list older than 60 s is still answered and asked again
  behind it. Without the refresher every read asks. Goal nudges (ADR-0143,
  `plugins/host/goals.rs`): the `[goals]` read tool of each enabled plugin is called after its
  successful writes, delivered events, enable, settings changes, a day's close and the daemon's
  start, never on a timer, and its C12 `GoalState` kept in the registry's `goal_state`; the client
  ops `goals_context` (the gate and filters on the stored rows only, at most one offer, recorded in
  `goal_offer`) and `goals_nudged` count a used offer toward N and M and pause 30 minutes after a
  skipped one (an offer unreported for 10 minutes is skipped); the MCP face lists the host's
  `goal_nudges` tool while an enabled plugin has `[goals]`. The gate is the pure `goals::gate`,
  tested with a fake clock. A plugin turned on during a logical day (`core_state`
  `goal_nudges.turned_on.<plugin>`, stored by the first refresh of its goals after it was off)
  takes no part in that day's offers or lone message (ADR-0143, amendment of 2026-12-06). With the
  core setting `goal_nudges_lone_message` on (off by default),
  once a logical day three hours before the quiet window it publishes one C1 `goal_nudge`
  (`core:goals:<day>`), signed and sent as the summary is, only when no owner turn was recorded
  since the window ended (and one was recorded at all), no nudge was used, none is paused, a gap
  passes the filters and the summary is not within 90 minutes; it then counts as a used nudge
  (`plugins/host/lone.rs`, the pure `lone::lone`, ADR-0143 section 8 and its phase 5 amendment).
  The client op `days` (`plugins/host/days.rs`, ADR-0187 section 2) refuses `invalid` a range
  that is not two dates `from` and `to`, `to` not before `from`, of at most `days::MAX_DAYS` (42)
  days; it calls the `[days]` tool of every enabled plugin (a `read` tool of the plugin, and none
  in a connector: `manifest`) with face `host` and `{from, to, today}`, the runs at once, and
  answers `DaysAnswer` in name order: each plugin's title and either its C12 `Days` or the
  refusal it met (a failed run, an answer that is not `Days` or is of another range), which also
  writes one audit line of the plugin; one plugin's failure never refuses the answer.
  A plugin's notify (`Host::plugin_notify`, `plugins/host/notify.rs`, ADR-0177 section 14) is one
  C1 `plugin_notify` (`plugin:<plugin>:notify:<n>`, the text cut to 280 characters and the ref to
  200), signed and sent as the summary is, at most 6 per plugin in any 60 minutes; one over that
  is counted, and the daemon's step `notify_folds` publishes one fold event with the count once
  the window has room. The counters live in the daemon's memory and start empty after a restart.
  A `notify` in the response of a run of face `agent`, `client` or `host` other than the evening
  one is written, cut, to the outbox with one delivery to the listener `notify::INBOX`
  (`core:inbox`, not a plugin name), and `deliver_due` publishes it with `n` its outbox id: a
  retry under the outbox's backoff (for a day while the inbox is down) reuses its id, and a
  folded notify counts as delivered. The notify of a relayed call (face `plugin`), one without a
  text, and every notify while no inbox is configured are dropped at the run with an audit line
  of the plugin, as is one whose plugin is off when it falls due; a run's event that is neither
  `notify` nor `data.<type>` is dropped. The host writes no event of its own to the outbox.
  A package is refused at load, at enable and by `paseka plugin check`, with one line, when its
  manifest holds a key C12 removed (`[evening]`, `[[prompt]]`, `[[event]]`, `[[on]]`, `[[uses]]
  events`, `[[input]]`, `[budget]`: the table `manifest::REMOVED`, in any contract version) or
  names a contract other than C12 1.0.x to 1.4.x (`manifest::CONTRACT`; `manifest::PREVIOUS` holds
  the version before a break for one release, none now); a refused
  package is listed off with its line and the others run. An own plugin (ADR-0177 section 12,
  `plugins::install`): `paseka-plugins install` copies a package folder or a tar archive (listed
  with the system's `tar` first; only plain files and directories under relative paths) into
  `plugins.dir/<name>` and records its sha256 in `<plugins.state>/own/<name>`; it never replaces
  a package without that record, and `remove` takes only one with it, through `plugin_remove`. A
  package's program is `bin/<program>` in the package when that file exists, else beside the
  host's binary (`Package::program_path`); `manifest::discover` skips directories whose name
  starts with a dot, where an install stages. `tests/plugin_install.rs` covers it, an upgrade
  that replaces the host's directory included. `tests/plugins.rs` runs it with the real
  `paseka-plugin-nutrition`, `paseka-plugin-finances` and `paseka-plugin-activity` and the
  scripted `paseka-plugin-fake` (a test binary of this crate, never released).
- The data layer `plugins::layer` (ADR-0167) owns `<plugins.state>/data.sqlite` (the registry's
  pragmas, one compiled schema at `user_version` 2, the one v0.1.0-alpha.9 left; a file of
  another version is refused, never upgraded, ADR-0175): records of the stored core types `weight`,
  `sleep` and `meal` and of user types (`layer::Type::User` with the introducer's `Schema`: the
  time form `instant`, `interval` or `day`, and the fields; never merged), every path by its type
  and `source_ref`, a revision for each change of what a record shows, and the `mark` of each
  package's one-time replay of a type (a `mark` of kind `import` and a revision of cause
  `imported` are v0.1.0-alpha.9's, kept and never written). Each
  type's join and precedence rule, and the check of a user type's record against its schema, is in
  `plugins/layer/rule.rs`. `Host::open` opens it; `tests/layer.rs` drives
  it with synthetic records and `tests/plugin_data.rs` through the host.
- The core's goals' store `plugins::aims` (ADR-0189; `aim` is the code name, plugin goals own
  `goals`) owns `<plugins.state>/aims.sqlite` (the registry's pragmas, `user_version` 2; a file of
  version 1 is upgraded at open in one transaction, one of a later version refused, so an older
  host does not start on an upgraded file): each goal, a `revision` row for its creation and each
  edit or change of state, in the same transaction, naming a source or an actor, a journal whose
  every entry has a source `<writer>:<what>:<native id>`, trimmed to the limit on append and by
  `cleanup`, and the goal's people, up to 20 entity ids of the garden kept as given (a merge is the
  reader's to resolve) with whether they were ever looked for, set without a revision or an entry.
  `Host::open` opens it, and `goals_context` reads its goals in-process: a due goal (a draft's
  still-needed ask and a closure the run made included) rides in the goal nudges' offers under
  their budget, and a used offer moves it to its next reminder, kept per goal in the registry's
  `aim_reminder` with each offer's items in `goal_offer_item` (`plugins/host/goals.rs`, ADR-0143,
  "Core goals in the channel"). On a goal's due day, at the lone message's check time, a due-day
  reminder not used in a reply goes as one `goal_nudge` event `core:goals:<day>:due` under the
  quiet window, the last call, the pause and N (`plugins/host/lone.rs`, the pure `lone::due_day`).
  Once a logical day at the core setting `morning_summary_time` (default `09:00`, a stored empty
  value off) the morning summary goes the same way as one `goal_nudge` event
  `core:goals:<day>:morning` with every due goal line no used offer of the day carried, and
  `goals_context` leaves out the goals it carried for the rest of the day. A `done` goal the
  reminders will not report is marked reported, so `goals_context` does not read its history
  again. Other processes reach it only through the client ops `aims_list`, `aims_heads`,
  `aims_people_pending`, `aim_*` and `aims_cleanup` (`plugins/host/aim_ops.rs`, ADR-0189 section
  3), one store call each. The dashboard's feed (`plugins/host/aim_feed.rs`,
  ADR-0189 section 12) reads it in-process: the core's entry `goals` of `days` and the op
  `aims_today`, on the reminders' due rules, reading no closed goal but the `done` ones due in the
  range. The secretary's turn (`plugins/host/aim_agent.rs`,
  ADR-0189, amendment of 2026-12-19) reads it in-process too: `goals_context`'s answer carries
  `aims`, the `<goals-live>` block of the live goals (never a done or rejected one, at most 20 lines
  and 6 KiB), and the MCP face lists `aim_close`, `aim_update` and `aim_step`, which write as the
  actor `owner` with journal sources `chat:owner_tool:<unix seconds>`; `tests/aim_agent.rs` covers
  both. `tests/aims.rs` drives the store and the upgrade of `tests/fixtures/aims-v1.sql`,
  `tests/aim_reminders.rs` the reminders with synthetic goals and a fake clock,
  `tests/aim_ops.rs` the ops over the client socket, and `tests/aim_feed.rs` the feed.
- The core's skills (`plugins/core_skills.rs`, ADR-0195 section 1): every file of the
  directory `src/plugins/core_skills/` (one directory with a `SKILL.md` per skill; English,
  nothing personal), built in with `include_str!` (a unit test keeps `FILES` equal to the
  tree), written by `paseka-plugins serve` at its start into `core/` of `engine.skills_dir` with
  mode 0444 through a temporary file and a rename; the layer's manifest `.paseka-core.manifest`
  bounds what a later release removes, and no other file of the layer is touched. The lint of a
  skill (`plugins/skill_lint.rs`, ported, ADR-0195 section 4) runs in CI on every shipped skill in
  `tests/skills_lint.rs`; an error there fails the build, a warning is printed.
- The skills' curator (`plugins/skill_curator.rs`, ported, ADR-0195 section 3) changes only the
  agent's own skills of `engine.skills_dir`, never `core/`, a `plugin-<name>/` or a dot
  directory, and never deletes: an own skill unused for 90 days (the newest of its last line in
  the engine's `.usage.log`, its `SKILL.md`'s mtime and the curator's first night) or the less
  recently active of two with one name or one body moves into `.archive/<dir>-<unix>/` with a
  `.curator.json` note; one unused for 30 days, or with a lint error (`skill_lint` with the tools
  of `PASEKA_TOOLS`, which `tests/skills_lint.rs` keeps equal to the sources' family words, and
  of the installed packages), is only reported. A pass drops the usage log's lines older than 90
  days and appends one line of counts to `<plugins.state>/skills-curator.jsonl`. The daemon's
  loop runs `skill_curator::nightly` once a logical day at `NIGHT_AT` (05:00 local, after the
  night gardener), its first night only recorded in `skills-curator.state`, and sleeps until its
  next time; `paseka-plugins skills-curate [--dry-run]` runs a pass by hand and prints its
  report. The pass takes the time as an argument, so its unit tests use a fixed clock;
  `tests/skills_curator.rs` runs the command.
- The agent's own skill writer `skill_manage` (`plugins/skill_manage.rs`, ported, ADR-0195
  section 2) is a tool of the MCP face, listed and called only while `engine.skills_dir` is set:
  it writes only the agent's own layer, never `core/` or a `plugin-<name>/` directory (by name,
  category, found skill or a path through a link), refuses a new skill whose name any skill
  holds, writes files through a temporary file and a rename with mode 0644, attaches the lint to
  a created skill as advice, and `delete` moves the skill to `.archive/<name>-<unix time>/` with
  the curator's `.curator.json` note (reason `deleted`), deleting nothing. Its unit tests cover every action and refusal;
  `tests/plugins.rs` calls it over the daemon's MCP face.
- Talk to other modules only through `paseka-contracts` and the wire; a new dependency needs an ADR.
- Check: as the root `AGENTS.md`, "Commands", says.
