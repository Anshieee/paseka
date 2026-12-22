# Release and install

The `release` job of every CI run builds every static `x86_64-unknown-linux-musl` binary of the
release, the list `BINS` of `ci/release.sh`: the CLI `paseka`, the programs of the units, the
privileged helper `paseka-priv`, the garden's embedder helper `paseka-garden-embed` with the encoder
engine (ADR-0075, ADR-0104), the plugins' host `paseka-plugins` with the first-party plugins'
programs, the dashboard `paseka-api`, the connector runner `paseka-connectors` with its grant
holder `paseka-connectors-https` and the custom connector wrapper `paseka-connector-custom`. Beside
them go the plugin packages of `plugins/`, the hive of `hive-py/` ([Hive](#hive)) and the
connectors of `CONNECTORS`, each `connectors/<name>/` with its binary `paseka-connector-<name>` and
its `connector.json` of `deploy/connectors/<name>/`: Gmail `gmail` and Calendar `calendar`
(ADR-0191) and the test connector `test`. Job `architecture` fails when a `[[bin]]` of the
workspace is neither released nor listed with why the owner never runs it in `ci/release_bins.py`,
and when the installer's binary lists differ from `BINS`. On a push to
`main` or a manual run it builds twice, the second time from a clean target directory at another
path, and fails unless both builds give the same `SHA256SUMS`, which lists every file by its
relative path. It also fails unless `deploy/install.sh --verify` accepts the release, so the release
holds and lists every binary the installer expects (ADR-0042 section 10, ADR-0056 section 6,
ADR-0070, ADR-0075, ADR-0104).

A release is a tag `v*` on `main` or on a release branch `release/*`. Its push starts the workflow
`Release` (ADR-0112), which builds the same way, refuses a tag whose commit is on neither or whose
build identity is not
`<tag>-0-g<sha>`, and publishes the GitHub release `<tag>` with four assets:
`paseka-x86_64-unknown-linux-musl.tar.gz` (`SHA256SUMS` and every file it lists, by relative path
with its mode), its sha256 line `paseka-x86_64-unknown-linux-musl.tar.gz.sha256`, the garden's
embedder model `paseka-garden-e5-small.paseka-infer` and its sha256 line
`paseka-garden-e5-small.paseka-infer.sha256` (ADR-0171); the release notes hold the identity,
`SHA256SUMS` and the model's line. A tag with a `-` (`v0.1.0-alpha`, a nightly
`v0.1.1-nightly.20261210`, a candidate `v0.1.1-rc.1`) is a pre-release; a plain `v0.M.P`, the
weekly Saturday release, is a stable one, which GitHub marks latest (ADR-0153). The
`release` job of every CI run makes the same archive and line and checks them unpacked, and job
`model` of the workflow `encoder.yml` builds the model asset on a change of the encoder or the
garden, so only the publishing differs.

After publishing, the workflow adds keyless sigstore build provenance of every asset in one
bundle, `paseka-x86_64-unknown-linux-musl.intoto.jsonl` (ADR-0120). From the directory of the
downloaded assets, for each `<asset>`:

```sh
gh attestation verify <asset> --repo pasekahq/paseka \
  --bundle paseka-x86_64-unknown-linux-musl.intoto.jsonl \
  --signer-workflow pasekahq/paseka/.github/workflows/release.yml
```

The first two pre-releases, `v0.1.0-alpha` and `v0.1.0-alpha.2`, came out before the provenance
and carry instead cosign signatures `<asset>.sigstore.json` of the archive and of its line, made
after the fact; both are older than v0.1.0-alpha.9, which an upgrade starts from (ADR-0173).

Also after publishing, job `metrics` (`ci/release_metrics.py`) appends the eval metrics table
under "Eval metrics" to the release notes and attaches the release metrics file
`paseka-evals-release-metrics.json` (ADR-0125). The pinned `./paseka-evals table` builds both
from this release's profile reports, the artifact `evals-fast` of the newest successful `ci.yml` run
and the artifact `evals-long` of the newest successful `assurance.yml` run of the tagged commit or
an ancestor, against the metrics file of the previous release: the newest earlier stable
release for a stable tag, the newest earlier release of any kind for a pre-release. A profile
without a report this release keeps its previous figures and shows the date and release of its last
run; a previous release without the file means no comparison. The same job attaches
`paseka-metrics.jsonl` (ADR-0180 section 5 item 4): the `paseka-metric` records of the newest
artifacts `metrics-evals-snapshot` and `metrics-night-replay` of a run of the tagged commit or an
ancestor, one record per line; with no such artifact there is no file. A failure of the job leaves the
release and its notes as published.

On a fresh Ubuntu 24.04 host, as root, one command installs the newest stable release for the account
that owns the deployment (`deploy/bootstrap.sh`, ADR-0114); put the account's name for `<account>`
(from an account with sudo, pipe into `sudo sh -s -- --user <account>` instead):

```sh
curl -fsSL https://raw.githubusercontent.com/pasekahq/paseka/main/deploy/bootstrap.sh | sh -s -- --user <account>
```

Read from a pipe, the script of `main` only picks the release: it prints `running bootstrap.sh of
<tag>` and runs the `deploy/bootstrap.sh` of that tag's source archive with the same flags, so a
release always installs with its own script. A download that gets no connection within 20 s, or
stays under 1 KiB/s for a minute, is tried twice more and then ends the run: run the command again.

An AI agent that installs paseka for a person over ssh, from the server's hardening to the bot's
first answer, follows [install-agent.md](install-agent.md).

As the account that owns the deployment, without root, the same script installs only that
account's part:

```sh
curl -fsSL https://raw.githubusercontent.com/pasekahq/paseka/main/deploy/bootstrap.sh | sh
```

Run as the account, it checks the archive against its `.sha256` line, has `deploy/install.sh
--verify` check `SHA256SUMS` before it writes anything, installs through `deploy/install.sh`, asks on the terminal
for the language, on a fresh install the model subscription (`claude`, the default on Enter, or
`chatgpt`), the bot token (not echoed, never printed), the owner's Telegram id (sending
`/start` to the Telegram bot `@userinfobot` gets it as the reply) and the bot's name (`Ботик` for
`ru`, `Buzz` for `en`), writes `paseka.toml` from `deploy/paseka.toml.in`, the language as
`engine.language` in it, and the token file `telegram.token` beside it, both mode 0600,
writes the bot's persona `SOUL.md` from `deploy/SOUL.md.in` with its name and language when none
exists, and enables and starts the units of the profile with `systemctl --user`: `full` on a fresh
install, which runs the memory archive, the garden, the night gardener and the backup beside the
bot, or `minimal`, the five units of the bot, the inbox, the plugin host and the dashboard (see
[Profiles](#profiles)). Every answer has a flag for a run without a terminal: `sh -s -- --tag <tag>
--profile full --provider claude --lang en --token-file <file> --owner-id <id> --bot-name <name>`.
`--provider chatgpt` installs for a ChatGPT subscription: the routes get its context window, root
mode below sets qb up for it, and profile `full` leaves the hive out, since its heads need a
Claude account. `bootstrap.record`
keeps the provider, a rerun takes it unasked, and a `--provider` other than the recorded one
fails before any write: an installed provider is not switched. To install
something other than a published release, `--release-dir <release-dir>` takes an unpacked release
directory, such as the CI artifact below, from a checkout: `deploy/bootstrap.sh --release-dir <release-dir>`. A second run with the
same answers changes nothing and says so. A rerun keeps every section, key and value of the
current `paseka.toml`, offers its `engine.language` as the language's default (a value other than `ru` or `en` is
named and `LANG` gives the default), rewrites only the
keys of the answers, adds the template's keys it lacks (`api.qbd_bearer_file` only once root mode
below made the qbd bearer),
and keeps a replaced file as `paseka.toml.bak.<UTC time>`. `--uninstall` stops and disables the
units it enabled, removes the binaries, units and install record `install.sh` wrote, the plugin
files its list `install.manifest` names with the bytes it names, that list and the garden's model,
and keeps
`paseka.toml`, the token file, the state directory and the directories of `paseka-backup`,
`~/.local/share/paseka-backup` and `~/.cache/paseka-backup`, naming each: the local backup
repository there holds copies of `paseka.toml` and the bot token, so remove it by hand when no
copy may stay. The engine still needs the qb gateway,
which root mode below sets up; without its socket the account install says so in one line.

As root, with `--user <account>`, it creates the account with its home (or takes an existing
one), turns its linger on, starts `user@<uid>.service`, asks the questions itself and runs the account install above as that
account in its own user manager, the token handed over in a file only the account reads. It
refuses, before writing anything, a symbolic link or a file of another owner among the account's
`~/.config`, `~/.config/paseka`, `paseka.toml` and token file. It also sets qb up in qb's own
formats at the pin of `ecosystem.lock` (ADR-0114 section 2): `/usr/local/bin/qb` from the pinned
release artifact after its sha256 check (a qb of that version or higher is kept and named; a
mismatched download is refused before any write), the group `qb-clients` with the account in it,
qbd's units `qbd.socket` and `qbd.service` from qb's source archive at the pin with a minimal
`/etc/qb/qbd.toml` (one vendor, one Claude subscription login, the role `paseka` with a ladder of
two steps, `claude-sonnet-5-5` and `claude-opus-5-5`, the gateway as a client by
`bearer_sha256`), and, as the account, `~/.config/qb/gateway.toml` with the routes `paseka.toml`
names, `main` on the Opus step and `compact` and `small` on the Sonnet one, and with the usage
ledger, one line per model call in `~/.config/qb/usage` (0700); the qbd bearer and the credential
directory (0600 and 0700); and qb's user unit `qb-gateway.service`, enabled. With
`--provider chatgpt` the pair comes from `deploy/qb/chatgpt/`: `qbd.toml` with the vendor
`openai`, one ChatGPT subscription login `chatgpt-1` and the role `paseka` with the steps
`gpt-6-luna` (effort medium) and `gpt-6-sol` (effort low), and `gateway.toml` with that login of
kind `chatgpt_oauth`, `main` on the `gpt-6-sol` step and `compact` and `small` on the
`gpt-6-luna` one and the same usage ledger, without the hive's routes and front. The account
install then sets `api.qbd_bearer_file` in `paseka.toml` to the qbd bearer
`~/.config/qb/credentials/qbd-bearer`, with which the dashboard shows the logins' state and
limits. A rerun replaces qb's two files with the release's while they are as the script wrote them and
keeps an edited one (see the upgrade below). With a terminal it then runs `qb login`
as the account: open the printed URL on any device, sign in with the Claude account of the
subscription and paste the `code#state` the page shows (not echoed). For ChatGPT, sign in with
the ChatGPT account of the subscription; the browser then opens
`http://localhost:1455/auth/callback?code=...`, which fails to load, and the paste is that
page's full address from the address bar. The install waits for the
paste; an empty line skips the sign-in. When the credential exists it skips the login and says so.
Before a ChatGPT sign-in the install prints one `warning:` line: qb signs in as the vendor's own
CLI client (the Codex CLI), which OpenAI's terms may not allow for other software; OpenAI's
documented route for self-hosted machines is Sign in with ChatGPT, which qb does not offer; the
owner decides whether to sign in this way. A Claude sign-in prints no such line.
With `--lang ru`, or `ru` at the language prompt, the sign-in's instructions and warnings and the
summary line are in Russian, from `deploy/bootstrap.ru.txt`; the root record keeps that file
beside its copy of the script as `/var/lib/paseka/bootstrap.<account>.ru.txt`, and
`--qb-code-file` speaks the account's `engine.language`.

Without a terminal, as when an agent runs the install over ssh, the sign-in takes two steps and
nobody needs a shell on the host. The install starts `qb login` as the account in the transient
unit `paseka-qb-login-<account>.service`, which waits 30 minutes for the code, and ends with its
summary line and exit 0 after one line that the model is not signed in, naming the command that
finishes the sign-in, and the authorize URL on a line of its own; that line also points to the
[headless sign-in](#headless-sign-in) for a host without a browser, for ChatGPT to the
[headless sign-in with ChatGPT](#headless-sign-in-with-chatgpt). The owner opens the URL on any
device, signs in with the Claude account of the subscription and hands back the `code#state` the
page shows, or for ChatGPT signs in with the ChatGPT account and hands back the full address of the
localhost page the browser fails to load; the agent pipes it into that command as root:

```sh
printf '%s\n' '<code#state>' | sudo sh /var/lib/paseka/bootstrap.<account>.sh --user <account> --qb-code-file -
printf '%s\n' 'http://localhost:1455/auth/callback?code=<code>&state=<state>' | sudo sh /var/lib/paseka/bootstrap.<account>.sh --user <account> --qb-code-file -
```

It hands the code to the waiting login (`--qb-code-file FILE` reads it from the first line of a
file instead), waits for qb to write the credential, reloads the account's `qb-gateway.service`
and prints qb's own lines, never the code. A file it cannot read or an empty code ends with a
`warning:` line naming the command to run once the code is there; no waiting login, a login that
does not end within 60 s or a code qb refuses (wrong or late) ends with a `warning:` line with
qb's reason and the command that runs the install again for a new URL. Each exits 0; only a
missing account and a gateway that does not reload exit 1. Running the install again starts a
new login with a new URL. When that unit cannot start, or `qb login`
fails on a terminal because the paste was skipped or wrong, the install still ends with its
summary line and exit 0, after one warning line that the model is not signed in and the command
to paste as root later: it runs `qb login` as the account with the account's `XDG_RUNTIME_DIR`,
which `su - <account>` leaves unset, and reloads the account's `qb-gateway.service`. A `/etc/qb/qbd.toml` it did not write is refused: it
sets qbd up only where there is none.

The default profile runs the engine in its user unit without a sandbox (ADR-0117): its tools read
and write what the account can and use `sudo` where the account has it, on any host, a fresh
Ubuntu 24.04 included. Pass `--profile system` only with `--sandbox` on a host whose user manager
cannot create namespaces (case (b) of `docs/dev/runbooks/mvp-pilot-cutover.md` part 6.1; on Ubuntu
24.04 `/proc/sys/kernel/apparmor_restrict_unprivileged_userns` reading `1`): the sandbox does not
apply in the user unit there and does in the system unit; without `--sandbox` the system unit
protects nothing the user unit does not. `--profile system` installs instead the engine's system
unit and its qb proxy through `deploy/install.sh --system`, leaves the engine's user unit out with
the user drop-ins of that runbook's part 6.3, and enables the system engine; its output names
profile `system` and the system unit. `--sandbox` installs the engine's sandbox drop-ins, with `--profile system` also
`--deny <path>` for drop-in 10 and `--owner-full-access` for 40. Without root, `--user` and `--profile
system` are refused. `sudo sh -s -- --user <account> --uninstall` removes the system units, qb
binary, qbd files, group and gateway files it installed new and the usage ledger, runs the
account's uninstall and
turns linger off when it turned it on; it keeps the account, its home, `paseka.toml`, the token,
the state, the qb credentials and a qb or qbd that was there before, and names them. The record
is `/var/lib/paseka/bootstrap.<account>.record` (ADR-0114 section 2).

Verify and install the release `<tag>`, as the account that owns the deployment, from a checkout of
`<tag>` (`docs/dev/runbooks/mvp-pilot-cutover.md` part 1.3):

```sh
gh release download <tag> --repo pasekahq/paseka --dir <download-dir>
(cd <download-dir> && sha256sum -c paseka-x86_64-unknown-linux-musl.tar.gz.sha256)
mkdir <release-dir> && tar -xzf <download-dir>/paseka-x86_64-unknown-linux-musl.tar.gz -C <release-dir>
(cd <release-dir> && sha256sum -c SHA256SUMS)   # compare with the release notes too
<checkout>/deploy/install.sh --verify <release-dir>
<checkout>/deploy/install.sh <release-dir>
```

A commit without a tag installs from its CI run instead: the artifact
`paseka-x86_64-unknown-linux-musl` on the run's summary page (Actions, the `CI` run of `<commit>`,
Artifacts; the download needs a GitHub login) holds the release's files and `SHA256SUMS`, which is
also the `SHA256SUMS` notice of the `release` job, readable without a login, beside the `toolchain`
notice with the `rustc` and `cargo` versions the build used.
`unzip paseka-x86_64-unknown-linux-musl.zip -d <release-dir>` replaces the download, its `.sha256`
check and `tar` above, from a checkout of `<commit>`. `ci/release.sh <out-dir>` in a checkout of a
tag or commit, with that toolchain, its musl target and `musl-tools`, builds the same files and
`SHA256SUMS`.

The script needs no root: it checks every file of `SHA256SUMS` before it copies anything, puts the
binaries into `$HOME/.local/bin` (mode 0755) and the units of `deploy/systemd` into
`$XDG_CONFIG_HOME/systemd/user` (default `$HOME/.config/systemd/user`, mode 0644), and leaves a
file with the same bytes as it is, so a second run changes nothing. It keeps the install record
`$HOME/.local/bin/paseka-install.record` and, before it copies a binary, names the installed ones
replaced outside it (`docs/dev/runbooks/mvp-pilot-cutover.md` part 1.3). It lists every file it
put in place, the binaries, the plugin packages under `$XDG_DATA_HOME/paseka/plugins` (default
`$HOME/.local/share/paseka/plugins`), the connectors gmail and calendar under
`$XDG_DATA_HOME/paseka/connectors` and the units, each with its sha256, in
`$XDG_DATA_HOME/paseka/install.manifest`. Once every file of a new release is in place, it removes
the listed files that release no longer ships, one `removed <path>` line each, and the plugin and
connector directories that leaves empty; an install of v0.1.0-alpha.9, which has no such list, is compared
with the files of that release (`deploy/install-alpha9.manifest`). It removes a file only while it
has the bytes it installed: a file you edited stays, named in one line, a file of your own beside
them is never touched, and a unit still enabled stays, named with the `systemctl --user disable
--now` after which the next install removes it. An install that fails or stops before then removes
nothing, and the next run finishes the removal (ADR-0042 section 12). It installs no test connector
and not `paseka-priv`, whose sum it checks: the privileged helper is installed by the owner as root to
`/usr/local/lib/paseka/` with its system unit and policy (`docs/dev/runbooks/mvp-pilot-cutover.md`
part 5.2, ADR-0073). It also installs the release's hive with its venv (see [Hive](#hive) below). It
never writes `paseka.toml` or a secret and never calls `systemctl`; it prints the `systemctl --user`
commands to run next. On a failure it exits 1 with one line `install.sh: <step>: <reason>`.
The bot needs nothing in front of it: Telegram updates go straight to `paseka-tg`, and the guest
gate of ADR-0083 (`telegram.guest_gate_url` and `telegram.guest_gate_token_file` of `paseka.toml`,
both or neither) is optional, only for a host that already runs one. A fresh install, in either
profile, has none, and `/secret`, `/bug` and the rest work without it. Either profile also enables
the plugin host `paseka-plugins`, with every plugin off until the owner turns it on, and the
dashboard `paseka-api` (`paseka plugin enable nutrition`, [plugins](plugins.md); `paseka-api
login`, [dashboard](dashboard.md)). To save a secret, open the form of `/secret` on a phone or in
Telegram Desktop, not Telegram Web ([secrets](secrets.md)).

After the install and `systemctl --user enable --now` of the units (see
[systemd user units](systemd.md)), `paseka doctor [--config PATH]` checks the host in one
run and prints one line per check, `ok <check>: <observed>` or `FAIL <check>: <observed>, <what to
do>`: the kernel is at least 6.2 (`uname -r`), systemd at least 253 (`systemctl --version`), every
enabled paseka user unit is active (`systemctl --user`, naming the others; with `XDG_RUNTIME_DIR`
unset, as `su - <account>` leaves it, through `/run/user/<uid>` when the account owns it, else
`FAIL units` naming that missing directory, the account's user manager not running, and
`loginctl enable-linger`), and so is every
enabled paseka system unit of this install: `--profile system`'s engine and qb proxy socket,
whose engine names this `paseka.toml`, and the root helper `paseka-priv` (a dead one is `system
<unit> (inactive)` with its `systemctl status` and `journalctl -u`), every socket `paseka.toml`
names exists and takes a connection (a socket file left by a dead daemon is `connect: Connection
refused`), the qb gateway answers C4G `health` and the routes the turns run on
(`engine.default_route`, and `engine.compression.route` and `engine.no_ask_guard.route` when set)
are `ready` in its `GET /v1/model/routes` (an unknown or `unavailable` route names the login command
below), and
a login of the account's gateway config `~/.config/qb/gateway.toml` (the one `deploy/bootstrap.sh`
writes) that can serve them has its credential file: qb reads a login that was never signed in
`ready` until the first turn, so on a fresh install before `qb login` the line is `FAIL qb: ...,
route main ready, but the model is not connected: login anthropic-1 has no credential at <path>
(qb login not done), sign the gateway in by URL and code: run the install again as root, sudo sh
/var/lib/paseka/bootstrap.<account>.sh --user <account>, <account> being this account (it signs
in only a login without a credential file, so move a rejected one away first); without a terminal
it prints a URL: open it in a browser on any device, sign in with the Claude account of the
subscription and within 30 minutes pipe the code#state the page shows into this command as root:
sudo sh /var/lib/paseka/bootstrap.<account>.sh --user <account> --qb-code-file -; or, at a
terminal (...), run as this account: stty -echo; qb login --config $HOME/.config/qb/gateway.toml
anthropic-1 && XDG_RUNTIME_DIR=/run/user/$(id -u) systemctl --user reload qb-gateway.service; stty
echo`: first the sign-in without a terminal, as an agent does it, then a command to paste as
printed into any shell of the account, `su - <account>` included; when the routes already fail
(qb marks such a login dead after its first turn), the failing line starts with `FAIL qb: the model
is not connected: login anthropic-1 has no credential at <path> (qb login not done);` and ends in
the same sign-in todo (doctor only looks the file up,
never reads it; without that gateway config the line says the credential was not checked;
ADR-0121), the hive is of
the binaries' own release (`ok hive: <identity>, the release of these binaries`; `ok hive: not
installed, no hive.toml` without either; a hive of another release, or a `hive.toml` without a
hive, is a `FAIL` naming the install to run; ADR-0158; while `engine.detach_after` is on, as by
default, a line without `hive.toml` adds that no long owner turn moves to the background, and a
`hive.toml` without `[executors.engine]` is a `FAIL` naming the table to add, ADR-0140) and its services run that release (an
`ok rollout` warning per one that does not, [Hive](#hive)), the bot token answers `getMe` (through `paseka-tg getme` beside it, which prints the bot's name and never the
token), whether a release newer than these binaries is out on the install's channel (`update`,
ADR-0153: the channel `bootstrap.channel` beside `paseka.toml` records, `stable` without one;
asked of GitHub's release API with `curl`, or of `PASEKA_GITHUB_API` when set; for stable the
release GitHub marks latest, and while there is none the newest release of any channel, which the
line says; for nightly the newest release, pre-releases included): `ok update: v0.1.1 is out on
channel stable, newer than the installed v0.1.0; rerun the install command to upgrade
(docs/install.md, Upgrade)`, else `ok update: v0.1.0 on channel stable, the newest release`; this
line is always `ok`, also as `ok update: not checked: <why>` when the API cannot be reached, so
neither an available release nor an offline host fails doctor, a warning when `paseka.toml` has
no `engine.web_helper`, without which the agent has no web tools (`ok web: engine.web_helper is
unset, so the agent has no web_search and web_extract; run deploy/bootstrap.sh again, which sets
it, or set engine.web_helper to the installed paseka-web`; none while it is set), and, one line per connector of the registry named by the connector (ADR-0159 section 6),
the connector's key in the stash passes its live check (through `paseka-tg connector <name>`
beside it, which sends the key only in the check's request), `garmin`, `exa`, `groq`, `github`,
`cloudflare` and `google` in that order ([connectors](connectors.md#the-connector-registry)): `ok garmin: not connected: no
GARMIN_API_KEY in the stash; adds steps, workouts, weigh-ins and nights from Garmin Connect: turn
the plugin on with paseka plugin enable garmin and send the bot /secret with the name
GARMIN_API_KEY and a Personal API key from Garmin Connect (Settings -> Personal API)` without the
key (a fresh install has none), so a connector that is not connected stays `ok` and says what it
adds and how to connect it (`google` names its services after what its check asks for, and
`github`, `cloudflare` and `google` add that the steps are on the dashboard's Settings ->
Connectors), `ok garmin: connected:
the key-for-token exchange at personal.connectapi.garmin.com answered HTTP 200` when the check
passes, else a `FAIL` naming the HTTP status or the transport error with its todo: to send the bot
/secret with the key's name when the service refused the key (HTTP 401 or 403) or the stash could
not be read, to check again later after HTTP 429, a 5xx or a transport error, to consent again on
Settings, Connectors when Google refused the stored grant (`invalid_grant`), and to install the
release when `paseka-tg` is missing or cannot run. A check that cannot run is a `FAIL` naming why; it exits 0 only when every check is `ok`,
else 1.

To report a fault, `paseka report export [--config PATH] [--out PATH]` collects the engine's event
journal (`engine.events_file`, on in an owner install) into one 0600 file and prints its path. The
journal holds event types, times, durations, counts, error classes and the build version, never
conversation text (ADR-0116); nothing is sent, the owner sends the file by hand.

`<checkout>/deploy/install.sh --connector NAME --dir <connectors-dir> <release-dir>`, NAME one of
`test`, `gmail` and `calendar`, checks the same way and installs the one connector into
`<connectors-dir>/NAME/` (`connector.json` mode 0644, its binary 0755); a name the release does not
hold is refused. Connecting it stays the owner's `paseka.toml`: `connectors.dir`, NAME in
`connectors.enabled`, `memory.socket` and, for `gmail` and `calendar`, `[connectors.NAME] secrets =
"GOOGLE_OAUTH_CLIENT,GOOGLE_OAUTH_TOKEN"`. Profile `full` of `deploy/bootstrap.sh` writes all of it
for gmail and calendar ([Profiles](#profiles)). The runner puts the items into the archive daemon
`paseka-memory`, released and installed with the others.

## Headless sign-in

When nobody can open the sign-in URL in a browser that reaches the host's account (a helper over
ssh, a host without a desktop), sign the gateway in with a Claude Code token instead. On any
machine with a browser and Claude Code, run `claude setup-token`, sign in with the Claude account
of the subscription and copy the token it prints. Then on the host, in a shell of the account
(`sudo su - <account>`), write the token into a file of the Claude Code credential format, import
it into the gateway's login and reload the gateway:

```sh
umask 077
# paste the token, press Enter, then Ctrl+D; expiresAt is a year ahead, in Unix milliseconds
printf '{"claudeAiOauth": {"accessToken": "%s", "expiresAt": %s}}\n' "$(cat)" \
  "$(( ($(date +%s) + 31536000) * 1000 ))" > ~/claude-token.json
qb login import --config ~/.config/qb/gateway.toml --from claude-code --source ~/claude-token.json anthropic-1
rm ~/claude-token.json
XDG_RUNTIME_DIR=/run/user/$(id -u) systemctl --user reload qb-gateway.service
```

`qb login import` copies the token into the login's credential file and prints no value; it
refuses to replace a credential file that exists unless given `--force`. The token has no
refresh token: when it expires, repeat these steps. `paseka doctor` prints `ok qb` once the
gateway is signed in.

## Headless sign-in with ChatGPT

On a ChatGPT install, sign the gateway in with the Codex CLI's credential instead. On any machine
with a browser and the Codex CLI, run `codex login` and sign in with the ChatGPT account of the
subscription; it writes `~/.codex/auth.json`. Copy that file to the host as `~/codex-auth.json`
of the account, mode 0600, then in a shell of the account (`sudo su - <account>`) import it into
the gateway's login and reload the gateway:

```sh
qb login import --config ~/.config/qb/gateway.toml --from codex --source ~/codex-auth.json chatgpt-1
rm ~/codex-auth.json
XDG_RUNTIME_DIR=/run/user/$(id -u) systemctl --user reload qb-gateway.service
```

`qb login import` copies the tokens into the login's credential file and prints no value; it
refuses to replace a credential file that exists unless given `--force`. The Codex CLI and the
gateway then share one refresh token, which works once: the first refresh by either leaves the
other with a dead token, so stop using the Codex CLI with that account, as qb's warning line
says. `paseka doctor` prints `ok qb` once the gateway is signed in.

## Profiles

`deploy/bootstrap.sh` installs a profile. A fresh install without `--profile` gets `full`; a rerun
takes the profile its record names (root mode its root record, else the account's own
`bootstrap.record`), so it never changes the profile unasked, and `--profile` changes it.

| Profile | Units it enables and starts |
|---|---|
| `full` (default) | the five of `minimal`, `paseka-memory`, `paseka-garden`, `paseka-connectors`, `paseka-uncertain.timer`, `paseka-night.timer` and `paseka-backup.timer`, and the hive it sets up ([Hive](#hive)) with `paseka-hive-mcp` and `paseka-hive-watchdog.timer`; then the backup replication's `paseka-backup-replicate.service`, `paseka-backup-replica-watch.timer` and `paseka-backup-replica-check.timer`, each once what it needs is there |
| `minimal` | `paseka-engine`, `paseka-inbox`, `paseka-tg`, the plugin host `paseka-plugins` and the dashboard `paseka-api`: no memory archive, garden, night gardener or backup |
| `system` | root only, meant for `--sandbox` on a host whose user manager cannot create namespaces (above): the engine's system unit instead of its user unit, beside the other units of `minimal` |

In every profile the plugin host runs with every plugin off. The bot reads which ones are off,
offers them once while it gets to know the owner and again when the owner asks for something one
of them does, and turns one on with its tool `plugin_enable` after the owner's yes; a no, or a
plugin turned off anywhere, is not offered again until it is turned on ([plugins](plugins.md)).
While `hive.toml` exists, every profile also enables the hive's units ([Hive](#hive)).

Profile `full` adds `[memory]`, `[garden]`, `[connectors]` and `[night]` to `paseka.toml`.
`[connectors]` runs the Gmail and Calendar connectors that `deploy/install.sh` put into
`~/.local/share/paseka/connectors` on the google grant's secrets: they read the owner's mail and
calendar into the archive once the dashboard's Settings, Connectors granted google, with no edit of
`paseka.toml`, and until then each run is refused `key_unreadable` naming the secret the stash
lacks ([connectors](connectors.md#the-released-connectors-gmail-and-calendar)). A `paseka.toml`
without `[connectors]` (profile `minimal`, or a file of an older release before a rerun) leaves
`paseka-connectors` off: its runner exits 2 with `paseka-connectors: missing connectors.dir`. The night gardener
(`paseka-night.timer`, ADR-0078, `docs/dev/runbooks/night-gardener.md`) sorts the seedbed and the
archive into the garden's facts every night on route `small`. It spends about 5% of the weekly
limit of the subscriptions behind that route (`night.weekly_share`), or 1 USD while that limit is
not known, as without root mode; `night.max_usd` sets a fixed budget instead. On a subscription
login these USD are only a notional cap. It also installs the garden's embedder model
(ADR-0171): from a release downloaded by tag, its asset `paseka-garden-e5-small.paseka-infer`
(multilingual-e5-small converted for paseka's encoder, about 121 MiB), downloaded only when the
installed model lacks the bytes of the asset's `.sha256` line, or with `--model FILE` that file
after `FILE.sha256` beside it; a file that does not match its line fails the run before any
write. Once the release's `paseka-garden-embed verify` passes it, it goes to
`~/.local/share/paseka/garden/e5-small/model.paseka-infer` and `paseka.toml` gets
`[garden.embedder]`, so the garden searches by meaning as well as by words, and the run says
`the garden searches by meaning and words: ...`. Root mode downloads the asset and hands it to
the account install as `--model FILE`; profile `minimal` downloads no model. A `--release-dir` run
without `--model` keeps an installed model that verifies; without one the garden searches by words
only, and one line says so. In root mode `full` installs the packages `restic`
and `sqlite3` with apt for the backup timer (`restic` is in Ubuntu's `universe` component, which
`add-apt-repository universe` enables). It enables a unit only once what it needs is there; the
units it leaves out go in one line, `left out until what each lacks is there, then rerun
bootstrap.sh: ...`, each with what it lacks, and a rerun after adding it enables the unit. The
connector runner needs the `[connectors]` keys (the template of profile `full` has them) and the hive tools the `[hive_mcp]` keys of
`docs/paseka.example.toml` in `paseka.toml`, the hive watchdog `HIVE_CLI` in
`~/.config/paseka/hive-watchdog.env` (`docs/systemd.md`; profile `full` writes both with the hive),
and the replication `enabled = true` in
`[replication]` of `backup.toml`, its age key and Litestream
([backup and restore](runbooks/backup-restore.md)).

In every profile the owner's turns run on route `main`, compaction on `compact` and the night
gardener on `small`; `paseka.toml` gives each route alias its context window in
`[engine.routes.<alias>]`, of which compaction's threshold is a share. In every profile the agent
has the web tools `web_search` and `web_extract`: `paseka.toml` gets `engine.web_helper` naming
the installed `~/.local/bin/paseka-web`, `engine.web_base_url` Exa's `https://api.exa.ai` and
`engine.web_store` `~/.local/state/paseka/engine/web`, where `web_extract` keeps the full text of a
page it cut. A rerun adds those the file lacks and keeps the values it has. The tools answer once
the owner sends `/secret EXA_API_KEY` ([connectors](connectors.md#the-connector-registry)). On a first install
the run says `first install into <dir>`, prints one `info:` line on the IOPS caps and the engine's
sandbox, and ends naming the CLI by its full path, `the CLI is <home>/.local/bin/paseka: ...`,
which a shell without `~/.local/bin` on `PATH` needs. Before it restarts the engine, it waits up
to 2 minutes while `paseka status` reads a turn of the owner's session running or queued, saying
so, then restarts it all the same; the engine itself lets a running turn end at a stop
([systemd user units](systemd.md), ADR-0170).

## Upgrade

An upgrade is the install again: the root command above (or, as the account, the command without
`--user`) with Enter at each question, or with the same flags. It installs the newest release of
the install's channel, or `--tag <tag>`. It migrates the stores, keeps `paseka.toml`, the token, `hive.toml` and every
state directory, and restarts the units it enabled when anything changed. Upgrades only go
forward; an older release may refuse stores a newer one wrote. Without the bootstrap script,
`deploy/install.sh <release-dir>` from a checkout of the release does the same for the files, and
prints the `systemctl --user` commands to run.

As root, an upgrade also brings qb's config to the release (ADR-0114, amendment of 2026-12-07).
`/etc/qb/qbd.toml` and `~/.config/qb/gateway.toml` are replaced with this release's, filled with
the host's values (the login, the gateway's bearer, the credential, its `token_url` and a
`base_url` line right after its `kind`), when both are as the script wrote them, and never one
without the other. An edited file stays as it
is: when the release changes it, the upgrade writes its own version beside it as `FILE.new`, holds
the other file back, and prints one line to merge `FILE.new` into the file by hand, remove it and
run the install again; that run takes the merge and upgrades the other file. A `qbd.toml` that
does not admit the gateway's bearer is replaced, an edited one kept first as
`qbd.toml.bak.<time>`. The script records the sha256 of each config file it writes, qb's in
`/var/lib/paseka/bootstrap.<account>.sha256` and `paseka.toml`'s in
`~/.config/paseka/bootstrap.sha256`; `sha256sum -c` on either file names what was edited since.
An install of v0.1.0-alpha.9 has no such file yet; its qb files count as untouched while they
have the bytes alpha.9's script wrote. When qbd, the gateway or the account's user manager has to
restart, the upgrade first waits for the owner's running turn as before, then stops the engine,
which finishes or hands back its turns (ADR-0170), restarts qb, and starts the engine again,
also when the run fails after the stop.

### Channels

`--channel stable`, the default, installs the weekly Saturday release, the one GitHub marks latest;
`--channel nightly` installs the newest release of any kind, the nightly builds of `main` included
(ADR-0153, amendment of 2026-12-08). The install keeps its channel in
`~/.config/paseka/bootstrap.channel`, so a rerun without `--channel` stays on it, and
`paseka doctor` prints one `update` line naming a newer release of that channel when one is out.
`--print-tag` prints the tag the command would install and installs nothing. Upgrades never go down: an install newer than its channel's newest release (a nightly
install switched to stable before the next stable release) is refused with one line naming
`--channel nightly` and `--tag`; it stays as it is.

An upgrade starts from v0.1.0-alpha.9 or a later release, whose files every later release keeps
reading (ADR-0173). An install of an earlier pre-release is not supported: remove it with
`--uninstall` and install again.

## Hive

The task hive (`hive-py/`, ADR-0068) ships in every release (ADR-0158): its Python code, its
command `paseka-hive`, `VERSION` with the release's build identity, and the wheel of each pin of
`hive-py/requirements.lock`. `deploy/install.sh` installs it for the account. It needs `python3`
3.12 or newer, which Ubuntu 24.04 has. It needs neither pip nor the `python3-venv` package, and
without a suitable `python3` it skips the hive with one line and installs the rest.

| Path | What |
|---|---|
| `~/.local/share/paseka/hive/releases/<identity>/` | One release's hive: `hive/`, `scripts/`, `texts/`, `config.example.toml`, `bin/paseka-hive` and its own `venv/` |
| `~/.local/share/paseka/hive/current`, `previous` | Links to the release in use and to the one before it; other releases are removed |
| `~/.local/bin/paseka-hive` | Link to `current/bin/paseka-hive`: `paseka-hive <hive.py command>`, `paseka-hive steward ...`, `paseka-hive rotation ...`, `paseka-hive --version`; without `HIVE_CONFIG` it reads `~/.config/paseka/hive.toml` |
| `~/.config/paseka/hive.toml` | The hive's config. Profile `full` writes it once when there is none (below); no install changes it after that. Its `db` key places the store |

(`~/.local/share` is `$XDG_DATA_HOME` and `~/.config` is `$XDG_CONFIG_HOME` when they are set.)

Profile `full` turns the hive on by itself while there is no `hive.toml` (ADR-0114, amendment of
2026-12-08). It writes `hive.toml` from `deploy/hive.toml.in`, with the store and the cards under
`~/.local/state/paseka/hive`, the release's texts in `~/.config/paseka/hive-texts/`, the token of
the hive's tools and its env file in `~/.config/paseka/secrets/`, `hive-watchdog.env`, and
`[engine.mcp.hive]`, `[hive_mcp]` and `hive` among `engine.mcp_servers` in `paseka.toml`. The heads
run Claude Code through `~/.local/bin/claude-hive`. When no Claude Code is there, the run installs
it with its installer, and a failure is one line naming the command to run. The heads reach the
models through the qb gateway's front on `127.0.0.1:18790`, which root mode configures with a
client token in `~/.config/qb/credentials/hive-front.token`: loopback only, never in
`paseka.toml`. The hive's own `migrate` checks the config before it goes in place. A rerun finds
`hive.toml` and writes none of these files again, so edit them in place. Profile `minimal` writes no
hive config. A `hive.toml` written before `deploy/hive.toml.in` had the table `[executors.engine]`
lacks it, and the hive then refuses every long owner turn the engine detaches (ADR-0140): add the
table as `paseka doctor`'s `hive` line prints it and restart `paseka-hive.service`.

To turn the hive on by hand, write `~/.config/paseka/hive.toml` from
`~/.local/share/paseka/hive/current/config.example.toml`: every deployment key there has a synthetic
value to replace, and `hive-py/AGENTS.md` ("Config") lists them. Then run the bootstrap command
again. While `hive.toml` exists it enables and starts the dispatcher `paseka-hive.service` and the
timers of the daily steward `paseka-hive-steward.timer` (07:30 host time) and of the worktree
rotation `paseka-hive-rotation.timer` (every 4 hours from 07:10). With `install.sh` alone:

```sh
systemctl --user daemon-reload
systemctl --user enable --now paseka-hive.service paseka-hive-steward.timer paseka-hive-rotation.timer
paseka-hive board
```

On an upgrade, `install.sh` stages the new release's hive and venv before it writes any binary,
and runs that release's `paseka-hive migrate` on `hive.toml`. The migrate checks the config with
the new code, makes the store when there is none and otherwise checks that it holds the new
release's schema. The store changes only additively, so the dispatcher still running keeps working on
it until its restart. A store made before v0.1.0-alpha.9 is refused naming the file: run
v0.1.0-alpha.9's `paseka-hive migrate` on it first, or remove it to start a new store. A refused
config or store fails the install with one `install.sh: hive: ...` line before any file in use
changes. Then it points `current` at the new release and `previous` at the old one, and removes
each other release unless a live process still runs from it. The bootstrap script takes that switch
as a change and only then restarts the enabled services, so the dispatcher `paseka-hive.service`
starts from the new `current` and the hive's tools `paseka-hive-mcp.service` from the installed
binary. The timers of the steward and the rotation are not restarted: each start of their services
runs `~/.local/bin/paseka-hive`, which resolves through `current`, and a run under way at the switch
ends on the old release, kept as `previous`. A head ends on the release it started from.
`paseka doctor`'s `hive` line says which release is current; while `paseka-hive.service` still
runs another release, or `paseka-hive-mcp.service` a binary no longer installed, an `ok rollout`
line names the unit, its release, the current one and the `systemctl --user restart` to run. Clients of the hive name the command, not a path into a release:
`hive_command = "<home>/.local/bin/paseka-hive"` of `[hive_mcp]` in `paseka.toml`, `HIVE_CLI=<home>/.local/bin/paseka-hive` in
`~/.config/paseka/hive-watchdog.env`, and `card_show_command = "<home>/.local/bin/paseka-hive show"` in `hive.toml`.

### Head isolation

Every head of the hive runs isolated while `enabled` under `[head_isolation]` of `hive.toml` is true, the
default. It runs with no_new_privs, so it cannot `sudo` or gain root through any setuid program; a head that
needs root reports the command as a blocker. It also runs under a Landlock ruleset that refuses listing the
cards directory (`workspaces` of `hive.toml`): a head lists its own card's directory and the directories
outside the cards directory, and reads another card's file only by its exact path. The ruleset is made when
the head starts, so a head cannot list the directories above the cards directory (such as
`~/.local/state/paseka/hive`), nor a directory created beside one of them after its start.

A card whose heads need root is made privileged when it is created: `paseka-hive create --privileged ...`
by the owner, or `privileged: true` in the secretary's `hive_create`. Its heads run without isolation, the
board labels the card, and each start of its head is a `privileged_head` event of the card. Nothing else
gives a head `sudo`.

`paseka-hive tick` and `daemon`, so `paseka-hive.service`, refuse to start with one line naming the cause
when the kernel has no Landlock or does not enable it. Landlock needs Linux 5.13 or later with `landlock`
among the security modules of `/sys/kernel/security/lsm`, as on Ubuntu 24.04. Enable it, or set
`enabled = false` to run every head without isolation.
