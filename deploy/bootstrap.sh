#!/bin/sh
# Installs paseka for an account in one command (ADR-0114).
#   curl -fsSL https://raw.githubusercontent.com/pasekahq/paseka/main/deploy/bootstrap.sh | sh
#   deploy/bootstrap.sh [--channel stable|nightly] [--tag TAG | --release-dir DIR] [--profile full|minimal]
#     [--system-engine | --sandbox] [--lang ru|en] [--token-file FILE] [--owner-id ID] [--bot-name NAME]
#     [--provider claude|chatgpt] [--model FILE] [--github URL] [--github-api URL]
#   deploy/bootstrap.sh [--channel stable|nightly] [--user NAME] --print-tag
#   deploy/bootstrap.sh --uninstall
# As root, for the account NAME (curl ... | sudo sh -s -- --user NAME):
#   deploy/bootstrap.sh --user NAME [--profile full|minimal|system] [--sandbox [--deny PATH]...
#     [--owner-full-access]] [--qb-token-url URL] [--claude-opus latest|ID] [--claude-sonnet latest|ID]
#     [the account flags above but --system-engine]
#   deploy/bootstrap.sh --user NAME --uninstall
#   deploy/bootstrap.sh --user NAME --qb-code-file FILE|-
# The release is the GitHub release TAG of pasekahq/paseka, by default the newest of the channel
# (ADR-0153, amendment of 2026-12-08): stable, the release GitHub marks latest (`releases/latest`,
# the Saturday release, never a pre-release), or nightly, the highest by semver precedence of the
# first page of the API's list (30 releases), pre-releases (the builds of main) included: the API
# orders by creation, so a Saturday release v0.M.P created after the night's v0.M.(P+1)-nightly is
# listed first and is the lower version. While the repository has no stable release, stable takes
# the nightly's pick, saying so on stderr. The channel is --channel, else the
# one bootstrap.channel beside paseka.toml records (an install of a release before channels has
# none), else stable; a run that installs writes it there (mode 0600), so a rerun stays on its
# channel. Outside a checkout, an install without --tag whose account runs a newer release than the
# channel's newest (the identity of ~/.local/bin/paseka-install.record) fails before any download:
# there are no downgrades (ADR-0173), so it names --channel nightly and --tag. --print-tag prints
# the tag an install would take and exits, installing nothing. The release's archive must match
# its .sha256 line before it is unpacked into a temporary directory. --release-dir takes an
# unpacked release directory instead. install.sh
# --verify checks SHA256SUMS before anything is written, then install.sh installs the release.
# install.sh, the units and paseka.toml.in come from the directory of this script when $0 names a
# readable file bootstrap.sh beside them (a checkout), else from the source archive of TAG. The
# base URLs are --github (or PASEKA_GITHUB, default https://github.com) and --github-api (or
# PASEKA_GITHUB_API, default https://api.github.com).
# Outside a checkout (read from a pipe, or a downloaded file) it first runs the release's own
# script: it unpacks the source archive of TAG into a temporary directory, prints `running
# bootstrap.sh of TAG` and runs that deploy/bootstrap.sh with PASEKA_BOOTSTRAP_RELEASED=1 and its
# own arguments but --channel, --tag TAG first in an install without one, the channel in
# PASEKA_BOOTSTRAP_CHANNEL (a release before channels ignores it) and /dev/null as input when read
# from a pipe, then removes the directory and exits with that script's status: a release always
# installs with its own script. --release-dir, PASEKA_BOOTSTRAP_RELEASED=1 and --uninstall or
# --qb-code-file of a readable file *.sh, such as the root record's copy, run this script itself.
# It asks on /dev/tty for what no flag gives: the language first (its default engine.language of
# the current paseka.toml, else from LANG), on a fresh install the provider in that language
# (Enter takes claude), the bot token without echo, the owner's Telegram id and
# the bot name (its default follows the language: Buzz for en); on a rerun Enter keeps the current
# language, token, id and name. Without a terminal it takes the current values and the language's defaults, and fails
# naming the flag of an answer it lacks.
# The profile is full on a fresh install, else the one bootstrap.record names, so a rerun never
# changes it unasked; --profile minimal installs only the units of the engine, the inbox, the
# channel, the plugins' host and the dashboard. Either way every plugin stays off until the owner
# turns it on.
# The provider is the owner's model subscription, claude or chatgpt: --provider, else the one
# bootstrap.record names (claude when it names none, as every record of an earlier release), else
# the answer on a fresh install, whose Enter takes claude, or claude without a terminal. A record
# names only a provider other than claude. A --provider other than the recorded one fails before
# any write: this release does not switch an installed provider. The provider picks the context
# window paseka.toml gives the routes, and in root mode qb's config pair. Provider chatgpt sets no
# hive up: profile full installs every other unit of its own and says in one line that the hive's
# heads need a Claude account.
# The account install writes paseka.toml from paseka.toml.in and the token file, both mode 0600,
# under ${XDG_CONFIG_HOME:-$HOME/.config}/paseka, and the brain directories and, when none exists
# under ${XDG_STATE_HOME:-$HOME/.local/state}/paseka, a SOUL.md from SOUL.md.in with the bot's name
# and language. A rerun keeps every section and key of the current paseka.toml, rewrites only the
# keys of the answers and adds the template's keys it lacks; a paseka.toml of other bytes is kept
# as paseka.toml.bak.<UTC time> before it is replaced. api.qbd_bearer_file, the bearer root mode
# makes at ~/.config/qb/credentials/qbd-bearer, is among the template's keys only while that file
# is there. The account install then enables and starts the units of the
# profile with systemctl --user, restarts the enabled ones when a binary, a unit, paseka.toml or the
# token changed or install.sh removed a file or switched the hive's current release, disables those
# of another profile, and keeps the
# profile, what it enabled and the unit files and drop-ins it installed new in bootstrap.record
# beside paseka.toml, and the sha256 of each paseka.toml it writes in bootstrap.sha256 beside it
# (sha256sum's format; a release before this one reads no such file, so the record keeps its
# v0.1.0-alpha.9 lines). Before it
# restarts the engine it waits up to 2 minutes while `paseka status` reads a turn of the owner
# session running or queued, saying so, then restarts it all the same. Profile full leaves out each
# unit whose needs are not met, all in one line naming each such unit (those of one reason
# together) and what it lacks, and enables it on the first run that finds them: paseka-backup.timer
# needs restic and sqlite3 on PATH (the line names the apt-get command), paseka-connectors.service
# and paseka-hive-mcp.service the keys their daemons require in paseka.toml, paseka-night.timer a
# [night] table there (the template of profile full has one) and
# paseka-hive-watchdog.timer HIVE_CLI in hive-watchdog.env beside it, and
# paseka-backup-replicate.service with paseka-backup-replica-watch.timer and
# paseka-backup-replica-check.timer [replication] enabled = true in backup.toml beside it, the age
# key `paseka-backup plan` names and the litestream the unit runs, ~/.local/bin's or else the first
# on the user manager's PATH, of version 0.3.14 or a later 0.3. While replication is
# enabled and no litestream is there, it downloads the Litestream release of litestream.toml
# beside this script, x86_64 only, and installs its litestream (mode 0755) into ~/.local/bin after
# the archive matches the pinned sha256, recorded like the unit files. In any profile of provider
# claude, while hive.toml (the hive's config, ADR-0158) is beside paseka.toml, the hive's units
# paseka-hive.service, paseka-hive-steward.timer and paseka-hive-rotation.timer are among the units
# it enables and restarts; install.sh has migrated the hive's store and switched hive/current before
# that, so the restart runs the dispatcher and paseka-hive-mcp.service on the new release
# (docs/install.md, Hive).
# Profile full of provider claude sets the hive up while there is no hive.toml, the release ships
# the hive and python3 3.12 or newer is on PATH: paseka.toml gets [engine.mcp.hive], [hive_mcp]
# and hive in engine.mcp_servers; beside it go the token of paseka-hive-mcp and the env file the engine sends
# it, both in secrets/, an empty hive-scripts.env, hive-watchdog.env naming the hive's CLI and
# config, and the release's hive texts in hive-texts/, each kept when it exists. When neither
# ~/.local/bin/claude nor a claude on PATH is there it runs Claude Code's installer (PASEKA_CLAUDE_INSTALLER,
# default https://claude.ai/install.sh), a failure being one line, also on a later run while the
# recorded claude-hive finds none; it writes ~/.local/bin/claude-hive, recorded like the unit files,
# which runs Claude Code for the hive's heads on the qb gateway's loopback front 127.0.0.1:18790
# with the client token root mode keeps in ~/.config/qb/credentials/hive-front.token; then
# hive.toml from hive.toml.in, put in place only once the hive's migrate accepts it and has made its
# store. paseka-hive-mcp.service, paseka-hive-watchdog.timer and the hive's units are then among the
# units it enables. A hive.toml there is never rewritten, and a run that finds one writes none of
# these files.
# With the hive set up and [hive_mcp] in paseka.toml, a run that gets past its units runs
# `paseka-aims register`, which makes the goals' run's series or moves a kept one to the current
# schedule (ADR-0189, amendment of 2026-12-19); a failure is one line saying how to make it later.
# Profile full also installs the garden's embedder model (ADR-0171): with a release downloaded by
# tag, its asset paseka-garden-e5-small.paseka-infer after the asset's .sha256 line, downloaded
# only when the installed model lacks those bytes, or with --model FILE that file after FILE.sha256
# beside it; a file that does not match its line fails the run before any write. The release's
# paseka-garden-embed verify must pass it; it then goes to
# ${XDG_DATA_HOME:-$HOME/.local/share}/paseka/garden/e5-small/model.paseka-infer (mode 0600,
# recorded like the unit files), and paseka.toml gets [garden.embedder] enabled on that directory,
# so the garden searches by meaning as well as by words. Without either source (--release-dir
# without --model) a model already there that verify passes keeps the embedder; else the garden
# stays lexical and one line says so. Profile minimal downloads no model.
# The engine's user unit runs without a sandbox, so its tools may use sudo where the account has
# it (ADR-0117); --sandbox passes --sandbox to install.sh, which adds the sandbox drop-in
# paseka-engine.service.d/05-sandbox.conf, recorded like the units.
# --system-engine, once root installed the engine's system unit, leaves the engine's user unit out
# and installs the clients' drop-ins of docs/dev/runbooks/mvp-pilot-cutover.md part 6.3 and
# docs/runbooks/backup-restore.md; with profile minimal its output names profile system, the one
# root installs, and no line of install.sh on the user unit. A run that changes nothing calls no
# systemctl and says so. It never prints the token. Without a qb gateway socket it says that root
# mode sets qb up. It ends naming the CLI by its full path, which a shell without ~/.local/bin on
# PATH (a non-login one) needs.
# As root, --user NAME creates the account with its home or takes an existing one, turns its linger
# on, starts user@<uid>.service and runs this account install as NAME in that manager, its answers
# as flags and the token in a file only NAME reads. Before any write it refuses a symbolic link or
# a file of another owner among NAME's ~/.config, ~/.config/paseka, paseka.toml and token file.
# Root mode also sets qb up: the qb of the pin in ecosystem.lock beside deploy/ at
# /usr/local/bin/qb after its sha256 check, unless one of that version or higher is there; the
# group qb-clients with NAME in it; qbd.socket and qbd.service from qb's source archive at the pin
# and /etc/qb/qbd.toml from qb/qbd.toml.in, refusing a qbd.toml it did not write; as NAME,
# ~/.config/qb/gateway.toml from qb/gateway.toml.in (the login's token_url from --qb-token-url,
# else the current file's, and a base_url line of the current file right after the login's kind
# line, carried over; with the hive's routes and its heads' front on 127.0.0.1:18790), the qbd
# bearer, the front's client token hive-front.token, the credential directory and the usage
# ledger's directory ~/.config/qb/usage (0700), which a rerun keeps, and qb's user unit
# qb-gateway.service with the drop-in qb/qb-gateway.conf, enabled. Provider chatgpt takes the two
# templates of qb/chatgpt/ instead, the login chatgpt-1 of vendor openai with the routes main,
# compact and small only, no front and no hive-front.token. A rerun replaces qbd.toml and
# gateway.toml with this release's, filled with this host's values, when it finds them as it
# wrote them: with the sha256 /var/lib/paseka/bootstrap.NAME.sha256 holds for each, or without
# one (an install of v0.1.0-alpha.9) with the bytes of that release's template, kept in
# qb/v0.1.0-alpha.9, filled the same way. The two change together or not at all: an edited file
# this release changes stays, with one line naming FILE.new, this release's file to merge by
# hand, and keeps the other one as it is until the owner removes FILE.new, which marks it merged;
# an edited file this release does not change just stays. The two steps of qbd.toml's role run the
# latest Opus and Sonnet the login serves (family = "opus", version = "latest"); --claude-opus and
# --claude-sonnet pin a model id instead, latest undoes that, and without them a rerun keeps the
# pin the file has. The models an earlier release wrote by default (claude-opus-5-5 and
# claude-sonnet-5-5) are no pins: a rerun moves them to the latest once, in an edited file in
# place, touching nothing else of it, the file before kept as qbd.toml.bak.<UTC time>. A qbd.toml that does not admit the
# gateway's bearer is replaced all the same, an edited one kept as qbd.toml.bak.<UTC time>. Before
# it restarts qbd.service, NAME's qb-gateway.service or NAME's manager it stops the running
# engine, the system unit or NAME's user unit, after the wait for the owner's turn below: the stop
# drains it (ADR-0170), and the engine starts again once qb is back, also when the run fails
# after the stop. With a terminal it then runs qb login as NAME, the paste
# read from /dev/tty without echo, unless the login's credential exists. Without a terminal (an
# agent installing over ssh) it starts qb login as NAME in the transient unit
# paseka-qb-login-NAME.service, which waits 30 minutes for the code on a FIFO only root opens, and
# prints the authorize URL on a line of its own after the command that finishes the sign-in:
# --user NAME --qb-code-file FILE (- for its input) hands the code to that login, the code#state
# the page shows for claude, for chatgpt the full address of the localhost page the browser opens
# after the sign-in and fails to load, waits for it and reloads NAME's gateway, through the copy
# bootstrap.NAME.sh the root record keeps; a code it cannot hand over or qb refuses ends with a
# warning line naming the root command to run next and exit 0, and a rerun starts a new login
# with a new URL. Its output without a terminal also points to the sign-in on a host without a
# browser of the provider, for chatgpt the import of the Codex CLI's auth.json. Before any sign-in
# provider chatgpt prints one warning line: qb signs in as the vendor's own CLI client, which the
# vendor's terms may not allow for other software, and the owner decides. When that unit
# cannot start, or qb login fails on a terminal (an empty paste skips it), it prints the root
# command that runs the login as NAME and reloads the gateway. Either way the run ends as one
# that signed in. For language ru the lines of the sign-in and the summary line come from
# bootstrap.ru.txt beside this script, which the root record keeps beside its copy as
# bootstrap.NAME.ru.txt; --qb-code-file speaks engine.language of NAME's paseka.toml.
# --sandbox with --profile minimal or full runs
# the account install with --sandbox. --profile system first installs the engine's system unit
# and its qb proxy through install.sh --system NAME, without a sandbox (ADR-0117), or with
# --sandbox its sandbox drop-ins too, with a parameter file of --deny (PASEKA_HOST_DENY) and
# --owner-full-access, runs the account install with --system-engine, then enables the system
# engine, or restarts it on a change after the same wait for the owner's turn. Without --profile
# root takes the profile of its record, else the one of NAME's own bootstrap.record, read as NAME,
# else full, and the provider likewise, else the answer of a fresh install; it passes both to the
# account install. The root record /var/lib/paseka/bootstrap.NAME.record keeps the profile, the
# provider as bootstrap.record does, whether it turned linger on and the system and qb files, group
# and membership it made new; the copy bootstrap.NAME.sh beside it runs the account uninstall.
# With profile full, after the checks of NAME's files and the questions of the language and the
# provider and before the others, it installs with apt-get, non-interactive, the Ubuntu packages
# among restic and sqlite3 whose command is not on PATH; when apt finds no candidate for one, its
# line names the universe component and add-apt-repository universe. With profile full and a
# release downloaded by tag, root downloads its model asset after the questions as the account
# install would, unless NAME's model has the bytes of the asset's .sha256 line, and hands it over
# as --model FILE.
# --uninstall stops and disables the units of bootstrap.record, removes its unit files,
# drop-ins, litestream and garden model, the binaries the install record names and that record, the
# plugin files install.sh's manifest ${XDG_DATA_HOME:-$HOME/.local/share}/paseka/install.manifest
# names while they have its bytes, the directories that leaves empty and the manifest (an install
# of v0.1.0-alpha.9 has none), the hive's releases under that paseka/hive and its link paseka-hive,
# and keeps hive.toml, paseka.toml, the token file, the state directory and paseka-backup's
# ~/.local/share/paseka-backup and ${XDG_CACHE_HOME:-$HOME/.cache}/paseka-backup, whose repository
# holds copies of paseka.toml and the token, naming them; it removes
# bootstrap.sha256 and bootstrap.channel with the record. As root it first disables and removes the system units of the
# root record and NAME's qb gateway files it recorded, runs that as NAME, then removes the recorded
# qbd files, each FILE.new its sha256 file names, the group or membership and the qb binary, turns
# linger off only when it turned it on, removes the usage ledger's directory, and
# keeps the account, its home and the qb credentials, naming them. A failure exits 1 (2 for usage)
# with one line naming the step.
set -eu

repo=pasekahq/paseka
asset=paseka-x86_64-unknown-linux-musl.tar.gz
nl="
"
minimal_units="paseka-engine.service paseka-inbox.service paseka-tg.service paseka-plugins.service paseka-api.service"
# The hive's units (ADR-0158), in any profile of provider claude while hive.toml exists.
hive_units="paseka-hive.service paseka-hive-steward.timer paseka-hive-rotation.timer"
full_units="$minimal_units paseka-memory.service paseka-garden.service paseka-connectors.service
  paseka-hive-mcp.service paseka-uncertain.timer paseka-night.timer paseka-hive-watchdog.timer
  paseka-backup.timer paseka-backup-replicate.service paseka-backup-replica-watch.timer
  paseka-backup-replica-check.timer"
# The user units that reach a system unit's socket: the engine's (runbook part 6.3) and, for the
# backup's root command states, paseka-priv's (ADR-0118 section 12).
client_units="paseka-inbox paseka-tg paseka-memory paseka-garden paseka-night paseka-uncertain
  paseka-backup"
asked="engine.bot_name engine.language engine.owner_session telegram.owner_ids telegram.token_file"
system_unit=/etc/systemd/system/paseka-engine.service
rootdir=/var/lib/paseka
qb_bin=/usr/local/bin/qb
qb_etc=/etc/qb
qb_group=qb-clients
# The words by which qbd.toml says that its model ids are pins; a file without them is of a release
# before `latest`, whose default ids are moved to it.
qb_pins='here is a pin: bootstrap.sh keeps it'
# How long, in seconds, a qb login started without a terminal waits for its code.
qb_wait=1800
# The sign-in on a host without a browser of each provider, which the output without a terminal
# points to.
headless_doc=https://github.com/$repo/blob/main/docs/install.md#headless-sign-in
headless_chatgpt_doc=https://github.com/$repo/blob/main/docs/install.md#headless-sign-in-with-chatgpt
# How long, in seconds, a restart of the engine waits for the owner's turn to end.
turn_wait=120
# The compatibility baseline (ADR-0173): its qb templates, kept in qb/ under its tag as
# `git show v0.1.0-alpha.9:deploy/qb/<file>` prints them, are the one older rendering a rerun
# compares qb's config with when no sha256 of it is recorded, as on an install of that release.
qb_baseline=v0.1.0-alpha.9
# The garden's embedder model of profile full (ADR-0171): a release asset beside the archive with
# its .sha256 line, installed as the weight file of garden.embedder.model_dir.
model_asset=paseka-garden-e5-small.paseka-infer
# Claude Code's installer, which profile full runs when the hive's heads find no claude.
claude_installer=${PASEKA_CLAUDE_INSTALLER:-https://claude.ai/install.sh}

fail() {
  echo "bootstrap.sh: $1: $(printf '%s' "$2" | tr '\n' ' ')" >&2
  exit 1
}

usage() {
  echo "usage: deploy/bootstrap.sh [--channel stable|nightly] [--tag TAG | --release-dir DIR] [--profile full|minimal]" >&2
  echo "         [--system-engine | --sandbox] [--lang ru|en] [--token-file FILE] [--owner-id ID] [--bot-name NAME]" >&2
  echo "         [--provider claude|chatgpt] [--model FILE] [--github URL] [--github-api URL]" >&2
  echo "       deploy/bootstrap.sh [--channel stable|nightly] [--user NAME] --print-tag" >&2
  echo "       deploy/bootstrap.sh --uninstall" >&2
  echo "  as root: deploy/bootstrap.sh --user NAME [--profile full|minimal|system] [--sandbox] [--deny PATH]... [--owner-full-access]" >&2
  echo "         (--deny and --owner-full-access only with --profile system --sandbox)" >&2
  echo "         [--qb-token-url URL] [--claude-opus latest|ID] [--claude-sonnet latest|ID]" >&2
  echo "         [the account flags but --system-engine]" >&2
  echo "       deploy/bootstrap.sh --user NAME --uninstall" >&2
  echo "       deploy/bootstrap.sh --user NAME --qb-code-file FILE|-" >&2
  echo "  --profile: full on a fresh install, else the recorded one" >&2
  echo "  --channel: else the recorded one, else stable" >&2
  echo "  --provider: the recorded one, else asked on a fresh install (Enter: claude)" >&2
  exit 2
}

need() {
  command -v "$1" > /dev/null 2>&1 || fail tools "$1 is not installed (Ubuntu package $2)"
}

# Sets $missing to the commands among restic, which paseka-backup.timer runs, and sqlite3, which the
# backup runbook inspects a database with, that are not on PATH; their Ubuntu packages have their
# names.
backup_missing() {
  missing=""
  for cmd in restic sqlite3; do
    command -v "$cmd" > /dev/null 2>&1 || missing="$missing${missing:+ }$cmd"
  done
}

# Installs with apt-get the packages of backup_missing before profile full enables the backup timer.
packages_step() {
  backup_missing
  [ -n "$missing" ] || return 0
  command -v apt-get > /dev/null 2>&1 ||
    fail packages "$missing missing for paseka-backup.timer and no apt-get to install them; install them first"
  for args in update "install -y --no-install-recommends $missing"; do
    # shellcheck disable=SC2086 # package names hold no space
    if ! reason=$(DEBIAN_FRONTEND=noninteractive LC_ALL=C apt-get $args 2>&1 < /dev/null); then
      said=$(printf '%s\n' "$reason" | tail -n 2)
      case "$reason" in
        *"has no installation candidate"* | *"Unable to locate package"*)
          fail packages "apt-get $args: $said; the apt sources lack Ubuntu's universe component, which holds restic: enable it with add-apt-repository universe, then rerun bootstrap.sh" ;;
      esac
      fail packages "apt-get $args: $said"
    fi
  done
  for cmd in $missing; do
    command -v "$cmd" > /dev/null 2>&1 || fail packages "$cmd is not on PATH after apt-get install $cmd"
  done
  echo "installed the Ubuntu packages $missing for paseka-backup.timer"
}

# The tables and keys of paseka.toml, one [table] or table.key per line.
toml_keys() {
  [ -f "$toml" ] || return 0
  awk '
    function trim(s) { sub(/^[ \t]+/, "", s); sub(/[ \t\r]+$/, "", s); return s }
    /^[ \t]*(#|$)/ { next }
    /^[ \t]*\[/ {
      t = $0
      sub(/^[ \t]*\[+/, "", t)
      sub(/\].*$/, "", t)
      cur = trim(t)
      print "[" cur "]"
      next
    }
    index($0, "=") {
      k = trim(substr($0, 1, index($0, "=") - 1))
      print (cur == "" ? k : cur "." k)
    }
  ' "$toml"
}

# The basic string value of the key $3 in the table $2 of the TOML file $1, empty without one.
toml_string() {
  [ -f "$1" ] || return 0
  # shellcheck disable=SC2016 # an awk program
  TABLE=$2 KEY=$3 awk '
    function trim(s) { sub(/^[ \t]+/, "", s); sub(/[ \t\r]+$/, "", s); return s }
    /^[ \t]*(#|$)/ { next }
    /^[ \t]*\[/ {
      t = $0
      sub(/^[ \t]*\[+/, "", t)
      sub(/\].*$/, "", t)
      cur = trim(t)
      next
    }
    cur == ENVIRON["TABLE"] && index($0, "=") {
      if (trim(substr($0, 1, index($0, "=") - 1)) != ENVIRON["KEY"]) next
      v = trim(substr($0, index($0, "=") + 1))
      if (v ~ /^"[^"\\]*"/) {
        sub(/^"/, "", v)
        sub(/".*$/, "", v)
        print v
      }
      exit
    }
  ' "$1"
}

# Whether backup.toml sets enabled = true in its [replication] table.
replication_on() {
  [ -f "$confdir/backup.toml" ] || return 1
  awk '
    /^[ \t]*\[/ { t = $0; gsub(/[ \t]/, "", t); sub(/#.*$/, "", t); on = t == "[replication]"; next }
    on && /^[ \t]*enabled[ \t]*=[ \t]*true[ \t]*(#.*)?$/ { found = 1 }
    END { exit !found }
  ' "$confdir/backup.toml"
}

# Whether litestream is in $bindir or on PATH, where paseka-backup replicate finds it.
has_litestream() {
  [ -x "$bindir/litestream" ] || command -v litestream > /dev/null 2>&1
}

# Installs the pinned Litestream into $bindir, recording it, while replication is enabled and no
# litestream is there; on another machine than x86_64 unit_lacks names what to install.
litestream_step() {
  if ! replication_on || has_litestream || [ "$(uname -m)" != x86_64 ]; then return 0; fi
  need curl curl
  pinned=$deploy/litestream.toml
  ls_version=$(pin "$pinned" litestream version)
  ls_asset=$(pin "$pinned" litestream asset)
  ls_sha=$(pin "$pinned" litestream sha256)
  url=$(on_github "$(pin "$pinned" litestream releases)/v$ls_version/$ls_asset")
  mkdir "$work/litestream"
  fetch "$url" "$work/litestream/$ls_asset" litestream
  got=$(sha256sum < "$work/litestream/$ls_asset" 2>&1) || fail litestream "$got"
  [ "${got%% *}" = "$ls_sha" ] ||
    fail litestream "$url does not match the sha256 of Litestream $ls_version in $pinned; nothing was installed"
  reason=$(tar -xzf "$work/litestream/$ls_asset" -C "$work/litestream" litestream 2>&1) ||
    fail litestream "cannot unpack litestream from $ls_asset: $reason"
  put "$work/litestream/litestream" "$bindir/litestream" 0755
  if ! listed "$bindir/litestream" "$files"; then files="$files$bindir/litestream$nl"; fi
  save_record
  changed=1
  echo "installed $bindir/litestream, Litestream $ls_version checked against the sha256 of $pinned"
}

# Sets $unit_ls to the litestream paseka-backup-replicate.service runs: $bindir's, else the first
# on the user manager's PATH; empty when there is none.
unit_litestream() {
  unit_ls=""
  if [ -x "$bindir/litestream" ]; then
    unit_ls=$bindir/litestream
    return 0
  fi
  manager_path=$(systemctl --user show-environment 2> /dev/null < /dev/null | sed -n 's/^PATH=//p' | head -n 1)
  saved_ifs=$IFS
  IFS=:
  for dir in $manager_path; do
    case "$dir" in /*) ;; *) continue ;; esac
    if [ -f "$dir/litestream" ] && [ -x "$dir/litestream" ]; then
      unit_ls=$dir/litestream
      break
    fi
  done
  IFS=$saved_ifs
}

# Sets $lacks to what paseka-backup-replicate.service and its watch and check timers need at start
# and this install lacks: replication enabled, the litestream the unit runs at version 0.3.14 or a
# later 0.3, and the age key of `paseka-backup plan`.
replicate_lacks() {
  if ! replication_on; then
    lacks="$confdir/backup.toml lacks enabled = true in [replication]; set it (docs/runbooks/backup-restore.md)"
    return 0
  fi
  ls_pinned=$(pin "$deploy/litestream.toml" litestream version)
  unit_litestream
  if [ -z "$unit_ls" ]; then
    lacks="no litestream in $bindir or on the user manager's PATH, which this script downloads only on x86_64; install Litestream v$ls_pinned into $bindir"
  else
    ls_said=$("$unit_ls" version 2> /dev/null < /dev/null | head -n 1) || ls_said=""
    case "$ls_said" in
      v0.3.1[4-9] | v0.3.[2-9][0-9] | v0.3.[1-9][0-9][0-9]*) ;;
      *) lacks="$unit_ls is Litestream ${ls_said:-of no readable version}, not 0.3.14 or a later 0.3; install Litestream v$ls_pinned into $bindir" ;;
    esac
  fi
  "$bindir/paseka-backup" plan > "$work/plan" 2> "$work/plan.err" < /dev/null || true
  key=$(sed -n 's/^age key //p' "$work/plan" | head -n 1)
  case "$key" in
    "") key="paseka-backup plan names no age key: $(head -n 1 "$work/plan.err")" ;;
    *": it does not exist; paseka-backup init writes it") key="no age key ${key%%: it does not exist*}; run $bindir/paseka-backup init" ;;
    *) key="" ;;
  esac
  if [ -n "$key" ]; then lacks="$lacks${lacks:+; }$key"; fi
}

# Sets $lacks to what the unit $1 needs at start and this install lacks, empty when nothing: the
# commands of paseka-backup.timer, the keys its daemon's config loader requires, the [night]
# table the night gardener's budget and prices go in, the watchdog's environment file, or what
# replicate_lacks names.
unit_lacks() {
  lacks=""
  case "$1" in
    paseka-backup-replicate.service | paseka-backup-replica-watch.timer | paseka-backup-replica-check.timer)
      replicate_lacks
      return 0 ;;
    paseka-backup.timer)
      backup_missing
      if [ -n "$missing" ]; then lacks="$missing not on PATH; install with sudo apt-get install $missing"; fi
      return 0 ;;
    paseka-connectors.service)
      set -- connectors.dir connectors.enabled connectors.log connectors.state connectors.run_dir memory.socket ;;
    paseka-hive-mcp.service)
      set -- hive_mcp.listen hive_mcp.token_file hive_mcp.hive_command hive_mcp.hive_config ;;
    paseka-night.timer)
      toml_keys | grep -q -e '^\[night\]$' -e '^night\.' ||
        lacks="$toml has no [night]; add it (docs/dev/runbooks/night-gardener.md)"
      return 0 ;;
    paseka-hive-watchdog.timer)
      grep -q '^[[:space:]]*HIVE_CLI=.' "$confdir/hive-watchdog.env" 2> /dev/null ||
        lacks="no HIVE_CLI in $confdir/hive-watchdog.env; write it (docs/systemd.md)"
      return 0 ;;
    *) return 0 ;;
  esac
  toml_keys > "$work/keys"
  absent=""
  for key in "$@"; do
    grep -qxF "$key" "$work/keys" || absent="$absent${absent:+, }$key"
  done
  if [ -n "$absent" ]; then lacks="$toml lacks $absent; add them (docs/paseka.example.toml)"; fi
}

# curl with the arguments $@ that gives up on a server that does not answer within 20 s and on a
# transfer below 1 KiB/s for 60 s. A slow download that moves has no limit of its own.
download() {
  curl --connect-timeout 20 --speed-limit 1024 --speed-time 60 --retry 2 "$@" < /dev/null
}

# Downloads $1 into the file $2, failing the step $3.
fetch() {
  reason=$(download -fsSL -o "$2" "$1" 2>&1) || fail "$3" "cannot fetch $1: $reason"
}

# Sets $want to the sha256 of the sha256sum line in the file $1, which must name the file $2;
# fails the step model otherwise.
model_line() {
  line=$(head -n 1 "$1")
  want=${line%% *}
  named=${line#"$want"}
  named=${named#" "}
  named=${named#[ *]}
  case "$want" in
    *[!0-9a-f]*) fail model "$2.sha256 is not a sha256 line: $line" ;;
  esac
  [ "${#want}" -eq 64 ] || fail model "$2.sha256 is not a sha256 line: $line"
  [ "$named" = "$2" ] || fail model "$2.sha256 names $named, not $2"
}

# Profile full: sets $embedder to embedder once the garden's model is checked and the release's
# helper verifies it, else to empty with one line saying why; a new model waits in $staged for
# model_put. The model comes from --model FILE, checked against FILE.sha256 beside it, else from
# the release downloaded by tag: its asset's .sha256 line, and the asset only when $model lacks
# those bytes. A file that does not match its line fails the run before any write; no source
# leaves the model in place to verify.
model_step() {
  embedder="" staged=""
  if [ "$profile" != full ]; then return 0; fi
  helper=$release/paseka-garden-embed
  if [ -n "$model_from" ]; then
    { [ -f "$model_from" ] && [ -f "$model_from.sha256" ]; } ||
      fail model "--model $model_from needs that file and $model_from.sha256 beside it"
    model_line "$model_from.sha256" "${model_from##*/}"
    got=$(sha256sum < "$model_from" 2>&1) || fail model "$got"
    [ "${got%% *}" = "$want" ] ||
      fail model "$model_from does not match its .sha256; nothing was installed"
    staged=$model_from
  elif [ -n "$base" ]; then
    mkdir "$work/model"
    fetch "$base/$model_asset.sha256" "$work/model/$model_asset.sha256" model
    model_line "$work/model/$model_asset.sha256" "$model_asset"
    got=""
    if [ -f "$model" ]; then got=$(sha256sum < "$model" 2> /dev/null) || got=""; fi
    if [ "${got%% *}" != "$want" ]; then
      fetch "$base/$model_asset" "$work/model/$model_asset" model
      got=$(sha256sum < "$work/model/$model_asset" 2>&1) || fail model "$got"
      [ "${got%% *}" = "$want" ] ||
        fail model "$model_asset of $tag does not match its .sha256; nothing was installed"
      echo "checked $model_asset of $tag against its .sha256"
      staged=$work/model/$model_asset
    fi
  fi
  mfile=${staged:-$model}
  if [ ! -f "$mfile" ]; then
    echo "the garden searches by words only: no model in $modeldir; a run that downloads a release by tag installs its $model_asset"
    return 0
  fi
  if ! said=$("$helper" verify "$mfile" 2>&1 < /dev/null); then
    [ -z "$staged" ] || fail model "$helper verify refused $mfile: $said; nothing was installed"
    echo "the garden searches by words only: $helper verify refused $model: $(printf '%s' "$said" | tr '\n' ' ')"
    return 0
  fi
  embedder=embedder
  echo "the garden searches by meaning and words: its model $model verified, ${said#*: }"
}

# Puts the model model_step checked in place by a rename (mode 0600), recorded for the uninstall;
# sets $model_changed to 1 when it wrote.
model_put() {
  model_changed=0
  [ -n "$embedder" ] || return 0
  if [ -n "$staged" ]; then
    reason=$(mkdir -p "$modeldir" 2>&1) || fail model "$reason"
    put "$staged" "$model" 0600
    if [ "$wrote" -eq 1 ]; then
      model_changed=1
      changed=1
      echo "installed $model"
    fi
  fi
  if ! listed "$model" "$files"; then files="$files$model$nl"; fi
}

# As root, profile full with a release downloaded by tag: fetches its model asset into
# $work/model for the account install as model_step would, unless the account's model has the
# bytes of the asset's .sha256 line; --model FILE is copied there instead. Sets $model_from.
root_model_step() {
  if [ "$profile" != full ]; then
    model_from=""
    return 0
  fi
  if [ -n "$model_from" ]; then
    { [ -f "$model_from" ] && [ -f "$model_from.sha256" ]; } ||
      fail model "--model $model_from needs that file and $model_from.sha256 beside it"
    mkdir "$work/model"
    reason=$(cp "$model_from" "$model_from.sha256" "$work/model/" 2>&1) || fail model "$reason"
    model_from=$work/model/${model_from##*/}
    return 0
  fi
  [ -n "$base" ] || return 0
  mkdir "$work/model"
  fetch "$base/$model_asset.sha256" "$work/model/$model_asset.sha256" model
  model_line "$work/model/$model_asset.sha256" "$model_asset"
  if [ -n "$home" ]; then
    got=$(as_account sha256sum "$home/.local/share/paseka/garden/e5-small/model.paseka-infer" 2> /dev/null) || got=""
    [ "${got%% *}" != "$want" ] || return 0
  fi
  fetch "$base/$model_asset" "$work/model/$model_asset" model
  got=$(sha256sum < "$work/model/$model_asset" 2>&1) || fail model "$got"
  [ "${got%% *}" = "$want" ] ||
    fail model "$model_asset of $tag does not match its .sha256; nothing was installed"
  echo "checked $model_asset of $tag against its .sha256"
  model_from=$work/model/$model_asset
}

# Whether the words $2 hold the word $1.
has() {
  case " $(printf '%s' "$2" | tr '\n' ' ') " in
    *" $1 "*) return 0 ;;
  esac
  return 1
}

# Before a restart of the engine: waits up to $turn_wait seconds while `paseka status`, the command
# $@, reads the owner session running a turn or holding one in its queue, so the restart does not
# cut the turn short. An engine that does not answer counts as idle. A second guard: the engine's
# stop drains a turn it starts after the last look (ADR-0170).
turn_end() {
  waited=0
  while :; do
    busy=$("$@" 2> /dev/null < /dev/null | awk '
      $1 == "session:" && $4 == "since" {
        queue = $0
        sub(/^.*, queue /, "", queue)
        sub(/,.*$/, "", queue)
        if ($3 == "running" || queue + 0 > 0) print "busy"
        exit
      }') || busy=""
    [ "$busy" = busy ] || break
    if [ "$waited" -ge "$turn_wait" ]; then
      echo "the owner's turn still runs after $turn_wait s: the engine restarts now and that turn ends unfinished"
      return 0
    fi
    if [ "$waited" -eq 0 ]; then
      echo "the engine runs a turn of the owner: waiting up to $turn_wait s for it to end before the engine restarts"
    fi
    sleep 2
    waited=$((waited + 2))
  done
  if [ "$waited" -gt 0 ]; then echo "the owner's turn ended after $waited s; the engine restarts"; fi
}

# The string value of the first line `$1 = "..."` of paseka.toml, empty without one.
current() {
  [ -f "$toml" ] || return 0
  sed -n "s/^$1 = \"\\(.*\\)\"\$/\\1/p" "$toml" | head -n 1
}

# Sets $lang to engine.language of $toml when that is ru or en, else from LANG.
lang_default() {
  lang=$(current language)
  case "$lang" in
    "" | ru | en) ;;
    *)
      echo "engine.language $lang of $toml is neither ru nor en: the default comes from LANG"
      lang="" ;;
  esac
  if [ -z "$lang" ]; then
    case "${LANG:-}" in
      ru*) lang=ru ;;
      *) lang=en ;;
    esac
  fi
}

# Sets $text to a message the owner acts on in $lang: for ru the text of the line `$1=TEXT` of the
# locale file $locale, else the English $2, with each {NAME} of the NAME=VALUE arguments after $2
# replaced by its value in one pass, so a value is never filled again.
message() {
  key=$1 text=$2
  shift 2
  if [ "$lang" = ru ]; then
    { [ -f "$locale" ] && [ -r "$locale" ]; } || fail locale "cannot read $locale"
    # shellcheck disable=SC2016 # an awk program
    text=$(KEY="$key=" awk 'index($0, ENVIRON["KEY"]) == 1 { print substr($0, length(ENVIRON["KEY"]) + 1); exit }' \
      "$locale") || fail locale "cannot read $locale"
    [ -n "$text" ] || fail locale "$locale has no line $key"
  fi
  names=""
  for pair in "$@"; do names="$names ${pair%%=*}"; done
  # shellcheck disable=SC2016 # an awk program
  text=$(env NAMES="$names" TEXT="$text" "$@" awk 'BEGIN {
    n = split(ENVIRON["NAMES"], list, " ")
    for (i = 1; i <= n; i++) known[list[i]] = 1
    rest = ENVIRON["TEXT"]
    out = ""
    while ((at = index(rest, "{")) > 0) {
      out = out substr(rest, 1, at - 1)
      rest = substr(rest, at + 1)
      end = index(rest, "}")
      name = substr(rest, 1, end - 1)
      if (end > 0 && name in known) {
        out = out ENVIRON[name]
        rest = substr(rest, end + 1)
      } else {
        out = out "{"
      }
    }
    print out rest
  }') || fail locale "cannot fill the message $key"
}

# Asks $1 on the terminal with the default $2 shown; sets $answer, the default on an empty line.
ask() {
  if [ -n "$2" ]; then printf '%s [%s]: ' "$1" "$2" > /dev/tty; else printf '%s: ' "$1" > /dev/tty; fi
  IFS= read -r answer < /dev/tty || answer=""
  [ -n "$answer" ] || answer=$2
}

# Asks $1 on the terminal without echo; sets $answer.
ask_secret() {
  printf '%s: ' "$1" > /dev/tty
  echo_off=1
  stty -echo < /dev/tty
  IFS= read -r answer < /dev/tty || answer=""
  stty echo < /dev/tty
  echo_off=""
  echo > /dev/tty
}

# Puts the file $1 at $2 with mode $3 by a rename, unless $2 has its bytes; sets $wrote to 1 when
# it wrote.
put() {
  wrote=0
  if [ -f "$2" ] && cmp -s "$1" "$2"; then
    chmod "$3" "$2" || fail write "cannot chmod $2"
    return 0
  fi
  reason=$( { cp "$1" "$2.new.$$" && chmod "$3" "$2.new.$$" && mv -f "$2.new.$$" "$2"; } 2>&1 ) || {
    rm -f "$2.new.$$"
    fail write "$reason"
  }
  wrote=1
}

# The sha256 of the file $1. Assign it (sum=$(sum_file FILE)), so that a failure stops the run.
sum_file() {
  got=$(sha256sum < "$1" 2>&1) || fail write "sha256sum $1: $got"
  printf '%s\n' "${got%% *}"
}

# The sha256 the sums file $1 holds for the path $2, empty without a line for it. A sums file has
# sha256sum's format, one "<sha256>  <path>" line per file this script wrote, so `sha256sum -c`
# names the files changed since.
sum_of() {
  [ -f "$1" ] || return 0
  # shellcheck disable=SC2016 # an awk program
  NAMED=$2 awk '
    substr($0, 65, 2) == "  " && substr($0, 67) == ENVIRON["NAMED"] && substr($0, 1, 64) ~ /^[0-9a-f]+$/ {
      print substr($0, 1, 64)
      exit
    }' "$1"
}

# Sets the line of the path $2 in the sums file $1 to the sha256 $3, in its place, or drops it when
# $3 is empty, keeping every other line, those of paths a later release records among them; puts
# the file (mode 0600) only when its bytes change.
sums_set() {
  if [ -f "$1" ]; then
    # shellcheck disable=SC2016 # an awk program
    NAMED=$2 SUM=$3 awk '
      substr($0, 65, 2) == "  " && substr($0, 67) == ENVIRON["NAMED"] {
        if (!done && ENVIRON["SUM"] != "") print ENVIRON["SUM"] "  " ENVIRON["NAMED"]
        done = 1
        next
      }
      { print }
      END { if (!done && ENVIRON["SUM"] != "") print ENVIRON["SUM"] "  " ENVIRON["NAMED"] }
    ' "$1" > "$work/sums" || fail record "cannot read $1"
  elif [ -n "$3" ]; then
    printf '%s  %s\n' "$3" "$2" > "$work/sums" || fail record "cannot write $work/sums"
  else
    return 0
  fi
  put "$work/sums" "$1" 0600
}

# The template $1 with each @KEY@ of the KEY=VALUE arguments after $2 filled, a line starting
# #<tag> without a space kept without that prefix when $2 names the tag and dropped otherwise.
fill() {
  template=$1 keep=$2
  shift 2
  keys=""
  for pair in "$@"; do keys="$keys ${pair%%=*}"; done
  # shellcheck disable=SC2016 # an awk program
  env KEYS="$keys" KEEP=" $keep " "$@" awk '
    function fill(line, key, value,   at, out) {
      out = ""
      while ((at = index(line, key)) > 0) {
        out = out substr(line, 1, at - 1) value
        line = substr(line, at + length(key))
      }
      return out line
    }
    /^#[a-z_]+( |$)/ {
      if (!index(ENVIRON["KEEP"], " " substr($1, 2) " ")) next
      sub(/^#[a-z_]+ ?/, "")
    }
    {
      n = split(ENVIRON["KEYS"], keys, " ")
      for (i = 1; i <= n; i++) $0 = fill($0, "@" keys[i] "@", ENVIRON[keys[i]])
      print
    }
  ' "$template"
}

# paseka.toml.in with its placeholders filled, the lines of the full profile and of the provider
# kept or dropped, those of the embedder kept only once model_step verified the model, those of
# the hive only on the run that sets the hive up (hive_plan) and those of qbd only while root
# mode's bearer is there.
render() {
  qbd_bearer=$HOME/.config/qb/credentials/qbd-bearer
  qbd=""
  if [ -f "$qbd_bearer" ]; then qbd=qbd; fi
  fill "$deploy/paseka.toml.in" "$profile $provider${embedder:+ $embedder}${hive:+ $hive}${qbd:+ $qbd}" \
    STATE="$statedir" RUNTIME="$runtime/paseka" RUNTIME_DIR="$runtime" OWNER_ID="$owner" BOT_NAME="$name" \
    INSTALL_LANG="$lang" TOKEN_FILE="$tokenfile" BIN="$bindir" MODEL_DIR="$modeldir" \
    DATA="$data_home/paseka" CONF="$confdir" MCP_SERVERS="$servers" QBD_BEARER="$qbd_bearer"
}

# The current paseka.toml $2 with the lines of the keys in $asked taken from the filled template
# $1 and the template's keys it lacks added to their tables, every other line kept. Returns 1 with
# the reason in the file $3 when $2 writes a table of the template as a dotted key, an inline table
# or an array of tables, which a key added to that table would duplicate.
merge() {
  ASKED=$asked REFUSED=$3 awk '
    function trim(s) { sub(/^[ \t]+/, "", s); sub(/[ \t\r]+$/, "", s); return s }
    # The count of [ less ] in s outside strings and comments.
    function depth_of(s,   i, c, q, n) {
      n = 0
      q = ""
      for (i = 1; i <= length(s); i++) {
        c = substr(s, i, 1)
        if (q != "") {
          if (c == "\\" && q == "\"") i++
          else if (c == q) q = ""
          continue
        }
        if (c == "\"" || c == "\047") q = c
        else if (c == "#") break
        else if (c == "[") n++
        else if (c == "]") n--
      }
      return n
    }
    # The kind of the line s: cont (of a multi-line value), blank, comment, table, array, key or
    # other; a table or array sets cur, a key sets k and inline.
    function scan(s,   t, v, at) {
      if (ml != "") {
        if (index(s, ml)) ml = ""
        return "cont"
      }
      if (depth > 0) {
        depth += depth_of(s)
        return "cont"
      }
      t = trim(s)
      if (t == "") return "blank"
      if (substr(t, 1, 1) == "#") return "comment"
      if (substr(t, 1, 2) == "[[") {
        t = substr(t, 3)
        sub(/\]\].*$/, "", t)
        cur = trim(t)
        return "array"
      }
      if (substr(t, 1, 1) == "[") {
        t = substr(t, 2)
        sub(/\].*$/, "", t)
        cur = trim(t)
        return "table"
      }
      at = index(t, "=")
      if (at == 0) return "other"
      k = trim(substr(t, 1, at - 1))
      v = trim(substr(t, at + 1))
      if (substr(v, 1, 3) == "\"\"\"" || substr(v, 1, 3) == "\047\047\047") {
        if (!index(substr(v, 4), substr(v, 1, 3))) ml = substr(v, 1, 3)
      } else if (substr(v, 1, 1) == "[") depth = depth_of(v)
      inline = substr(v, 1, 1) == "{"
      return "key"
    }
    function add(s,   i, key) {
      for (i = 1; i <= count[s]; i++) {
        key = keys[s, i]
        if (!((s SUBSEP key) in have)) print line[s SUBSEP key]
      }
    }
    FNR == 1 {
      file++
      cur = ""
      ml = ""
      depth = 0
    }
    file == 1 {
      kind = scan($0)
      if (kind == "table" && !(cur in template)) {
        template[cur] = 1
        order[++tables] = cur
      } else if (kind == "key" && !((cur SUBSEP k) in line)) {
        line[cur SUBSEP k] = $0
        keys[cur, ++count[cur]] = k
      }
      next
    }
    file == 2 {
      kind = scan($0)
      if (kind == "table" || kind == "array") {
        seen[cur] = kind
        if (kind == "array" && (cur in template)) {
          bad = bad sep "[[" cur "]]"
          sep = ", "
        }
      } else if (kind == "key") {
        have[cur SUBSEP k] = 1
        full = cur == "" ? k : cur "." k
        if (cur == "" || inline || index(k, ".")) {
          for (s in template) {
            if (s != cur && (full == s || index(full, s ".") == 1)) {
              bad = bad sep full
              sep = ", "
              break
            }
          }
        }
      }
      if (kind != "blank" && kind != "comment") last[cur] = FNR
      next
    }
    bad != "" { next }
    {
      kind = scan($0)
      out = $0
      if (kind == "key" && index(" " ENVIRON["ASKED"] " ", " " cur "." k " ") && ((cur SUBSEP k) in line))
        out = line[cur SUBSEP k]
      print out
      if (FNR == last[cur] && (cur in template) && seen[cur] == "table") add(cur)
    }
    END {
      if (bad != "") {
        print "it writes " bad " as a dotted key, an inline table or an array of tables where the template writes a table; write them in that table" > ENVIRON["REFUSED"]
        exit 1
      }
      for (i = 1; i <= tables; i++) {
        if (!(order[i] in seen)) {
          print ""
          print "[" order[i] "]"
          add(order[i])
        }
      }
    }
  ' "$1" "$2" "$2"
}

# Writes bootstrap.record: the profile, a provider other than claude, the engine mode, the units in
# $enabled and the unit files, drop-ins, litestream and garden model in $files.
save_record() {
  {
    echo "profile $profile"
    if [ "$provider" != claude ]; then echo "provider $provider"; fi
    if [ "$engine" = system ]; then echo "engine system"; fi
    for unit in $enabled; do echo "enabled $unit"; done
    printf '%s' "$files" | while IFS= read -r file; do
      [ -z "$file" ] || echo "file $file"
    done
  } > "$work/record" || fail record "cannot write $work/record"
  put "$work/record" "$own" 0600
}

# Reads bootstrap.record into $recorded_profile, $recorded_provider (empty without a record),
# $recorded_engine, $recorded (units) and $files (one per line).
read_record() {
  recorded_profile="" recorded_provider="" recorded_engine="" recorded="" files=""
  [ -e "$own" ] || return 0
  { [ -f "$own" ] && [ -r "$own" ]; } || fail record "cannot read $own"
  recorded_provider=claude
  while IFS= read -r line || [ -n "$line" ]; do
    case "$line" in
      "profile minimal" | "profile full") recorded_profile=${line#profile } ;;
      "provider claude" | "provider chatgpt") recorded_provider=${line#provider } ;;
      "engine system") recorded_engine=system ;;
      "enabled paseka-"*.service | "enabled paseka-"*.timer)
        unit=${line#enabled }
        case "$unit" in
          *[!A-Za-z0-9._-]*) fail record "$own has a malformed line: $line" ;;
        esac
        recorded="$recorded${recorded:+ }$unit" ;;
      "file $unitdir/"?*)
        case "${line#file "$unitdir"/}" in
          .* | */.* | */*/* | *[!A-Za-z0-9._/@-]*) fail record "$own has a malformed line: $line" ;;
          *.d/?*) ;;
          */*) fail record "$own has a malformed line: $line" ;;
        esac
        files="$files${line#file }$nl" ;;
      "file $bindir/litestream" | "file $bindir/claude-hive" | "file $model") files="$files${line#file }$nl" ;;
      *) fail record "$own has a malformed line: $line" ;;
    esac
  done < "$own"
}

# Turns the terminal's echo back on after an interrupted secret prompt, starts the engine again
# when the run stopped it for a restart of qb and fails before engine_start, and removes $work and
# the account's copy $acct.
cleanup() {
  if [ -n "$echo_off" ]; then stty echo < /dev/tty; fi
  case "${engine_stopped:-}" in
    system | user)
      if [ "$engine_stopped" = system ]; then
        systemctl start paseka-engine.service < /dev/null > /dev/null 2>&1 || true
      else
        as_account systemctl --user start paseka-engine.service > /dev/null 2>&1 || true
      fi
      engine_stopped=none
      echo "started paseka-engine.service again, which this run had stopped for qb's restart" >&2 ;;
  esac
  rm -rf "$work" ${acct:+"$acct"}
}

# Prints the paths of the kept configuration, token, state and paseka-backup's directories that
# exist; the backup's hold copies of the configuration and the token.
kept() {
  for path in "$toml" "$tokenfile" "$confdir/hive.toml" "$statedir"; do
    if [ -e "$path" ]; then echo "kept $path"; fi
  done
  if [ -e "$backup_data" ]; then
    echo "kept $backup_data: the local backup repository with its password, holding copies of paseka.toml and the bot token"
  fi
  if [ -e "$backup_cache" ]; then
    echo "kept $backup_cache: the backup's cache and spool, with copies of the state"
  fi
}

uninstall() {
  read_record
  if [ ! -e "$own" ] && [ ! -e "$record" ]; then
    echo "nothing to uninstall: neither $own nor $record exists"
    kept
    return 0
  fi
  need systemctl systemd
  if [ -n "$recorded" ]; then
    # shellcheck disable=SC2086 # unit names hold no space
    reason=$(systemctl --user disable --now $recorded 2>&1 < /dev/null) ||
      fail units "systemctl --user disable --now $recorded: $reason"
    echo "stopped and disabled $recorded"
  fi
  reloaded=0
  if [ -n "$files" ]; then
    printf '%s' "$files" > "$work/files"
    while IFS= read -r file; do
      if [ -e "$file" ] || [ -L "$file" ]; then
        rm -f "$file" || fail units "cannot remove $file"
        echo "removed $file"
      fi
      dir=${file%/*}
      if [ "$dir" != "$unitdir" ] && [ "$dir" != "$bindir" ] && [ -d "$dir" ] && [ -z "$(ls -A "$dir")" ]; then
        rmdir "$dir" || fail units "cannot remove $dir"
        echo "removed $dir"
      fi
    done < "$work/files"
    reloaded=1
  fi
  if [ -e "$record" ]; then
    { [ -f "$record" ] && [ -r "$record" ]; } || fail record "cannot read $record"
    grep '^sha256 ' "$record" > "$work/bins" || true
    while IFS= read -r line; do
      bin=${line##* }
      case "$bin" in
        paseka*) ;;
        *) fail record "$record names $bin, which is no paseka binary" ;;
      esac
      case "$bin" in
        *[!A-Za-z0-9._-]*) fail record "$record has a malformed line: $line" ;;
      esac
      if [ -e "$bindir/$bin" ]; then
        rm -f "$bindir/$bin" || fail binaries "cannot remove $bindir/$bin"
        echo "removed $bindir/$bin"
      fi
    done < "$work/bins"
    rm -f "$record" || fail record "cannot remove $record"
    echo "removed $record"
  fi
  # The plugin files of install.sh's manifest (ADR-0042 section 12) that still have its bytes, the
  # directories that leaves empty, then the manifest; it is read whole before anything goes. An
  # install of v0.1.0-alpha.9 that no later release upgraded has no manifest: its plugin files stay.
  if [ -e "$manifest" ] || [ -L "$manifest" ]; then
    { [ -f "$manifest" ] && [ ! -L "$manifest" ] && [ -r "$manifest" ]; } ||
      fail plugins "cannot read $manifest"
    : > "$work/plugin-files"
    while IFS= read -r line || [ -n "$line" ]; do
      case "$line" in
        "" | "#"*) continue ;;
      esac
      sha=${line%%  *}
      rel=${line#"$sha"  }
      case "$sha$rel" in
        *[!A-Za-z0-9._/@-]* | */ | *//* | */.*) fail plugins "$manifest has a malformed line: $line" ;;
      esac
      case "$sha" in
        *[!0-9a-f]*) fail plugins "$manifest has a malformed line: $line" ;;
      esac
      { [ "${#sha}" -eq 64 ] && [ "$rel" != "$line" ]; } ||
        fail plugins "$manifest has a malformed line: $line"
      case "$rel" in
        plugins/?*/?*) echo "$sha $rel" >> "$work/plugin-files" ;;
      esac
    done < "$manifest"
    while read -r sha rel; do
      file=$data_home/paseka/$rel
      { [ -f "$file" ] && [ ! -L "$file" ]; } || continue
      got=$(sha256sum < "$file") || fail plugins "cannot read $file"
      if [ "${got%% *}" != "$sha" ]; then
        echo "kept $file: its bytes changed since install.sh put it in place"
        continue
      fi
      rm -f "$file" || fail plugins "cannot remove $file"
      echo "removed $file"
      dir=${file%/*}
      while [ "$dir" != "$data_home/paseka" ] && rmdir "$dir" 2> /dev/null; do
        echo "removed $dir"
        dir=${dir%/*}
      done
    done < "$work/plugin-files"
    rm -f "$manifest" || fail plugins "cannot remove $manifest"
    echo "removed $manifest"
  fi
  # The hive's code (ADR-0158); its config and store are where hive.toml puts them and stay.
  if [ -L "$bindir/paseka-hive" ]; then
    rm -f "$bindir/paseka-hive" || fail hive "cannot remove $bindir/paseka-hive"
    echo "removed $bindir/paseka-hive"
  fi
  for path in "$hivedir/current" "$hivedir/previous" "$hivedir/releases"; do
    if [ -e "$path" ] || [ -L "$path" ]; then
      rm -rf "$path" || fail hive "cannot remove $path"
      echo "removed $path"
    fi
  done
  if [ -d "$hivedir" ] && [ -z "$(ls -A "$hivedir")" ]; then
    rmdir "$hivedir" || fail hive "cannot remove $hivedir"
  fi
  for path in "$own" "$sums" "$channel_file"; do
    if [ -e "$path" ]; then
      rm -f "$path" || fail record "cannot remove $path"
      echo "removed $path"
    fi
  done
  if [ "$reloaded" -eq 1 ]; then
    reason=$(systemctl --user daemon-reload 2>&1 < /dev/null) || fail units "systemctl --user daemon-reload: $reason"
  fi
  kept
  echo "uninstalled: the kept files above hold the configuration, the bot token, the state and their backups"
}

# Prints the channel the file $1 records, stable or nightly, else nothing.
channel_of() {
  if [ -f "$1" ] && [ ! -L "$1" ] && [ -r "$1" ]; then
    case "$(sed -n 1p "$1" 2> /dev/null)" in
      stable) echo stable ;;
      nightly) echo nightly ;;
    esac
  fi
  return 0
}

# Sets an empty $channel to the one bootstrap.channel records in the config directory $1, else to
# stable.
channel_default() {
  [ -n "$channel" ] || channel=$(channel_of "$1/bootstrap.channel")
  [ -n "$channel" ] || channel=stable
}

# Prints the tag_name of each release in the GitHub API answer in the file $1, in its order.
tag_names() {
  tr ',{}' '[\n*]' < "$1" |
    sed -n 's/^[[:space:]]*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)"[[:space:]]*$/\1/p'
}

# Prints the tag_name of the first release in the GitHub API answer in the file $1, else nothing.
tag_name() {
  tag_names "$1" | head -n 1
}

# Prints the highest by semver precedence (see precedes) of the tags in the file $1, one per line:
# the first of those, on a tie. Tags that are not vMAJOR.MINOR.PATCH[-PRERELEASE] are passed over;
# when there is none of that shape, the first tag, as the API lists it, else nothing.
highest_tag() {
  best=
  while IFS= read -r candidate; do
    printf '%s\n' "$candidate" | grep -Eq '^v[0-9]+[.][0-9]+[.][0-9]+(-[0-9A-Za-z.-]+)?$' || continue
    if [ -z "$best" ] || precedes "$best" "$candidate"; then best=$candidate; fi
  done < "$1"
  [ -n "$best" ] || best=$(head -n 1 "$1")
  [ -z "$best" ] || printf '%s\n' "$best"
}

# Sets an empty $tag to the newest release of $channel (ADR-0153, amendment of 2026-12-08):
# stable, the release GitHub marks latest, or nightly, the highest by semver of the first page of
# the API's list, pre-releases included (the list is ordered by creation, not by version), which
# stable takes too while there is no stable release, saying so on stderr; checks that $tag is a
# release tag, failing the step release.
release_tag() {
  if [ -z "$tag" ] && [ "$channel" != nightly ]; then
    url=$api/repos/$repo/releases/latest
    code=$(download -sSL -o "$work/latest.json" -w '%{http_code}' "$url" 2> "$work/latest.err") ||
      fail release "cannot fetch $url: $(cat "$work/latest.err")"
    case "$code" in
      200)
        tag=$(tag_name "$work/latest.json")
        [ -n "$tag" ] || fail release "$url names no tag_name" ;;
      404) echo "$repo has no stable release yet: channel stable takes the newest release, as channel nightly does" >&2 ;;
      *) fail release "cannot fetch $url: HTTP $code" ;;
    esac
  fi
  if [ -z "$tag" ]; then
    fetch "$api/repos/$repo/releases?per_page=30" "$work/releases.json" release
    tag_names "$work/releases.json" > "$work/releases.tags"
    tag=$(highest_tag "$work/releases.tags")
    [ -n "$tag" ] || fail release "$repo has no release yet; pass --release-dir DIR, an unpacked release directory such as the artifact paseka-x86_64-unknown-linux-musl of the latest green main"
  fi
  case "$tag" in
    "" | -* | *[!A-Za-z0-9._-]*) fail release "$tag is not a release tag" ;;
  esac
}

# Exits 0 when the version of the tag $1 precedes that of the tag $2 by semver precedence, each
# vMAJOR.MINOR.PATCH with an optional -PRERELEASE (a release before its pre-releases' order:
# v0.1.0-alpha.12 < v0.1.0 < v0.1.1-nightly.20261212 < v0.1.1); 1 otherwise, also when either is
# of another shape.
precedes() {
  awk -v a="$1" -v b="$2" '
    function version(t, p,   i, n, c) {
      sub(/^v/, "", t)
      p["pre"] = ""
      i = index(t, "-")
      if (i) { p["pre"] = substr(t, i + 1); t = substr(t, 1, i - 1) }
      n = split(t, c, "[.]")
      if (n != 3) return 0
      for (i = 1; i <= 3; i++) { if (c[i] !~ /^[0-9]+$/) return 0; p[i] = c[i] + 0 }
      return 1
    }
    function pre(x, y,   xs, ys, nx, ny, i, xn, yn) {
      if (x == y) return 0
      if (x == "") return 1
      if (y == "") return -1
      nx = split(x, xs, "[.]"); ny = split(y, ys, "[.]")
      for (i = 1; i <= nx && i <= ny; i++) {
        if (xs[i] == ys[i]) continue
        xn = xs[i] ~ /^[0-9]+$/; yn = ys[i] ~ /^[0-9]+$/
        if (xn && yn) return xs[i] + 0 < ys[i] + 0 ? -1 : 1
        if (xn) return -1
        if (yn) return 1
        return "" xs[i] < "" ys[i] ? -1 : 1
      }
      return nx < ny ? -1 : (nx > ny ? 1 : 0)
    }
    BEGIN {
      if (!version(a, pa) || !version(b, pb)) exit 1
      for (i = 1; i <= 3; i++) if (pa[i] != pb[i]) exit (pa[i] < pb[i] ? 0 : 1)
      exit (pre(pa["pre"], pb["pre"]) < 0 ? 0 : 1)
    }'
}

# Fails the step release when the install record $1 names a release newer than $tag, the newest of
# $channel: an upgrade only goes forward (ADR-0173, amendment of 2026-12-07). The record's identity
# is `git describe` of the installed build, its tag with -N-g<commit> after it.
no_downgrade() {
  if [ ! -f "$1" ] || [ -L "$1" ] || [ ! -r "$1" ]; then return 0; fi
  installed=$(sed -n 's/^identity //p' "$1" 2> /dev/null | head -n 1)
  installed_tag=$(printf '%s\n' "$installed" | sed 's/-[0-9][0-9]*-g[0-9a-f][0-9a-f]*\(-dirty\)\{0,1\}$//')
  if [ -n "$installed_tag" ] && precedes "$tag" "$installed_tag"; then
    if [ "$channel" = nightly ]; then
      fail release "this account runs $installed_tag, newer than $tag, the newest release of channel nightly, and paseka has no downgrades; rerun with --tag $installed_tag to keep this one"
    fi
    fail release "this account runs $installed_tag, newer than $tag, the newest release of channel $channel, and paseka has no downgrades; rerun with --channel nightly to stay on the newest releases, or with --tag $installed_tag to keep this one"
  fi
}

# Sets $release to the unpacked release: --release-dir, or the archive of $tag (by default the
# newest release) checked against its .sha256 line and unpacked into $work/release.
release_step() {
  if [ -z "$release" ]; then
    need curl curl
    release_tag
    mkdir "$work/download" "$work/release"
    base=$github/$repo/releases/download/$tag
    fetch "$base/$asset" "$work/download/$asset" download
    fetch "$base/$asset.sha256" "$work/download/$asset.sha256" download
    line=$(head -n 1 "$work/download/$asset.sha256")
    want=${line%% *}
    named=${line#"$want"}
    named=${named#" "}
    named=${named#[ *]}
    case "$want" in
      *[!0-9a-f]*) fail download "$asset.sha256 of $tag is not a sha256 line: $line" ;;
    esac
    [ "${#want}" -eq 64 ] || fail download "$asset.sha256 of $tag is not a sha256 line: $line"
    [ "$named" = "$asset" ] || fail download "$asset.sha256 of $tag names $named, not $asset"
    got=$(sha256sum < "$work/download/$asset" 2>&1) || fail download "$got"
    [ "${got%% *}" = "$want" ] || fail download "$asset of $tag does not match its .sha256; nothing was written"
    echo "checked $asset of $tag against its .sha256"
    reason=$(tar -xzf "$work/download/$asset" -C "$work/release" 2>&1) ||
      fail download "cannot unpack $asset: $reason"
    release=$work/release
  fi
  [ -d "$release" ] || fail release "$release is not a directory"
  release=$(cd "$release" && pwd) || fail release "cannot resolve $release"
}

# Sets $here to the directory of this script when $0 is a readable file bootstrap.sh beside
# install.sh, paseka.toml.in and systemd/ (a checkout, or an unpacked source archive), else to
# nothing. A shell reading this script from a pipe has its own name in $0.
checkout() {
  here=""
  case "$0" in
    bootstrap.sh | */bootstrap.sh)
      if [ -f "$0" ] && [ -r "$0" ]; then here=$(dirname "$0"); fi ;;
  esac
  if [ -z "$here" ] || [ ! -f "$here/install.sh" ] || [ ! -f "$here/paseka.toml.in" ] || [ ! -d "$here/systemd" ]; then
    here=""
  fi
}

# Unpacks the source archive of $tag into $work/source and sets $deploy to its deploy/, which
# must hold install.sh, paseka.toml.in and bootstrap.sh.
source_step() {
  mkdir "$work/source"
  fetch "$github/$repo/archive/refs/tags/$tag.tar.gz" "$work/source.tar.gz" source
  reason=$(tar -xzf "$work/source.tar.gz" -C "$work/source" 2>&1) ||
    fail source "cannot unpack the source archive of $tag: $reason"
  set -- "$work/source"/*
  { [ "$#" -eq 1 ] && [ -f "$1/deploy/install.sh" ] && [ -f "$1/deploy/paseka.toml.in" ] &&
    [ -f "$1/deploy/bootstrap.sh" ]; } ||
    fail source "the source archive of $tag holds no deploy/install.sh, deploy/paseka.toml.in and deploy/bootstrap.sh"
  deploy=$1/deploy
}

# Sets $deploy to the absolute directory of install.sh, the units, paseka.toml.in and
# bootstrap.sh: this script's in a checkout, else the source archive of $tag.
deploy_step() {
  checkout
  if [ -n "$here" ]; then
    deploy=$(cd "$here" && pwd) || fail source "cannot resolve $here"
  elif [ -n "$tag" ]; then
    source_step
  else
    fail source "with --release-dir, run deploy/bootstrap.sh of a checkout, whose deploy/install.sh installs the release"
  fi
}

# Sets $tty, $lang with its texts and $provider from the flags, the record, the terminal or the
# current $toml, and checks them.
language_step() {
  tty=0
  if (true < /dev/tty) 2> /dev/null; then tty=1; fi
  if [ -z "$lang" ]; then
    lang_default
    if [ "$tty" -eq 1 ]; then
      ask "Language / Язык (ru, en)" "$lang"
      lang=$answer
    fi
  fi
  case "$lang" in
    ru)
      default_name="Ботик"
      ask_token="Токен Telegram-бота от @BotFather"
      ask_keep=" (Enter оставит текущий)"
      ask_owner="Ваш id пользователя Telegram (цифры; отправьте /start боту @userinfobot, он ответит вашим id)"
      ask_name="Имя бота"
      language_name=Russian ;;
    en)
      default_name="Buzz"
      ask_token="Telegram bot token from @BotFather"
      ask_keep=" (Enter keeps the current one)"
      ask_owner="Your Telegram user id (digits; send /start to the bot @userinfobot and it replies with your id)"
      ask_name="Bot name"
      language_name=English ;;
    *) fail answers "the language must be ru or en, got $lang" ;;
  esac
  provider_step
}

# Sets $provider: --provider, else $recorded_provider, else the answer of a fresh install (Enter
# and no terminal take claude). Fails on a change of the recorded provider before any write.
provider_step() {
  if [ -z "$provider" ]; then
    provider=${recorded_provider:-claude}
    if [ -z "$recorded_provider" ] && [ "$tty" -eq 1 ]; then
      message ask_provider "Your model subscription (claude, chatgpt)"
      ask "$text" claude
      provider=$answer
    fi
  fi
  case "$provider" in
    claude | chatgpt) ;;
    *) fail answers "the provider must be claude or chatgpt, got $provider" ;;
  esac
  if [ -n "$recorded_provider" ] && [ "$provider" != "$recorded_provider" ]; then
    fail provider "the install runs the provider $recorded_provider, not $provider: this release does not switch an installed provider; nothing was written"
  fi
}

# Sets $token, $owner and $name from the flags, the terminal ($tty), or the current $toml and
# $tokenfile, and checks them.
answers_step() {
  if [ -n "$token_from" ]; then
    { [ -f "$token_from" ] && [ -r "$token_from" ]; } || fail answers "cannot read the token file $token_from"
    token=$(head -n 1 "$token_from" | tr -d ' \t\r')
  elif [ "$tty" -eq 1 ]; then
    if [ -f "$tokenfile" ]; then
      ask_secret "$ask_token$ask_keep"
      token=$answer
      if [ -z "$token" ]; then token=$(head -n 1 "$tokenfile" | tr -d ' \t\r'); fi
    else
      ask_secret "$ask_token"
      token=$answer
    fi
  elif [ -f "$tokenfile" ]; then
    token=$(head -n 1 "$tokenfile" | tr -d ' \t\r')
  else
    fail answers "no terminal to ask for the bot token: pass --token-file FILE"
  fi
  bot_id=${token%%:*}
  bot_key=${token#*:}
  valid=1
  case "$token" in
    *:*) ;;
    *) valid=0 ;;
  esac
  case "$bot_id" in
    "" | *[!0-9]*) valid=0 ;;
  esac
  case "$bot_key" in
    "" | *[!A-Za-z0-9_-]*) valid=0 ;;
  esac
  [ "$valid" -eq 1 ] || fail answers "the bot token is not of the form <digits>:<letters, digits, _ or ->"

  if [ -z "$owner" ]; then
    owner=$(current owner_ids)
    if [ "$tty" -eq 1 ]; then
      ask "$ask_owner" "$owner"
      owner=$answer
    fi
    [ -n "$owner" ] || fail answers "no terminal to ask for the owner's Telegram id: pass --owner-id ID"
  fi
  case "$owner" in
    "" | 0* | *[!0-9]*) fail answers "the owner's Telegram id must be a positive integer, got $owner" ;;
  esac
  [ "${#owner}" -le 19 ] || fail answers "the owner's Telegram id must be a positive integer, got $owner"

  if [ -z "$name" ]; then
    name=$(current bot_name)
    name=${name:-$default_name}
    if [ "$tty" -eq 1 ]; then
      ask "$ask_name" "$name"
      name=$answer
    fi
  fi
  case "$name" in
    "" | *'"'* | *\\*) fail answers "the bot name must be a non-empty name without \" or \\, got $name" ;;
  esac
  if [ "$(printf '%s' "$name" | LC_ALL=C tr -d '[:cntrl:]')" != "$name" ] || [ "${#name}" -gt 64 ]; then
    fail answers "the bot name must be at most 64 bytes long, without control characters"
  fi
}

# Puts the drop-in $1 at $2 (mode 0644), naming what it did; a new one joins $files.
dropin() {
  reason=$(mkdir -p "${2%/*}" 2>&1) || fail units "$reason"
  existed=0
  if [ -e "$2" ]; then existed=1; fi
  put "$1" "$2" 0644
  if [ "$wrote" -eq 0 ]; then
    echo "unchanged $2"
    return 0
  fi
  dropins_changed=1
  if [ "$existed" -eq 1 ]; then
    echo "replaced $2"
  else
    echo "installed $2"
    if ! listed "$2" "$files"; then files="$files$2$nl"; fi
  fi
}

# Profile full of provider claude sets the hive up (ADR-0158) while there is no hive.toml, the
# release ships the hive and python3 3.12 or newer, which install.sh needs for it, is on PATH:
# sets $hive to hive then, else empty, and $servers to the engine's mcp_servers, the current list
# with hive added on that run, which takes engine.mcp_servers from the template like an answer.
# Profile full of provider chatgpt says in one line why it has no hive.
hive_plan() {
  hive="" servers=plugins
  if [ "$profile" = full ] && [ "$provider" = chatgpt ]; then
    echo "left the hive out: its heads need a Claude account, and this release does not run the hive on ChatGPT"
  elif [ "$profile" = full ] && [ ! -e "$confdir/hive.toml" ] && [ ! -L "$confdir/hive.toml" ] &&
    [ -f "$release/hive-py/bin/paseka-hive" ] && command -v python3 > /dev/null 2>&1 &&
    python3 -I -c 'import sys; sys.exit(sys.version_info < (3, 12))' > /dev/null 2>&1 < /dev/null; then
    hive=hive
  fi
  [ -n "$hive" ] || return 0
  if [ -f "$toml" ] && grep -q '^[[:space:]]*mcp_servers[[:space:]]*=' "$toml"; then
    servers=$(toml_string "$toml" engine mcp_servers)
  fi
  case ",$(printf '%s' "$servers" | tr -d ' \t')," in
    *,hive,*) ;;
    ,,) servers=hive ;;
    *) servers="$servers, hive" ;;
  esac
  asked="$asked engine.mcp_servers"
}

# Makes the file $1 (mode 0600) with a new random token of 64 hex characters and no newline unless
# it exists; sets $made to 1 when it made one. The token is never printed.
token_file() {
  made=0
  if [ -s "$1" ]; then
    chmod 0600 "$1" || fail hive "cannot chmod $1"
    return 0
  fi
  # The mode is set before the token is written: a default ACL of the directory overrides umask.
  reason=$( { (umask 077 && : > "$1.new.$$") && chmod 0600 "$1.new.$$" &&
    head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n' > "$1.new.$$" &&
    mv -f "$1.new.$$" "$1"; } 2>&1 ) || { rm -f "$1.new.$$"; fail hive "cannot write $1: $reason"; }
  made=1
}

# Sets $claude to the Claude Code the hive's heads run: $bindir/claude, else the claude on PATH;
# without either it runs Claude Code's installer ($claude_installer, PASEKA_CLAUDE_INSTALLER), which
# puts it at $bindir/claude, and on a failure says so in one line and goes on: the heads need it, the
# rest of the install does not.
claude_step() {
  claude=$bindir/claude
  if [ -x "$claude" ]; then return 0; fi
  if found=$(command -v claude 2> /dev/null); then
    case "$found" in
      /*) claude=$found; return 0 ;;
    esac
  fi
  how="install it with curl -fsSL https://claude.ai/install.sh | bash, then the hive's heads run"
  if ! command -v bash > /dev/null 2>&1; then
    echo "no Claude Code for the hive's heads: its installer needs bash; $how"
    return 0
  fi
  if ! said=$(download -fsSL -o "$work/claude-install.sh" "$claude_installer" 2>&1); then
    echo "no Claude Code for the hive's heads: cannot fetch $claude_installer: $(printf '%s' "$said" | tail -n 1); $how"
    return 0
  fi
  if ! said=$(cd "$work" && bash "$work/claude-install.sh" 2>&1 < /dev/null) || [ ! -x "$claude" ]; then
    echo "no Claude Code for the hive's heads: $claude_installer did not install $claude: $(printf '%s' "$said" | tail -n 1); $how"
    return 0
  fi
  echo "installed Claude Code into $claude for the hive's heads with $claude_installer"
}

# Profile full on the run hive_plan chose: the hive's state directories, the owner inbox's producer
# key, the hive's texts (the release's samples without their SAMPLE line) in hive-texts/, the tokens of paseka-hive-mcp and the env file
# the engine sends it, the hive's script env file, the watchdog's hive-watchdog.env, Claude Code and
# the heads' $bindir/claude-hive (recorded like the unit files), each kept when it exists; then
# hive.toml from hive.toml.in, put in place only once the hive's migrate accepts it and made its
# store. A rerun finds hive.toml and writes none of them again, but Claude Code while the recorded
# claude-hive finds none.
hive_step() {
  wrapper=$bindir/claude-hive
  if [ -z "$hive" ]; then
    if [ "$profile" = full ] && listed "$wrapper" "$files" && [ ! -x "$bindir/claude" ] &&
      ! command -v claude > /dev/null 2>&1; then
      claude_step
    fi
    return 0
  fi
  if [ ! -L "$bindir/paseka-hive" ]; then
    echo "left the hive off: install.sh installed no hive"
    return 0
  fi
  hivestate=$statedir/hive
  secrets=$confdir/secrets
  reason=$(mkdir -p "$hivestate/cards" "$hivestate/out" "$hivestate/steward" "$hivestate/reports" \
    "$confdir/hive-texts" "$secrets" 2>&1 && chmod 0700 "$hivestate" "$secrets" 2>&1) || fail hive "$reason"
  for sample in "$release"/hive-py/texts/*.sample; do
    [ -f "$sample" ] || continue
    text=${sample##*/}
    text=$confdir/hive-texts/${text%.sample}
    [ ! -e "$text" ] || continue
    tail -n +2 "$sample" > "$work/text" || fail hive "cannot read $sample"
    put "$work/text" "$text" 0600
  done
  token_file "$secrets/hive-mcp.token"
  if [ ! -s "$secrets/hive-mcp.env" ] || [ "$made" -eq 1 ]; then
    { printf 'Authorization=Bearer ' && cat "$secrets/hive-mcp.token" && echo; } > "$work/hive-mcp.env" ||
      fail hive "cannot write $work/hive-mcp.env"
    put "$work/hive-mcp.env" "$secrets/hive-mcp.env" 0600
  fi
  if [ ! -e "$confdir/hive-scripts.env" ]; then
    : > "$work/scripts.env"
    put "$work/scripts.env" "$confdir/hive-scripts.env" 0600
  fi
  if [ ! -e "$confdir/hive-watchdog.env" ]; then
    printf 'HIVE_CLI=%s\nHIVE_CONFIG=%s\n' "$bindir/paseka-hive" "$confdir/hive.toml" > "$work/watchdog.env" ||
      fail hive "cannot write $work/watchdog.env"
    put "$work/watchdog.env" "$confdir/hive-watchdog.env" 0600
  fi
  claude_step
  if [ ! -e "$wrapper" ]; then
    fill "$deploy/claude-hive.in" "" CLAUDE="$claude" FRONT_TOKEN="$config_home/qb/credentials/hive-front.token" \
      > "$work/claude-hive" || fail hive "cannot fill $deploy/claude-hive.in"
    put "$work/claude-hive" "$wrapper" 0755
    if ! listed "$wrapper" "$files"; then files="$files$wrapper$nl"; fi
    echo "installed $wrapper, Claude Code $claude for the hive's heads on the qb gateway's front 127.0.0.1:18790"
  fi
  zone=""
  if [ -L /etc/localtime ]; then
    zone=$(readlink /etc/localtime) || zone=""
    zone=${zone##*zoneinfo/}
  fi
  case "$zone" in
    "" | /* | *..* | *[!A-Za-z0-9/_+-]*) zone=UTC ;;
  esac
  socket=$(toml_string "$toml" inbox socket)
  inbox=$(toml_string "$toml" inbox root)
  inbox=${inbox:-$statedir/inbox}
  # The owner inbox's producer key, which the hive signs its events with: made as paseka-inbox
  # makes it at its first start (32 random bytes, 0600), which then reads this one.
  if [ ! -e "$inbox/producer.key" ] && [ ! -L "$inbox/producer.key" ]; then
    reason=$( { (umask 077 && : > "$inbox/.producer.key.$$") && chmod 0600 "$inbox/.producer.key.$$" &&
      head -c 32 /dev/urandom > "$inbox/.producer.key.$$" &&
      mv -n "$inbox/.producer.key.$$" "$inbox/producer.key"; } 2>&1 ) ||
      { rm -f "$inbox/.producer.key.$$"; fail hive "cannot write $inbox/producer.key: $reason"; }
    rm -f "$inbox/.producer.key.$$"
  fi
  fill "$deploy/hive.toml.in" "" HIVE_STATE="$hivestate" INBOX_SOCKET="${socket:-$runtime/paseka/inbox.sock}" \
    PRODUCER_KEY="$inbox/producer.key" TZ="$zone" BIN="$bindir" CONF="$confdir" \
    RUNTIME_DIR="$runtime" HOME="$HOME" TOML="$toml" > "$work/hive.toml" || fail hive "cannot fill $deploy/hive.toml.in"
  staged=$confdir/.hive.toml.$$
  reason=$( { cp "$work/hive.toml" "$staged" && chmod 0600 "$staged"; } 2>&1 ) || { rm -f "$staged"; fail hive "$reason"; }
  if ! said=$(HIVE_CONFIG=$staged "$bindir/paseka-hive" migrate 2>&1 < /dev/null); then
    rm -f "$staged"
    fail hive "the hive refuses the hive.toml filled from $deploy/hive.toml.in, so none was written: $said"
  fi
  reason=$(mv -f "$staged" "$confdir/hive.toml" 2>&1) || { rm -f "$staged"; fail hive "$reason"; }
  changed=1
  echo "wrote $confdir/hive.toml for the hive's units, its texts in $confdir/hive-texts and the tokens of paseka-hive-mcp in $secrets; $said"
}

# The install for the account running this script.
account_main() {
  case "${HOME:-}" in
    /*) ;;
    *) fail account "HOME is not an absolute path" ;;
  esac
  case "${XDG_CONFIG_HOME:-}" in
    /*) config_home=$XDG_CONFIG_HOME ;;
    *) config_home=$HOME/.config ;;
  esac
  case "${XDG_STATE_HOME:-}" in
    /*) state_home=$XDG_STATE_HOME ;;
    *) state_home=$HOME/.local/state ;;
  esac
  case "${XDG_DATA_HOME:-}" in
    /*) data_home=$XDG_DATA_HOME ;;
    *) data_home=$HOME/.local/share ;;
  esac
  case "${XDG_CACHE_HOME:-}" in
    /*) backup_cache=$XDG_CACHE_HOME/paseka-backup ;;
    *) backup_cache=$HOME/.cache/paseka-backup ;;
  esac
  backup_data=$HOME/.local/share/paseka-backup
  hivedir=$data_home/paseka/hive
  manifest=$data_home/paseka/install.manifest
  modeldir=$data_home/paseka/garden/e5-small
  model=$modeldir/model.paseka-infer
  confdir=$config_home/paseka
  statedir=$state_home/paseka
  toml=$confdir/paseka.toml
  tokenfile=$confdir/telegram.token
  own=$confdir/bootstrap.record
  sums=$confdir/bootstrap.sha256
  channel_file=$confdir/bootstrap.channel
  channel_default "$confdir"
  bindir=$HOME/.local/bin
  record=$bindir/paseka-install.record
  unitdir=$config_home/systemd/user

  echo_off="" acct=""
  work=$(mktemp -d) || fail work "mktemp -d failed"
  trap cleanup EXIT
  trap 'exit 130' HUP INT TERM
  umask 077

  if [ "$uninstall_mode" -eq 1 ]; then
    uninstall
    exit 0
  fi

  case "${XDG_RUNTIME_DIR:-}" in
    /*) runtime=$XDG_RUNTIME_DIR ;;
    *) fail account "XDG_RUNTIME_DIR is not set: log in as the account (not su) so its user manager runs" ;;
  esac
  need sha256sum coreutils
  need tar tar
  need systemctl systemd

  release_step
  deploy_step
  locale=$deploy/bootstrap.ru.txt

  if ! verified=$(sh "$deploy/install.sh" --verify "$release" 2>&1 < /dev/null); then
    printf '%s\n' "$verified" >&2
    fail verify "deploy/install.sh --verify refused $release; nothing was written"
  fi
  printf '%s\n' "$verified"

  read_record
  if [ -z "$profile" ]; then profile=${recorded_profile:-full}; fi
  engine=$recorded_engine
  if [ "$system_engine" -eq 1 ]; then engine=system; fi
  if [ "$engine" = system ] && [ ! -f "$system_unit" ]; then
    fail engine "the engine's system unit $system_unit is missing; root installs it with bootstrap.sh --user ACCOUNT --profile system"
  fi
  language_step
  answers_step
  model_step
  hive_plan

  render > "$work/rendered" || fail config "cannot fill $deploy/paseka.toml.in"
  if [ -s "$toml" ]; then
    merge "$work/rendered" "$toml" "$work/refused" > "$work/paseka.toml" ||
      fail config "$toml: $(cat "$work/refused"); nothing was written"
  else
    cp "$work/rendered" "$work/paseka.toml" || fail config "cannot copy $work/rendered"
  fi
  reason=$(mkdir -p "$confdir" "$statedir/engine/brain/memories" "$statedir/engine/brain/skills" \
    "$statedir/inbox" "$statedir/telegram/attachments" "$statedir/feedback" 2>&1) || fail write "$reason"
  changed=0
  model_put
  backup=""
  if [ -f "$toml" ] && ! cmp -s "$work/paseka.toml" "$toml"; then
    stamp=$(date -u +%Y%m%dT%H%M%SZ) || fail write "date failed"
    backup=$toml.bak.$stamp
    n=1
    while [ -e "$backup" ]; do
      backup=$toml.bak.$stamp.$n
      n=$((n + 1))
    done
    reason=$(cp "$toml" "$backup" 2>&1 && chmod 0600 "$backup" 2>&1) || fail write "$reason"
  fi
  put "$work/paseka.toml" "$toml" 0600
  config_changed=$wrote
  if [ "$config_changed" -eq 1 ]; then
    changed=1
    if [ -n "$backup" ]; then echo "wrote $toml, the previous one kept as $backup"; else echo "wrote $toml"; fi
    toml_sum=$(sum_file "$toml")
    sums_set "$sums" "$toml" "$toml_sum"
  else
    echo "unchanged $toml"
  fi
  printf '%s\n' "$token" > "$work/token"
  put "$work/token" "$tokenfile" 0600
  token_changed=$wrote
  if [ "$wrote" -eq 1 ]; then changed=1; echo "wrote $tokenfile"; else echo "unchanged $tokenfile"; fi
  # The channel a rerun without --channel takes (ADR-0153, amendment of 2026-12-08); no unit reads it.
  printf '%s\n' "$channel" > "$work/channel"
  put "$work/channel" "$channel_file" 0600
  if [ "$wrote" -eq 1 ]; then echo "recorded the release channel $channel in $channel_file"; fi
  soulfile=$statedir/engine/brain/SOUL.md
  if [ ! -e "$soulfile" ]; then
    fill "$deploy/SOUL.md.in" "" BOT_NAME="$name" LANGUAGE="$language_name" > "$work/soul" ||
      fail write "cannot fill $deploy/SOUL.md.in"
    put "$work/soul" "$soulfile" 0600
    changed=1
    echo "wrote $soulfile"
  fi
  if [ ! -e "$statedir/inbox/ENABLED" ]; then
    reason=$(touch "$statedir/inbox/ENABLED" 2>&1) || fail write "$reason"
    changed=1
    echo "wrote $statedir/inbox/ENABLED"
  fi

  set --
  if [ "$sandbox" -eq 1 ]; then set -- --sandbox; fi
  if ! sh "$deploy/install.sh" "$@" "$release" < /dev/null > "$work/install.out" 2> "$work/install.err"; then
    cat "$work/install.out"
    cat "$work/install.err" >&2
    fail install "deploy/install.sh failed on $release"
  fi
  # install.sh ends with the systemctl steps for an operator, which this script runs itself, and
  # the part of its info line on the engine's user unit, which the system unit replaces, would
  # mislead.
  if [ "$engine" = system ]; then
    sed -e '/^next, as this account:$/,$d' -e "/^info: the engine's user unit /d" \
      -e "s/; the engine's user unit .*\$//" "$work/install.out"
  else
    sed '/^next, as this account:$/,$d' "$work/install.out"
  fi
  # A file install.sh removed, which its release no longer ships (ADR-0042 section 12), is a change
  # like one it installed; a removed unit file needs the reload of the account's user manager below,
  # never one of the system manager (system_reload).
  installed=0
  if grep -q -e '^installed ' -e '^replaced ' -e '^recorded ' -e '^switched the hive ' -e '^removed ' \
    "$work/install.out"; then
    installed=1
    changed=1
  fi
  units_changed=0
  if grep -q -e "^installed $unitdir/" -e "^replaced $unitdir/" -e "^removed $unitdir/" "$work/install.out"; then
    units_changed=1
  fi
  sed -n -e "s|^installed \\($unitdir/.*\\)\$|\\1|p" "$work/install.out" > "$work/new-files"
  while IFS= read -r file; do
    if ! listed "$file" "$files"; then files="$files$file$nl"; fi
  done < "$work/new-files"
  hive_step
  dropins_changed=0
  if [ "$engine" = system ]; then
    dropin "$deploy/systemd/system/user-engine-off.conf" "$unitdir/paseka-engine.service.d/90-system-unit.conf"
    for unit in $client_units; do
      dropin "$deploy/systemd/system/client-no-userns.conf" "$unitdir/$unit.service.d/90-system-engine.conf"
    done
  fi
  if [ "$dropins_changed" -eq 1 ]; then installed=1; changed=1; units_changed=1; fi
  enabled=$recorded
  save_record

  # The minimal units beside the system engine are what root's profile system installs.
  shown=$profile
  if [ "$engine" = system ] && [ "$profile" = minimal ]; then shown=system; fi
  units=$minimal_units
  if [ "$profile" = full ]; then units=$full_units; fi
  if [ "$provider" = claude ] && [ -f "$confdir/hive.toml" ] && [ -L "$bindir/paseka-hive" ]; then
    units="$units $hive_units"
  fi
  units=$(printf '%s' "$units" | tr -s ' \n' '  ')
  if [ "$provider" = chatgpt ]; then
    units=$(printf '%s' " $units " | sed -e 's/ paseka-hive-mcp\.service / /' -e 's/ paseka-hive-watchdog\.timer / /')
  fi
  if [ "$engine" = system ]; then
    units=$(printf '%s' " $units " | sed 's/ paseka-engine\.service / /')
  fi
  if has paseka-backup-replicate.service "$units"; then litestream_step; fi
  # The units left out go in one line, each with what it lacks; units of one reason share it.
  ready="" left="" group="" reason_of=""
  for unit in $units; do
    unit_lacks "$unit"
    if [ -z "$lacks" ]; then
      ready="$ready${ready:+ }$unit"
    elif [ "$lacks" = "$reason_of" ]; then
      group="$group, $unit"
    else
      if [ -n "$group" ]; then left="$left${left:+. }$group: $reason_of"; fi
      group=$unit reason_of=$lacks
    fi
  done
  if [ -n "$group" ]; then left="$left${left:+. }$group: $reason_of"; fi
  if [ -n "$left" ]; then echo "left out until what each lacks is there, then rerun bootstrap.sh: $left"; fi
  units=$ready
  extra="" fresh="" again=""
  for unit in $recorded; do
    has "$unit" "$units" || extra="$extra${extra:+ }$unit"
  done
  for unit in $units; do
    if has "$unit" "$recorded"; then
      case "$unit" in
        *.service) again="$again${again:+ }$unit" ;;
      esac
    else
      fresh="$fresh${fresh:+ }$unit"
    fi
  done
  if [ "$changed" -eq 0 ] && [ -z "$extra" ] && [ -z "$fresh" ]; then
    echo "nothing changed: the release, paseka.toml, the token file and the units of profile $shown are as they were"
    exit 0
  fi
  calls=""
  if [ "$units_changed" -eq 1 ]; then
    reason=$(systemctl --user daemon-reload 2>&1 < /dev/null) || fail units "systemctl --user daemon-reload: $reason"
    calls="daemon-reload"
  fi
  if [ -n "$extra" ]; then
    # shellcheck disable=SC2086 # unit names hold no space
    reason=$(systemctl --user disable --now $extra 2>&1 < /dev/null) || fail units "systemctl --user disable --now $extra: $reason"
    calls="$calls${calls:+; }disabled and stopped $extra (not in profile $shown)"
  fi
  enabled=""
  for unit in $recorded; do
    if has "$unit" "$units"; then enabled="$enabled${enabled:+ }$unit"; fi
  done
  save_record
  if [ -n "$fresh" ]; then
    # shellcheck disable=SC2086 # unit names hold no space
    reason=$(systemctl --user enable --now $fresh 2>&1 < /dev/null) || fail units "systemctl --user enable --now $fresh: $reason"
    enabled="$enabled${enabled:+ }$fresh"
    save_record
    calls="$calls${calls:+; }enabled and started $fresh"
  fi
  if [ -n "$again" ] && { [ "$installed" -eq 1 ] || [ "$config_changed" -eq 1 ] || [ "$token_changed" -eq 1 ] ||
    [ "$model_changed" -eq 1 ]; }; then
    if has paseka-engine.service "$again"; then turn_end "$bindir/paseka" status --config "$toml"; fi
    # shellcheck disable=SC2086 # unit names hold no space
    reason=$(systemctl --user restart $again 2>&1 < /dev/null) || fail units "systemctl --user restart $again: $reason"
    calls="$calls${calls:+; }restarted $again"
  fi

  # The goals' run (ADR-0189, amendment of 2026-12-19) is on from the install: with the hive set
  # up, paseka-aims register makes its series, or moves a kept one to the current schedule. A
  # failure leaves the install as it is and says how to make the series by hand.
  if [ "$provider" = claude ] && [ -f "$confdir/hive.toml" ] && [ -L "$bindir/paseka-hive" ] &&
    [ -x "$bindir/paseka-aims" ] && grep -q '^[[:space:]]*hive_command[[:space:]]*=' "$toml"; then
    if aims=$("$bindir/paseka-aims" register --config "$toml" 2>&1 < /dev/null); then
      echo "$aims"
    else
      echo "the goals' run has no series yet ($aims); make it with $bindir/paseka-aims register"
    fi
  fi

  identity=$(sed -n 's/^identity //p' "$record" | head -n 1)
  echo "installed paseka $identity, profile $shown, bot $name for the owner id $owner"
  echo "systemctl --user: ${calls:-no call}"
  echo "config $toml and bot token $tokenfile (mode 0600); rename the bot with engine.bot_name there"
  if [ "$provider" = claude ] && [ -L "$bindir/paseka-hive" ] && [ ! -f "$confdir/hive.toml" ]; then
    echo "the hive $("$bindir/paseka-hive" --version | sed 's/^paseka-hive //') is installed and off: write $confdir/hive.toml from $hivedir/current/config.example.toml and run bootstrap.sh again to start it (docs/install.md)"
  fi
  if [ "$engine" = system ]; then
    echo "the engine runs from the system unit $system_unit, which root starts and restarts"
  fi
  if [ -S "$runtime/qb-gateway/gateway.sock" ]; then
    echo "the engine reaches models through the qb gateway at $runtime/qb-gateway/gateway.sock and route main; check with $bindir/paseka doctor"
  else
    echo "no qb gateway at $runtime/qb-gateway/gateway.sock: root mode (bootstrap.sh --user $(id -un) as root) installs qb, qbd and the gateway with route main"
  fi
  echo "the CLI is $bindir/paseka: a shell without $bindir on PATH, such as a non-login one, runs it by that path, as $bindir/paseka doctor"
}

# Runs $@ as $user in its user manager's environment, from /, with no terminal input.
as_account() {
  on_account "$@" < /dev/null
}

# Runs $@ as $user in its user manager's environment, from /, with the caller's input.
on_account() {
  (
    cd / && exec runuser -u "$user" -- env -i HOME="$home" USER="$user" LOGNAME="$user" SHELL=/bin/sh \
      PATH="$PATH" LANG="${LANG:-C.UTF-8}" XDG_RUNTIME_DIR="/run/user/$uid" "$@"
  )
}

# Run by aput as $user: puts the file $1 at $2 with mode $3 by a rename unless $2 has its bytes,
# printing wrote or unchanged.
# shellcheck disable=SC2016 # expanded by the account's shell
account_put='if [ -f "$2" ] && cmp -s "$1" "$2"; then echo unchanged; exit 0; fi
cp "$1" "$2.new.$$" && chmod "$3" "$2.new.$$" && mv -f "$2.new.$$" "$2" && echo wrote'

# Puts the file $1 at $2 with mode $3 as $user; sets $wrote to 1 when it wrote.
aput() {
  said=$(as_account sh -c "$account_put" sh "$1" "$2" "$3" 2>&1) || fail qb "cannot write $2 as $user: $said"
  wrote=0
  if [ "$said" = wrote ]; then wrote=1; fi
}

# Whether the list $2, one entry per line, holds the line $1.
listed() {
  printf '%s' "$2" | grep -Fqx -e "$1"
}

# Sets the paths of $user's qb gateway files under $home.
qb_paths() {
  qbconf=$home/.config/qb
  qbcreds=$qbconf/credentials
  qbusage=$qbconf/usage
  gw=$qbconf/gateway.toml
  gwnew=$gw.new
  bearer=$qbcreds/qbd-bearer
  front=$qbcreds/hive-front.token
  aunits=$home/.config/systemd/user
  gwunit=$aunits/qb-gateway.service
  gwdrop=$aunits/qb-gateway.service.d/10-paseka-qb.conf
}

# Sets $qb_login, the gateway's login of the provider $1, and $cred, its credential file.
qb_login_of() {
  case "$1" in
    chatgpt) qb_login=chatgpt-1 ;;
    *) qb_login=anthropic-1 ;;
  esac
  cred=$qbcreds/$qb_login.json
}

# Reads the root record into $rprofile, $rprovider (empty without a record), $rlinger, $rdir,
# $rfiles (the engine's system files), $rqb, $rgroup, $rmember, $retc, $qfiles (qbd's files) and
# $afiles (the account's qb gateway files), each list one entry per line.
read_root_record() {
  rprofile="" rprovider="" rlinger=0 rdir=0 rfiles="" rqb=0 rgroup=0 rmember=0 retc=0 qfiles="" afiles=""
  [ -e "$rrecord" ] || return 0
  { [ -f "$rrecord" ] && [ -r "$rrecord" ]; } || fail record "cannot read $rrecord"
  rprovider=claude
  while IFS= read -r line || [ -n "$line" ]; do
    case "$line" in
      "profile minimal" | "profile full" | "profile system") rprofile=${line#profile } ;;
      "provider claude" | "provider chatgpt") rprovider=${line#provider } ;;
      "linger on") rlinger=1 ;;
      "dir $dropdir") rdir=1 ;;
      "file /etc/systemd/system/paseka-engine.service" | "file /etc/systemd/system/paseka-qb-proxy.socket" | \
        "file /etc/systemd/system/paseka-qb-proxy.service" | \
        "file /etc/systemd/system/paseka-system-alert@.service")
        rfiles="$rfiles${line#file }$nl" ;;
      "file $dropdir/"[0-9][0-9]-*.conf)
        case "${line#file "$dropdir"/}" in
          */* | *[!A-Za-z0-9._-]*) fail record "$rrecord has a malformed line: $line" ;;
        esac
        rfiles="$rfiles${line#file }$nl" ;;
      "qb $qb_bin") rqb=1 ;;
      "group $qb_group") rgroup=1 ;;
      "member $qb_group") rmember=1 ;;
      "dir $qb_etc") retc=1 ;;
      "file $qb_etc/qbd.toml" | "file /etc/systemd/system/qbd.socket" | "file /etc/systemd/system/qbd.service")
        qfiles="$qfiles${line#file }$nl" ;;
      "file $gw" | "file $gwunit" | "file $gwdrop") afiles="$afiles${line#file }$nl" ;;
      *) fail record "$rrecord has a malformed line: $line" ;;
    esac
  done < "$rrecord"
}

save_root_record() {
  {
    echo "profile $profile"
    if [ "$provider" != claude ]; then echo "provider $provider"; fi
    if [ "$rlinger" -eq 1 ]; then echo "linger on"; fi
    if [ "$rdir" -eq 1 ]; then echo "dir $dropdir"; fi
    if [ "$rqb" -eq 1 ]; then echo "qb $qb_bin"; fi
    if [ "$rgroup" -eq 1 ]; then echo "group $qb_group"; fi
    if [ "$rmember" -eq 1 ]; then echo "member $qb_group"; fi
    if [ "$retc" -eq 1 ]; then echo "dir $qb_etc"; fi
    printf '%s' "$rfiles$qfiles$afiles" | while IFS= read -r file; do
      [ -z "$file" ] || echo "file $file"
    done
  } > "$work/root.record" || fail record "cannot write $work/root.record"
  put "$work/root.record" "$rrecord" 0600
}

# Reloads the system manager, failing the step $1; called only after this script wrote, replaced or
# removed a system unit file of its own, so a run that changes none never reloads. It runs while
# the installing agent's sshd runs, and this script never touches ssh's units. systemd 255 (Ubuntu
# 24.04) loses a running service's state only when a reload turns a name it had loaded as a unit
# of its own into an alias of that service (systemd issues 14141 and 38817, fixed in v261); when
# the service's main process then exits, service_sigchld_event() meets a state it does not expect
# and PID 1 freezes. The hardening role met that when `systemctl enable ssh.service` linked the
# alias sshd.service, which cloud-init's units load. The units this script installs (qbd's, the
# engine's system unit and its qb proxy) are new names without Alias=, and their enable and
# disable, which reload as well, add or remove only .wants links.
system_reload() {
  reason=$(systemctl daemon-reload 2>&1 < /dev/null) || fail "$1" "systemctl daemon-reload: $reason"
}

# Starts the account's user manager and checks its runtime directory.
manager() {
  reason=$(systemctl start "user@$uid.service" 2>&1 < /dev/null) ||
    fail manager "systemctl start user@$uid.service: $reason"
  [ -d "/run/user/$uid" ] || fail manager "user@$uid.service runs without /run/user/$uid"
}

# Refuses, before any write, a symbolic link or an entry of another owner than $user among the
# account's files root reads.
account_files_step() {
  for path in "$home/.config" "$home/.config/paseka" "$toml" "$tokenfile"; do
    if [ -L "$path" ]; then
      fail account "$path is a symbolic link; root reads no link in the home of $user, nothing was written"
    fi
    if [ -e "$path" ]; then
      owner_uid=$(stat -c %u "$path" 2>&1) || fail account "stat $path: $owner_uid"
      [ "$owner_uid" = "$uid" ] ||
        fail account "$path is owned by uid $owner_uid, not by $user; root reads only the account's own files, nothing was written"
    fi
  done
}

# The value of the key $3 of the table [$2] in the file $1.
pin() {
  awk -v table="[$2]" -v key="$3" '
    /^\[/ { in_table = $0 == table; next }
    in_table && $1 == key && $2 == "=" { v = $3; gsub(/"/, "", v); print v; exit }
  ' "$1"
}

# The URL $1 with a https://github.com/ prefix moved to the base URL $github.
on_github() {
  case "$1" in
    https://github.com/*) printf '%s/%s\n' "$github" "${1#https://github.com/}" ;;
    *) printf '%s\n' "$1" ;;
  esac
}

# Whether the dotted version $1 is at least the dotted version $2.
at_least() {
  awk -v a="$1" -v b="$2" 'BEGIN {
    n = split(a, x, ".")
    m = split(b, y, ".")
    if (m > n) n = m
    for (i = 1; i <= n; i++) if (x[i] + 0 != y[i] + 0) exit !(x[i] + 0 > y[i] + 0)
    exit 0
  }'
}

# Fails unless $2 is a dotted version; $1 names its source.
version_of() {
  case "$2" in
    "" | .* | *. | *..* | *[!0-9.]*) fail qb "$1 names no version: $2" ;;
  esac
}

# Checks, writing only into $work, what the qb part of root mode needs: the pin of ecosystem.lock
# beside $deploy; $qb_have, the version of /usr/local/bin/qb; $qb_new, the pin's binary checked
# against its sha256 when no qb of the pin's version or higher is there; $qb_units, the units of
# qb's source archive at the pin; no qbd.toml but this script's; and --qb-token-url.
qb_check_step() {
  need curl curl
  lock=$deploy/../ecosystem.lock
  [ -f "$lock" ] || fail qb "no ecosystem.lock beside $deploy, which pins qb"
  qb_version=$(pin "$lock" products.qb version)
  qb_commit=$(pin "$lock" products.qb commit)
  qb_repo=$(pin "$lock" products.qb repo)
  qb_artifact=$(pin "$lock" products.qb artifact)
  qb_sha=$(pin "$lock" products.qb sha256)
  version_of "$lock" "$qb_version"
  case "$qb_commit$qb_sha" in
    *[!0-9a-f]*) fail qb "$lock pins no qb commit and sha256" ;;
  esac
  { [ "${#qb_commit}" -eq 40 ] && [ "${#qb_sha}" -eq 64 ]; } || fail qb "$lock pins no qb commit and sha256"
  for url in "$qb_repo" "$qb_artifact"; do
    case "$url" in
      https://*) ;;
      *) fail qb "$lock pins no https repository and artifact of qb" ;;
    esac
  done
  case "$qb_token_url" in
    *'"'* | *\\* | *[[:space:]]*) fail qb "--qb-token-url holds a quote, a backslash or a space" ;;
    "" | https://?* | http://127.0.0.1:443/* | http://localhost:443/* | "http://[::1]:443/"*) ;;
    *) fail qb "--qb-token-url must be https:// or http:// on a loopback host and port 443, got $qb_token_url" ;;
  esac
  if [ -e "$qb_etc/qbd.toml" ] && ! listed "$qb_etc/qbd.toml" "$qfiles"; then
    fail qb "$qb_etc/qbd.toml exists and this script did not write it; it sets up qbd only where there is none, nothing was written"
  fi

  qb_have="" qb_new=""
  if [ -e "$qb_bin" ]; then
    said=$("$qb_bin" --version 2>&1 < /dev/null) || fail qb "$qb_bin --version: $said"
    qb_have=$(printf '%s\n' "$said" | awk 'NR == 1 && $1 == "qb" { print $2 }')
    version_of "$qb_bin --version" "$qb_have"
  fi
  if [ -z "$qb_have" ] || ! at_least "$qb_have" "$qb_version"; then
    url=$(on_github "$qb_artifact")
    fetch "$url" "$work/qb" qb
    got=$(sha256sum < "$work/qb" 2>&1) || fail qb "$got"
    [ "${got%% *}" = "$qb_sha" ] ||
      fail qb "$url does not match the sha256 of qb $qb_version in ecosystem.lock; nothing was written"
    echo "checked qb $qb_version against the sha256 of ecosystem.lock"
    qb_new=$work/qb
  fi
  mkdir "$work/qb-source"
  url=$(on_github "$qb_repo")/archive/$qb_commit.tar.gz
  fetch "$url" "$work/qb-source.tar.gz" qb
  reason=$(tar -xzf "$work/qb-source.tar.gz" -C "$work/qb-source" 2>&1) ||
    fail qb "cannot unpack the source archive of qb at $qb_commit: $reason"
  set -- "$work/qb-source"/*
  qb_units=$1/deploy/systemd
  { [ "$#" -eq 1 ] && [ -f "$qb_units/qbd.socket" ] && [ -f "$qb_units/qbd.service" ] &&
    [ -f "$qb_units/qb-gateway.service" ]; } ||
    fail qb "the source archive of qb at $qb_commit holds no deploy/systemd/qbd.socket, qbd.service and qb-gateway.service"
}

# Installs the checked qb binary, the group qb-clients and $user's membership, recording what it
# made new; sets $qb_changed, and $qb_regroup when $user's running manager lacks the group.
qb_system_step() {
  qb_changed=0 qb_regroup=0
  if [ -n "$qb_new" ]; then
    [ -d "${qb_bin%/*}" ] || fail qb "${qb_bin%/*} is not a directory"
    reason=$( { cp "$qb_new" "$qb_bin.new.$$" && chmod 0755 "$qb_bin.new.$$" && mv -f "$qb_bin.new.$$" "$qb_bin"; } 2>&1 ) || {
      rm -f "$qb_bin.new.$$"
      fail qb "$reason"
    }
    qb_changed=1
    if [ -n "$qb_have" ]; then
      echo "replaced qb $qb_have at $qb_bin with $qb_version of the pin"
    else
      rqb=1
      save_root_record
      echo "installed qb $qb_version at $qb_bin"
    fi
  else
    echo "kept qb $qb_have at $qb_bin; the pin is $qb_version"
  fi
  if ! getent group "$qb_group" > /dev/null; then
    reason=$(groupadd --system "$qb_group" 2>&1 < /dev/null) || fail qb "groupadd $qb_group: $reason"
    rgroup=1
    save_root_record
    echo "created the group $qb_group"
  fi
  if ! id -Gn "$user" | tr ' ' '\n' | grep -Fqx -e "$qb_group"; then
    reason=$(usermod -aG "$qb_group" "$user" 2>&1 < /dev/null) || fail qb "usermod -aG $qb_group $user: $reason"
    rmember=1
    save_root_record
    echo "added $user to the group $qb_group"
    if systemctl is-active --quiet "user@$uid.service" < /dev/null; then qb_regroup=1; fi
  fi
}

# As $user: the qb config, credential and usage ledger directories (0700), the qbd bearer made once
# and kept 0600, for provider claude the front's token of the hive's heads likewise, and qb's
# gateway unit with its drop-in unless a unit this script did not install is there; gateway.toml is
# qb_config_step's. Sets $bearer_sha, $qb_unit_ours and $qb_units_changed.
qb_account_step() {
  reason=$(as_account install -d -m 0700 "$qbconf" "$qbcreds" "$qbusage" 2>&1) ||
    fail qb "cannot make $qbcreds and $qbusage as $user: $reason"
  # shellcheck disable=SC2016 # expanded by the account's shell
  made=$(as_account sh -c 'umask 077; [ -e "$1" ] && exec chmod 0600 "$1"
    : > "$1.new" && chmod 0600 "$1.new" && head -c 32 /dev/urandom | od -An -tx1 | tr -d " \n" > "$1.new" &&
    mv "$1.new" "$1" && echo made' sh "$bearer" 2>&1) ||
    fail qb "cannot write $bearer as $user: $made"
  if [ "$made" = made ]; then echo "wrote the qbd bearer $bearer (mode 0600)"; fi
  if [ "$provider" = claude ]; then
    # shellcheck disable=SC2016 # expanded by the account's shell
    made=$(as_account sh -c 'umask 077; [ -s "$1" ] && exec chmod 0600 "$1"
      : > "$1.new" && chmod 0600 "$1.new" && head -c 32 /dev/urandom | od -An -tx1 | tr -d " \n" > "$1.new" &&
      mv "$1.new" "$1" && echo made' sh "$front" 2>&1) ||
      fail qb "cannot write $front as $user: $made"
    if [ "$made" = made ]; then echo "wrote the token of the gateway's front for the hive's heads $front (mode 0600)"; fi
  fi
  said=$(as_account sha256sum "$bearer" 2>&1) || fail qb "sha256sum $bearer as $user: $said"
  bearer_sha=${said%% *}
  case "$bearer_sha" in
    *[!0-9a-f]*) fail qb "sha256sum $bearer printed no sum" ;;
  esac
  [ "${#bearer_sha}" -eq 64 ] || fail qb "sha256sum $bearer printed no sum"

  mkdir "$acct/qb" || fail work "cannot make $acct/qb"
  reason=$( { cp "$qb_units/qb-gateway.service" "$acct/qb/" && cp "$deploy/qb/qb-gateway.conf" "$acct/qb/${gwdrop##*/}" &&
    chown -R "$user:" "$acct/qb"; } 2>&1 ) || fail work "$reason"

  qb_unit_ours=1 qb_units_changed=0
  if as_account test -e "$gwunit" && ! listed "$gwunit" "$afiles"; then
    qb_unit_ours=0
    echo "kept $gwunit, which this script did not install"
    return 0
  fi
  # shellcheck disable=SC2016 # expanded by the account's shell
  reason=$(as_account sh -c 'umask 022; mkdir -p "$1"' sh "${gwdrop%/*}" 2>&1) || fail qb "cannot make ${gwdrop%/*} as $user: $reason"
  for file in "$gwunit" "$gwdrop"; do
    existed=0
    if as_account test -e "$file"; then existed=1; fi
    aput "$acct/qb/${file##*/}" "$file" 0644
    if [ "$wrote" -eq 0 ]; then
      echo "unchanged $file"
      continue
    fi
    qb_units_changed=1
    if [ "$existed" -eq 1 ]; then
      echo "replaced $file"
    else
      if ! listed "$file" "$afiles"; then afiles="$afiles$file$nl"; fi
      save_root_record
      echo "installed $file"
    fi
  done
}

# Sets $state, $base and $merged for one file of qb's config pair: $1 a copy of the file there
# (empty when there is none), $2 this release's file for this host, $3 the baseline release's, $4
# the sha256 $rsums holds for the file, $5 the one it holds for FILE.new and $6 1 when FILE.new is
# there. $base is the sha256 of the file as this script wrote it: $4, or without one that of $3,
# or that of FILE.new once the owner removed it from beside an edited file ($merged 1, as when the
# file took this release's bytes since this script wrote it: qb must read it again). $state is new
# (none there), same (the bytes of $2), clean (the bytes of $base), kept (edited, and $2 is the file
# it was written from: nothing to merge) or stale (edited, and this release changes it).
qb_file() {
  state=new base="" merged=0
  [ -n "$1" ] || return 0
  base=$4
  if [ -z "$base" ]; then base=$(sum_file "$3"); fi
  have=$(sum_file "$1")
  render=$(sum_file "$2")
  if [ -n "$5" ] && [ "$6" -eq 0 ] && [ "$have" != "$base" ]; then
    base=$5
    merged=1
  fi
  if [ "$have" = "$render" ]; then
    state=same
    if [ -n "$4" ] && [ "$4" != "$render" ]; then merged=1; fi
  elif [ "$have" = "$base" ]; then
    state=clean
  elif [ "$render" = "$base" ]; then
    state=kept
  else
    state=stale
  fi
}

# Prints the filled gateway.toml $1 with the line base_url = "$gw_base" right after its login's
# kind line when $gw_base is set: a base_url the current gateway.toml has there, as on a host
# whose login reaches the vendor through another endpoint, is this host's value, carried over
# like the login's token_url.
with_base() {
  # shellcheck disable=SC2016 # an awk program
  BASE_URL=$gw_base awk '
    { print }
    ($0 == "kind = \"oauth_anthropic\"" || $0 == "kind = \"chatgpt_oauth\"") && ENVIRON["BASE_URL"] != "" {
      print "base_url = \"" ENVIRON["BASE_URL"] "\""
    }
  ' "$1"
}

# Reads the qbd.toml $1 for the first model of each step of the role paseka: with $2 get, prints
# that of the difficulty $3, its id or `latest` for a family; with $2 set, prints the file with
# that of difficulty 0 replaced by $3 and that of difficulty 1 by $4, each when not empty, and the
# two lines on families and pins put before the first [[roles]] unless the file has them.
qb_models() {
  # shellcheck disable=SC2016 # an awk program
  MODE=$2 ONE=$3 TWO=${4:-} PINS=$qb_pins awk '
    BEGIN { model = "(model = \"[^\"]*\"|family = \"[^\"]*\", version = \"latest\")" }
    FNR == 1 { pass++ }
    pass == 1 { if (index($0, ENVIRON["PINS"])) noted = 1; next }
    /^\[/ { table = $1; step = ""; if (table == "[[roles]]") role = "" }
    table == "[[roles]]" && $1 == "name" { role = $3 }
    table == "[[roles.ladder]]" && $1 == "difficulty" { step = $3 }
    ENVIRON["MODE"] == "set" && table == "[[roles]]" && !noted && /^\[/ {
      print "# `family` with version \"latest\" follows the newest version the login serves (qb\047s ADR 0003)."
      print "# A model = \"<id>\" " ENVIRON["PINS"] " (--claude-opus, --claude-sonnet set one)."
      noted = 1
    }
    table == "[[roles.ladder]]" && role == "\"paseka\"" && (step == "0" || step == "1") && !done[step] &&
      !/^[ \t]*#/ && match($0, model) {
      done[step] = 1
      found = substr($0, RSTART, RLENGTH)
      if (ENVIRON["MODE"] == "get") {
        if (step != ENVIRON["ONE"]) next
        if (found ~ /^family/) found = "latest"
        gsub(/^model = "|"$/, "", found)
        print found
        exit
      }
      put = step == "0" ? ENVIRON["ONE"] : ENVIRON["TWO"]
      if (put != "") $0 = substr($0, 1, RSTART - 1) put substr($0, RSTART + RLENGTH)
    }
    ENVIRON["MODE"] == "set" { print }
  ' "$1" "$1"
}

# Prints the line part that names the model $2 (an id or latest) of the family $1.
qb_model_line() {
  if [ "$2" = latest ]; then
    printf 'family = "%s", version = "latest"' "$1"
  else
    printf 'model = "%s"' "$2"
  fi
}

# Sets $small_model and $main_model, what this run writes on the role's two steps: the flag's, else
# the model qbd.toml has there, else the latest; and $small_set and $main_set, the same where an
# edited file must change in place for it and empty where it stays: a flag was given, or the file
# says nothing of pins and has the model an earlier release wrote by default: 5.5, or 5.6 while the
# file has the sha256 $rsums holds for it, since no release wrote 5.6 when owners set it by hand.
qb_models_step() {
  noted=0 written=0
  if [ -n "$conf_old" ]; then
    if grep -Fq -e "$qb_pins" "$conf_old"; then noted=1; fi
    if [ "$(sum_file "$conf_old")" = "$(sum_of "$rsums" "$conf")" ]; then written=1; fi
  fi
  for step in 0 1; do
    family=sonnet flag=$qb_sonnet
    if [ "$step" -eq 1 ]; then family=opus flag=$qb_opus; fi
    model=$flag moved=$flag
    if [ -z "$model" ]; then
      if [ -n "$conf_old" ]; then
        model=$(qb_models "$conf_old" get "$step") || fail qbd "cannot read $conf_old"
      fi
      case "$noted$written$model" in
        0?"claude-$family-5-5" | 01"claude-$family-5-6") model=latest moved=latest ;;
      esac
      case "$model" in
        latest) ;;
        *[!A-Za-z0-9._-]*) model=latest ;;
        claude-*) ;;
        *) model=latest ;;
      esac
    fi
    line=$(qb_model_line "$family" "$model")
    if [ -n "$moved" ]; then moved=$line; fi
    if [ "$step" -eq 0 ]; then
      small_model=$line small_set=$moved
    else
      main_model=$line main_set=$moved
    fi
  done
}

# Puts $small_set and $main_set into $conf, which this run keeps, and nothing else; an edited one
# is first copied to qbd.toml.bak.<UTC time>. $conf_sum follows a file that is as this script wrote
# it.
qb_models_in_place() {
  if [ -z "$small_set$main_set" ]; then return 0; fi
  qb_models "$conf" set "$small_set" "$main_set" > "$work/qbd.models" || fail qbd "cannot read $conf"
  if cmp -s "$work/qbd.models" "$conf"; then return 0; fi
  kept_as=""
  if [ "$conf_state" != clean ]; then
    stamp=$(date -u +%Y%m%dT%H%M%SZ) || fail qbd "date failed"
    reason=$(cp "$conf" "$conf.bak.$stamp" 2>&1 && chmod 0644 "$conf.bak.$stamp" 2>&1) || fail qbd "$reason"
    kept_as="; the file before is $conf.bak.$stamp"
  fi
  put "$work/qbd.models" "$conf" 0644
  conf_changed=1
  if [ "$conf_state" = clean ]; then conf_sum=$(sum_file "$conf"); fi
  echo "set the models of the role paseka in $conf in place, the rest of it as it was$kept_as"
}

# One line on the models qbd.toml pins, if any, and one on a flag the file has no line for.
qb_models_said() {
  pinned=""
  for step in 0 1; do
    flag=$qb_sonnet want=--claude-sonnet
    if [ "$step" -eq 1 ]; then flag=$qb_opus want=--claude-opus; fi
    model=$(qb_models "$conf" get "$step") || fail qbd "cannot read $conf"
    if [ -n "$flag" ] && [ "$model" != "$flag" ]; then
      echo "$conf has no model of the role paseka on difficulty $step, so $want $flag changed nothing; set it there by hand"
    fi
    case "$model" in
      "" | latest) ;;
      *) pinned="$pinned${pinned:+, }$model ($want latest undoes it)" ;;
    esac
  done
  if [ -n "$pinned" ]; then echo "$conf pins $pinned; a pinned model does not follow new versions"; fi
}

# qb's config pair (ADR-0114 section 2, amendment of 2026-12-07): /etc/qb/qbd.toml and, as $user,
# gateway.toml, each filled from this release's template of the provider, in qb/ for claude and in
# qb/chatgpt/ for chatgpt, with this host's values: the login, the sha256 of the gateway's bearer,
# the account's paths and the login's token_url, --qb-token-url's or else the current
# gateway.toml's, and its base_url, the current gateway.toml's (with_base). A file there is as this
# script wrote it when it has the bytes whose sha256 $rsums holds for it or, with none, those of
# the template of $qb_baseline in qb/$qb_baseline filled the same way (the bearer's sha256 taken
# from that qbd.toml); that release installed only claude, so a chatgpt file never matches it. The
# claude template's two models are this host's values too (qb_models_step), and a qbd.toml that
# stays gets a moved one in place (qb_models_in_place).
# Such files are replaced, both or neither: an edited file this release changes stays, with one
# line naming FILE.new, this release's file to merge by hand, and holds the other one as it is too
# until the owner removes FILE.new; an edited one this release does not change stays, and so does
# a gateway.toml this script did not write, outside the pair. A
# qbd.toml that does not admit the gateway's bearer is replaced in any case, an edited one kept as
# qbd.toml.bak.<UTC time>. $rsums then holds the sha256 of each file as this script wrote it. Sets
# $gateway_changed and $conf_changed when a file the running qb reads changed.
qb_config_step() {
  conf=$qb_etc/qbd.toml
  confnew=$conf.new
  templates=$deploy/qb
  if [ "$provider" = chatgpt ]; then templates=$deploy/qb/chatgpt; fi
  baseline=$deploy/qb/$qb_baseline
  { [ -f "$baseline/gateway.toml.in" ] && [ -f "$baseline/qbd.toml.in" ]; } ||
    fail qb "$baseline lacks the qb templates of $qb_baseline"
  if [ ! -d "$qb_etc" ]; then
    reason=$(mkdir -m 0755 "$qb_etc" 2>&1) || fail qbd "$reason"
    retc=1
    save_root_record
  fi

  gw_old="" gw_url="" gw_base="" gw_there=0
  if as_account test -e "$gw"; then
    as_account cat "$gw" > "$work/gateway.old" || fail qb "cannot read $gw as $user"
    gw_old=$work/gateway.old
    gw_url=$(sed -n 's/^token_url = "\(.*\)"$/\1/p' "$gw_old" | head -n 1)
    case "$gw_url" in
      *'"'* | *\\* | *[[:space:]]*) gw_url="" ;;
    esac
    gw_base=$(sed -n 's/^base_url = "\(.*\)"$/\1/p' "$gw_old" | head -n 1)
    case "$gw_base" in
      *'"'* | *\\* | *[[:space:]]*) gw_base="" ;;
    esac
  fi
  if as_account test -e "$gwnew"; then gw_there=1; fi
  url=${qb_token_url:-$gw_url}
  keep=""
  if [ -n "$url" ]; then keep=token_url; fi
  fill "$templates/gateway.toml.in" "$keep" RUNTIME_DIR="/run/user/$uid" CREDENTIALS="$qbcreds" \
    LOGIN="$qb_login" TOKEN_URL="$url" USAGE="$qbusage" > "$work/gateway.fill" ||
    fail qb "cannot fill $templates/gateway.toml.in"
  with_base "$work/gateway.fill" > "$work/gateway.toml" || fail qb "cannot write $work/gateway.toml"
  keep=""
  if [ -n "$gw_url" ]; then keep=token_url; fi
  fill "$baseline/gateway.toml.in" "$keep" RUNTIME_DIR="/run/user/$uid" CREDENTIALS="$qbcreds" \
    LOGIN="$qb_login" TOKEN_URL="$gw_url" > "$work/gateway.fill" || fail qb "cannot fill $baseline/gateway.toml.in"
  with_base "$work/gateway.fill" > "$work/gateway.base" || fail qb "cannot write $work/gateway.base"
  conf_old="" conf_bearer="" conf_there=0
  if [ -e "$conf" ]; then
    conf_old=$conf
    conf_bearer=$(sed -n 's/^bearer_sha256 = "\([0-9a-f]*\)"$/\1/p' "$conf" | head -n 1)
  fi
  if [ -e "$confnew" ]; then conf_there=1; fi
  small_model="" main_model="" small_set="" main_set=""
  if [ "$provider" = claude ]; then qb_models_step; fi
  fill "$templates/qbd.toml.in" "" LOGIN="$qb_login" BEARER_SHA256="$bearer_sha" SMALL_MODEL="$small_model" \
    MAIN_MODEL="$main_model" > "$work/qbd.toml" ||
    fail qbd "cannot fill $templates/qbd.toml.in"
  fill "$baseline/qbd.toml.in" "" LOGIN="$qb_login" BEARER_SHA256="${conf_bearer:-$bearer_sha}" > "$work/qbd.base" ||
    fail qbd "cannot fill $baseline/qbd.toml.in"

  qb_file "$gw_old" "$work/gateway.toml" "$work/gateway.base" "$(sum_of "$rsums" "$gw")" \
    "$(sum_of "$rsums" "$gwnew")" "$gw_there"
  gw_state=$state gw_sum=$base gateway_changed=$merged
  if [ -n "$gw_old" ] && ! listed "$gw" "$afiles"; then gw_state=foreign gw_sum="" gateway_changed=0; fi
  qb_file "$conf_old" "$work/qbd.toml" "$work/qbd.base" "$(sum_of "$rsums" "$conf")" \
    "$(sum_of "$rsums" "$confnew")" "$conf_there"
  conf_state=$state conf_sum=$base conf_changed=$merged
  # A qbd.toml that does not admit the gateway's bearer cuts qb off whatever its state, so it is
  # replaced even while gateway.toml waits to be merged, and gateway.toml then follows it.
  if [ -n "$conf_old" ] && ! grep -Fqx -e "bearer_sha256 = \"$bearer_sha\"" "$conf"; then
    if [ "$conf_state" = kept ] || [ "$conf_state" = stale ]; then
      stamp=$(date -u +%Y%m%dT%H%M%SZ) || fail qbd "date failed"
      reason=$(cp "$conf" "$conf.bak.$stamp" 2>&1 && chmod 0644 "$conf.bak.$stamp" 2>&1) || fail qbd "$reason"
      kept_as="; the previous one kept as $conf.bak.$stamp"
    else
      kept_as=""
    fi
    put "$work/qbd.toml" "$conf" 0644
    conf_state=replaced conf_changed=1
    echo "replaced $conf: it did not admit the gateway's bearer $bearer$kept_as"
  fi

  wanted=$(sum_file "$work/qbd.toml")
  confnew_sum=""
  case "$conf_state" in
    new)
      put "$work/qbd.toml" "$conf" 0644
      if ! listed "$conf" "$qfiles"; then qfiles="$qfiles$conf$nl"; fi
      save_root_record
      conf_changed=1 conf_sum=$wanted
      echo "wrote $conf" ;;
    replaced) conf_sum=$wanted ;;
    clean)
      if [ "$gw_state" = stale ]; then
        echo "kept $conf as bootstrap.sh wrote it until $gw is merged: the two change together"
      else
        put "$work/qbd.toml" "$conf" 0644
        conf_changed=1 conf_sum=$wanted
        echo "upgraded $conf to this release's file for this host: it was as bootstrap.sh wrote it"
      fi ;;
    stale)
      put "$work/qbd.toml" "$confnew" 0644
      confnew_sum=$wanted
      echo "kept $conf, edited since bootstrap.sh wrote it: merge $confnew, this release's file for this host, into it by hand, then remove $confnew and run bootstrap.sh again" ;;
    *)
      if [ "$conf_state" = same ]; then conf_sum=$wanted; fi
      qb_kept "$conf" "$conf_state" "$conf_changed" ;;
  esac

  if [ "$provider" = claude ]; then
    case "$conf_state" in
      new | replaced) ;;
      *) qb_models_in_place ;;
    esac
    qb_models_said
  fi

  wanted=$(sum_file "$work/gateway.toml")
  gwnew_sum=""
  case "$gw_state" in
    new)
      gw_put "$gw"
      if ! listed "$gw" "$afiles"; then afiles="$afiles$gw$nl"; fi
      save_root_record
      gateway_changed=1 gw_sum=$wanted
      echo "wrote $gw" ;;
    clean)
      if [ "$conf_state" = stale ]; then
        echo "kept $gw as bootstrap.sh wrote it until $conf is merged: the two change together"
      else
        gw_put "$gw"
        gateway_changed=1 gw_sum=$wanted
        echo "upgraded $gw to this release's file for this host: it was as bootstrap.sh wrote it"
      fi ;;
    stale)
      gw_put "$gwnew"
      gwnew_sum=$wanted
      echo "kept $gw, edited since bootstrap.sh wrote it: merge $gwnew, this release's file for this host, into it by hand, then remove $gwnew and run bootstrap.sh again" ;;
    foreign) echo "kept $gw, which this script did not write" ;;
    *)
      if [ "$gw_state" = same ]; then gw_sum=$wanted; fi
      qb_kept "$gw" "$gw_state" "$gateway_changed" ;;
  esac

  # A FILE.new this script offered goes once its file is no longer edited against this release.
  if [ -z "$gwnew_sum" ] && [ "$gw_there" -eq 1 ] && [ -n "$(sum_of "$rsums" "$gwnew")" ]; then
    reason=$(as_account rm -f "$gwnew" 2>&1) || fail qb "cannot remove $gwnew as $user: $reason"
    echo "removed $gwnew"
  fi
  if [ -z "$confnew_sum" ] && [ "$conf_there" -eq 1 ] && [ -n "$(sum_of "$rsums" "$confnew")" ]; then
    rm -f "$confnew" || fail qbd "cannot remove $confnew"
    echo "removed $confnew"
  fi
  sums_set "$rsums" "$gw" "$gw_sum"
  sums_set "$rsums" "$gwnew" "$gwnew_sum"
  sums_set "$rsums" "$conf" "$conf_sum"
  sums_set "$rsums" "$confnew" "$confnew_sum"
}

# The line on the file $1 of qb's config pair that stays as it is, in the state $2 (same or kept)
# of qb_file; $3 is 1 when the owner changed it since this script wrote it, which qb reads at its
# restart.
qb_kept() {
  if [ "$3" -eq 1 ]; then
    echo "took $1 as merged by hand since bootstrap.sh wrote it; qb restarts to read it"
  elif [ "$2" = same ]; then
    echo "unchanged $1"
  else
    echo "kept $1, edited since bootstrap.sh wrote it; this release has no change for it"
  fi
}

# Puts this release's gateway.toml for this host at $1 as $user (mode 0600).
gw_put() {
  reason=$( { cp "$work/gateway.toml" "$acct/qb/gateway.toml" && chown "$user:" "$acct/qb/gateway.toml"; } 2>&1 ) ||
    fail work "$reason"
  aput "$acct/qb/gateway.toml" "$1" 0600
}

# Before a restart of qbd.service, $user's qb-gateway.service or its manager, once per run: a
# gateway that starts again makes its runtime directory, and with it the socket, anew, so an
# engine that runs on keeps reaching for a socket that is gone, and a restart of qbd or of the
# gateway cuts a running turn's model call. So it stops the running engine, the system unit or
# else $user's user unit, after turn_end's wait for the owner's turn; the stop drains it
# (ADR-0170): no turn starts, a running one ends within its bound and a queued one goes back to
# its channel, which holds it until the engine is back. Sets $engine_stopped to system, user or
# none; engine_start, or cleanup on a failure, starts it again.
engine_stop() {
  [ -z "$engine_stopped" ] || return 0
  engine_stopped=none
  if systemctl is-active --quiet paseka-engine.service < /dev/null; then
    stopped=system
  elif as_account systemctl --user is-active --quiet paseka-engine.service 2> /dev/null; then
    stopped=user
  else
    return 0
  fi
  turn_end as_account "$home/.local/bin/paseka" status --config "$home/.config/paseka/paseka.toml"
  if [ "$stopped" = system ]; then
    engine_stopped=system
    reason=$(systemctl stop paseka-engine.service 2>&1 < /dev/null) ||
      fail engine "systemctl stop paseka-engine.service: $reason"
    calls="$calls${calls:+; }stopped paseka-engine.service"
  else
    engine_stopped=user
    reason=$(as_account systemctl --user stop paseka-engine.service 2>&1) ||
      fail engine "systemctl --user stop paseka-engine.service as $user: $reason"
    calls="$calls${calls:+; }stopped paseka-engine.service of $user"
  fi
  echo "stopped the engine, which drained its turns, before qb restarts; it starts again once qb is back"
}

# Starts the engine engine_stop stopped, unless the account install or the system unit's step
# started it already.
engine_start() {
  stopped=$engine_stopped
  engine_stopped=none
  if [ "$stopped" = system ] && ! systemctl is-active --quiet paseka-engine.service < /dev/null; then
    reason=$(systemctl start paseka-engine.service 2>&1 < /dev/null) ||
      fail engine "systemctl start paseka-engine.service: $reason"
    calls="$calls${calls:+; }started paseka-engine.service"
  elif [ "$stopped" = user ] && ! as_account systemctl --user is-active --quiet paseka-engine.service 2> /dev/null; then
    reason=$(as_account systemctl --user start paseka-engine.service 2>&1) ||
      fail engine "systemctl --user start paseka-engine.service as $user: $reason"
    calls="$calls${calls:+; }started paseka-engine.service of $user"
  fi
}

# qb's qbd units of the pin, then qbd.socket enabled, or qbd restarted when they, qb or qbd.toml
# changed, after engine_stop; adds the systemctl calls to $calls.
qbd_step() {
  qbd_changed=$qb_changed
  if [ "$conf_changed" -eq 1 ]; then qbd_changed=1; fi
  reload=0
  for qbd_unit in qbd.socket qbd.service; do
    dest=/etc/systemd/system/$qbd_unit
    if [ -e "$dest" ] && ! listed "$dest" "$qfiles"; then
      echo "kept $dest, which this script did not install"
      continue
    fi
    existed=0
    if [ -e "$dest" ]; then existed=1; fi
    put "$qb_units/$qbd_unit" "$dest" 0644
    if [ "$wrote" -eq 0 ]; then
      echo "unchanged $dest"
      continue
    fi
    reload=1
    qbd_changed=1
    if [ "$existed" -eq 1 ]; then
      echo "replaced $dest"
    else
      if ! listed "$dest" "$qfiles"; then qfiles="$qfiles$dest$nl"; fi
      save_root_record
      echo "installed $dest"
    fi
  done
  if [ "$reload" -eq 1 ]; then
    system_reload qbd
    calls="$calls${calls:+; }daemon-reload"
  fi
  if ! systemctl is-enabled --quiet qbd.socket < /dev/null; then
    reason=$(systemctl enable --now qbd.socket 2>&1 < /dev/null) || fail qbd "systemctl enable --now qbd.socket: $reason"
    calls="$calls${calls:+; }enabled and started qbd.socket"
  elif [ "$qbd_changed" -eq 1 ]; then
    # try-restart leaves a qbd.service that socket activation has not started yet as it is.
    if systemctl is-active --quiet qbd.service < /dev/null; then engine_stop; fi
    reason=$(systemctl try-restart qbd.service 2>&1 < /dev/null) || fail qbd "systemctl try-restart qbd.service: $reason"
    calls="$calls${calls:+; }restarted qbd.service"
  fi
}

# Enables and starts qb's gateway unit as $user, or restarts it on a change after engine_stop; adds
# the calls to $calls. After a restart of $user's manager in this run ($qb_regroup) the gateway
# runs from the files of this run already.
qb_gateway_step() {
  [ "$qb_unit_ours" -eq 1 ] || return 0
  if [ "$qb_units_changed" -eq 1 ]; then
    reason=$(as_account systemctl --user daemon-reload 2>&1) || fail qb "systemctl --user daemon-reload as $user: $reason"
  fi
  if ! as_account systemctl --user is-enabled --quiet qb-gateway.service; then
    reason=$(as_account systemctl --user enable --now qb-gateway.service 2>&1) ||
      fail qb "systemctl --user enable --now qb-gateway.service as $user: $reason"
    calls="$calls${calls:+; }enabled and started qb-gateway.service of $user"
  elif [ "$gateway_changed$qb_units_changed$qb_changed" != 000 ] && [ "$qb_regroup" -eq 0 ]; then
    engine_stop
    reason=$(as_account systemctl --user restart qb-gateway.service 2>&1) ||
      fail qb "systemctl --user restart qb-gateway.service as $user: $reason"
    calls="$calls${calls:+; }restarted qb-gateway.service of $user"
  fi
}

# Stops a qb login that waits for its code in $waitunit and removes $waitdir.
qb_login_unwait() {
  systemctl stop "$waitunit" > /dev/null 2>&1 < /dev/null || true
  rm -rf "$waitdir"
}

# Starts qb login as $user in the transient unit $waitunit, outside any terminal: the unit's root
# shell opens the FIFO $waitdir/in read-write, so neither end ever blocks, as qb's input and
# $waitdir/out as its output, and writes qb's exit status to $waitdir/status; the unit stops
# after $qb_wait seconds. Sets $url to the authorize URL qb prints; returns 1 when the unit does
# not start or prints none within 20 s.
qb_login_wait() {
  url=""
  qb_login_unwait
  { mkdir -m 0700 "$waitdir" && mkfifo -m 0600 "$waitdir/in"; } 2> /dev/null || return 1
  # shellcheck disable=SC2016 # expanded by the unit's shell
  if ! systemd-run --quiet --collect --unit="$waitunit" --property=RuntimeMaxSec="$qb_wait" \
    sh -c 'exec 0<>"$1/in" > "$1/out" 2>&1
cd / && runuser -u "$2" -- env -i HOME="$3" USER="$2" LOGNAME="$2" SHELL=/bin/sh \
  PATH=/usr/local/bin:/usr/bin:/bin LANG=C.UTF-8 XDG_RUNTIME_DIR="/run/user/$4" "$5" login --config "$6" "$7"
echo "$?" > "$1/status"' sh "$waitdir" "$user" "$home" "$uid" "$qb_bin" "$gw" "$qb_login" \
    < /dev/null > /dev/null 2>&1; then
    rm -rf "$waitdir"
    return 1
  fi
  tries=0
  while [ "$tries" -lt 20 ]; do
    url=$(grep -m 1 '^https://.*[?&]state=' "$waitdir/out" 2> /dev/null) || url=""
    if [ -n "$url" ] || [ -s "$waitdir/status" ]; then break; fi
    sleep 1
    tries=$((tries + 1))
  done
  if [ -z "$url" ]; then
    qb_login_unwait
    return 1
  fi
}

# Prints the message of message's arguments as a warning line.
warn() {
  message "$@"
  echo "warning: $text"
}

# Sets $text to the sign-in message of $provider: for claude message's key $1 and English $2, for
# chatgpt the key $1_chatgpt and the English $3, each filled from the NAME=VALUE arguments after $3.
signin_message() {
  key=$1 text=$2
  if [ "$provider" = chatgpt ]; then key=${1}_chatgpt text=$3; fi
  shift 3
  message "$key" "$text" "$@"
}

# Fails the step login when $user's gateway does not reload after its sign-in.
qb_reload() {
  if ! reason=$(as_account systemctl --user try-reload-or-restart qb-gateway.service 2>&1); then
    message reload_failed "systemctl --user try-reload-or-restart qb-gateway.service as {user}: {reason}" \
      user="$user" reason="$reason"
    fail login "$text"
  fi
}

# --qb-code-file: hands the code in the first line of $code_from (- for this script's input), the
# code#state of provider claude or the redirect address of provider chatgpt, to the qb login that
# waits in $waitunit, waits up to 60 s for it to end and, once it wrote the credential, reloads
# $user's gateway. It prints qb's own lines after the URL, which hold no value, and never the
# code. It speaks the account's engine.language, the Russian from the locale file beside this
# script, of the recorded provider. Only a missing account or a failed reload exit 1: every
# sign-in that does not happen ends with a warning naming the root command to run next.
qb_code_main() {
  toml=""
  if [ -n "$home" ]; then toml=$home/.config/paseka/paseka.toml; fi
  lang_default
  locale=${0%.sh}.ru.txt
  if [ -z "$home" ]; then
    message code_no_account "there is no account {user}" user="$user"
    fail login "$text"
  fi
  read_root_record
  root_provider
  provider=${recorded_provider:-claude}
  retry="sh $kept_script --user $user --qb-code-file $code_from"
  again="sh $kept_script --user $user"
  code=""
  if [ "$code_from" = - ]; then
    IFS= read -r code || true
  elif [ -f "$code_from" ] && [ -r "$code_from" ]; then
    IFS= read -r code < "$code_from" || true
  else
    signin_message code_unreadable "cannot read {file}; put the code#state the page showed in its first line and run as root: {command}" \
      "cannot read {file}; put the full address of the localhost page the browser opened after the sign-in in its first line and run as root: {command}" \
      file="$code_from" command="$retry"
    echo "warning: $text"
    return 0
  fi
  code=$(printf '%s' "$code" | tr -d ' \t\r')
  if [ -z "$code" ] && [ "$code_from" = - ]; then
    signin_message code_empty_input "no code#state in the input; pipe the code#state the page showed into this command as root: {command}" \
      "no address in the input; pipe the full address of the localhost page the browser opened after the sign-in into this command as root: {command}" \
      command="$retry"
    echo "warning: $text"
    return 0
  elif [ -z "$code" ]; then
    signin_message code_empty_file "no code#state in the first line of {file}; put the code#state the page showed there and run as root: {command}" \
      "no address in the first line of {file}; put the full address of the localhost page the browser opened after the sign-in there and run as root: {command}" \
      file="$code_from" command="$retry"
    echo "warning: $text"
    return 0
  fi
  if ! systemctl is-active --quiet "$waitunit" < /dev/null || [ ! -p "$waitdir/in" ]; then
    warn code_no_wait "no qb login of {user} waits for a code: one waits {minutes} minutes after an install without a terminal printed its URL; run the install again for a new URL, as root: {command}" \
      user="$user" minutes="$((qb_wait / 60))" command="$again"
    return 0
  fi
  if ! printf '%s\n' "$code" 1<> "$waitdir/in"; then
    warn code_unhanded "cannot hand the code to the qb login of {user}; run the install again for a new URL, as root: {command}" \
      user="$user" command="$again"
    return 0
  fi
  code=""
  tries=0
  while [ ! -s "$waitdir/status" ] && [ "$tries" -lt 60 ]; do
    sleep 1
    tries=$((tries + 1))
  done
  said=$(sed -e '1,/^https:\/\//d' -e 's/^<[0-7]>//' "$waitdir/out" 2> /dev/null | tr '\n' ' ' | sed 's/ *$//')
  status=""
  if [ -s "$waitdir/status" ]; then status=$(cat "$waitdir/status"); fi
  qb_login_unwait
  if [ -z "$status" ]; then
    warn code_timeout "the qb login of {user} did not end within 60 s of the code: {said}; run the install again for a new URL, as root: {command}" \
      user="$user" said="$said" command="$again"
    return 0
  elif [ "$status" != 0 ]; then
    warn code_exited "qb login exited {status}: {said}; run the install again for a new URL, as root: {command}" \
      status="$status" said="$said" command="$again"
    return 0
  fi
  qb_reload
  if [ -n "$said" ]; then echo "$said"; fi
  message code_signed "signed the qb gateway of {user} in; reloaded qb-gateway.service of {user}" user="$user"
  echo "$text"
}

# Signs the gateway's login in with qb login as $user, the paste read from the terminal without
# echo, unless the login's credential exists. Without a terminal it starts the login that waits
# for --qb-code-file and prints its URL; when that cannot start, or qb login fails on the
# terminal, an empty paste among the causes, it prints the root command that signs in later. The
# run goes on either way. The lines the owner acts on are in $lang and name the sign-in of
# $provider; provider chatgpt first warns that qb signs in as the vendor's own client.
qb_login_step() {
  # The command sets the account's XDG_RUNTIME_DIR itself: su - leaves it unset.
  run="stty -echo; runuser -u $user -- env -i HOME=$home PATH=/usr/local/bin:/usr/bin:/bin XDG_RUNTIME_DIR=/run/user/$uid sh -c 'cd / && $qb_bin login --config $gw $qb_login && systemctl --user reload qb-gateway.service'; stty echo"
  if as_account test -e "$cred"; then
    echo "kept the qb credential $cred; qb login skipped"
    return 0
  fi
  doc=$headless_doc
  if [ "$provider" = chatgpt ]; then
    doc=$headless_chatgpt_doc
    warn login_terms_chatgpt "qb signs in as the vendor's own CLI client (the Codex CLI), which OpenAI's terms may not allow for other software; the documented route for self-hosted machines is Sign in with ChatGPT; whether to sign in this way is the owner's decision"
  fi
  if [ "$tty" -eq 0 ]; then
    signin_message login_headless "on a host without a browser, sign in with claude setup-token on any machine that has one and import its token as {doc} shows" \
      "on a host without a browser, sign in with the Codex CLI on any machine that has one and import its auth.json as {doc} shows" \
      doc="$doc"
    headless=$text
    if qb_login_wait; then
      signin_message login_no_terminal_wait "no terminal for qb login: the model is not signed in and the engine's turns fail until it is; {headless}; qb login {login} waits {minutes} minutes: open the URL on the next line in a browser on any device, sign in with the Claude account of the subscription and pipe the code#state the page shows into this command as root: {command}" \
        "no terminal for qb login: the model is not signed in and the engine's turns fail until it is; {headless}; qb login {login} waits {minutes} minutes: open the URL on the next line in a browser on any device, sign in with the ChatGPT account of the subscription and pipe the full address of the localhost page the browser opens after the sign-in and fails to load into this command as root: {command}" \
        headless="$headless" login="$qb_login" minutes="$((qb_wait / 60))" command="sh $kept_script --user $user --qb-code-file -"
      echo "$text"
      echo "$url"
      return 0
    fi
    signin_message login_no_terminal "no terminal for qb login: the model is not signed in and the engine's turns fail until it is; {headless}; to sign the gateway in with the owner's Claude subscription, run as root: {command}" \
      "no terminal for qb login: the model is not signed in and the engine's turns fail until it is; {headless}; to sign the gateway in with the owner's ChatGPT subscription, run as root: {command}" \
      headless="$headless" command="$run"
    echo "$text"
    return 0
  fi
  signin_message login_paste "qb login {login}: open the URL below in a browser on any device, sign in with the Claude account of the subscription and paste the code#state the page shows here (it is not echoed); the install waits for the paste, and an empty line (Enter alone) skips the sign-in, after which it prints the root command that signs in later" \
    "qb login {login}: open the URL below in a browser on any device, sign in with the ChatGPT account of the subscription and paste here the full address of the localhost page the browser opens after the sign-in and fails to load, from its address bar (it is not echoed); the install waits for the paste, and an empty line (Enter alone) skips the sign-in, after which it prints the root command that signs in later" \
    login="$qb_login"
  echo "$text"
  echo_off=1
  stty -echo < /dev/tty
  status=0
  on_account "$qb_bin" login --config "$gw" "$qb_login" < /dev/tty > /dev/tty 2>&1 || status=$?
  stty echo < /dev/tty
  echo_off=""
  echo > /dev/tty
  if [ "$status" -ne 0 ]; then
    signin_message login_failed "qb login exited {status}: the model is not signed in and the engine's turns fail until it is; to sign the gateway in with the owner's Claude subscription, run as root: {command}" \
      "qb login exited {status}: the model is not signed in and the engine's turns fail until it is; to sign the gateway in with the owner's ChatGPT subscription, run as root: {command}" \
      status="$status" command="$run"
    echo "warning: $text"
    return 0
  fi
  qb_reload
  calls="$calls${calls:+; }reloaded qb-gateway.service of $user"
}

# Stops and removes, as $user, the qb gateway files of the root record and the usage ledger's
# directory, and names the qb credentials it keeps.
qb_account_uninstall() {
  if [ -n "$afiles" ]; then
    if listed "$gwunit" "$afiles" && as_account test -e "$gwunit"; then
      reason=$(as_account systemctl --user disable --now qb-gateway.service 2>&1) ||
        fail qb "systemctl --user disable --now qb-gateway.service as $user: $reason"
      echo "stopped and disabled qb-gateway.service of $user"
    fi
    printf '%s' "$afiles" > "$work/account-files"
    if [ -n "$(sum_of "$rsums" "$gwnew")" ]; then printf '%s\n' "$gwnew" >> "$work/account-files"; fi
    while IFS= read -r file; do
      if as_account test -e "$file" || as_account test -L "$file"; then
        reason=$(as_account rm -f "$file" 2>&1) || fail qb "cannot remove $file as $user: $reason"
        echo "removed $file"
      fi
    done < "$work/account-files"
    dir=${gwdrop%/*}
    if as_account test -d "$dir" && [ -z "$(as_account ls -A "$dir")" ]; then
      reason=$(as_account rmdir "$dir" 2>&1) || fail qb "cannot remove $dir as $user: $reason"
      echo "removed $dir"
    fi
    reason=$(as_account systemctl --user daemon-reload 2>&1) || fail qb "systemctl --user daemon-reload as $user: $reason"
  fi
  if as_account test -e "$qbusage" || as_account test -L "$qbusage"; then
    reason=$(as_account rm -rf "$qbusage" 2>&1) || fail qb "cannot remove $qbusage as $user: $reason"
    echo "removed $qbusage"
  fi
  for file in "$bearer" "$front" "$cred"; do
    if as_account test -e "$file"; then echo "kept the qb credential $file"; fi
  done
}

# Stops and removes qbd's recorded units and config, the group or the membership and the qb binary
# the root record names, and names a qb binary that was there before.
qb_system_uninstall() {
  stop=""
  for qbd_unit in qbd.socket qbd.service; do
    if listed "/etc/systemd/system/$qbd_unit" "$qfiles" && [ -e "/etc/systemd/system/$qbd_unit" ]; then
      stop="$stop${stop:+ }$qbd_unit"
    fi
  done
  if [ -n "$stop" ]; then
    # shellcheck disable=SC2086 # unit names hold no space
    reason=$(systemctl stop $stop 2>&1 < /dev/null) || fail qbd "systemctl stop $stop: $reason"
    if has qbd.socket "$stop"; then
      reason=$(systemctl disable qbd.socket 2>&1 < /dev/null) || fail qbd "systemctl disable qbd.socket: $reason"
    fi
    echo "stopped and disabled $stop"
  fi
  removed=0
  printf '%s' "$qfiles" > "$work/qbd-files"
  if [ -n "$(sum_of "$rsums" "$qb_etc/qbd.toml.new")" ]; then
    printf '%s\n' "$qb_etc/qbd.toml.new" >> "$work/qbd-files"
  fi
  while IFS= read -r file; do
    if [ -e "$file" ] || [ -L "$file" ]; then
      rm -f "$file" || fail qbd "cannot remove $file"
      echo "removed $file"
      removed=1
    fi
  done < "$work/qbd-files"
  if [ "$retc" -eq 1 ] && [ -d "$qb_etc" ]; then
    if [ -z "$(ls -A "$qb_etc")" ]; then
      rmdir "$qb_etc" || fail qbd "cannot remove $qb_etc"
      echo "removed $qb_etc"
    else
      echo "kept $qb_etc: it holds files this script did not install"
    fi
  fi
  if [ "$removed" -eq 1 ]; then
    system_reload qbd
  fi
  if [ "$rgroup" -eq 1 ] && getent group "$qb_group" > /dev/null; then
    reason=$(groupdel "$qb_group" 2>&1 < /dev/null) || fail qb "groupdel $qb_group: $reason"
    echo "removed the group $qb_group"
  elif [ "$rmember" -eq 1 ] && id -Gn "$user" | tr ' ' '\n' | grep -Fqx -e "$qb_group"; then
    reason=$(gpasswd -d "$user" "$qb_group" 2>&1 < /dev/null) || fail qb "gpasswd -d $user $qb_group: $reason"
    echo "removed $user from the group $qb_group"
  fi
  if [ "$rqb" -eq 1 ] && [ -e "$qb_bin" ]; then
    rm -f "$qb_bin" || fail qb "cannot remove $qb_bin"
    echo "removed $qb_bin"
  elif [ -e "$qb_bin" ]; then
    echo "kept $qb_bin, which was there before"
  fi
}

root_uninstall() {
  if [ ! -e "$rrecord" ]; then
    echo "nothing to uninstall: no $rrecord"
    if [ -n "$home" ]; then echo "kept the account $user and its home $home"; fi
    return 0
  fi
  read_root_record
  [ -n "$home" ] || fail account "no account $user, which $rrecord names"
  qb_login_of "$rprovider"
  { [ -f "$kept_script" ] && [ -r "$kept_script" ]; } || fail record "cannot read $kept_script"
  need systemctl systemd
  qb_login_unwait
  need runuser util-linux
  need loginctl systemd
  need groupdel passwd
  need gpasswd passwd
  units=""
  printf '%s' "$rfiles" > "$work/root-files"
  while IFS= read -r file; do
    case "$file" in
      */paseka-engine.service | */paseka-qb-proxy.socket | */paseka-qb-proxy.service)
        if [ -e "$file" ]; then units="$units${units:+ }${file##*/}"; fi ;;
    esac
  done < "$work/root-files"
  if [ -n "$units" ]; then
    # shellcheck disable=SC2086 # unit names hold no space
    reason=$(systemctl disable --now $units 2>&1 < /dev/null) || fail system "systemctl disable --now $units: $reason"
    echo "stopped and disabled $units"
  fi
  removed=0
  while IFS= read -r file; do
    if [ -e "$file" ] || [ -L "$file" ]; then
      rm -f "$file" || fail system "cannot remove $file"
      echo "removed $file"
      removed=1
    fi
  done < "$work/root-files"
  if [ "$rdir" -eq 1 ] && [ -d "$dropdir" ]; then
    if [ -z "$(ls -A "$dropdir")" ]; then
      rmdir "$dropdir" || fail system "cannot remove $dropdir"
      echo "removed $dropdir"
    else
      echo "kept $dropdir: it holds files this script did not install"
    fi
  fi
  if [ "$removed" -eq 1 ]; then
    system_reload system
  fi
  manager
  qb_account_uninstall
  if ! as_account sh "$kept_script" --uninstall > "$work/account.out" 2> "$work/account.err"; then
    cat "$work/account.out"
    cat "$work/account.err" >&2
    exit 1
  fi
  cat "$work/account.out"
  qb_system_uninstall
  if [ "$rlinger" -eq 1 ]; then
    reason=$(loginctl disable-linger "$user" 2>&1 < /dev/null) || fail linger "loginctl disable-linger $user: $reason"
    echo "turned linger off for $user"
  fi
  if [ -e "$rsums" ]; then
    rm -f "$rsums" || fail record "cannot remove $rsums"
    echo "removed $rsums"
  fi
  rm -f "$kept_script" "$rrecord" || fail record "cannot remove $rrecord"
  echo "removed $rrecord and $kept_script"
  if [ -e "$kept_locale" ]; then
    rm -f "$kept_locale" || fail record "cannot remove $kept_locale"
    echo "removed $kept_locale"
  fi
  if [ -z "$(ls -A "$rootdir")" ]; then
    rmdir "$rootdir" || fail record "cannot remove $rootdir"
  fi
  echo "kept the account $user and its home $home"
  echo "uninstalled for $user: the account, its home and its kept files above stay"
}

# The profile of root mode without --profile and a root record: the one the account's own
# bootstrap.record names, read as the account, so root keeps an account install's profile; else
# full, the profile of a fresh install.
account_profile() {
  said=""
  if [ -n "$home" ]; then
    # shellcheck disable=SC2016 # an awk program
    said=$(as_account awk '$1 == "profile" && ($2 == "minimal" || $2 == "full") { print $2; exit }' \
      "$home/.config/paseka/bootstrap.record" 2> /dev/null) || said=""
  fi
  echo "${said:-full}"
}

# Sets $recorded_provider for root mode once read_root_record ran: the root record's, else
# account_provider's.
root_provider() {
  recorded_provider=$rprovider
  if [ ! -e "$rrecord" ]; then account_provider; fi
}

# Sets $recorded_provider for root mode without a root record: the one the account's own
# bootstrap.record names, read as the account, claude for a record naming none, empty without one.
account_provider() {
  recorded_provider=""
  [ -n "$home" ] || return 0
  account_record=$home/.config/paseka/bootstrap.record
  as_account test -e "$account_record" || return 0
  # shellcheck disable=SC2016 # an awk program
  recorded_provider=$(as_account awk '$1 == "provider" && ($2 == "claude" || $2 == "chatgpt") { said = $2 }
    END { print (said == "" ? "claude" : said) }' "$account_record") ||
    fail record "cannot read $account_record as $user"
}

# The install for the account $user, run as root.
root_main() {
  case "$user" in
    "" | root | -* | [!a-z_]* | *[!a-z0-9_-]*)
      fail account "$user is not an account name: lower case letters, digits, _ and -, not root" ;;
  esac
  [ "${#user}" -le 32 ] || fail account "$user is longer than 32 characters"
  rrecord=$rootdir/bootstrap.$user.record
  rsums=$rootdir/bootstrap.$user.sha256
  kept_script=$rootdir/bootstrap.$user.sh
  kept_locale=$rootdir/bootstrap.$user.ru.txt
  waitunit=paseka-qb-login-$user
  waitdir=/run/paseka-qb-login.$user
  dropdir=$system_unit.d
  home="" uid=""
  if entry=$(getent passwd "$user"); then
    uid=$(printf '%s\n' "$entry" | cut -d: -f3)
    home=$(printf '%s\n' "$entry" | cut -d: -f6)
    [ "$uid" != 0 ] || fail account "$user has uid 0; name the account that owns the deployment"
    case "$home" in
      /*) ;;
      *) fail account "the home $home of $user is not an absolute path" ;;
    esac
  fi
  qb_paths

  echo_off="" acct="" engine_stopped=""
  work=$(mktemp -d) || fail work "mktemp -d failed"
  trap cleanup EXIT
  trap 'exit 130' HUP INT TERM
  umask 077

  if [ -n "$code_from" ]; then
    qb_code_main
    exit 0
  fi
  if [ "$uninstall_mode" -eq 1 ]; then
    root_uninstall
    exit 0
  fi

  read_root_record
  if [ -z "$profile" ]; then profile=${rprofile:-$(account_profile)}; fi
  root_provider
  if [ "$rprofile" = system ] && [ "$profile" != system ]; then
    fail profile "$user runs the engine as a system unit (profile system); run --uninstall first to change the profile"
  fi
  # --deny and --owner-full-access fill or widen the system unit's sandbox drop-ins.
  if { [ "$profile" != system ] || [ "$sandbox" -eq 0 ]; } && { [ -n "$deny" ] || [ "$full_access" -eq 1 ]; }; then usage; fi
  need sha256sum coreutils
  need tar tar
  need systemctl systemd
  need runuser util-linux
  need loginctl systemd
  need useradd passwd
  need groupadd passwd
  need usermod passwd
  need cmp diffutils

  if [ "$profile" = system ] && [ -n "$home" ] && ! getent group "$user" > /dev/null; then
    fail account "profile system runs the engine with Group=$user, and $user has no group of that name"
  fi
  # The account's own record of its channel; root reads it as the account's configuration does.
  channel_default "${home:-/nonexistent}/.config/paseka"
  release_step
  deploy_step
  locale=$deploy/bootstrap.ru.txt
  qb_check_step
  toml="" tokenfile=""
  if [ -n "$home" ]; then
    toml=$home/.config/paseka/paseka.toml
    tokenfile=$home/.config/paseka/telegram.token
    account_files_step
  fi
  language_step
  qb_login_of "$provider"
  if [ "$profile" = full ]; then packages_step; fi
  answers_step
  root_model_step

  if [ -z "$home" ]; then
    reason=$(useradd --create-home --user-group --shell /bin/bash "$user" 2>&1 < /dev/null) ||
      fail account "useradd $user: $reason"
    entry=$(getent passwd "$user") || fail account "no account $user after useradd"
    uid=$(printf '%s\n' "$entry" | cut -d: -f3)
    home=$(printf '%s\n' "$entry" | cut -d: -f6)
    qb_paths
    qb_login_of "$provider"
    echo "created the account $user (uid $uid) with its home $home"
  else
    echo "took the account $user (uid $uid, home $home)"
  fi
  [ -d "$home" ] || fail account "the home $home of $user is not a directory"
  reason=$(mkdir -p "$rootdir" 2>&1 && chmod 0755 "$rootdir" 2>&1) || fail record "$reason"
  save_root_record
  calls="" system_changed=0
  qb_system_step
  if [ -e "/var/lib/systemd/linger/$user" ]; then
    echo "linger of $user was on"
  else
    reason=$(loginctl enable-linger "$user" 2>&1 < /dev/null) || fail linger "loginctl enable-linger $user: $reason"
    rlinger=1
    echo "turned linger on for $user"
  fi
  save_root_record

  # The account's copy of the release, the deploy files, the token and the qb gateway's files:
  # root runs nothing the account may change, and the account reads none of root's files.
  acct=$(mktemp -d) || fail work "mktemp -d failed"
  reason=$( {
    cp -R "$deploy" "$acct/deploy" && cp -R "$release" "$acct/release" &&
      printf '%s\n' "$token" > "$acct/token" &&
      if [ -n "$model_from" ]; then mv "$work/model" "$acct/model"; fi && chown -R "$user:" "$acct"
  } 2>&1 ) || fail work "$reason"
  qb_account_step
  qb_config_step
  qbd_step
  if [ "$qb_regroup" -eq 1 ]; then
    engine_stop
    reason=$(systemctl restart "user@$uid.service" 2>&1 < /dev/null) ||
      fail manager "systemctl restart user@$uid.service: $reason"
    calls="$calls${calls:+; }restarted user@$uid.service for the group $qb_group"
  fi
  manager
  echo "user@$uid.service runs"
  qb_gateway_step
  put "$deploy/bootstrap.sh" "$kept_script" 0644
  put "$locale" "$kept_locale" 0644

  if ! verified=$(as_account sh "$acct/deploy/install.sh" --verify "$acct/release" 2>&1); then
    printf '%s\n' "$verified" >&2
    fail verify "deploy/install.sh --verify refused $release as $user"
  fi

  if [ "$profile" = system ]; then
    newdir=0
    if [ ! -e "$dropdir" ]; then newdir=1; fi
    {
      echo "# deploy/install.sh --system parameters of deploy/bootstrap.sh"
      if [ -n "$deny" ]; then echo "PASEKA_HOST_DENY=$deny"; fi
    } > "$work/params" || fail system "cannot write $work/params"
    set --
    if [ "$sandbox" -eq 1 ]; then set -- --sandbox --params "$work/params"; fi
    if [ "$full_access" -eq 1 ]; then set -- "$@" --owner-full-access; fi
    if ! (umask 022 && exec sh "$deploy/install.sh" --system "$user" "$@" < /dev/null > "$work/system.out" 2> "$work/system.err"); then
      cat "$work/system.out"
      cat "$work/system.err" >&2
      fail system "deploy/install.sh --system $user failed"
    fi
    # install.sh ends with the systemctl steps for an operator, which this script runs itself.
    sed '/^next, as root:$/,$d' "$work/system.out"
    if [ "$newdir" -eq 1 ] && [ -d "$dropdir" ]; then rdir=1; fi
    sed -n 's|^installed \(/etc/systemd/system/.*\)$|\1|p' "$work/system.out" > "$work/new-system"
    while IFS= read -r file; do
      if ! listed "$file" "$rfiles"; then rfiles="$rfiles$file$nl"; fi
    done < "$work/new-system"
    save_root_record
    if grep -q -e '^installed ' -e '^replaced ' "$work/system.out"; then
      system_changed=1
      system_reload system
      calls="$calls${calls:+; }daemon-reload"
    fi
    set -- --profile minimal --system-engine
  else
    set -- --profile "$profile"
    if [ "$sandbox" -eq 1 ]; then set -- "$@" --sandbox; fi
    if [ -n "$model_from" ]; then set -- "$@" --model "$acct/model/${model_from##*/}"; fi
  fi

  if ! as_account sh "$acct/deploy/bootstrap.sh" --release-dir "$acct/release" --lang "$lang" \
    --token-file "$acct/token" --owner-id "$owner" --bot-name "$name" --channel "$channel" \
    --provider "$provider" "$@" \
    > "$work/account.out" 2> "$work/account.err"; then
    cat "$work/account.out"
    cat "$work/account.err" >&2
    exit 1
  fi
  cat "$work/account.out"

  if [ "$profile" = system ]; then
    if ! systemctl is-enabled --quiet paseka-engine.service < /dev/null; then
      reason=$(systemctl enable --now paseka-engine.service 2>&1 < /dev/null) ||
        fail system "systemctl enable --now paseka-engine.service: $reason"
      calls="$calls${calls:+; }enabled and started paseka-engine.service"
    elif [ "$system_changed" -eq 1 ] || ! grep -q '^nothing changed: ' "$work/account.out"; then
      turn_end as_account "$home/.local/bin/paseka" status --config "$home/.config/paseka/paseka.toml"
      reason=$( { systemctl stop paseka-qb-proxy.service &&
        systemctl restart paseka-qb-proxy.socket paseka-engine.service; } 2>&1 < /dev/null) ||
        fail system "systemctl restart paseka-qb-proxy.socket paseka-engine.service: $reason"
      calls="$calls${calls:+; }restarted paseka-qb-proxy.socket paseka-engine.service"
    fi
  fi
  engine_start
  qb_login_step
  where=""
  if [ "$profile" = system ]; then
    message summary_system_unit "with the engine's system unit {unit}" unit="$system_unit"
    where=" $text"
  fi
  if [ -z "$calls" ]; then
    message summary_no_call "no call"
    calls=$text
  fi
  message summary "installed for the account {user}, profile {profile}{where}, with qb's gateway {gateway} and route main; systemctl as root: {calls}" \
    user="$user" profile="$profile" where="$where" gateway="$gw" calls="$calls"
  echo "$text"
}

# Sets $tag, $github and $api from the flags $@ over their defaults, $install to 0 for
# --uninstall or --qb-code-file, and $resolve to 0 for --release-dir or a last flag that lacks its
# value. A light scan: main's flag loop checks the flags.
released_flags() {
  tag="" install=1 resolve=1 channel="" user="" print_tag=0
  github=${PASEKA_GITHUB:-https://github.com}
  api=${PASEKA_GITHUB_API:-https://api.github.com}
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --release-dir) resolve=0; return 0 ;;
      --uninstall) install=0 ;;
      --print-tag) print_tag=1 ;;
      --tag | --github | --github-api | --qb-code-file | --profile | --lang | --token-file | --owner-id | --bot-name | --model | --user | --deny | --qb-token-url | --channel | --provider)
        if [ "$#" -lt 2 ]; then resolve=0; return 0; fi
        case "$1" in
          --tag) tag=$2 ;;
          --github) github=$2 ;;
          --github-api) api=$2 ;;
          --qb-code-file) install=0 ;;
          --channel) channel=$2 ;;
          --user) user=$2 ;;
        esac
        shift ;;
    esac
    shift
  done
  case "$channel" in
    "" | stable | nightly) ;;
    *) resolve=0 ;;
  esac
}

# The home directory of the account the run installs for: --user NAME's as root, else $HOME.
account_home() {
  if [ -n "$user" ] && [ "$(id -u)" -eq 0 ]; then
    entry=$(getent passwd "$user") || entry=""
    printf '%s\n' "$(printf '%s\n' "$entry" | cut -d: -f6)"
  else
    printf '%s\n' "$HOME"
  fi
}

# The configuration directory of the account the run installs for, whose bootstrap.channel
# records its channel: --user NAME's ~/.config/paseka as root, else this account's.
channel_dir() {
  if [ -z "$user" ] || [ "$(id -u)" -ne 0 ]; then
    case "${XDG_CONFIG_HOME:-}" in
      /*) printf '%s/paseka\n' "$XDG_CONFIG_HOME"; return 0 ;;
    esac
  fi
  printf '%s/.config/paseka\n' "$(account_home)"
}

# Runs the bootstrap.sh of the release it installs, so a newer script (main's, read from a pipe)
# never drives an older release's install.sh. It returns, and this script runs on, when $0 is the
# bootstrap.sh of a checkout or of an unpacked source archive, when PASEKA_BOOTSTRAP_RELEASED=1
# marks the script it starts, with --release-dir, and when a readable file *.sh runs --uninstall
# or --qb-code-file, which install no release: the copy bootstrap.NAME.sh of the root record
# runs both, as NAME under env -i or as root under sudo. Otherwise it takes --tag, else the newest
# release of the channel (nightly for --uninstall and --qb-code-file, whose newest script knows
# every older install), refusing one older than the account's install, unpacks the tag's source
# archive into a temporary directory, runs its deploy/bootstrap.sh with these arguments but
# --channel, --tag first in an install that names none, the channel in PASEKA_BOOTSTRAP_CHANNEL,
# its input /dev/null when this script is read from a pipe, and exits with its status.
released_bootstrap() {
  [ "${PASEKA_BOOTSTRAP_RELEASED:-}" != 1 ] || return 0
  checkout
  [ -z "$here" ] || return 0
  released_flags "$@"
  [ "$resolve" -eq 1 ] || return 0
  script_file=0
  case "$0" in
    *.sh) if [ -f "$0" ] && [ -r "$0" ]; then script_file=1; fi ;;
  esac
  if [ "$install" -eq 0 ] && [ "$script_file" -eq 1 ]; then return 0; fi
  given=$tag
  need curl curl
  work=$(mktemp -d) || fail work "mktemp -d failed"
  trap 'rm -rf "$work"' EXIT
  trap 'exit 130' HUP INT TERM
  # --uninstall and --qb-code-file run the newest release's script, which knows every older install.
  if [ "$install" -eq 0 ] && [ -z "$channel" ]; then channel=nightly; fi
  channel_default "$(channel_dir)"
  release_tag
  if [ "$print_tag" -eq 1 ]; then
    echo "$tag"
    exit 0
  fi
  if [ "$install" -eq 1 ] && [ -z "$given" ]; then
    no_downgrade "$(account_home)/.local/bin/paseka-install.record"
  fi
  source_step
  # A release before channels refuses --channel: the channel goes in PASEKA_BOOTSTRAP_CHANNEL.
  skip=0
  for arg do
    shift
    if [ "$skip" -eq 1 ]; then skip=0; continue; fi
    case "$arg" in
      --channel) skip=1; continue ;;
    esac
    set -- "$@" "$arg"
  done
  if [ "$install" -eq 1 ] && [ -z "$given" ]; then set -- --tag "$tag" "$@"; fi
  echo "running bootstrap.sh of $tag"
  status=0
  if [ "$script_file" -eq 1 ]; then
    PASEKA_BOOTSTRAP_RELEASED=1 PASEKA_BOOTSTRAP_CHANNEL=$channel sh "$deploy/bootstrap.sh" "$@" || status=$?
  else
    PASEKA_BOOTSTRAP_RELEASED=1 PASEKA_BOOTSTRAP_CHANNEL=$channel sh "$deploy/bootstrap.sh" "$@" < /dev/null ||
      status=$?
  fi
  exit "$status"
}

# The whole run is one function, so a shell reading this script from a pipe runs nothing of a
# truncated download.
main() {
  released_bootstrap "$@"
  tag="" release="" profile="" provider="" lang="" token_from="" owner="" name="" uninstall_mode=0 base="" model_from=""
  user="" deny="" full_access=0 sandbox=0 system_engine=0 qb_token_url="" qb_opus="" qb_sonnet="" code_from="" channel="" print_tag=0
  github=${PASEKA_GITHUB:-https://github.com}
  api=${PASEKA_GITHUB_API:-https://api.github.com}
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --tag) [ "$#" -ge 2 ] || usage; tag=$2; shift 2 ;;
      --channel) [ "$#" -ge 2 ] || usage; channel=$2; shift 2 ;;
      --print-tag) print_tag=1; shift ;;
      --release-dir) [ "$#" -ge 2 ] || usage; release=$2; shift 2 ;;
      --profile) [ "$#" -ge 2 ] || usage; profile=$2; shift 2 ;;
      --provider)
        [ "$#" -ge 2 ] || usage
        case "$2" in
          claude | chatgpt) provider=$2 ;;
          *) echo "bootstrap.sh: usage: --provider takes claude or chatgpt, not \"$2\"" >&2; exit 2 ;;
        esac
        shift 2 ;;
      --lang) [ "$#" -ge 2 ] || usage; lang=$2; shift 2 ;;
      --token-file) [ "$#" -ge 2 ] || usage; token_from=$2; shift 2 ;;
      --owner-id) [ "$#" -ge 2 ] || usage; owner=$2; shift 2 ;;
      --bot-name) [ "$#" -ge 2 ] || usage; name=$2; shift 2 ;;
      --model) [ "$#" -ge 2 ] || usage; model_from=$2; shift 2 ;;
      --github) [ "$#" -ge 2 ] || usage; github=$2; shift 2 ;;
      --github-api) [ "$#" -ge 2 ] || usage; api=$2; shift 2 ;;
      --user) [ "$#" -ge 2 ] || usage; user=$2; shift 2 ;;
      --deny) [ "$#" -ge 2 ] || usage; deny="$deny${deny:+ }$2"; shift 2 ;;
      --owner-full-access) full_access=1; shift ;;
      --sandbox) sandbox=1; shift ;;
      --qb-token-url) [ "$#" -ge 2 ] || usage; qb_token_url=$2; shift 2 ;;
      --claude-opus | --claude-sonnet)
        [ "$#" -ge 2 ] || usage
        case "$2" in
          latest) ;;
          *[!a-z0-9-]*) usage ;;
          "claude-${1#--claude-}-"[0-9]*) ;;
          *) echo "bootstrap.sh: usage: $1 takes latest or a model id claude-${1#--claude-}-..., not \"$2\"" >&2; exit 2 ;;
        esac
        if [ "$1" = --claude-opus ]; then qb_opus=$2; else qb_sonnet=$2; fi
        shift 2 ;;
      --qb-code-file) [ "$#" -ge 2 ] || usage; code_from=$2; shift 2 ;;
      --system-engine) system_engine=1; shift ;;
      --uninstall) uninstall_mode=1; shift ;;
      *) usage ;;
    esac
  done
  if [ -n "$tag" ] && [ -n "$release" ]; then usage; fi
  if [ "$uninstall_mode" -eq 1 ] && [ -n "$tag$release$profile$provider$lang$token_from$owner$name$deny$qb_token_url$qb_opus$qb_sonnet$model_from$channel" ]; then usage; fi
  if [ "$uninstall_mode" -eq 1 ] && [ "$full_access$sandbox$system_engine" != 000 ]; then usage; fi
  # --qb-code-file only finishes a sign-in: it takes no other flag but --user.
  if [ -n "$code_from" ] && { [ -n "$tag$release$profile$provider$lang$token_from$owner$name$deny$qb_token_url$qb_opus$qb_sonnet$model_from$channel" ] ||
    [ "$full_access$sandbox$system_engine$uninstall_mode" != 0000 ]; }; then usage; fi
  case "$profile" in
    "" | minimal | full | system) ;;
    *) usage ;;
  esac
  # The channel of the script that ran this one, a release's own bootstrap.sh run by main's.
  [ -n "$channel" ] || channel=${PASEKA_BOOTSTRAP_CHANNEL:-}
  case "$channel" in
    "" | stable | nightly) ;;
    *) usage ;;
  esac
  if [ "$print_tag" -eq 1 ]; then
    if [ -n "$release$code_from" ] || [ "$uninstall_mode" -eq 1 ]; then usage; fi
    need curl curl
    work=$(mktemp -d) || fail work "mktemp -d failed"
    trap 'rm -rf "$work"' EXIT
    trap 'exit 130' HUP INT TERM
    channel_default "$(channel_dir)"
    release_tag
    echo "$tag"
    exit 0
  fi

  if [ "$(id -u)" -eq 0 ]; then
    [ -n "$user" ] || fail account "as root, name the account that owns the deployment with --user NAME; nothing installs into root's home"
    [ "$system_engine" -eq 0 ] || usage
    root_main
    exit 0
  fi
  if [ -n "$user" ]; then
    fail account "--user $user needs root: run it as root (sudo), or run this script as the account itself without --user"
  fi
  if [ "$profile" = system ] || [ -n "$deny$qb_token_url$qb_opus$qb_sonnet$code_from" ] || [ "$full_access" -eq 1 ]; then
    fail account "--profile system, --deny, --owner-full-access, --qb-token-url, --claude-opus, --claude-sonnet and --qb-code-file need root: run as root with --user NAME"
  fi
  # The engine's user unit is off beside the system unit, whose sandbox root chooses.
  if [ "$sandbox$system_engine" = 11 ]; then usage; fi
  account_main
}

main "$@"
