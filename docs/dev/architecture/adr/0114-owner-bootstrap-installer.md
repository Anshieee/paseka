# ADR-0114: One command installs paseka for the owner's account, and `engine.bot_name` names the bot

Status: accepted
Date: 2026-11-29
Affects: deploy/bootstrap.sh, deploy/bootstrap.ru.txt, deploy/paseka.toml.in, deploy/hive.toml.in, deploy/claude-hive.in, deploy/qb, ci/bootstrap_run.py, .github/workflows/ci.yml, README.md, crates/engine, crates/contracts, contract:C9
Amended by: the amendment of 2026-12-06 below (outside a checkout the script runs the `bootstrap.sh` of the release it installs); the amendment of 2026-12-07 below (a rerun replaces qb's config while it is as the script wrote it, and restarts qb around a drained engine); the amendment of 2026-12-08 below (profile full sets the hive up, its heads on Claude Code through the gateway's loopback front); the second amendment of 2026-12-08 below (the release channels stable and nightly, `--print-tag`, no install below the installed release); the amendment of 2026-12-17 below (the sign-in's lines in Russian, `--qb-code-file` warns and exits 0); the amendment of 2026-12-24 below (the steps run the latest version of a model family, a model id is a pin).
Amended by: ADR-0171 (sections 1 and 2: profile full installs the garden's model and turns the
embedder on), ADR-0117 (`--profile system` installs no sandbox without `--sandbox`), ADR-0153 (the
release channels), ADR-0173 (the compatibility baseline and no downgrades).

Builds on ADR-0042 section 10 (the release and `deploy/install.sh`), ADR-0112 (the GitHub
release assets), ADR-0069 and ADR-0111 (the engine's system unit and `install.sh --system`) and
ADR-0038 section 1 (qb on a host only from the pinned release artifact, never downgraded).

## Context

- An owner install is today the manual steps of runbook `mvp-pilot-cutover.md` parts 1.3 and 1.4:
  download, two checksum checks, `install.sh --verify`, `install.sh`, a hand-edited `paseka.toml`
  and token file, then `systemctl --user`.
- The release holds the binaries only; `install.sh`, the units and any template live in the
  repository.
- The engine reaches models only through the qb gateway at `qb.socket` and its route
  `engine.default_route`; runbook `engine-live-smoke.md` steps 1 to 4 set qb up by hand from qb's
  docs at the pin (`README.md` "Install as a service", `docs/config.md`).
- No C9 key names the assistant. The reference agent has no such setting either: its name lives
  in SOUL.md, which the owner writes.

## Decision

### 1. `deploy/bootstrap.sh`

A POSIX sh script for the owner's account, run as that account (or as root, section 2), from a
checkout or read from a pipe (`curl -fsSL .../deploy/bootstrap.sh | sh`). Its whole body is one
function called on the last line, so a truncated download runs nothing.

- Release: `--tag TAG`, else the newest release of the install's channel, `stable` (the release
  GitHub marks latest) or `nightly` (the second amendment of 2026-12-08 below); none is one error
  line naming `--release-dir`. The archive must match its
  `.sha256` line before it is unpacked into a temporary directory. `--release-dir DIR` takes an
  unpacked release directory instead. `install.sh --verify` checks `SHA256SUMS` before anything is
  written; `install.sh` then installs. The script copies none of `install.sh`'s logic.
- Its own files: `install.sh`, `deploy/systemd/` and `deploy/paseka.toml.in` come from the script's
  directory when `$0` names a readable file `bootstrap.sh` beside them, else from GitHub's source
  archive of TAG, which is fetched over HTTPS like the script itself. A shell reading the script
  from a pipe has its own name in `$0`, so a current directory holding such files is never used.
  `--release-dir` without a checkout is refused.
- Answers: language, bot token, owner id, bot name, each with a flag. Prompts and answers go
  through `/dev/tty`; the token is read without echo and never printed. The language is asked first,
  its default `engine.language` of the current `paseka.toml`, else `ru` for a `LANG` starting `ru`
  and `en` otherwise; it picks the default name (a Russian diminutive of "bot" for `ru`, `Buzz` for `en`) and the text of
  a SOUL.md the script writes only when none exists. A rerun keeps the current language, token, id
  and name by default, also without a terminal.
- Files: `paseka.toml` from the one template `deploy/paseka.toml.in`, with the paths of
  `$XDG_STATE_HOME/paseka` and `$XDG_RUNTIME_DIR/paseka` of ADR-0042 section 3 and runbook part
  1.4's key set, and `telegram.token` beside it, both mode 0600. A rerun starts from the current
  `paseka.toml`: it keeps every line, so every section, key, value and comment the owner wrote,
  replaces only the lines of the keys of the answers (`engine.bot_name`, `engine.language`,
  `engine.owner_session`, `telegram.owner_ids`, `telegram.token_file`) and adds the template's keys the file lacks to
  their tables. A table of the template written as a dotted key, an inline table or an array of
  tables, which an added key would duplicate, is refused before any write with one line naming
  them. A `paseka.toml` of other bytes is kept as `paseka.toml.bak.<UTC time>` before it is
  replaced.
- Profiles: `minimal` (`paseka-engine`, `paseka-inbox`, `paseka-tg`; the default, or the profile of
  the previous run) and `full` (every user unit `install.sh` installs, the timer-run services
  through their timers; the template's `#full` lines add `[memory]` and `[garden]`). The script
  enables and starts the units of the profile, restarts the enabled ones when a binary, a unit,
  `paseka.toml` or the token changed, and disables those of the other profile. A run that changes
  nothing calls no `systemctl` and says so. Profile `full` counts a unit among its units only once
  what it needs at start is there: `paseka-backup.timer` `restic` and `sqlite3` (ADR-0115 section
  2) on `PATH`; `paseka-connectors.service` the keys `paseka-connectors serve` requires
  (`connectors.dir`, `enabled`, `log`, `state`, `run_dir` and `memory.socket`) and
  `paseka-hive-mcp.service` those of `[hive_mcp]` (`listen`, `token_file`, `hive_command`,
  `hive_config`) in `paseka.toml`; `paseka-night.timer` a `[night]` table there, where the owner
  sets the night's route, budget and prices; `paseka-hive-watchdog.timer` `HIVE_CLI` in the
  `hive-watchdog.env` beside `paseka.toml` its unit reads. The template writes none of these
  but the full profile's `[memory]` and `[garden]`, so a fresh install leaves those four units out.
  A unit left out is neither enabled nor recorded (an enabled one is disabled), and one line names
  it and what it lacks: the missing commands and `sudo apt-get install` of them, the keys, the
  table or the file. Every other unit of the profile is enabled; the first run that finds what a
  unit needs enables it.
- `--system-engine`, once root installed the engine's system unit (section 2), leaves
  `paseka-engine.service` out of the profile's units, disabling it when it was enabled, and
  installs the user drop-ins of runbook part 6.3: `user-engine-off.conf` as
  `paseka-engine.service.d/90-system-unit.conf` and `client-no-userns.conf` as
  `<unit>.service.d/90-system-engine.conf` of `paseka-inbox`, `paseka-tg`, `paseka-memory`,
  `paseka-garden`, `paseka-night` and `paseka-uncertain`. A rerun keeps it. Without the system
  unit it is refused.
- `bootstrap.record` beside `paseka.toml` keeps the profile, the engine mode, the units the script
  enabled, and the unit files `install.sh` reported as `installed` (new, not `replaced` or
  `unchanged`) and the drop-ins it installed new. `--uninstall` disables and stops those units,
  removes those unit files and drop-ins (and a drop-in directory left empty), the binaries the
  install record names and both records, and keeps `paseka.toml`, the token file and the state
  directory. A slice that was on the host before stays.
- Run as the account, `--user`, `--profile system`, `--deny` and `--owner-full-access` are refused
  with one line naming the need for root.

### 2. Root mode

Run as root (`curl ... | sudo sh -s -- --user NAME`), the same script sets up the account and runs
the account install of section 1 as that account. Root without `--user` is refused with one line;
nothing installs into root's home.

- The account: `useradd --create-home --user-group` when NAME does not exist, else the existing
  one (not uid 0). Its linger is turned on unless `/var/lib/systemd/linger/NAME` exists, and
  `systemctl start user@<uid>.service` waits for its manager.
- The answers are asked by root, with the account's current `paseka.toml` and token file as the
  defaults, before anything but the backup packages below is written. A symbolic link or an entry of another owner than NAME
  among `~/.config`, `~/.config/paseka`, `paseka.toml` and `telegram.token` is refused with one
  line before any write, so root follows no link the account planted. The release, `deploy/` and the token go into a temporary
  directory owned by NAME; root runs nothing from it, so the account cannot change what root
  executes. `install.sh --verify` and then `bootstrap.sh` of that copy run as NAME through
  `runuser` with only `HOME`, `USER`, `LOGNAME`, `SHELL`, `PATH`, `LANG` and
  `XDG_RUNTIME_DIR=/run/user/<uid>`, the answers as flags and the token by `--token-file`: the
  token is on no command line, in no environment and in no output. Every file the account install
  writes is NAME's.
- Profile `full` installs the backup's tools first: after the check of NAME's files and before the
  answers, `apt-get update` and `apt-get install -y --no-install-recommends` with
  `DEBIAN_FRONTEND=noninteractive` of exactly the packages among `restic` and `sqlite3` whose
  command is not on `PATH`; with both there it calls no package manager. A failed call, no
  `apt-get` or a command still missing after the install is refused with one line naming the step
  `packages`, before any unit is enabled. When apt cannot locate a package or has no installation
  candidate for it, as on an Ubuntu without the `universe` component that holds `restic`, that line
  also names `universe` and `add-apt-repository universe`, then a rerun.
- Profiles `minimal` and `full` are the account's. Profile `system` (runbook part 6.1 case (b), for
  example Ubuntu 24.04) first runs `install.sh --system NAME --params FILE [--owner-full-access]`
  under umask 022, FILE written into the temporary directory from the `--deny PATH` flags
  (`PASEKA_HOST_DENY`) and nothing else, so drop-in 10 only with `--deny`, 30 never, 40 only with
  `--owner-full-access`; then `systemctl daemon-reload` when a file changed, the account install
  with `--profile minimal --system-engine`, and as root `systemctl enable --now
  paseka-engine.service` the first time, or on a change of the system files or of the account
  install the proxy's stop and the restart of `paseka-qb-proxy.socket` and the engine.
- `/var/lib/paseka/bootstrap.NAME.record` (0600) keeps the profile, whether the script turned
  linger on, and the system files and the drop-in directory `install.sh --system` installed new; a
  rerun keeps what it holds. A rerun without `--profile` takes the recorded one; leaving `system`
  for another profile is refused, naming `--uninstall`. `bootstrap.NAME.sh` beside it is the copy
  of the script that installed, which runs the account uninstall.
- `--uninstall` with `--user NAME`: disables and stops the recorded system units, removes the
  recorded files and the drop-in directory when it is empty, disables NAME's gateway and removes
  its recorded files as NAME, runs `bootstrap.NAME.sh --uninstall` as NAME in its manager, stops
  and removes the recorded qbd units and `qbd.toml` (`/etc/qb` when empty), deletes the group or
  the membership it made and the qb binary it installed new, turns linger off only when the record
  says the script turned it on, and removes the record and the copy. It never removes the account,
  its home, `paseka.toml`, the token, the state or the qb credentials, a qb binary or qbd that were
  there before, and names what it keeps. Without the record it says there is nothing to uninstall
  and changes nothing.
- qb for one owner with one Claude subscription, before the account install, in qb's documented
  formats at the pin of `ecosystem.lock` (read beside `deploy/`, so a checkout or the tag's source
  archive):
  - `/usr/local/bin/qb`: kept, and named with its version, when its `qb --version` is the pin's or
    higher; else the pin's artifact, whose sha256 must match `ecosystem.lock` before anything is
    written. `--github` also moves the artifact's and qb's source archive's `https://github.com`.
  - Before any write a `/etc/qb/qbd.toml` this script did not write is refused with one line: it
    sets qbd up only where there is none. Other qbd clients are not handled.
  - The group `qb-clients` and NAME in it, before linger starts NAME's manager; a manager that
    already runs is restarted so the gateway has the group.
  - qbd: `qbd.socket` and `qbd.service` from qb's source archive at the pinned commit, unchanged,
    and `/etc/qb/qbd.toml` (0644) from `deploy/qb/qbd.toml.in`: journal off, one vendor
    `anthropic` with the windows `five_hour` and `seven_day`, one login `anthropic-1`, the role
    `paseka` whose ladder names it, and the client `gateway` by `bearer_sha256`, because
    `qbd.service` runs with `PrivateUsers=yes`. A rerun keeps that file unless it does not admit
    the gateway's bearer (amended 2026-12-07: a rerun replaces it with the release's while it is
    as the script wrote it, see the amendment below). Then `systemctl enable --now qbd.socket`, or
    `try-restart qbd.service` on a change. Amended 2026-12-06: the role's ladder has two steps, `claude-sonnet-5-5` at
    difficulty 0 and `claude-opus-5-5` at difficulty 1, and no route runs below Sonnet (owner
    decision 2026-12-06); a step whose model is unavailable on the login falls to the other.
    Amended 2026-12-24: the two steps run the latest Sonnet and Opus (the amendment of that date
    below), and the front keeps the 5.5 names of its clients as names of the same routes.
  - As NAME, so root writes through no link in the home: `~/.config/qb`, its `credentials/` and its
    `usage/` (0700), the qbd bearer `credentials/qbd-bearer` (32 random bytes in hex, 0600) made once,
    and `~/.config/qb/gateway.toml` (0600) from `deploy/qb/gateway.toml.in` when there is none
    (amended 2026-12-07: and on a rerun while it is as the script wrote it):
    the gateway's socket `/run/user/<uid>/qb-gateway/gateway.sock`, which `qb.socket` of
    `paseka.toml` names, `qbd_bearer_file`, the `oauth_anthropic` login with
    `credentials/anthropic-1.json` and, with `--qb-token-url URL`, its `token_url`, and the routes
    `main`, `compact` and `small` on the role's step 1 (amended 2026-12-06: `main` on step 1,
    `compact` and `small` on step 0), and for both providers the usage ledger, `[usage]` with
    `file` in `usage/` and `keep_days = 90`, which `GET /v1/model/usage` sums. The directory is
    made before the gateway starts on the file, a rerun keeps it, and the uninstall removes it.
    The gateway admits its own uid without a `[[clients]]` entry, and the engine, its user unit or the system unit with its proxy, runs as NAME, so the
    file has none. qb's user unit `qb-gateway.service`, unchanged, and the drop-in
    `qb-gateway.service.d/10-paseka-qb.conf` from `deploy/qb/qb-gateway.conf`, which runs
    `/usr/local/bin/qb`, enabled and started, or restarted on a change; a unit this script did not
    install is kept as it is.
  - Last, with a terminal and no credential file, `qb login --config <gateway.toml> anthropic-1` as
    NAME, its URL and the paste on `/dev/tty` with echo off, then `systemctl --user
    try-reload-or-restart qb-gateway.service`. With a credential file it says the login is
    skipped. Amended 2026-11-30: without a terminal, or when `qb login` exits non-zero (the paste
    skipped or wrong), it prints one line that the model is not signed in and the engine's turns
    fail until it is, with the command to run as root later: `runuser -u NAME` with
    `XDG_RUNTIME_DIR=/run/user/<uid>` set, as `su - NAME` leaves it unset, running `qb login` and
    then `systemctl --user reload qb-gateway.service`, between `stty -echo` and `stty echo`. The
    install then goes on and ends with its summary line and exit 0. No output or record holds the
    code, a token or the bearer. Amended 2026-12-06, so that an agent can drive the whole install
    over ssh and the owner only opens a URL and hands back a code: without a terminal the script
    first starts `qb login` as NAME with `systemd-run` in the transient unit
    `paseka-qb-login-NAME.service` (`RuntimeMaxSec` 30 minutes), whose root shell opens the FIFO
    `/run/paseka-qb-login.NAME/in` read-write as qb's input, so neither end blocks, and writes qb's
    output and exit status beside it in that 0700 directory. Its line that the model is not signed
    in then names the command that finishes the sign-in, `sh /var/lib/paseka/bootstrap.NAME.sh
    --user NAME --qb-code-file -`, and the authorize URL follows on a line of its own; a rerun
    stops a waiting login and starts a new one. `--qb-code-file FILE` (`-` for its input), with
    `--user` and no other flag, writes the code's first line to the FIFO, waits up to 60 s for qb
    to end, removes the directory and, on exit 0, reloads NAME's gateway; it prints qb's lines
    after the URL and exits 1 with them otherwise. Only when the unit does not start or prints no
    URL within 20 s does the run print the root command above. qb itself is not changed (hard
    rule 4): its `login` already reads the paste from any input. `--uninstall` stops a waiting
    login. Amended 2026-12-17, so that a failed sign-in by code ends as the terminal's does:
    an unreadable file or an empty code, no waiting login, no end within 60 s or a
    non-zero `qb login` print one `warning:` line with the root command to run next (the same
    `--qb-code-file` command, or the install again for a new URL) and exit 0; a missing account
    and a failed reload still exit 1. For language `ru` the lines the owner acts on in this step
    (the paste instruction, which says the install waits and an empty line skips, the warnings,
    every `--qb-code-file` line and the summary line) come from `deploy/bootstrap.ru.txt`, the
    locale file beside the script; the root record keeps it beside its copy as
    `bootstrap.NAME.ru.txt`, removed with the copy, and `--qb-code-file` takes NAME's
    `engine.language`. The output without a terminal points to the headless sign-in of
    `docs/install.md` (`claude setup-token`, then `qb login import --from claude-code`). Provider
    chatgpt's lines of this step, each under its own locale key, name the ChatGPT account and the
    full address of the localhost page the browser fails to load where claude's name the Claude
    account and `code#state`, its headless pointer names the import of the Codex CLI's
    `auth.json` (`qb login import --from codex`), and before its sign-in one `warning:` line says
    that qb signs in as the vendor's own CLI client, which the vendor's terms may not allow for
    other software, and that the owner decides; `--qb-code-file` takes the recorded provider.
  - The account install sets `api.qbd_bearer_file` of `paseka.toml` to
    `~/.config/qb/credentials/qbd-bearer` when that file is there and the key is not, so the
    installer's one bearer also reads qbd's `GET /v1/state` for the account's own programs, the
    dashboard and the night. Without the file, as in an install without root mode, it writes no
    key: a key naming a missing file is an error on the dashboard's page of models. It leaves
    `api.qbd_socket` out, whose default is the socket of `qbd.socket`.
  - The template's `[night]` has no `max_usd`, so a new install's night spends
    `night.weekly_share` of the weekly limit of its route's subscriptions, read with
    `api.qbd_bearer_file` and the gateway's usage ledger, and 1 USD while no limit is known
    (ADR-0078 section 6); a rerun keeps the `max_usd` a `paseka.toml` has.
  - The root record keeps the qb binary, the group, the membership, `/etc/qb`, qbd's files and
    NAME's gateway files the script made new.

### 3. `engine.bot_name` and `engine.language`

C9 0.20.0 adds the string key `engine.bot_name` (environment `PASEKA_ENGINE_BOT_NAME`). When it
is set, the stable tier of the system prompt carries the line `Your name is <name>.` right after
SOUL.md; unset, the prompt is byte for byte what it was. This is a deviation from the reference
agent's system prompt (`agent/system_prompt.py`, `build_system_prompt_parts`), which has no name
setting: the installer asks for the name and the owner renames the bot in `paseka.toml` without
editing SOUL.md.

C9 0.22.0 adds the string key `engine.language`, `ru` or `en`, the installer's language, which
`deploy/bootstrap.sh` writes. It is optional and additive: unset, it is `en`, so a `paseka.toml`
written before it loads unchanged. `Config::language` of `paseka-contracts` gives it to the
binaries that answer fixed texts of their own; another value is a config error naming the key, its
line and the two values, never the value.

### 4. Test

`ci/bootstrap_run.py`, stdlib, with a loopback HTTP server standing for GitHub and its API (base
URLs by `--github`/`--github-api` or `PASEKA_GITHUB`/`PASEKA_GITHUB_API`) and no terminal. Mode
`account` runs in job `release` on that job's release directory: `systemctl` records its calls
and HOME is a scratch directory. Mode `root` runs in job `systemd-units` through `sudo` with the
real managers, the pinned qb artifact and qb's source archive downloaded and checked as job
`qb-contract` does, a fake OAuth token endpoint on loopback port 443 as the login's `token_url`,
and a fake Bot API in the `telegram.base_url` of the throwaway account the test creates. The `qb
login` of profile `minimal` runs on a pseudo-terminal that types a scripted paste.

## Consequences

- The README's install section starts with the one command; runbook part 1.3 stays the manual path.
- The script fetches its own files from the tag's source archive, which no checksum of the release
  covers; the trust is the same HTTPS fetch as the script's.
- `default_route` and `engine.compression.route` are `main` and `qb.socket` is
  `$XDG_RUNTIME_DIR/qb-gateway/gateway.sock`, which root mode provides; an account install without
  that socket prints one line naming root mode. Account mode installs no qb. Amended 2026-12-06:
  `engine.compression.route` is `compact`, the code's default, on the role's cheaper step.
- The gateway answers `health` before `qb login`, so `paseka doctor`'s `qb` line was green before the
  sign-in; the engine's turns fail until the credential exists. Amended 2026-11-29: the `qb` check
  also asks C4G `GET /v1/model/routes` for the routes the turns run on and fails, naming `qb login`,
  on an unknown or `unavailable` one. qb 0.2.0 reads a login without a credential `ready` until the
  first turn, when qbd marks it `auth_dead`; from then on the line is a `FAIL`
  (`ci/bootstrap_run.py` root mode checks it). Amended again by ADR-0121: before that first turn
  the check also finds the login's credential path in the gateway config this script writes and
  fails, saying the model is not connected and naming `qb login`, when no login of a turn route has
  its file, so a fresh install before `qb login` is a `FAIL` too (`ci/bootstrap_run.py` root mode
  checks it with no turn sent).
- qb's units come from its source archive at the pinned commit, which no checksum of
  `ecosystem.lock` covers; the trust is the same HTTPS fetch as the script's own files.
- In root mode from a pipe, the account install and its uninstall run the `bootstrap.sh` of the
  tag's source archive, so a tag's release installs with that tag's script.
- Profile `system` holds one account per host: the system unit's name is fixed.

## Amendment 2026-12-06: outside a checkout the script runs the release's own `bootstrap.sh`

The install command pipes `deploy/bootstrap.sh` from `main`, which runs ahead of the newest
release: until now that newer script drove the release's binaries with its own steps, flags and
records, and only `install.sh`, the units and the templates came from the tag's source archive.
Since v0.1.0-alpha.9 has users, a change on `main` must not change how a published release
installs.

- `main()` first calls `released_bootstrap`. The script runs itself when `$0` is the
  `bootstrap.sh` of a checkout or of an unpacked source archive (the test of section 1), when
  `PASEKA_BOOTSTRAP_RELEASED=1` is set, with `--release-dir`, and when a readable file `*.sh` runs
  `--uninstall` or `--qb-code-file`, which install no release: the root record's copy
  `bootstrap.NAME.sh` runs both, as NAME under `env -i` and as root under `sudo`, which drop
  `PASEKA_*`.
- Otherwise it takes `--tag`, else the newest release of the channel as section 1 does, unpacks the
  tag's source archive as section 1 does into a temporary directory, prints `running bootstrap.sh
  of TAG` and runs that `deploy/bootstrap.sh` with `PASEKA_BOOTSTRAP_RELEASED=1` and its own
  arguments, `--tag TAG` first in an install that names none (`--uninstall` and `--qb-code-file`
  refuse `--tag`). Read from a pipe, the child's input is `/dev/null`; run from a file, it keeps
  the caller's. It is run, not exec'd: the script then removes the directory and exits with the
  child's status. `--github`, `--github-api` and their variables apply as in the flag loop.
- The release's script finds its own directory a checkout, so it fetches no second source
  archive, and with `--tag` it fetches no releases list: a run fetches what it fetched before
  (releases list, source archive, the asset and its `.sha256`, the model asset in profile full).
  v0.1.0-alpha.9's script accepts `--tag` and installs as it did when piped itself.
- The call sits in `main()`, so a truncated download still runs nothing.
- Section 4: `ci/bootstrap_run.py` serves a source archive whose `bootstrap.sh` is a stub that
  prints its arguments, the variable and its input, then exits 7, and checks the piped and the
  downloaded runs, the passed status, the removed directory and the fetches, and that the
  checkout's script and a copy `*.sh` running `--uninstall` resolve nothing.

## Amendment 2026-12-07: a rerun replaces qb's config while it is as the script wrote it, and restarts qb around a drained engine

Since v0.1.0-alpha.9 is the compatibility baseline (ADR-0173) and the install command runs the
release's own script (amendment of 2026-12-06), a rerun is the upgrade. Root mode had two gaps:

- A rerun kept an existing `gateway.toml`, and `qbd.toml` unless its bearer changed, so a change
  of `deploy/qb/*.toml.in` after alpha.9 never reached an alpha.9 install.
- A rerun restarted `qbd.service`, the account's `qb-gateway.service` or its `user@<uid>.service`
  while the engine ran (ADR-0170's follow-up). A restart of qbd or of the gateway cuts the running
  turn's model call. The gateway's restart also makes its runtime directory anew, so an engine
  that runs on, a sandboxed one above all, keeps reaching for a socket that is gone until it is
  restarted.

### 1. The sums files

- Root mode keeps `/var/lib/paseka/bootstrap.NAME.sha256` and the account install keeps
  `bootstrap.sha256` beside `bootstrap.record`, both 0600, in `sha256sum`'s format: one line per
  file the script wrote, with the sha256 of the bytes it wrote. They hold `gateway.toml`,
  `qbd.toml` and a `FILE.new` it offered (section 2), and `paseka.toml` each time the script
  writes it. A line for a path this script does not know is kept for the release that wrote it.
  `sha256sum -c` of the file names the files changed since.
- The records keep only the lines of v0.1.0-alpha.9, the compatibility baseline (ADR-0173), whose
  record readers refuse any other line. The sums go in a file of their own, so the records keep
  the baseline's format and need no migration. Both uninstalls remove the sums file; root's also
  removes each `FILE.new` it names.

### 2. qb's config pair

- Each root run fills this release's `qb/gateway.toml.in` and `qb/qbd.toml.in` with the host's
  values: the login, the sha256 of the gateway's bearer, the account's runtime and credential
  paths, and the login's `token_url`, that of `--qb-token-url` or else the current
  `gateway.toml`'s. A `base_url` line of the current `gateway.toml` right after the login's `kind`
  line is a host value too and goes into the new file at the same place: a host whose login
  reaches the vendor through another endpoint, as the job `upgrade` points it at its fake vendor,
  keeps it.
- A file there is untouched when its sha256 is the one the sums file holds for it. Without a line,
  as on an alpha.9 install, which records no sums, it is untouched when it has the bytes of
  v0.1.0-alpha.9's template filled the same way, with the bearer's sha256 read from that
  `qbd.toml`. `deploy/qb/v0.1.0-alpha.9/` holds that release's two templates as
  `git show v0.1.0-alpha.9:deploy/qb/<file>` prints them, and job `release` checks that they
  still do. It is the one older rendering kept: the installs of later releases have sums.
- Untouched files are replaced with this release's, both or neither: `qbd.toml`'s role ladder
  and `gateway.toml`'s routes name the same role and steps.
- An edited file whose template this release changes stays. The run writes this release's file
  beside it as `FILE.new`, of the same owner and mode, and prints one line: merge it by hand,
  remove it and run the install again. The other file stays as it is meanwhile, with a line saying
  so. The next run that finds `FILE.new` gone takes the file as merged with it: its sha256 becomes
  the base the file was written from, the other file is upgraded when untouched, and qb restarts
  to read both.
- An edited file whose template this release does not change stays, with a line, and holds back
  nothing. A `gateway.toml` the script did not write stays outside the pair, as before.
- A `qbd.toml` that does not admit the gateway's bearer is replaced in any case, as before; an
  edited one is kept first as `qbd.toml.bak.<UTC time>`.
- The routes stay as they were: `main` on the Opus step, `compact` and `small` on the Sonnet
  step, and no route below Sonnet (owner decision 2026-12-06). Job `release` fails
  on a template under `deploy/qb` that names a Haiku model.
- The provider picks the pair's templates: `qb/` for claude, `qb/chatgpt/` for chatgpt. The
  ChatGPT pair has the vendor `openai` with the windows of `anthropic`, the login `chatgpt-1` of
  kind `chatgpt_oauth`, the role's step 0 on `gpt-6-luna` with effort `medium` and step 1 on
  `gpt-6-sol` with effort `low`, the routes `main`, `compact` and `small` only, no `[fronts]`
  and no `hive-front.token`. Profile full of provider chatgpt sets no hive up. v0.1.0-alpha.9 installed only claude, so the baseline has no ChatGPT pair.
- The templates' header comments said that a rerun keeps the file. They now describe the upgrade,
  so the first upgrade from alpha.9 replaces an untouched pair once.

### 3. Restart order

- Before the first restart in a run of `qbd.service` (only while it runs: `try-restart` leaves a
  qbd that socket activation has not started yet as it is), of the account's `qb-gateway.service`
  or of its `user@<uid>.service`, the script stops the running engine: the system unit, else the
  account's user unit.
- It first waits for the owner's turn as before (up to 120 s while `paseka status` reads one
  running or queued), then runs `systemctl stop`, which drains the engine (ADR-0170): no turn
  starts, a running turn ends within its bound, and a queued one is handed back to the channel,
  which holds it until the engine is back.
- Then qb restarts. A restarted manager starts the gateway from this run's files, so the gateway
  is then not restarted a second time.
- The engine starts again after the account install and, in profile `system`, the system unit's
  step, unless one of them started it already. A run that fails after the stop starts the engine
  again on its way out.
- The output says so, and the root summary's systemctl calls name the stop and the start. This
  closes ADR-0170's follow-up for the bootstrap; `deploy/install.sh` restarts no qb.

### 4. Test

- `ci/bootstrap_run.py account` (job `release`) checks:
  - the two baseline templates against `git show`;
  - that no template under `deploy/qb` names a Haiku model;
  - the account's record in alpha.9's lines, and `bootstrap.sha256` with `paseka.toml`'s sha256.
- Mode `root` (job `systemd-units`) starts from an alpha.9-shaped install: the baseline templates
  with the host's values, records in alpha.9's lines and no sums file. On it, the script of a
  later release (this `deploy/` with one more line in each qb template):
  - replaces both files, keeps the `token_url`, a login's `base_url` the test put in, the
    bearer and the credential, and records the sums;
  - stops the engine before qbd and the gateway go down and starts it once they are up, by the
    units' monotonic timestamps.
- On the same install, after that:
  - an owner's edit of `gateway.toml` is kept with the `.new` line, `qbd.toml` is kept, and qb
    does not restart;
  - once the owner removed `.new`, the merge is taken and `qbd.toml` upgraded;
  - with the edit undone, this checkout's script upgrades both files by their recorded sums
    alone.
- Job `upgrade` (`ci/upgrade_run.py`, ADR-0173) installs the real v0.1.0-alpha.9 as root, signs
  qb in with a login `base_url` at its fake vendor, writes data, then reruns this checkout's
  script. Besides the sign-in it checks that:
  - both qb files, which were alpha.9's templates filled for the host, are this checkout's
    templates filled the same way, with the `token_url` and the `base_url`;
  - the root sums file holds their sha256, and the account's holds `paseka.toml`'s when the
    upgrade rewrote it;
  - when qb restarted, the engine stopped before qbd or the gateway went down and started once
    they were up, by the units' monotonic timestamps.

### Consequences

- The upgrade from alpha.9 replaces an untouched qb config and restarts qb once, around the
  engine's drain. The engine restarts on that upgrade anyway, for its new binary.
- Upgrades only go forward; an older release may refuse stores a newer one wrote. Nothing here
  makes an install of an older release read the sums files.

## Amendment 2026-12-08: profile full sets the hive up, its heads on Claude Code through the gateway's loopback front

### Context

The hive shipped in every release (ADR-0158), but profile full left it off until the owner wrote
`hive.toml`, the hive's texts, the token of `paseka-hive-mcp` and the env file the engine sends it,
`[engine.mcp.hive]` and `[hive_mcp]` in `paseka.toml`, `hive-watchdog.env`, a gateway route and
front for the heads and a Claude Code that reaches it. The owner does not log in to the server
(owner's policy), so profile full must do all of it.

### Decision

1. **Account install, profile full, while there is no `hive.toml`** (and the release ships the hive
   and `python3` 3.12 or newer is on `PATH`, which `install.sh` needs for it). `paseka.toml` gets
   `[engine.mcp.hive]` and `[hive_mcp]` (the `#hive` lines of `paseka.toml.in`) and `hive` in
   `engine.mcp_servers`, which that one run takes from the template like an answer, appended to
   the current list. After `install.sh` it writes, each only when absent:
   - the hive's state directories under `~/.local/state/paseka/hive`, where the hive's units may
     write;
   - the release's `hive-py/texts/*.sample` without their SAMPLE line in
     `~/.config/paseka/hive-texts/`;
   - `secrets/hive-mcp.token` (64 random hex characters, 0600) and `secrets/hive-mcp.env`
     (`Authorization=Bearer <token>`);
   - an empty `hive-scripts.env`, and `hive-watchdog.env` with `HIVE_CLI` and `HIVE_CONFIG`;
   - Claude Code, through its installer (`PASEKA_CLAUDE_INSTALLER`, default
     `https://claude.ai/install.sh`) when neither `~/.local/bin/claude` nor a `claude` on `PATH`
     is there. A failure is one line and the install goes on; a later run retries while the
     recorded wrapper finds no Claude Code;
   - `~/.local/bin/claude-hive` from `deploy/claude-hive.in`, recorded like the unit files: Claude
     Code with `ANTHROPIC_BASE_URL=http://127.0.0.1:18790` and the token of the front (below);
   - last, `hive.toml` from `deploy/hive.toml.in`: put in place only after the hive's own
     `migrate` has accepted it as a staged file beside it and made its store, so a refused
     template fails the run with nothing half-configured.
   The units `paseka-hive-mcp.service` and `paseka-hive-watchdog.timer` then have what they need,
   and the hive's units join because `hive.toml` exists. A run that finds `hive.toml` writes none
   of these files, so an upgrade never rewrites the owner's hive or its texts.
2. **Root mode.** `qb/gateway.toml.in` gains the hive's routes (`claude-large`, `claude-small`,
   the judge's `judge-light`, `judge-standard`, `judge-deep`, the steward's `steward`) and a
   `[fronts]` Messages front on `127.0.0.1:18790`, loopback only. It admits one named client
   `hive` limited to `claude-large` and `claude-small`, whose token qb reads from
   `token_file = <credentials>/hive-front.token` and keeps only as a sha256. `qb_account_step`
   writes that token next to the bearer (64 random hex characters, 0600) when absent. The
   template thus holds no secret and no hash, and the gateway's sandbox already allows its
   directory. `claude-opus-5-6` and `claude-sonnet-5-6`, the models the hive's ladder names (the
   5.5 ids until 2026-12-24, which stay as names of the same routes), map to the two routes. The
   template still names no model below Sonnet.
3. The hive's settings in `hive.toml.in` are those of the owner's hand-made hive, with synthetic
   or derived values only. The admission thresholds stay the defaults of `config.example.toml`. A
   host with heavy IO raises them in its own `hive.toml`.

### Test

- `ci/bootstrap_run.py account`: the fresh profile-full install gets Claude Code from a stand-in
  installer on the fake GitHub. It checks `hive.toml`, the store `migrate` made, the texts, both
  tokens' files (the token in no output), `hive-watchdog.env`, the `paseka.toml` tables, the
  wrapper and the enabled units. Later runs check that the hive's units stay with profile minimal
  and that a removed `hive-watchdog.env` is not written again.
- `ci/bootstrap_run.py root`: after profile full over minimal, under the real user manager,
  `paseka-hive.service` and `paseka-hive-mcp.service` are active, the watchdog timer is enabled,
  the front's token is 0600 and `paseka doctor` prints `ok hive`. A stand-in `claude` on root's
  `PATH` keeps the run from downloading Claude Code.

## Amendment 2026-12-08 (second): the release channels

ADR-0153's amendment of 2026-12-08 sets two release channels; the script resolves them.

- `--channel stable|nightly`, else the channel `bootstrap.channel` beside `paseka.toml` records,
  else stable. Stable is the release GitHub marks latest (`releases/latest`); nightly the newest
  release the API lists, pre-releases included, as every run took before. While the repository has
  no stable release, a 404 of `releases/latest`, stable takes the newest release too, with one
  line on stderr. `--uninstall` and `--qb-code-file` from a pipe keep taking the newest release's
  script, which knows every older install.
- The account install writes the channel to `bootstrap.channel` (mode 0600); the uninstall removes
  it with the record. Root passes its channel to the account install with `--channel`, reading the
  account's record as the account would. Outside a checkout main's script passes the channel in
  `PASEKA_BOOTSTRAP_CHANNEL` and not as `--channel`, which a release before channels refuses; such a
  release just records nothing.
- Outside a checkout, an install without `--tag` whose account's `paseka-install.record` names a
  release newer than the channel's newest by semver precedence (ADR-0173, no downgrades) fails
  before any download, naming `--channel nightly` and `--tag` of the installed release. An install a
  few commits past the same tag (a build of `main`) is not refused.
- `--print-tag` prints the tag an install would take and exits; workflow `channels.yml` uses it to
  check daily that main's script installs what GitHub marks latest.

Tests: `ci/bootstrap_run.py`, check "bootstrap outside a checkout runs the release's script": the
newest release with the stderr line while `releases/latest` answers 404, the stable release once
it answers, nightly by `--channel nightly` and by a recorded `nightly`, `--print-tag` of both, the
refusal over an install of a newer release and no refusal over one a few commits past the stable
tag.

## Amendment 2026-12-24: the steps run the latest version of a model family, a model id is a pin

The owner's order: a step's default model is the latest of its family, and new and running installs
move to a new version by themselves. Until now `qb/qbd.toml.in` named two ids, so every new version
needed a release of paseka, and an install whose owner had edited `qbd.toml` got it only by a merge
by hand.

- The template's steps are `family = "sonnet"` and `family = "opus"` with `version = "latest"`. qb
  0.6.0 resolves them per login in its gateway: it reads the vendor's models list, tries a newer
  version before it switches, and rolls back (qb's ADR 0003). Its ladder answer names the id that
  runs, which is what the engine takes the window of a route from. `gateway.toml` gets
  `[families]`, the file that keeps the versions over a restart, in the usage ledger's directory.
- A pin is an option. `--claude-opus ID` and `--claude-sonnet ID` (root mode, provider claude)
  write `model = "ID"` on the step, `latest` undoes that. The two models are host values as the
  login's `token_url` is: a run without the flags fills the template with what `qbd.toml` has, so a
  pin survives every upgrade, and a file in which only a model was pinned still counts as written
  by the script. An id below Sonnet is refused by the flags.
- The ids earlier releases wrote, `claude-opus-5-5` and `claude-sonnet-5-5`, are defaults and no
  pins: a run moves them to the latest. It does so once, in a file without the template's line that
  a model id there is a pin; that line comes with the move. `claude-opus-5-6` and
  `claude-sonnet-5-6` were a default for a short time too, after owners had set them by hand, so
  they move only in a file with the sha256 the script recorded for it. Any other id counts as the
  owner's.
- A `qbd.toml` that stays, edited or held back by an edited `gateway.toml`, gets the move or a flag
  in place: only the first model of the role's steps 0 and 1 and the two comment lines change, and
  an edited file is kept first as `qbd.toml.bak.<UTC time>`. The `FILE.new` of section 2 of the
  amendment of 2026-12-07 is still offered for the rest.
- The hive's client names (`claude-opus-5-6` and the others in `[fronts]`) are names of routes; the
  model behind them is the step's. `claude-hive` and `hive.toml` need no change for a new version.
- Provider chatgpt keeps its ids: qb resolves families of Anthropic logins only.

Tests: `ci/bootstrap_run.py root` moves the defaults of an edited alpha.9 `qbd.toml` in place, keeps
5.6 in an edited file and moves it in one the script recorded, pins a model in it, reruns over the pin, asks the gateway's ladder for it, and sets and undoes a pin in
an untouched file; job `upgrade` checks that an untouched older install gets the new template.
