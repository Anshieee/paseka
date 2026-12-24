"""Test of ``deploy/bootstrap.sh`` on a release directory and a fake GitHub (ADR-0114).

``python3 ci/bootstrap_run.py account RELEASE_DIR WORKDIR`` packs RELEASE_DIR into the release
assets with ``ci/release_assets.sh`` and serves them, the garden's model asset with its
``.sha256`` line (the tiny model of ``ci/garden_encoder.py``, converted by the release's helper;
ADR-0171), a source archive of this checkout's
``deploy/`` and ``ecosystem.lock``, the pinned Litestream asset and the releases listing from a loopback HTTP server that stands
for GitHub and its API.

Mode ``account`` runs the script as the current account with a recording ``systemctl`` on a PATH
without ``restic`` and with a fake ``sqlite3``, a scratch HOME and no terminal. It checks
``--user`` and ``--profile system`` refused without root, the qb templates of v0.1.0-alpha.9 in
``deploy/qb/v0.1.0-alpha.9`` as ``git show`` prints them at that tag and no qb template naming a
Haiku model, a fresh install from the newest release
with the script read from a pipe and no ``--profile`` giving profile full: its ``bootstrap.record``
naming exactly the unit files it installed new, in lines the record reader of v0.1.0-alpha.9
accepts, ``bootstrap.sha256`` with the sha256 of ``paseka.toml``, the units of profile full
enabled but those whose
needs a fresh install lacks, all named in one line with what each lacks (``paseka-backup.timer``
naming ``restic`` and its ``apt-get install``; connectors and replication), the night timer among
the enabled ones by the ``[night]`` of the template, which sets no budget, the hive set up
(ADR-0114, 2026-12-08):
``hive.toml`` accepted by the hive's migrate with its store, the release's texts, the token of the
hive's tools and its env file 0600 and in no output, ``hive-watchdog.env``, ``paseka.toml`` naming
the hive's tools, Claude Code from a stand-in installer on the fake GitHub and ``claude-hive`` of
the template, with the hive's tools, watchdog and units enabled,
``paseka.toml`` with the context window of each route and the web tools' keys, ``web_helper``
naming the installed ``paseka-web``, the model asset
downloaded, checked against its line, installed 0600 under ``~/.local/share``, recorded and
``[garden.embedder]`` enabled on it, the installed ``paseka-garden`` on that ``paseka.toml``
answering C7 ``health`` with the dense side ready, a ``SOUL.md`` of
the template with the bot's name and language, the plugins' host enabled with every plugin off,
one line saying it is a first install, one info line instead of the lines on ``[host.io]``, the io
controller and the engine's sandbox, no line of one left-out unit and the CLI named by its full
path; a piped run from a directory holding a decoy ``install.sh``, ``paseka.toml.in`` and
``systemd/`` still taking the tag's source archive, outside a checkout the ``deploy/bootstrap.sh``
of a stub source archive run with ``PASEKA_BOOTSTRAP_RELEASED=1`` from a temporary directory
removed after it, its exit status passed on (from a pipe with ``--tag`` of the newest release
first and no input, with ``--uninstall`` and no ``--tag``, with ``--tag`` fetching only the
source archive, from a downloaded ``bootstrap.sh`` with the caller's input) while the checkout's
script and a copy ``*.sh`` running ``--uninstall`` run themselves, an idempotent second run from
``--release-dir``, a changed bot name and ``--lang ru`` rewriting only ``paseka.toml`` beside its
backup, and its sha256 in ``bootstrap.sha256``, and restarting the engine only after a fake
engine's owner session stops running its turn,
a rerun without ``--lang`` under an English ``LANG`` taking the stored ``ru`` without a terminal
and offering it at the language prompt on a pseudo-terminal, both changing nothing, a stored
language ``de`` named in one line and replaced by ``ru`` of a Russian ``LANG`` without a terminal,
in another HOME a fresh install on a pseudo-terminal asking the provider after the language
``ru`` in Russian (the question of ``deploy/bootstrap.ru.txt``), Enter taking ``claude`` with a
record naming no provider, a rerun on a terminal taking it unasked, ``--provider claude``
accepted, ``--provider chatgpt`` over it failing naming both and nothing written,
``--provider gemini`` and an empty one exiting 2 with one line, in another HOME ``chatgpt`` typed
at that question with profile minimal giving each route of ``paseka.toml`` the window 128000 with
a comment naming the ChatGPT models, its record naming ``provider chatgpt`` beside lines of the
baseline's grammar, a rerun changing nothing and ``--provider claude`` over it failing naming
both, in another HOME ``--provider chatgpt`` of profile full setting no hive up and saying why in
one line, with no hive file, ``claude-hive`` or Claude Code, ``paseka.toml`` without the hive's
tables and the other units of profile full enabled or left out as for claude, a rerun printing
the line again and changing nothing,
``--profile minimal`` disabling the units of profile full, a rerun without ``--profile`` keeping
minimal and ``--profile full`` enabling them again (the hive's units staying with ``hive.toml``),
``hive-watchdog.env`` removed making a rerun leave the watchdog timer out and disable it without
writing the file again, and ``HIVE_CLI`` written to it making a rerun enable the timer alone, an uninstall of a profile full install in another
HOME without ``install.sh``'s ``install.manifest``, as v0.1.0-alpha.9 left it, a rerun with a fake
``restic`` enabling the backup timer, in another
HOME profile full with replication off downloading no Litestream and leaving out
``paseka-backup-replicate.service`` with its watch and check timers, with ``[replication] enabled =
true`` an asset of other bytes than the pin of ``deploy/litestream.toml`` refused with one line and
nothing installed, the pinned one (which the fake GitHub serves at its path) installed as
``litestream`` 0755 and recorded while the three units are left out naming ``paseka-backup init``
for the missing age key, the units enabled together once the key exists, disabled together when
replication is off again, left out naming the version of a ``litestream`` printing v0.2.0, and
``litestream`` removed by the uninstall, in another HOME profile minimal requesting no model,
profile full refusing a model asset of other bytes than its line with one line and nothing
written, ``--model FILE`` installed after its ``FILE.sha256`` and recorded, and an uninstall
removing it,
reruns keeping the sections, keys and values the owner added to
``paseka.toml``, a rerun adding the web tools' keys ``engine.web_helper``, ``web_base_url`` and
``web_store`` and, once the qbd bearer of root mode is there, ``api.qbd_bearer_file`` a
``paseka.toml`` lacks and keeping custom values of them and a ``night.max_usd`` byte for byte, a
plugin file and then a unit file that ``install.manifest`` lists and the release no longer
ships removed and named by a rerun, which restarts the units, after a reload of the user
manager for the unit file, a rerun from a release whose hive has another build identity restarting
the enabled services, ``paseka-hive.service`` and ``paseka-hive-mcp.service`` among them, once
``install.sh`` pointed ``hive/current`` at it, and a rerun of that release restarting none, a
corrupted archive refused before any write, a repository without a release
refused with one line naming ``--release-dir``, an uninstall removing the binaries, the backup
``paseka-backup`` among them, through the install record, the units, and the plugin files of
``install.manifest`` with the manifest, and keeping an edited plugin file, named, a file of the
owner's beside them, the
configuration, the token file, the state, paseka-backup's repository and cache directories, named,
and a slice that was there before, with a ``hive.toml``
and ``--profile minimal`` a ``paseka.toml`` without the tables of profile full and the hive's units
enabled after its store is migrated and an uninstall removing the hive's releases
and keeping ``hive.toml`` (ADR-0158), and a second uninstall
doing nothing.

Mode ``root``, ``python3 ci/bootstrap_run.py root RELEASE_DIR WORKDIR QB_DIR``, runs the script with
``sudo`` and the real system and user managers. QB_DIR holds the pinned qb release binary ``qb``
and qb's source archive ``source.tar.gz`` at the pin, which the fake GitHub serves at the paths of
``ecosystem.lock``; a fake OAuth token endpoint on loopback port 443 is the login's token_url and
a fake Bot API answers the account's ``paseka-tg``. Root without ``--user`` refused; a corrupted
qb download refused before any write; profile ``full`` on a PATH without ``restic`` asking a
recording ``apt-get`` for exactly ``restic`` and refused with one line when it fails, naming the
``universe`` component and ``add-apt-repository universe`` when apt cannot locate ``restic`` or has
no installation candidate for it, and with both tools calling no ``apt-get`` before the missing
token file is refused, none writing anything;
then on a throwaway account the test creates with a ``paseka.toml`` naming the fake Bot API, a
symbolic link and a root-owned ``paseka.toml`` refused
before any write; without ``--profile`` profile full asking ``apt-get`` for ``restic``, and with
the account's own ``bootstrap.record`` of profile minimal no ``apt-get`` call, both stopping at the
missing token file; profile ``minimal`` with ``--lang ru`` and no ``--bot-name`` on a pseudo-terminal,
Enter at the Russian provider question taking ``claude`` and Enter at the name prompt giving
``bot_name`` the language's default and ``language`` ``ru``, installing qb, qbd and the
gateway, its paste instruction and summary line those of ``deploy/bootstrap.ru.txt`` (every Russian
line below is compared with that locale file, its placeholders filled), its ``qb login`` taking a
scripted paste and writing the credential 0600 of the account, the usage ledger of
``gateway.toml`` in a 0700 directory of the account, ``api.qbd_bearer_file`` naming the bearer,
the account's engine logging a window for every route, and its gateway's ladder running route
``main`` on ``claude-opus-5-6`` and ``compact`` and ``small`` on ``claude-sonnet-5-6``, with
compaction on ``compact``; the account's
``paseka doctor`` printing ``ok qb`` with route ``main`` ready and the login's credential present,
and in a login shell of the account without ``XDG_RUNTIME_DIR`` (as ``su - <account>`` leaves it)
every line ``ok`` with exit 0, then, in that shell, with the credential moved away and no turn sent
(a fresh install before ``qb login``: qb reads the route ``ready``), ``FAIL qb`` saying the model is
not connected and naming ``qb login`` and exit 1, and after one turn (qbd marks the login
``auth_dead``) ``FAIL qb`` with the route ``unavailable`` naming ``qb login`` and exit 1, and
``ok qb`` again once the command that line prints, pasted into that shell on a pseudo-terminal
that types the sign-in's paste, has signed the gateway in and reloaded it; without the credential,
in the account's language ``ru``, a run without a terminal exiting 0 with the root summary line
last after one line saying the model is not signed in, which points to the headless sign-in of
``docs/install.md`` and names ``--qb-code-file -`` of the root record's copy of the script, and the
authorize URL, the root record keeping the locale file beside that copy, the paste piped into
that command signing the gateway in through the waiting ``qb login`` and reloading it until doctor
prints ``ok qb``, that command again with no login waiting, a missing code file and an empty input
each exiting 0 with a warning naming the root command to run next, and a run on a
pseudo-terminal whose ``qb login`` (a fake ``qb`` that exits 1 there) fails, exiting 0 with the
root summary line last after the paste instruction and a warning that the model is not signed in
with the root command, which, run as root without ``XDG_RUNTIME_DIR``, signs the gateway in and
reloads it until doctor prints ``ok qb``, neither run warning that qb signs in as the vendor's own
client; an idempotent rerun skipping the login, its summary
line saying it made no ``systemctl`` call; the root record naming no provider, a rerun with
``--provider chatgpt`` failing naming both before any write and one with ``--provider claude``
changing nothing; qb files that are v0.1.0-alpha.9's templates with this
host's values and a login's base_url, beside records holding only lines of v0.1.0-alpha.9 and no
sums file, replaced by the script of a later release (this ``deploy/`` with a line more in each qb
template) with its templates, the login's token_url and base_url, the bearer and the credential
kept, the usage ledger's directory made and the sha256 of both files
recorded, the account's engine stopped before the restarts of the gateway and qbd and started
after them (by the units' monotonic timestamps); the owner's edit of ``gateway.toml`` kept by a
release that changes the templates again, with the line naming ``gateway.toml.new``, its file for
the host, and ``qbd.toml`` kept as well, no qb restart; once the owner merged and removed
``gateway.toml.new``, ``qbd.toml`` upgraded and qb restarted around the engine again; with the
edit undone, this checkout's script upgrading both files by their recorded sha256 alone; an edited
``qbd.toml`` of v0.1.0-alpha.9 with its two default models moved to the latest of their families in
place, all else of it kept, and a model ``--claude-opus`` pinned kept by a rerun; profile
``full`` over that install refused with the
``... is not on PATH after apt-get install ...`` line and nothing written when its ``apt-get
install`` exits 0 without ``restic``, and with one that puts fake ``restic`` and ``sqlite3`` on
the PATH, taking the release by tag, printing the ``installed the Ubuntu packages ...`` line and enabling
``paseka-backup.timer`` and the night timer, the plugins' host active with every plugin off, the
garden's model asset downloaded and checked by root and handed to the account install, installed
there with ``[garden.embedder]`` and ``paseka-garden.service`` answering ``health`` with the dense
side ready; an
uninstall removing
qb, qbd, the gateway files, the usage ledger's directory and the root record with its sums file and
kept locale file while
keeping the credentials
and the account. Then from a pipe with
``--profile system`` an output naming profile ``system`` and the engine's system unit, with no line
naming profile ``minimal`` or the engine's user unit, ``bot_name`` the name ``--bot-name`` passes,
the account's linger on and its manager up, every file of its home its own
with the installer's modes, its user units without the engine's, the clients' drop-ins
``90-system-engine.conf``, ``paseka-backup``'s among them, with the bytes of
``client-no-userns.conf``, the gateway with the kept credential, and the engine's system units with ``--sandbox`` (ADR-0117): its drop-in 05, the
drop-in of ``--deny`` and without 40, accepted by ``systemd-analyze verify``; none of the
bootstrap's system unit files and drop-ins a link or naming an ``Alias=`` and no service of the
system manager inactive or failed with a main process, which keeps its reloads safe under a live
sshd; the system engine stopped giving ``paseka doctor``'s ``FAIL
units`` naming ``system paseka-engine.service`` and its ``journalctl -u``, and a socket file nobody
listens on at ``engine.c6_socket`` its ``FAIL sockets`` with ``Connection refused``; an idempotent
rerun naming profile ``system``; an uninstall removing the system units, qb, the
usage ledger's directory, the account install and the linger it turned on while keeping the
account, its home, ``paseka.toml``, the token, the state and the qb credentials; a second
uninstall doing nothing. Then, on a second
throwaway account with a ``paseka.toml`` naming the fake Bot API, a fresh install with
``--provider chatgpt``, ``--profile minimal`` and ``--qb-token-url``: ``qbd.toml`` of vendor
``openai`` with the claude vendor's windows, login ``chatgpt-1``, the role's steps ``gpt-6-luna``
with effort medium and ``gpt-6-sol`` with effort low and the gateway as client by bearer,
``gateway.toml`` with the ``chatgpt_oauth`` login, its credential and token_url, the routes
``main``, ``compact`` and ``small`` only and the usage ledger in a 0700 directory of the account,
no front or its token, ``paseka.toml`` with the window 128000 and the bearer's path, both
records naming ``provider chatgpt`` beside lines of the baseline's grammar, the gateway's ladder
running those models, and
before the summary line the warning that qb signs in as the Codex CLI, the ChatGPT sign-in naming
the Codex CLI import and ``--qb-code-file -``, and the authorize URL;
a rerun leaving the three files, the records and the usage directory as they were, an owner's
edit of ``gateway.toml`` kept, and a ``base_url`` line after its login's kind taken as merged
with the gateway active on it; in Russian, without the credential and a terminal, that warning,
the ChatGPT sign-in line pointing to the Codex CLI import and the URL, a synthetic redirect address
piped into ``--qb-code-file -`` signing the gateway in through the waiting login with a
``chatgpt_oauth`` credential holding the account of the fake vendor's ``id_token``, a missing code
file and an empty input each ending with its ChatGPT warning, and on a pseudo-terminal the warning
and the ChatGPT paste instruction, an empty paste ending with the ChatGPT failure warning whose root
command signs in with the redirect address typed; an uninstall removing the usage directory with
qb, keeping the bearer.

Every check also requires that no output holds the bot token, nor in mode ``root`` the sign-in
code, a qb token or the qbd bearer. In mode ``account`` each check's result is one GitHub annotation;
mode ``root`` folds its passed checks into three notices, a long one split into several under
GitHub's cut of 4096 characters. Any failed check makes the exit status 1.
"""

from __future__ import annotations

import base64
import hashlib
import http.server
import io
import json
import os
import pwd
import re
import select
import shutil
import socket
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import tomllib
import urllib.parse
from pathlib import Path
from typing import Callable

from annotations import Notices, annotate
from doctor_run import CHECKS as DOCTOR_CHECKS
from garden_encoder import write_model as tiny_model
from garden_run import spawn
from inbox_load import Failure, call, stop
from litestream_pin import GITHUB_PATH as LITESTREAM_PATH
from litestream_pin import tarball as litestream_tarball
from install_run import (BINS, HIVE, HIVE_LINK, UNIT_DIR, hive_config, hive_identity, hive_release,
                         path_without, snapshot)
from status_run import Failure as RequestCut
from status_run import read_target
from tg_idle import TOKEN as BOT_TOKEN
from tg_idle import FakeBotApi

ROOT = Path(__file__).resolve().parent.parent
SCRIPT = ROOT / "deploy/bootstrap.sh"
REPO = "/pasekahq/paseka"
ASSET = "paseka-x86_64-unknown-linux-musl.tar.gz"
TAG = "v0.1.0"
CORRUPT_TAG = "v0.2.0"
# The release whose source archive holds STUB as deploy/bootstrap.sh: the script a run outside a
# checkout runs, which prints its arguments, PASEKA_BOOTSTRAP_RELEASED, PASEKA_BOOTSTRAP_CHANNEL,
# its directory and its input's first line, then exits 7. STUB_TAG is the newest release the
# listing names (channel nightly), STABLE_TAG the one `releases/latest` names once the check serves
# it (channel stable), with the same source archive.
STUB_TAG = "v0.4.0"
STABLE_TAG = "v0.3.5"
# A Saturday: the night's nightly v0.4.1-nightly.20261212 is older by creation than the day's
# release v0.4.0 the API lists first, though it is the higher version (v0.4.0 < NIGHTLY_TAG < v0.4.1).
NIGHTLY_TAG = "v0.4.1-nightly.20261212"
STUB = """#!/bin/sh
printf 'stub args:'
printf ' %s' "$@"
printf '\\n'
echo "stub released: ${PASEKA_BOOTSTRAP_RELEASED:-}"
echo "stub channel: ${PASEKA_BOOTSTRAP_CHANNEL:-}"
echo "stub dir: $(dirname "$0")"
if IFS= read -r line; then echo "stub input: $line"; else echo "stub input: empty"; fi
exit 7
"""
# The garden's model asset of a release (ADR-0171), the fake GitHub's a tiny model the released
# helper converts at run time, and a release whose asset does not match its line.
MODEL_ASSET = "paseka-garden-e5-small.paseka-infer"
BAD_MODEL_TAG = "v0.3.0"
# Where profile full installs the model, under HOME.
MODEL = ".local/share/paseka/garden/e5-small/model.paseka-infer"
# install.sh's list of the files it put in place and the plugin packages' directory (ADR-0042
# section 12), under a HOME without XDG_DATA_HOME.
PARTS = ".local/share/paseka"
MANIFEST = f"{PARTS}/install.manifest"
PLUGINS = f"{PARTS}/plugins"
TOKEN = "123456789:SyntheticTokenForTheBootstrapTest_x-1"
OWNER = "4242"
MINIMAL = ("paseka-engine.service", "paseka-inbox.service", "paseka-tg.service", "paseka-plugins.service", "paseka-api.service")
FULL_EXTRA = (
    "paseka-memory.service", "paseka-garden.service", "paseka-connectors.service",
    "paseka-hive-mcp.service", "paseka-uncertain.timer", "paseka-night.timer",
    "paseka-hive-watchdog.timer", "paseka-backup.timer", "paseka-backup-replicate.service",
    "paseka-backup-replica-watch.timer", "paseka-backup-replica-check.timer",
)
REPLICATE = "paseka-backup-replicate.service"
# The replicate unit with its watch and check timers, enabled and disabled together.
REPLICATION_UNITS = (REPLICATE, "paseka-backup-replica-watch.timer",
                     "paseka-backup-replica-check.timer")
SYNTHETIC_SPOOL = "/srv/paseka-check/spool"
WATCHDOG_TIMER = "paseka-hive-watchdog.timer"
# The units of profile full left out until the configuration their daemons read exists; the
# night timer is not among them, the template's [night] being its configuration, nor the
# connector runner, the template's [connectors] being its (issue #1016), nor the hive's tools and
# watchdog, whose configuration a fresh profile full writes with the hive's.
NEEDS_CONFIG = REPLICATION_UNITS
# The first-party connectors profile full enables, which read once the owner granted google.
CONNECTORS = ("gmail", "calendar")
GOOGLE_STASH_NAMES = "GOOGLE_OAUTH_CLIENT,GOOGLE_OAUTH_TOKEN"
NIGHT_TIMER = "paseka-night.timer"
# The units a fresh profile full enables beside the minimal ones and the hive's on a PATH without
# restic.
FULL_READY = tuple(u for u in FULL_EXTRA if u not in (*NEEDS_CONFIG, "paseka-backup.timer"))
# The start of the one line naming the units a run left out, each with what it lacks.
LEFT_OUT = "left out until what each lacks is there, then rerun bootstrap.sh: "
SOUL_TEMPLATE = ROOT / "deploy/SOUL.md.in"
# The route aliases of the gateway, the model the role of deploy/qb/qbd.toml.in runs on the step
# of each (never one below Sonnet), and the context window paseka.toml gives each: the one of
# both models (crates/engine/src/window.rs).
ROUTES = ("main", "compact", "small")
MODELS = {"main": "claude-opus-5-6", "compact": "claude-sonnet-5-6", "small": "claude-sonnet-5-6"}
# The hive's routes of the gateway (ADR-0114, 2026-12-08) and the model each runs on: its heads'
# through the front, its judge's and steward's on the socket. The engine runs no turn on them, so
# paseka.toml gives them no window.
HIVE_MODELS = {"claude-large": "claude-opus-5-6", "claude-small": "claude-sonnet-5-6",
               "judge-light": "claude-sonnet-5-6", "judge-standard": "claude-opus-5-6",
               "judge-deep": "claude-opus-5-6", "steward": "claude-sonnet-5-6"}
WINDOW = 1000000
# Provider chatgpt (ADR-0114): the login of its gateway, the vendor and the windows of its qbd.toml,
# the window paseka.toml gives each route, and the model the role runs on each route's step.
CHATGPT_LOGIN = "chatgpt-1"
CHATGPT_VENDOR = "openai"
QB_WINDOWS = [{"name": "five_hour", "length_s": 18000, "t_burn_s": 1800},
              {"name": "seven_day", "length_s": 604800, "t_burn_s": 43200}]
CHATGPT_WINDOW = 128000
CHATGPT_MODELS = {"main": "gpt-6-sol", "compact": "gpt-6-luna", "small": "gpt-6-luna"}
# The one line of a profile full install of provider chatgpt, which sets no hive up, and the units
# of profile full it leaves out with the hive's.
HIVE_SKIPPED = ("left the hive out: its heads need a Claude account, and this release does not run "
                "the hive on ChatGPT")
HIVE_TOOLS = ("paseka-hive-mcp.service", "paseka-hive-watchdog.timer")
# The units a fresh profile full of provider chatgpt enables on a PATH without restic.
CHATGPT_FULL = (*MINIMAL, *(u for u in FULL_READY if u not in HIVE_TOOLS))
# The line a record of provider chatgpt holds beside the lines of the baseline's grammar.
CHATGPT_RECORD = "provider chatgpt"
# What install.sh no longer prints as lines of their own: its one info line and the one line of
# the units left out say it.
NOISE = ("binaries replaced outside install.sh cannot be named", "no [host.io] in",
         "io controller", "the engine's user unit ")
FIRST = "first install into "
# What the bootstrap prints while it waits for the owner's turn before restarting the engine.
WAITING = "the engine runs a turn of the owner: waiting up to 120 s for it to end"
UNIT_FILES = tuple(sorted(p.name for p in UNIT_DIR.iterdir() if p.is_file()))
PRESENT_SLICE = "hive.slice"
# The hive's units, enabled in any profile while hive.toml exists (ADR-0158).
HIVE_UNITS = ("paseka-hive.service", "paseka-hive-steward.timer", "paseka-hive-rotation.timer")
# The units a fresh profile full enables, in bootstrap.sh's order: it sets the hive up.
FULL_HIVE = (*MINIMAL, *FULL_READY, *HIVE_UNITS)
# Claude Code's installer on the fake GitHub, which the account runs get as
# PASEKA_CLAUDE_INSTALLER: it puts a stand-in claude into ~/.local/bin, as the real one does.
CLAUDE_INSTALLER = "/claude/install.sh"
CLAUDE_SCRIPT = b"""#!/bin/bash
set -e
mkdir -p "$HOME/.local/bin"
printf '#!/bin/sh\necho "claude stand-in $*"\n' > "$HOME/.local/bin/claude"
chmod 0755 "$HOME/.local/bin/claude"
echo "Claude Code stand-in installed"
"""
# The heads' Claude Code of profile full and the gateway front's client token it reads, under HOME.
WRAPPER = ".local/bin/claude-hive"
FRONT_TOKEN = ".config/qb/credentials/hive-front.token"
WRAPPER_TEMPLATE = ROOT / "deploy/claude-hive.in"
# The root test's stand-in Claude Code on root's PATH.
CLAUDE_STAND_IN = "/usr/local/bin/claude"
ACCOUNT = "pasekaboot"
# The throwaway account of the root install of provider chatgpt.
CHATGPT_ACCOUNT = "pasekachat"
SYSTEM_DIR = Path("/etc/systemd/system")
SYSTEM_UNITS = ("paseka-engine.service", "paseka-qb-proxy.socket", "paseka-qb-proxy.service",
                "paseka-system-alert@.service")
DROPIN_DIR = SYSTEM_DIR / "paseka-engine.service.d"
DENY = "-/srv/paseka-synthetic-secret"
CLIENT_DROPINS = tuple(
    f"{unit}.service.d/90-system-engine.conf"
    for unit in ("paseka-inbox", "paseka-tg", "paseka-memory", "paseka-garden", "paseka-night",
                 "paseka-uncertain", "paseka-backup")
)
CLIENT_SOURCE = ROOT / "deploy/systemd/system/client-no-userns.conf"
QB_BIN = Path("/usr/local/bin/qb")
QB_ETC = Path("/etc/qb")
QB_GROUP = "qb-clients"
QB_LOGIN = "anthropic-1"
QB_ROLE = "paseka"
QBD_UNITS = ("qbd.socket", "qbd.service")
VENDOR = ("127.0.0.1", 443)
QB_CODE = "SyntheticSignInCode"
QB_ACCESS = "at:synthetic-access-of-the-sign-in"
QB_REFRESH = "rt:synthetic-refresh-of-the-sign-in"
POLL_HOLD_SECONDS = 1.0
# The compatibility baseline (ADR-0173), whose qb templates bootstrap.sh keeps in deploy/qb under
# its tag as `git show` prints them, and the lines its record readers accept: a record of a later
# release keeps to them, so the records' format needs no migration (ADR-0114, 2026-12-07).
QB_BASELINE = "v0.1.0-alpha.9"
QB_TEMPLATES = ("gateway.toml.in", "qbd.toml.in")
BASELINE_RECORD = re.compile(r"profile (minimal|full)|engine system"
                             r"|enabled paseka-[A-Za-z0-9._@-]+\.(service|timer)|file /\S.*")
BASELINE_ROOT_RECORD = re.compile(r"profile (minimal|full|system)|linger on|dir /\S+|qb /usr/local/bin/qb"
                                  r"|group qb-clients|member qb-clients|file /\S.*")
RU_NAME = "Ботик"
# The Russian of the lines a run of language ru prints for the owner to act on, one key=text line
# each, its {name} placeholders filled by bootstrap.sh.
LOCALE = ROOT / "deploy/bootstrap.ru.txt"
# The sign-in on a host without a browser, which the output without a terminal points to.
HEADLESS_DOC = "https://github.com/pasekahq/paseka/blob/main/docs/install.md#headless-sign-in"
HEADLESS_CHATGPT_DOC = f"{HEADLESS_DOC}-with-chatgpt"
# Provider chatgpt's sign-in: the redirect the browser fails to load, whose full address the owner
# pastes, and the id_token the fake vendor answers its form-encoded exchange with, a JWT naming a
# synthetic ChatGPT account.
CHATGPT_REDIRECT = "http://localhost:1455/auth/callback"
CHATGPT_ID_TOKEN = ".".join(
    base64.urlsafe_b64encode(json.dumps(part).encode()).decode().rstrip("=")
    for part in ({"alg": "none"},
                 {"exp": 1900000000, "https://api.openai.com/auth": {"chatgpt_account_id": "acct-synthetic"}})
) + ".c2ln"
# The commands paseka-backup.timer needs, which no test PATH holds unless a test provides them.
BACKUP_TOOLS = ("restic", "sqlite3")
BACKUP_TIMER = "paseka-backup.timer"
# The units the account test's HOME has enabled once restic is there, in the order of its record:
# profile minimal kept the hive's units, profile full added its own units again after them.
FULL_ENABLED = (*MINIMAL, *HIVE_UNITS, *FULL_READY, BACKUP_TIMER)
# The services among them, which a change restarts, in bootstrap.sh's order.
FULL_SERVICES = tuple(u for u in FULL_HIVE if u.endswith(".service"))
# What no output of a run may hold, by kind.
SECRETS = {"bot token": TOKEN.split(":")[1]}


class Fake(http.server.BaseHTTPRequestHandler):
    """GitHub's release downloads, source archives and releases listing from ``routes``."""

    routes: dict[str, bytes] = {}
    seen: list[str] = []

    def do_GET(self) -> None:  # noqa: N802 - the handler's name is fixed by http.server
        self.seen.append(self.path)
        body = self.routes.get(self.path)
        if body is None:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_: object) -> None:
        return


def source_archive() -> bytes:
    """The source archive GitHub serves for a tag: this checkout's ``deploy/`` and
    ``ecosystem.lock`` under one top-level directory."""
    buffer = io.BytesIO()
    with tarfile.open(fileobj=buffer, mode="w:gz") as archive:
        archive.add(ROOT / "deploy", arcname="paseka-0.1.0/deploy")
        archive.add(ROOT / "ecosystem.lock", arcname="paseka-0.1.0/ecosystem.lock")
    return buffer.getvalue()


def stub_archive() -> bytes:
    """The source archive of ``STUB_TAG``: ``STUB`` as ``deploy/bootstrap.sh`` beside the
    ``install.sh`` and ``paseka.toml.in`` the script requires of a source archive."""
    buffer = io.BytesIO()
    with tarfile.open(fileobj=buffer, mode="w:gz") as archive:
        for name, text in (("bootstrap.sh", STUB), ("install.sh", "#!/bin/sh\nexit 1\n"),
                           ("paseka.toml.in", "")):
            data = text.encode()
            info = tarfile.TarInfo(f"paseka-0.4.0/deploy/{name}")
            info.size, info.mode = len(data), 0o755
            archive.addfile(info, io.BytesIO(data))
    return buffer.getvalue()


def assets(release: Path, work: Path) -> tuple[bytes, bytes]:
    """The archive and its ``.sha256`` line, packed by ``ci/release_assets.sh``."""
    out = work / "assets"
    done = subprocess.run([str(ROOT / "ci/release_assets.sh"), str(release), str(out)],
                          capture_output=True, text=True, check=False, timeout=300)
    if done.returncode != 0:
        raise Failure(f"ci/release_assets.sh exit {done.returncode}: {done.stdout}{done.stderr}")
    return (out / ASSET).read_bytes(), (out / f"{ASSET}.sha256").read_bytes()


class Run:
    """``deploy/bootstrap.sh`` runs under a scratch HOME with a recording ``systemctl``, a PATH
    without ``restic`` and with a fake ``sqlite3``, a temporary directory outside HOME and, but
    for ``tty``, no controlling terminal."""

    def __init__(self, work: Path, base: str) -> None:
        self.work = work
        self.base = base
        self.tools = work / "tools"
        self.tools.mkdir()
        self.log = work / "systemctl.log"
        systemctl = self.tools / "systemctl"
        # With SYSTEMCTL_HIVE set, each call also logs where that link (hive/current) points then.
        systemctl.write_text(
            '#!/bin/sh\n'
            'if [ -n "${SYSTEMCTL_HIVE:-}" ]; then\n'
            '  printf \'%s at %s\\n\' "$*" "$(readlink "$SYSTEMCTL_HIVE")" >> "$SYSTEMCTL_LOG"\n'
            'else\n'
            '  printf \'%s\\n\' "$*" >> "$SYSTEMCTL_LOG"\n'
            'fi\n', encoding="utf-8")
        systemctl.chmod(0o755)
        # No claude either: profile full runs Claude Code's installer when none is there.
        self.path = path_without(work / "path", (*BACKUP_TOOLS, "claude"), os.environ["PATH"])
        self.provide("sqlite3")
        self.tmp = work / "tmp"
        self.tmp.mkdir()
        self.runtime = work / "runtime"
        self.runtime.mkdir(mode=0o700)
        self.token_file = work / "token"
        self.token_file.write_text(TOKEN + "\n", encoding="utf-8")

    def provide(self, name: str) -> None:
        """Puts a command ``name`` that does nothing on the runs' PATH."""
        tool = self.tools / name
        tool.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
        tool.chmod(0o755)

    def calls(self) -> list[str]:
        if not self.log.exists():
            return []
        return self.log.read_text(encoding="utf-8").splitlines()

    def environ(self, home: Path, env: dict[str, str] | None) -> dict[str, str]:
        environ = {
            "HOME": str(home), "PATH": f"{self.tools}:{self.path}", "LANG": "C.UTF-8",
            "TMPDIR": str(self.tmp), "XDG_RUNTIME_DIR": str(self.runtime),
            "PASEKA_GITHUB": self.base, "PASEKA_GITHUB_API": self.base,
            "PASEKA_CLAUDE_INSTALLER": self.base + CLAUDE_INSTALLER,
            "SYSTEMCTL_LOG": str(self.log),
        }
        environ.update(env or {})
        return environ

    def clean(self) -> None:
        leftover = sorted(p.name for p in self.tmp.iterdir())
        if leftover:
            raise Failure(f"the run left {leftover} in its temporary directory")

    def tty(self, home: Path, args: tuple[str, ...], answer: Callable[[str, int], bytes | None],
            env: dict[str, str] | None = None) -> subprocess.CompletedProcess[str]:
        """The script on a new pseudo-terminal that ``answer`` types into, as ``on_tty`` runs it."""
        result = on_tty(("sh", str(SCRIPT), *args), answer=answer, cwd=ROOT,
                        env=self.environ(home, env))
        self.clean()
        return result

    def __call__(self, home: Path, args: tuple[str, ...], piped: bool = False,
                 env: dict[str, str] | None = None,
                 cwd: Path | None = None) -> subprocess.CompletedProcess[str]:
        environ = self.environ(home, env)
        if piped:
            if cwd is None:
                cwd = self.work / "cwd"
                cwd.mkdir(exist_ok=True)
            with SCRIPT.open("rb") as script:
                done = subprocess.run(["sh", "-s", "--", *args], stdin=script, cwd=cwd,
                                      env=environ, capture_output=True, check=False,
                                      timeout=300, start_new_session=True)
        else:
            done = subprocess.run(["sh", str(SCRIPT), *args], stdin=subprocess.DEVNULL, cwd=ROOT,
                                  env=environ, capture_output=True, check=False, timeout=300,
                                  start_new_session=True)
        result = decoded(done)
        self.clean()
        return result


def decoded(done: subprocess.CompletedProcess[bytes]) -> subprocess.CompletedProcess[str]:
    """``done`` with its output as text; a Failure when the output holds one of ``SECRETS``."""
    result = subprocess.CompletedProcess(done.args, done.returncode,
                                         done.stdout.decode("utf-8", "replace"),
                                         done.stderr.decode("utf-8", "replace"))
    for kind, secret in SECRETS.items():
        if secret in result.stdout + result.stderr:
            raise Failure(f"the output holds the {kind}")
    return result


def check(title: str, body: Callable[[], str]) -> bool:
    try:
        message = body()
    except (Failure, OSError, subprocess.SubprocessError) as e:
        annotate("error", title, str(e))
        return False
    annotate("notice", title, message)
    return True


def ok(done: subprocess.CompletedProcess[str]) -> None:
    if done.returncode != 0:
        raise Failure(f"exit {done.returncode}: {done.stderr.strip()} (stdout: {done.stdout[-1500:]})")


def refused(done: subprocess.CompletedProcess[str], *words: str, status: int = 1) -> str:
    """The one stderr line of a run that exits ``status``, holding ``words``."""
    lines = done.stderr.strip().splitlines()
    if done.returncode != status or len(lines) != 1 or not all(w in lines[0] for w in words):
        raise Failure(f"want exit {status} with one stderr line naming {words}, got exit "
                      f"{done.returncode}: {done.stderr!r}")
    return lines[0]


def left_out(done: subprocess.CompletedProcess[str]) -> dict[str, str]:
    """What each unit the one line of left-out units names lacks, empty without the line; a
    Failure for two such lines or a line of one left-out unit, which that line replaces."""
    lines = done.stdout.splitlines()
    folded = [x for x in lines if x.startswith(LEFT_OUT)]
    single = [x for x in lines if x.startswith("skipped paseka-")]
    if len(folded) > 1 or single:
        raise Failure(f"want at most one line starting {LEFT_OUT!r} and none of a single unit, "
                      f"got {folded + single}")
    reasons: dict[str, str] = {}
    if not folded:
        return reasons
    for n, group in enumerate(folded[0].removeprefix(LEFT_OUT).split(". paseka-")):
        units, colon, reason = (group if n == 0 else "paseka-" + group).partition(": ")
        if not colon or not reason:
            raise Failure(f"a group of {folded[0]!r} names no reason: {group!r}")
        for unit in units.split(", "):
            reasons[unit] = reason
    return reasons


def together(done: subprocess.CompletedProcess[str], units: tuple[str, ...]) -> str:
    """The one reason the line of left-out units gives ``units``, which it names together."""
    reasons = left_out(done)
    named = {reasons.get(u) for u in units}
    line = next(x for x in done.stdout.splitlines() if x.startswith(LEFT_OUT)) if reasons else ""
    if len(named) != 1 or None in named or f"{', '.join(units)}: " not in line:
        raise Failure(f"want {units} left out together with one reason, got {reasons}")
    return named.pop() or ""


def skipped(done: subprocess.CompletedProcess[str], *commands: str) -> str:
    """What the line of left-out units says the backup timer lacks: the missing ``commands`` and
    their apt-get install."""
    reason = left_out(done).get(BACKUP_TIMER, "")
    install = "apt-get install " + " ".join(commands)
    others = [c for c in BACKUP_TOOLS if c not in commands]
    if (install not in reason or not all(c in reason for c in commands)
            or any(c in reason for c in others)):
        raise Failure(f"want {BACKUP_TIMER} left out naming {commands} and {install!r}, got "
                      f"{reason!r}")
    return reason


def unconfigured(done: subprocess.CompletedProcess[str], units: tuple[str, ...]) -> dict[str, str]:
    """What the line of left-out units says each of ``units`` lacks, which it names as the units
    left out for lack of configuration, and no other."""
    reasons = {u: r for u, r in left_out(done).items() if u != BACKUP_TIMER}
    if sorted(reasons) != sorted(units) or not all(
            " lacks " in r or " has no " in r or "no HIVE_CLI " in r for r in reasons.values()):
        raise Failure(f"want each of {units} left out with what it lacks, got {reasons}")
    return reasons


def quiet(done: subprocess.CompletedProcess[str], bindir: Path) -> str:
    """The info line of a first install, which says it is one in one line, has one line of the
    units it left out and no line of ``NOISE`` of its own, and names the CLI by its path."""
    lines = done.stdout.splitlines()
    first = [x for x in lines if x.startswith(FIRST)]
    info = [x for x in lines if x.startswith("info: ")]
    noisy = [x for x in lines if not x.startswith("info: ") and any(n in x for n in NOISE)]
    left_out(done)
    cli = f"the CLI is {bindir}/paseka: "
    if first != [f"{FIRST}{bindir}"] or len(info) != 1 or noisy or not any(
            x.startswith(cli) for x in lines):
        raise Failure(f"want one line {FIRST!r}, one info line, the CLI line {cli!r} and no line "
                      f"of {NOISE}, got {first}, {info}, {noisy}: {done.stdout[-1500:]}")
    return info[0]


def web_settings(bindir: Path, statedir: Path) -> dict[str, str]:
    """The web tools' keys of ``[engine]`` the template fills for an install."""
    return {"web_helper": f"{bindir}/paseka-web", "web_base_url": "https://api.exa.ai",
            "web_store": f"{statedir}/engine/web"}


def expect_config(toml: Path, statedir: Path, bindir: Path, full: bool, window: int = WINDOW) -> str:
    """``paseka.toml`` with the window ``window`` of each route, the web tools' keys with
    ``web_helper`` naming an installed executable and, for profile full only, the tables [memory],
    [garden], [night] and [connectors] of the template, [night] without a budget and the last
    enabling gmail and calendar on the google grant's secrets, which the installed
    ``paseka-connectors list`` lists from the connectors directory install.sh filled.
    No [api] table, as the home has no qbd bearer."""
    config = tomllib.loads(toml.read_text(encoding="utf-8"))
    engine = config.get("engine", {})
    windows = {a: engine.get("routes", {}).get(a, {}).get("context_length") for a in ROUTES}
    if windows != dict.fromkeys(ROUTES, window):
        raise Failure(f"paseka.toml has the windows {windows}, not {window} for each of {ROUTES}")
    web = web_settings(bindir, statedir)
    got = {k: engine.get(k) for k in web}
    if got != web:
        raise Failure(f"paseka.toml's web keys are {got}, not {web}")
    if not os.access(web["web_helper"], os.X_OK) or not Path(web["web_helper"]).is_file():
        raise Failure(f"engine.web_helper {web['web_helper']} is not an installed executable")
    if "api" in config:
        raise Failure(f"paseka.toml without a qbd bearer has [api] {config['api']}")
    night = config.get("night")
    want = {"route": "small", "state": f"{statedir}/night", "price_input": "1.0",
            "price_output": "5.0", "price_cache_read": "0.1", "price_cache_write": "1.25",
            "sources": "*"}
    tables = {"memory", "garden", "night", "connectors"} & config.keys()
    if full and (night != want or len(tables) != 4):
        raise Failure(f"paseka.toml of profile full has {sorted(tables)} and [night] {night}, "
                      f"not {want}")
    if not full and tables:
        raise Failure(f"paseka.toml of profile minimal has {sorted(tables)}")
    if not full:
        return (f"context_length {window} on {', '.join(ROUTES)}, {web} with an executable helper"
                ", no table of profile full")
    return (f"context_length {window} on {', '.join(ROUTES)}, {web} with an executable helper"
            f", [night] {want}, {expect_connectors(toml, config, bindir)}")


def expect_connectors(toml: Path, config: dict, bindir: Path) -> str:
    """[connectors] of profile full: gmail and calendar enabled, each naming the google grant's
    stash entries, and the installed runner listing both from connectors.dir without a refusal."""
    connectors = config["connectors"]
    enabled = [n.strip() for n in str(connectors.get("enabled", "")).split(",") if n.strip()]
    stash_names = {n: connectors.get(n, {}).get("secrets") for n in CONNECTORS}
    if enabled != list(CONNECTORS) or stash_names != dict.fromkeys(CONNECTORS, GOOGLE_STASH_NAMES):
        raise Failure(f"[connectors] enables {enabled} with the stash names {stash_names}, not {CONNECTORS} "
                      f"with {GOOGLE_STASH_NAMES}")
    listed = subprocess.run([str(bindir / "paseka-connectors"), "list", "--config", str(toml)],
                            capture_output=True, text=True, check=False, timeout=60)
    names = [line.split()[0] for line in listed.stdout.splitlines() if line.strip()]
    if listed.returncode != 0 or names != list(CONNECTORS):
        raise Failure(f"paseka-connectors list exits {listed.returncode} listing {names}, not "
                      f"{CONNECTORS}: {listed.stderr[-600:]}")
    return f"[connectors] enabling {', '.join(CONNECTORS)} on {GOOGLE_STASH_NAMES}, listed: " + \
        "; ".join(listed.stdout.splitlines())


def chatgpt_comment(text: str) -> None:
    """A paseka.toml ``text`` of provider chatgpt, whose comments name its models and no Claude
    model."""
    comments = [x for x in text.splitlines() if x.startswith("#")]
    named = [m for m in set(CHATGPT_MODELS.values()) if not any(m in x for x in comments)]
    claude = [x for x in comments if "claude-" in x]
    if named or claude:
        raise Failure(f"paseka.toml's comments name no {named} or name a Claude model: {claude}")


def chatgpt_record(record: list[str], grammar: re.Pattern[str]) -> None:
    """A ``record`` of provider chatgpt: its provider line once, every other line one of
    ``grammar``, the baseline's, which a record of provider claude keeps to alone."""
    later = [x for x in record if x != CHATGPT_RECORD and not grammar.fullmatch(x)]
    if record.count(CHATGPT_RECORD) != 1 or later:
        raise Failure(f"want one line {CHATGPT_RECORD!r} and the baseline's lines besides, got {record}")


def expect_soul(statedir: Path, name: str, language: str) -> str:
    """``SOUL.md`` of mode 0600 with the bytes of the template filled with ``name`` and
    ``language``."""
    soul = statedir / "engine/brain/SOUL.md"
    want = SOUL_TEMPLATE.read_text(encoding="utf-8").replace("@BOT_NAME@", name).replace(
        "@LANGUAGE@", language)
    if not soul.is_file() or soul.read_text(encoding="utf-8") != want or mode(soul) != 0o600:
        raise Failure(f"{soul} is not the template {SOUL_TEMPLATE.name} for {name} in {language} "
                      "with mode 0600")
    return f"SOUL.md the template's {len(want.splitlines())} lines for {name} in {language}"


def expect_embedder(home: Path, served: bytes | None) -> str:
    """``paseka.toml`` under ``home`` with ``[garden.embedder]`` on the model directory and the
    model of mode 0600 with the ``served`` bytes, or, for None, neither the table nor the model."""
    toml = home / ".config/paseka/paseka.toml"
    found = tomllib.loads(toml.read_text(encoding="utf-8")).get("garden", {}).get("embedder")
    model = home / MODEL
    if served is None:
        if found is not None or model.parent.exists():
            raise Failure(f"want no [garden.embedder] and no {model.parent}, got {found}, "
                          f"{model.parent.exists()}")
        return "no [garden.embedder], no model"
    want = {"enabled": True, "helper": f"{home}/.local/bin/paseka-garden-embed",
            "model_dir": str(model.parent),
            "ort_library": f"{home}/.local/share/paseka/garden/onnxruntime/libonnxruntime.so"}
    if found != want:
        raise Failure(f"[garden.embedder] is {found}, not {want}")
    if not model.is_file() or model.read_bytes() != served or mode(model) != 0o600:
        raise Failure(f"{model} is not the served model with mode 0600")
    return f"[garden.embedder] enabled on {model.parent}, the model there 0600"


def plugins_off(listing: subprocess.CompletedProcess[str]) -> str:
    """The plugins ``paseka plugin list`` names, each off."""
    lines = listing.stdout.splitlines()
    states = {x.split()[0]: x.split()[2] for x in lines if len(x.split()) >= 3}
    if listing.returncode != 0 or not states or set(states.values()) != {"off"}:
        raise Failure(f"paseka plugin list: exit {listing.returncode}, want every plugin off: "
                      f"{lines} {listing.stderr.strip()}")
    return f"plugins {', '.join(sorted(states))} all off"


class BusyEngine:
    """A C6 engine on the Unix socket ``path`` whose owner session ``session`` runs a turn for
    the first ``busy`` status calls and idles after; ``calls`` counts the status calls."""

    def __init__(self, path: Path, session: str, busy: int) -> None:
        self.session, self.busy, self.calls = session, busy, 0
        self.listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.listener.bind(str(path))
        self.listener.listen(8)
        threading.Thread(target=self.serve, daemon=True).start()

    def serve(self) -> None:
        while True:
            try:
                conn, _ = self.listener.accept()
            except OSError:
                return
            with conn:
                try:
                    target = read_target(conn)
                except (RequestCut, OSError):
                    continue
                running = self.calls < self.busy
                if target == "POST /v1/status":
                    self.calls += 1
                    answer: dict = {"session": self.session, "running": running, "since": 1.0,
                                    "queue_depth": 0, "route": "main"}
                else:
                    answer = {"idle": not running, "since": 1.0, "channel": True}
                body = json.dumps(answer).encode()
                conn.sendall(f"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n"
                             f"Content-Length: {len(body)}\r\nConnection: close\r\n\r\n".encode()
                             + body)

    def close(self) -> None:
        self.listener.close()


def expect_hive(home: Path, release: Path, runtime: Path,
                done: subprocess.CompletedProcess[str]) -> str:
    """The hive a fresh profile full sets up under ``home``: hive.toml 0600 of deploy/hive.toml.in
    with this install's paths, accepted by the hive's migrate, which made its store; the release's
    texts without their SAMPLE line; the token of paseka-hive-mcp 0600 and the env file the engine
    sends it, neither in the output; the watchdog's and the scripts' env files; paseka.toml naming
    the hive's tools; Claude Code put by its installer; and claude-hive of the template, 0755."""
    confdir, statedir = home / ".config/paseka", home / ".local/state/paseka"
    bindir = home / ".local/bin"
    hive_toml = confdir / "hive.toml"
    text = hive_toml.read_text(encoding="utf-8")
    hive = tomllib.loads(text)
    want = {"db": f"{statedir}/hive/hive.db", "delivery": "paseka",
            "inbox_socket": f"{runtime}/paseka/inbox.sock",
            "inbox_producer_key_file": f"{statedir}/inbox/producer.key",
            "card_show_command": f"{bindir}/paseka-hive show"}
    got = {k: hive.get(k) for k in want}
    if (mode(hive_toml) != 0o600 or got != want or "@" in text
            or hive["vendors"]["claude"]["binary"] != [str(bindir / "claude-hive")]
            or hive["executors"]["engine"]["command"][0] != str(bindir / "paseka-engine")):
        raise Failure(f"hive.toml (mode {mode(hive_toml):o}) holds {got}, not {want}, or a "
                      "placeholder, or other heads or engine")
    migrated = [x for x in done.stdout.splitlines() if x.startswith(f"wrote {hive_toml} ")]
    if len(migrated) != 1 or "migrated " not in migrated[0] or \
            not (statedir / "hive/hive.db").is_file():
        raise Failure(f"no line writing {hive_toml} after the hive's migrate, or no store: "
                      f"{done.stdout[-1500:]}")
    samples = sorted((release / "hive-py/texts").glob("*.sample"))
    for sample in samples:
        written = confdir / "hive-texts" / sample.name.removesuffix(".sample")
        body = sample.read_text(encoding="utf-8").split("\n", 1)[1]
        if written.read_text(encoding="utf-8") != body or mode(written) != 0o600:
            raise Failure(f"{written} is not {sample.name} without its SAMPLE line, mode 0600")
    key = statedir / "inbox/producer.key"
    if len(key.read_bytes()) != 32 or mode(key) != 0o600:
        raise Failure(f"{key} is not 32 bytes of mode 0600 for the hive's events")
    token_path = confdir / "secrets/hive-mcp.token"
    token = token_path.read_text(encoding="utf-8")
    env = confdir / "secrets/hive-mcp.env"
    if (not re.fullmatch(r"[0-9a-f]{64}", token) or mode(token_path) != 0o600 or mode(env) != 0o600
            or env.read_text(encoding="utf-8") != f"Authorization=Bearer {token}\n"
            or token in done.stdout + done.stderr):
        raise Failure("the token of paseka-hive-mcp is not 64 hex characters 0600 with its env "
                      "file 0600, or the output holds it")
    watchdog = (confdir / "hive-watchdog.env").read_text(encoding="utf-8")
    if watchdog != f"HIVE_CLI={bindir}/paseka-hive\nHIVE_CONFIG={hive_toml}\n" or \
            (confdir / "hive-scripts.env").read_bytes():
        raise Failure(f"hive-watchdog.env holds {watchdog!r} or hive-scripts.env is not empty")
    config = tomllib.loads((confdir / "paseka.toml").read_text(encoding="utf-8"))
    mcp = config["engine"]["mcp"].get("hive", {})
    tools = config.get("hive_mcp", {})
    if (config["engine"]["mcp_servers"] != "plugins, hive"
            or mcp.get("url") != "http://127.0.0.1:8740/mcp" or mcp.get("env_file") != str(env)
            or tools.get("listen") != "127.0.0.1:8740" or tools.get("token_file") != str(token_path)
            or tools.get("hive_command") != f"{bindir}/paseka-hive"
            or tools.get("hive_config") != str(hive_toml)):
        raise Failure(f"paseka.toml's mcp_servers {config['engine']['mcp_servers']!r}, "
                      f"[engine.mcp.hive] {mcp} or [hive_mcp] {tools} do not name the hive's tools")
    claude = bindir / "claude"
    if (CLAUDE_INSTALLER not in Fake.seen or not os.access(claude, os.X_OK)
            or f"installed Claude Code into {claude} for the hive's heads with " not in done.stdout):
        raise Failure(f"Claude Code's installer did not run or put {claude}: {done.stdout[-800:]}")
    wrapper = home / WRAPPER
    want_wrapper = fill(WRAPPER_TEMPLATE.read_text(encoding="utf-8"), (), CLAUDE=str(claude),
                        FRONT_TOKEN=str(home / FRONT_TOKEN))
    if wrapper.read_text(encoding="utf-8") != want_wrapper or mode(wrapper) != 0o755:
        raise Failure(f"{wrapper} is not deploy/claude-hive.in for this install with mode 0755")
    return (f"the hive set up: hive.toml 0600 accepted by its migrate with its store, "
            f"{len(samples)} texts, the hive-mcp token and env file 0600 kept out of the output, "
            "hive-watchdog.env, paseka.toml naming hive among mcp_servers with [engine.mcp.hive] "
            "and [hive_mcp], Claude Code from its installer and claude-hive 0755 on the front")


def mode(path: Path) -> int:
    return path.stat().st_mode & 0o7777


def fill(template: str, keep: tuple[str, ...], **values: str) -> str:
    """``template`` filled as bootstrap.sh's ``fill`` fills it: a line ``#<tag> ...`` kept without
    that prefix when ``keep`` names the tag and dropped otherwise, each ``@KEY@`` replaced."""
    lines = []
    for line in template.splitlines():
        tagged = re.match(r"#([a-z_]+)( |$)", line)
        if tagged:
            if tagged.group(1) not in keep:
                continue
            line = re.sub(r"^#[a-z_]+ ?", "", line)
        for key, value in values.items():
            line = line.replace(f"@{key}@", value)
        lines.append(line + "\n")
    return "".join(lines)


def sums(text: str) -> dict[str, str]:
    """The paths and sha256 of a sums file bootstrap.sh writes, in sha256sum's format."""
    found = {}
    for line in text.splitlines():
        value, sep, path = line.partition("  ")
        if not sep or not re.fullmatch(r"[0-9a-f]{64}", value):
            raise Failure(f"a sums file holds the line {line!r}")
        found[path] = value
    return found


def digest(text: str) -> str:
    return hashlib.sha256(text.encode()).hexdigest()


def changed(before: dict, after: dict) -> list[str]:
    return sorted(k for k in before.keys() | after.keys() if before.get(k) != after.get(k))


RELEASES = f'[{{"tag_name": "{TAG}", "prerelease": true}}]'.encode()


def model_path(tag: str, suffix: str = "") -> str:
    """The fake GitHub's path of the model asset of ``tag``, or of its ``.sha256`` line."""
    return f"{REPO}/releases/download/{tag}/{MODEL_ASSET}{suffix}"


def tiny(release: Path, work: Path) -> tuple[bytes, bytes]:
    """The tiny model of ``ci/garden_encoder.py``, converted by the release's helper, and its
    ``.sha256`` line."""
    tiny_model(work / "tiny-model", str(release / "paseka-garden-embed"))
    model = (work / "tiny-model/model/model.paseka-infer").read_bytes()
    return model, f"{hashlib.sha256(model).hexdigest()}  {MODEL_ASSET}\n".encode()


def serve(release: Path, work: Path) -> tuple[http.server.ThreadingHTTPServer, str]:
    """The fake GitHub with the assets of ``release``, the tiny model as the garden's model asset
    and this checkout's source archive."""
    archive, line = assets(release, work)
    corrupt = bytearray(archive)
    corrupt[len(corrupt) // 2] ^= 0xFF
    model, model_line = tiny(release, work)
    bad_model = bytearray(model)
    bad_model[len(bad_model) // 2] ^= 0xFF
    Fake.routes = {
        f"/repos{REPO}/releases?per_page=30": RELEASES,
        f"{REPO}/releases/download/{TAG}/{ASSET}": archive,
        f"{REPO}/releases/download/{TAG}/{ASSET}.sha256": line,
        model_path(TAG): model,
        model_path(TAG, ".sha256"): model_line,
        f"{REPO}/releases/download/{CORRUPT_TAG}/{ASSET}": bytes(corrupt),
        f"{REPO}/releases/download/{CORRUPT_TAG}/{ASSET}.sha256": line,
        f"{REPO}/releases/download/{BAD_MODEL_TAG}/{ASSET}": archive,
        f"{REPO}/releases/download/{BAD_MODEL_TAG}/{ASSET}.sha256": line,
        model_path(BAD_MODEL_TAG): bytes(bad_model),
        model_path(BAD_MODEL_TAG, ".sha256"): model_line,
        f"{REPO}/archive/refs/tags/{TAG}.tar.gz": source_archive(),
        LITESTREAM_PATH: litestream_tarball(),
        CLAUDE_INSTALLER: CLAUDE_SCRIPT,
    }
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Fake)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server, f"http://127.0.0.1:{server.server_address[1]}"


def run(release: Path, work: Path) -> bool:
    work.mkdir(parents=True, exist_ok=True)
    server, base = serve(release, work)
    bootstrap = Run(work, base)
    home = work / "home"
    unitdir = home / ".config/systemd/user"
    confdir = home / ".config/paseka"
    toml = confdir / "paseka.toml"
    token = confdir / "telegram.token"
    statedir = home / ".local/state/paseka"
    bindir = home / ".local/bin"
    answers = ("--lang", "en", "--token-file", str(bootstrap.token_file), "--owner-id", OWNER)
    sandbox_dir = unitdir / "paseka-engine.service.d"

    def config_lines() -> set[str]:
        return set(toml.read_text(encoding="utf-8").splitlines())

    def new_calls(before: int) -> list[str]:
        return bootstrap.calls()[before:]

    def fresh() -> str:
        unitdir.mkdir(parents=True)
        (unitdir / PRESENT_SLICE).write_bytes((UNIT_DIR / PRESENT_SLICE).read_bytes())
        done = bootstrap(home, answers, piped=True)
        ok(done)
        for bin_name in BINS:
            if mode(bindir / bin_name) != 0o755:
                raise Failure(f"{bin_name} has mode {mode(bindir / bin_name):o}")
        for unit in UNIT_FILES:
            if mode(unitdir / unit) != 0o644:
                raise Failure(f"{unit} is missing or has another mode than 0644")
        if not (bindir / "paseka-install.record").is_file():
            raise Failure("no install record")
        files = {line.removeprefix("file ") for line in
                 (confdir / "bootstrap.record").read_text(encoding="utf-8").splitlines()
                 if line.startswith("file ")}
        new_units = {str(unitdir / u) for u in UNIT_FILES if u != PRESENT_SLICE}
        if files != new_units | {str(home / MODEL), str(home / WRAPPER)}:
            raise Failure(f"bootstrap.record names the files {sorted(files ^ new_units)} beside "
                          "or without the units it installed new, the garden's model and "
                          "claude-hive")
        if sandbox_dir.exists():
            raise Failure(f"{sandbox_dir} exists without --sandbox (ADR-0117)")
        for path in (toml, token):
            if mode(path) != 0o600:
                raise Failure(f"{path} has mode {mode(path):o}, not 600")
        if token.read_text(encoding="utf-8") != TOKEN + "\n":
            raise Failure("the token file does not hold the token")
        lines = config_lines()
        want = {'bot_name = "Buzz"', 'language = "en"', f'owner_ids = "{OWNER}"',
                f'token_file = "{token}"', f'owner_session = "agent:main:telegram:dm:{OWNER}"',
                f'root = "{statedir}/inbox"', f'socket = "{bootstrap.runtime}/paseka/inbox.sock"'}
        if not want <= lines:
            raise Failure(f"paseka.toml lacks {sorted(want - lines)}")
        if any("@" in x for x in lines if not x.startswith("#")):
            raise Failure("paseka.toml keeps a placeholder")
        config = expect_config(toml, statedir, bindir, full=True)
        soul = expect_soul(statedir, "Buzz", "English")
        if not (statedir / "inbox/ENABLED").is_file():
            raise Failure(f"no {statedir / 'inbox/ENABLED'}")
        record = (confdir / "bootstrap.record").read_text(encoding="utf-8").splitlines()
        if "profile full" not in record:
            raise Failure("bootstrap.record of a fresh install without --profile names no profile full")
        later = [x for x in record if not BASELINE_RECORD.fullmatch(x)]
        if later:
            raise Failure(f"bootstrap.record holds lines the record reader of {QB_BASELINE} refuses: {later}")
        recorded_sums = sums((confdir / "bootstrap.sha256").read_text(encoding="utf-8"))
        if recorded_sums != {str(toml): hashlib.sha256(toml.read_bytes()).hexdigest()} or \
                mode(confdir / "bootstrap.sha256") != 0o600:
            raise Failure(f"bootstrap.sha256 holds {recorded_sums}, not the sha256 of {toml} alone, "
                          f"or its mode is {mode(confdir / 'bootstrap.sha256'):o}")
        want_calls = ["--user daemon-reload", "--user enable --now " + " ".join(FULL_HIVE)]
        if bootstrap.calls() != want_calls:
            raise Failure(f"systemctl calls {bootstrap.calls()}, want {want_calls}")
        backup = skipped(done, "restic")
        lacking = unconfigured(done, NEEDS_CONFIG)
        hive = expect_hive(home, release, bootstrap.runtime, done)
        info = quiet(done, bindir)
        source = f"{REPO}/archive/refs/tags/{TAG}.tar.gz"
        if f"/repos{REPO}/releases?per_page=30" not in Fake.seen or source not in Fake.seen:
            raise Failure(f"the fake GitHub saw {Fake.seen}")
        if f"checked {ASSET} of {TAG} against its .sha256" not in done.stdout:
            raise Failure("the output does not say the archive was checked")
        embedder = expect_embedder(home, Fake.routes[model_path(TAG)])
        if (f"checked {MODEL_ASSET} of {TAG} against its .sha256" not in done.stdout
                or model_path(TAG) not in Fake.seen):
            raise Failure("the model asset was not downloaded or the output does not say it was "
                          "checked")
        listing = decoded(subprocess.run(
            [str(bindir / "paseka"), "plugin", "list", "--config", str(toml)],
            env=bootstrap.environ(home, None), capture_output=True, check=False, timeout=60))
        plugins = plugins_off(listing)
        return (f"from a pipe without --profile, newest release {TAG} and deploy/ from its source "
                f"archive: profile full, {len(BINS)} binaries 0755, {len(UNIT_FILES)} units 0644, "
                f"bootstrap.record naming the {len(new_units)} it installed new in lines {QB_BASELINE} "
                f"reads, bootstrap.sha256 with the sha256 of paseka.toml, paseka.toml and the "
                f"token file 0600 with bot Buzz and owner {OWNER}; {config}; {embedder}; {soul}; {hive}; systemctl: "
                f"{want_calls}, paseka-plugins.service among them with {plugins}; left out: "
                f"{BACKUP_TIMER} ({backup}) and {sorted(lacking)}, in one line; {info!r}")

    def baseline() -> str:
        """The qb templates of the compatibility baseline, which bootstrap.sh fills to tell an
        install's untouched qb config without a recorded sha256, are the bytes `git show` prints
        at that tag (the job's checkout has its tags); no qb template names a Haiku model."""
        kept = ROOT / "deploy/qb" / QB_BASELINE
        names = sorted(p.name for p in kept.iterdir())
        if names != sorted(QB_TEMPLATES):
            raise Failure(f"{kept} holds {names}, not {sorted(QB_TEMPLATES)}")
        for name in QB_TEMPLATES:
            shown = subprocess.run(["git", "-C", str(ROOT), "show", f"{QB_BASELINE}:deploy/qb/{name}"],
                                   capture_output=True, check=False, timeout=60)
            if shown.returncode != 0:
                raise Failure(f"git show {QB_BASELINE}:deploy/qb/{name}: "
                              f"{shown.stderr.decode(errors='replace').strip()}")
            if shown.stdout != (kept / name).read_bytes():
                raise Failure(f"{kept / name} is not what git show {QB_BASELINE}:deploy/qb/{name} "
                              "prints: write it again from that command")
        below = [str(p.relative_to(ROOT)) for p in sorted((ROOT / "deploy/qb").rglob("*"))
                 if p.is_file() and "haiku" in p.read_text(encoding="utf-8").lower()]
        if below:
            raise Failure(f"{below} name a Haiku model: no route runs below Sonnet")
        return (f"deploy/qb/{QB_BASELINE}/ holds {', '.join(QB_TEMPLATES)} as git show prints them "
                "at that tag; no qb template names a model below Sonnet")

    def vector() -> str:
        """The installed paseka-garden on the fresh install's paseka.toml, as its unit starts
        it, answers C7 health with the dense side ready on the release's model: it searches by
        meaning as well as by words. The inbox, which writes the producer key, does not run here:
        profile full wrote it for the hive, else the check writes one and removes it; it removes
        the garden's state afterwards."""
        key = statedir / "inbox/producer.key"
        made = not key.exists()
        if made:
            fd = os.open(key, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
            try:
                os.write(fd, bytes(range(32)))
            finally:
                os.close(fd)
        sock = str(bootstrap.runtime / "paseka/garden.sock")
        try:
            daemon, ready = spawn(str(bindir / "paseka-garden"), toml, sock)
            try:
                health, _ = call(sock, "health", {})
            finally:
                stop(daemon)
        finally:
            if made:
                key.unlink()
            shutil.rmtree(statedir / "garden", ignore_errors=True)
        if health.get("dense") != "ready":
            raise Failure(f"health answered {health}")
        return (f"paseka-garden serve on the fresh install's paseka.toml: health dense "
                f"{health['dense']} {ready * 1000:.0f} ms after spawn")

    def model_sources() -> str:
        """Profile minimal downloads no model; profile full refuses a model asset that does not
        match its .sha256 line before any write, installs --model FILE checked against
        FILE.sha256 beside it, and an uninstall removes the model."""
        other = work / "home-model"
        other.mkdir()
        model = other / MODEL
        seen = len(Fake.seen)
        done = bootstrap(other, ("--tag", BAD_MODEL_TAG, "--profile", "minimal", *answers))
        ok(done)
        asked = [x for x in Fake.seen[seen:] if MODEL_ASSET in x]
        if asked:
            raise Failure(f"profile minimal fetched {asked}")
        minimal = expect_embedder(other, None)
        before, calls = snapshot(other), len(bootstrap.calls())
        done = bootstrap(other, ("--tag", BAD_MODEL_TAG, "--profile", "full", *answers))
        bad = refused(done, "model", MODEL_ASSET, ".sha256", "nothing was installed")
        if (new_calls(calls) or changed(before, snapshot(other))
                or model_path(BAD_MODEL_TAG) not in Fake.seen):
            raise Failure(f"the refused model: calls {new_calls(calls)}, changed "
                          f"{changed(before, snapshot(other))}")
        handed = work / "handed"
        handed.mkdir()
        (handed / MODEL_ASSET).write_bytes(Fake.routes[model_path(TAG)])
        (handed / f"{MODEL_ASSET}.sha256").write_bytes(Fake.routes[model_path(TAG, ".sha256")])
        done = bootstrap(other, ("--release-dir", str(release), "--profile", "full", "--model",
                                 str(handed / MODEL_ASSET)))
        ok(done)
        given = expect_embedder(other, Fake.routes[model_path(TAG)])
        record = (other / ".config/paseka/bootstrap.record").read_text(encoding="utf-8")
        if f"installed {model}" not in done.stdout or f"file {model}" not in record.splitlines():
            raise Failure(f"--model: no line installing {model} or no record of it: {done.stdout[-800:]}")
        done = bootstrap(other, ("--uninstall",))
        ok(done)
        if model.exists() or f"removed {model}" not in done.stdout:
            raise Failure(f"the uninstall left {model} or did not name it")
        return (f"--profile minimal: no model request, {minimal}; profile full with a model "
                f"asset of other bytes: {bad!r}, nothing written; --model FILE: {given}, "
                "recorded; the uninstall removed it")

    def without_root() -> str:
        empty = work / "home-refused"
        empty.mkdir()
        messages = []
        for args in (("--user", ACCOUNT, *answers), ("--profile", "system", *answers)):
            done = bootstrap(empty, args)
            messages.append(refused(done, "account", args[0], "root"))
        if any(empty.iterdir()) or bootstrap.calls():
            raise Failure("a refused run wrote into HOME or called systemctl")
        return f"without root: {messages}"

    def decoy() -> str:
        decoy_home, cwd = work / "home-decoy", work / "decoy"
        decoy_home.mkdir()
        (cwd / "systemd").mkdir(parents=True)
        marker = work / "decoy-ran"
        (cwd / "install.sh").write_text(f"#!/bin/sh\ntouch {marker}\nexit 1\n", encoding="utf-8")
        (cwd / "paseka.toml.in").write_text("decoy = @BROKEN@\n", encoding="utf-8")
        source = f"{REPO}/archive/refs/tags/{TAG}.tar.gz"
        fetched = Fake.seen.count(source)
        ok(bootstrap(decoy_home, answers, piped=True, cwd=cwd))
        if marker.exists():
            raise Failure("the piped run ran the decoy install.sh of its current directory")
        if Fake.seen.count(source) != fetched + 1:
            raise Failure("the piped run did not fetch the tag's source archive")
        lines = set((decoy_home / ".config/paseka/paseka.toml").read_text(encoding="utf-8").splitlines())
        if "decoy = " in "\n".join(lines) or 'bot_name = "Buzz"' not in lines:
            raise Failure("paseka.toml is not the source archive's template")
        return ("from a pipe in a directory holding a decoy install.sh, paseka.toml.in and "
                "systemd/: the tag's source archive fetched, the decoy never run")

    def released() -> str:
        """Outside a checkout the script runs the bootstrap.sh of the release it installs, the
        newest of the channel (ADR-0153, amendment of 2026-12-08)."""
        stub_home = work / "home-released"
        stub_home.mkdir()
        releases = f"/repos{REPO}/releases?per_page=30"
        latest = f"/repos{REPO}/releases/latest"
        source = f"{REPO}/archive/refs/tags/{STUB_TAG}.tar.gz"
        stable_source = f"{REPO}/archive/refs/tags/{STABLE_TAG}.tar.gz"
        channel_file = stub_home / ".config/paseka/bootstrap.channel"
        record = stub_home / ".local/bin/paseka-install.record"
        no_stable = "has no stable release yet: channel stable takes the newest release"
        downloaded, kept = work / "downloaded/bootstrap.sh", work / "kept/bootstrap.released.sh"
        for copy in (downloaded, kept):
            copy.parent.mkdir()
            shutil.copyfile(SCRIPT, copy)

        def from_file(script: Path, args: tuple[str, ...]) -> subprocess.CompletedProcess[str]:
            done = decoded(subprocess.run(
                ["sh", str(script), *args], input=b"from the caller\n", cwd=work,
                env=bootstrap.environ(stub_home, None), capture_output=True, check=False,
                timeout=300, start_new_session=True))
            bootstrap.clean()
            return done

        def stub(start: Callable[[], subprocess.CompletedProcess[str]], args: tuple[str, ...],
                 given: str, fetched: list[str], tag: str = STUB_TAG, channel: str = "stable",
                 note: bool = False) -> None:
            seen = len(Fake.seen)
            result = start()
            lines = result.stdout.splitlines()
            want = [f"running bootstrap.sh of {tag}", "stub args: " + " ".join(args),
                    "stub released: 1", f"stub channel: {channel}"]
            if result.returncode != 7 or lines[:4] != want or f"stub input: {given}" not in lines:
                raise Failure(f"want exit 7 and the lines {want} with the input {given!r}, got "
                              f"exit {result.returncode}: {result.stdout!r} {result.stderr!r}")
            if (no_stable in result.stderr) != note:
                raise Failure(f"the line that there is no stable release yet is {'not ' * note}"
                              f"on stderr: {result.stderr!r}")
            ran = [x.removeprefix("stub dir: ") for x in lines if x.startswith("stub dir: ")]
            if len(ran) != 1 or not ran[0].startswith(f"{bootstrap.tmp}/") or Path(ran[0]).exists():
                raise Failure(f"the release's script ran in {ran}, not in a temporary directory "
                              f"under {bootstrap.tmp} removed after it")
            if Fake.seen[seen:] != fetched:
                raise Failure(f"the run fetched {Fake.seen[seen:]}, not {fetched}")

        def printed(args: tuple[str, ...], tag: str, fetched: list[str]) -> None:
            seen = len(Fake.seen)
            done = bootstrap(stub_home, args, piped=True)
            ok(done)
            if done.stdout != f"{tag}\n" or Fake.seen[seen:] != fetched:
                raise Failure(f"{args} printed {done.stdout!r} fetching {Fake.seen[seen:]}, not "
                              f"{tag} fetching {fetched}")

        def itself(start: Callable[[], subprocess.CompletedProcess[str]], where: str) -> None:
            seen = len(Fake.seen)
            done = start()
            ok(done)
            if "nothing to uninstall" not in done.stdout or "stub" in done.stdout:
                raise Failure(f"{where} did not run its own --uninstall: {done.stdout!r}")
            if Fake.seen[seen:]:
                raise Failure(f"{where} fetched {Fake.seen[seen:]}")

        Fake.routes[source] = stub_archive()
        Fake.routes[stable_source] = stub_archive()
        Fake.routes[releases] = f'[{{"tag_name": "{STUB_TAG}", "prerelease": true}}]'.encode()
        try:
            # No stable release yet: GitHub answers releases/latest with 404.
            stub(lambda: bootstrap(stub_home, ("--lang", "en"), piped=True),
                 ("--tag", STUB_TAG, "--lang", "en"), "empty", [latest, releases, source], note=True)
            stub(lambda: bootstrap(stub_home, ("--uninstall",), piped=True),
                 ("--uninstall",), "empty", [releases, source], channel="nightly")
            stub(lambda: bootstrap(stub_home, ("--tag", STUB_TAG, "--lang", "en"), piped=True),
                 ("--tag", STUB_TAG, "--lang", "en"), "empty", [source])
            stub(lambda: from_file(downloaded, ("--lang", "en")),
                 ("--tag", STUB_TAG, "--lang", "en"), "from the caller", [latest, releases, source],
                 note=True)
            itself(lambda: bootstrap(stub_home, ("--uninstall",)), "the checkout's script")
            itself(lambda: from_file(kept, ("--uninstall",)), f"the copy {kept.name}")
            # A stable release: the default takes it, nightly the newest of the listing.
            Fake.routes[latest] = f'{{"tag_name": "{STABLE_TAG}", "prerelease": false}}'.encode()
            stub(lambda: bootstrap(stub_home, ("--lang", "en"), piped=True),
                 ("--tag", STABLE_TAG, "--lang", "en"), "empty", [latest, stable_source],
                 tag=STABLE_TAG)
            stub(lambda: bootstrap(stub_home, ("--channel", "nightly", "--lang", "en"), piped=True),
                 ("--tag", STUB_TAG, "--lang", "en"), "empty", [releases, source], channel="nightly")
            printed(("--print-tag",), STABLE_TAG, [latest])
            printed(("--channel", "nightly", "--print-tag"), STUB_TAG, [releases])
            channel_file.parent.mkdir(parents=True)
            channel_file.write_text("nightly\n", encoding="utf-8")
            stub(lambda: bootstrap(stub_home, ("--lang", "en"), piped=True),
                 ("--tag", STUB_TAG, "--lang", "en"), "empty", [releases, source], channel="nightly")
            printed(("--channel", "stable", "--print-tag"), STABLE_TAG, [latest])
            channel_file.unlink()
            # No downgrades (ADR-0173): an install newer than the channel's newest stays.
            record.parent.mkdir(parents=True)
            record.write_text("identity v0.4.0-0-g0123abc\ninstalled 2026-12-08T00:00:00Z\n",
                              encoding="utf-8")
            seen = len(Fake.seen)
            done = bootstrap(stub_home, ("--lang", "en"), piped=True)
            message = refused(done, "release", "v0.4.0", STABLE_TAG, "--channel nightly",
                              "--tag v0.4.0")
            if Fake.seen[seen:] != [latest] or "stub" in done.stdout:
                raise Failure(f"the refused downgrade fetched {Fake.seen[seen:]}: {done.stdout!r}")
            record.write_text(f"identity {STABLE_TAG}-3-g0123abc\n", encoding="utf-8")
            stub(lambda: bootstrap(stub_home, ("--lang", "en"), piped=True),
                 ("--tag", STABLE_TAG, "--lang", "en"), "empty", [latest, stable_source],
                 tag=STABLE_TAG)
            record.unlink()
            # The listing is ordered by creation, not by version: the Saturday release v0.4.0 is
            # listed before the night's v0.4.1-nightly, and the nightly is the higher version. Channel
            # nightly takes the highest of the page, so an account on the nightly reinstalls it
            # instead of being refused as a downgrade to v0.4.0.
            nightly_source = f"{REPO}/archive/refs/tags/{NIGHTLY_TAG}.tar.gz"
            Fake.routes[nightly_source] = stub_archive()
            Fake.routes[releases] = json.dumps([
                {"tag_name": STUB_TAG, "prerelease": False},
                {"tag_name": NIGHTLY_TAG, "prerelease": True},
                {"tag_name": "v0.4.0-nightly.20261205", "prerelease": True},
                {"tag_name": "v0.3.5", "prerelease": False},
            ]).encode()
            printed(("--channel", "nightly", "--print-tag"), NIGHTLY_TAG, [releases])
            record.write_text(f"identity {NIGHTLY_TAG}-0-g0123abc\n", encoding="utf-8")
            stub(lambda: bootstrap(stub_home, ("--channel", "nightly", "--lang", "en"), piped=True),
                 ("--tag", NIGHTLY_TAG, "--lang", "en"), "empty", [releases, nightly_source],
                 tag=NIGHTLY_TAG, channel="nightly")
            record.unlink()
        finally:
            Fake.routes[releases] = RELEASES
            Fake.routes.pop(f"{REPO}/archive/refs/tags/{NIGHTLY_TAG}.tar.gz", None)
            Fake.routes.pop(latest, None)
            channel_file.unlink(missing_ok=True)
            record.unlink(missing_ok=True)
        return (f"outside a checkout the bootstrap.sh of the tag's source archive ran with "
                "PASEKA_BOOTSTRAP_RELEASED=1 and the channel from a removed temporary directory and "
                "its exit 7 came through: without a stable release the newest release with a line "
                "saying so, from a pipe with --tag first and no input, with --uninstall and no "
                "--tag on channel nightly, with --tag fetching only the source archive, from a "
                f"downloaded bootstrap.sh with the caller's input; with a stable release {STABLE_TAG} "
                f"by default, {STUB_TAG} with --channel nightly or a recorded nightly, --print-tag "
                f"printing each; {message!r} for an install of v0.4.0 and the stable release over "
                f"an install a few commits past its tag; with {STUB_TAG} listed before {NIGHTLY_TAG} "
                f"channel nightly takes {NIGHTLY_TAG}, the higher version, and an account on it "
                "reinstalls it; the checkout's script and a copy *.sh "
                "running --uninstall ran themselves, fetching nothing")

    def owner_kept() -> str:
        text = toml.read_text(encoding="utf-8")
        if "deliver = true\n" not in text or f'owner_ids = "{OWNER}"\n' not in text:
            raise Failure("paseka.toml lacks deliver = true or owner_ids")
        edited = text.replace("deliver = true\n", "deliver = false\n").replace(
            f'owner_ids = "{OWNER}"\n', f'owner_ids = "{OWNER}"\npoll_timeout = 30\n')
        if 'enabled = "gmail, calendar"\n' not in edited:
            raise Failure("paseka.toml of profile full lacks the template's connectors.enabled")
        edited = edited.replace('enabled = "gmail, calendar"\n', 'enabled = ["test"]\n', 1)
        toml.write_text(edited, encoding="utf-8")
        before, calls = snapshot(home), len(bootstrap.calls())
        done = bootstrap(home, ("--release-dir", str(release)))
        ok(done)
        if "nothing changed" not in done.stdout or new_calls(calls) or changed(before, snapshot(home)):
            raise Failure(f"a rerun without answers changed {changed(before, snapshot(home))}, "
                          f"called {new_calls(calls)}: {done.stdout[-800:]}")
        backups = set(confdir.glob("paseka.toml.bak.*"))
        done = bootstrap(home, ("--release-dir", str(release), "--owner-id", "4343"))
        ok(done)
        lines = config_lines()
        want = {'owner_ids = "4343"', 'owner_session = "agent:main:telegram:dm:4343"',
                "deliver = false", "poll_timeout = 30", "[connectors]", 'enabled = ["test"]',
                "[memory]", 'bot_name = "Ботик"'}
        if not want <= lines or f'owner_ids = "{OWNER}"' in lines:
            raise Failure(f"paseka.toml lacks {sorted(want - lines)} or keeps the old owner id")
        made = sorted(set(confdir.glob("paseka.toml.bak.*")) - backups)
        if len(made) != 1 or made[0].read_text(encoding="utf-8") != edited:
            raise Failure(f"want one new backup with the owner's file, got {made}")
        restart = ["--user restart " + " ".join(FULL_SERVICES)]
        if new_calls(calls) != restart:
            raise Failure(f"systemctl calls {new_calls(calls)}, want {restart}")
        return ("[connectors], telegram.poll_timeout and inbox.deliver = false of the owner kept by a "
                "rerun without answers (nothing changed) and by one with another owner id, which "
                f"rewrites only owner_ids and owner_session; {restart}")

    def keys_kept() -> str:
        """With the qbd bearer of root mode there, a rerun over a paseka.toml without the web
        tools' keys and [api] adds all three with the template's values and api.qbd_bearer_file
        naming the bearer; a rerun over custom values of them and a night.max_usd keeps the file
        byte for byte."""
        bearer = home / ".config/qb/credentials/qbd-bearer"
        bearer.parent.mkdir(parents=True)
        bearer.write_text("0" * 64, encoding="utf-8")
        original = toml.read_text(encoding="utf-8")
        web = web_settings(bindir, statedir)
        bare = "".join(x for x in original.splitlines(keepends=True)
                       if x.split("=", 1)[0].strip() not in web)
        if len(original.splitlines()) - len(bare.splitlines()) != len(web):
            raise Failure(f"paseka.toml does not hold each of {sorted(web)} once")
        toml.write_text(bare, encoding="utf-8")
        ok(bootstrap(home, ("--release-dir", str(release))))
        config = tomllib.loads(toml.read_text(encoding="utf-8"))
        added = {k: config["engine"].get(k) for k in web}
        api = {"qbd_bearer_file": str(bearer)}
        if added != web or config.get("api") != api:
            raise Failure(f"a rerun over paseka.toml without the web keys and [api] gives {added} "
                          f"and {config.get('api')}, not {web} and {api}")
        custom = {"web_helper": "/opt/example/bin/paseka-web",
                  "web_base_url": "https://search.example.invalid",
                  "web_store": "/srv/example/engine/web",
                  "qbd_bearer_file": "/srv/example/qbd-bearer"}
        text = toml.read_text(encoding="utf-8").replace("\n[night]\n", '\n[night]\nmax_usd = "0.5"\n')
        if tomllib.loads(text)["night"].get("max_usd") != "0.5":
            raise Failure("paseka.toml of profile full has no [night] to set max_usd in")
        for key, value in {**web, **api}.items():
            line = f'{key} = "{value}"\n'
            if text.count(line) != 1:
                raise Failure(f"paseka.toml does not hold {line.strip()!r} once")
            text = text.replace(line, f'{key} = "{custom[key]}"\n')
        toml.write_text(text, encoding="utf-8")
        ok(bootstrap(home, ("--release-dir", str(release))))
        kept = toml.read_text(encoding="utf-8")
        toml.write_text(original, encoding="utf-8")
        shutil.rmtree(home / ".config/qb")
        if kept != text:
            raise Failure("a rerun over custom keys and a night.max_usd changed paseka.toml")
        return (f"a rerun adds {web} and [api] {api} to a paseka.toml without them and keeps "
                f"{custom} and night.max_usd 0.5 byte for byte")

    def removed() -> str:
        """A file of install.sh's manifest that the release no longer ships is removed by a rerun,
        which then restarts the units like any change; a unit file first reloads the user manager
        (ADR-0042 section 12)."""
        manifest = home / MANIFEST
        plugin = next(p for p in sorted((home / PLUGINS).iterdir()) if p.is_dir())
        restart = ["--user restart " + " ".join(FULL_SERVICES)]
        steps = []
        for dropped, want in ((plugin / "dropped.md", restart),
                              (unitdir / "paseka-dropped.service", ["--user daemon-reload", *restart])):
            dropped.write_text("# a file an earlier release shipped\n", encoding="utf-8")
            rel = (f"plugins/{plugin.name}/{dropped.name}" if dropped.parent == plugin
                   else f"units/{dropped.name}")
            sha = hashlib.sha256(dropped.read_bytes()).hexdigest()
            manifest.write_text(manifest.read_text(encoding="utf-8") + f"{sha}  {rel}\n", encoding="utf-8")
            calls = len(bootstrap.calls())
            done = bootstrap(home, ("--release-dir", str(release)))
            ok(done)
            if dropped.exists() or f"removed {dropped}" not in done.stdout.splitlines():
                raise Failure(f"{dropped} is left or not named: {done.stdout[-800:]}")
            if f"  {rel}\n" in manifest.read_text(encoding="utf-8"):
                raise Failure(f"install.manifest still lists {rel}")
            if new_calls(calls) != want:
                raise Failure(f"removing {rel}: systemctl calls {new_calls(calls)}, want {want}")
            steps.append(f"{rel}: {want}")
        return ("a rerun removes and names a file of install.manifest the release no longer ships, "
                "a change: " + "; ".join(steps))

    def hive_switched() -> str:
        """A rerun whose release switches hive/current restarts the enabled services, the hive's
        dispatcher and tools among them, after install.sh switched it; a rerun of that release
        restarts none."""
        current = home / HIVE / "current"
        logged = {"SYSTEMCTL_HIVE": str(current)}
        hive_services = ("paseka-hive.service", "paseka-hive-mcp.service")
        steps = []
        installed = hive_identity(release)
        for identity in (f"{installed}.next", installed):
            tree = release if identity == installed else hive_release(
                release, work / f"release-{identity}", identity)
            calls = len(bootstrap.calls())
            done = bootstrap(home, ("--release-dir", str(tree)), env=logged)
            ok(done)
            switched = [x for x in done.stdout.splitlines()
                        if x.startswith(f"switched the hive {current} to {identity}, previous ")]
            want = [f"--user restart {' '.join(FULL_SERVICES)} at releases/{identity}"]
            called = new_calls(calls)
            restarted = called[0].split() if len(called) == 1 else []
            if len(switched) != 1 or called != want or not all(u in restarted for u in hive_services):
                raise Failure(f"switching the hive to {identity}: systemctl calls "
                              f"{new_calls(calls)}, want {want}: {done.stdout[-800:]}")
            calls = len(bootstrap.calls())
            done = bootstrap(home, ("--release-dir", str(tree)), env=logged)
            ok(done)
            if "nothing changed" not in done.stdout or new_calls(calls):
                raise Failure(f"a rerun of the hive {identity} called {new_calls(calls)}: "
                              f"{done.stdout[-800:]}")
            steps.append(f"{switched[0]!r}, then {want}; a rerun of it: no call")
        return "; ".join(steps)

    def again() -> str:
        before, calls = snapshot(home), len(bootstrap.calls())
        done = bootstrap(home, ("--release-dir", str(release), *answers))
        ok(done)
        if "nothing changed" not in done.stdout:
            raise Failure(f"the output does not say nothing changed: {done.stdout[-800:]}")
        if new_calls(calls) or changed(before, snapshot(home)):
            raise Failure(f"calls {new_calls(calls)}, changed {changed(before, snapshot(home))}")
        return "--release-dir with the same answers: no file written, no systemctl call, says so"

    def renamed() -> str:
        """--lang ru and another bot name rewrite only paseka.toml, and the restart they make
        waits until the owner session of a fake engine at engine.c6_socket stops running its
        turn."""
        before, calls = snapshot(home), len(bootstrap.calls())
        previous = toml.read_bytes()
        c6 = bootstrap.runtime / "paseka/c6.sock"
        c6.parent.mkdir(exist_ok=True)
        engine = BusyEngine(c6, f"agent:main:telegram:dm:{OWNER}", busy=2)
        try:
            done = bootstrap(home, ("--tag", TAG, "--lang", "ru", "--bot-name", "Ботик",
                                    "--token-file", str(bootstrap.token_file), "--owner-id", OWNER))
        finally:
            engine.close()
            c6.unlink(missing_ok=True)
        ok(done)
        lines = done.stdout.splitlines()
        waited = [x for x in lines if x.startswith(WAITING)]
        ended = [x for x in lines if x.startswith("the owner's turn ended after ")]
        if len(waited) != 1 or len(ended) != 1 or engine.calls != 3:
            raise Failure(f"want one line {WAITING!r} and one saying the turn ended after the "
                          f"engine's 3 status calls, got {waited}, {ended} after {engine.calls}")
        backups = sorted(confdir.glob("paseka.toml.bak.*"))
        if len(backups) != 1 or backups[0].read_bytes() != previous or mode(backups[0]) != 0o600:
            raise Failure(f"want one backup of mode 0600 with the previous bytes, got {backups}")
        rel = str(backups[0].relative_to(home))
        diff = changed(before, snapshot(home))
        summed = confdir / "bootstrap.sha256"
        if diff != sorted([str(toml.relative_to(home)), rel, str(summed.relative_to(home))]):
            raise Failure(f"the run changed {diff}")
        if sums(summed.read_text(encoding="utf-8")).get(str(toml)) != \
                hashlib.sha256(toml.read_bytes()).hexdigest():
            raise Failure(f"{summed} does not hold the sha256 of the paseka.toml written")
        if not {'bot_name = "Ботик"', 'language = "ru"'} <= config_lines():
            raise Failure("paseka.toml does not name the bot Ботик with the language ru")
        want = ["--user restart " + " ".join(FULL_SERVICES)]
        if new_calls(calls) != want:
            raise Failure(f"systemctl calls {new_calls(calls)}, want {want}")
        return (f"--tag {TAG}, --lang ru over the stored en, bot Ботик: only paseka.toml rewritten "
                f"with language ru and its sha256 recorded, the previous kept as {rel}; {want} "
                f"after {waited[0]!r} and "
                f"{ended[0]!r}")

    def language_kept() -> str:
        """A rerun without --lang under an English LANG takes the stored ru: without a terminal
        it changes nothing, and on a terminal its language prompt offers ru."""
        english = {"LANG": "en_US.UTF-8"}
        before, calls = snapshot(home), len(bootstrap.calls())
        done = bootstrap(home, ("--release-dir", str(release)), env=english)
        ok(done)
        if "nothing changed" not in done.stdout or new_calls(calls) or changed(before, snapshot(home)):
            raise Failure(f"a rerun without --lang changed {changed(before, snapshot(home))}, "
                          f"called {new_calls(calls)}: {done.stdout[-800:]}")
        prompt = "Language / Язык (ru, en) ["

        def enter(seen: str, typed: int) -> bytes | None:
            return b"\n" if typed == 0 and prompt in seen else None

        asked = bootstrap.tty(home, ("--release-dir", str(release), "--token-file",
                                     str(bootstrap.token_file), "--owner-id", OWNER,
                                     "--bot-name", RU_NAME), enter, env=english)
        ok(asked)
        offered = [x for x in asked.stdout.splitlines() if prompt in x]
        if len(offered) != 1 or f"{prompt}ru]: " not in offered[0]:
            raise Failure(f"want one language prompt offering ru, got {offered}")
        if "nothing changed" not in asked.stdout or new_calls(calls) or \
                changed(before, snapshot(home)):
            raise Failure(f"Enter at the language prompt changed {changed(before, snapshot(home))}, "
                          f"called {new_calls(calls)}: {asked.stdout[-800:]}")
        return (f"LANG en_US.UTF-8, no --lang: without a terminal language ru kept and nothing "
                f"changed; on a terminal the prompt {offered[0].strip()!r}, Enter changing nothing")

    def language_unknown() -> str:
        """A stored engine.language other than ru or en is named once and replaced by the default
        of LANG, without a terminal, instead of being refused."""
        previous = toml.read_bytes()
        stored = b'\nlanguage = "ru"\n'
        if previous.count(stored) != 1:
            raise Failure(f"paseka.toml does not hold one line {stored.strip()!r}")
        toml.write_bytes(previous.replace(stored, b'\nlanguage = "de"\n'))
        before = snapshot(home)
        done = bootstrap(home, ("--release-dir", str(release)), env={"LANG": "ru_RU.UTF-8"})
        ok(done)
        note = f"engine.language de of {toml} is neither ru nor en: the default comes from LANG"
        noted = [x for x in done.stdout.splitlines() if x == note]
        if len(noted) != 1 or toml.read_bytes() != previous:
            raise Failure(f"want the line {note!r} once and paseka.toml back with language ru, got "
                          f"{noted}: {done.stdout[-800:]}")
        backups = sorted(confdir.glob("paseka.toml.bak.*"))
        new = [b for b in backups if str(b.relative_to(home)) not in before]
        if len(new) != 1:
            raise Failure(f"want one new backup of the paseka.toml with language de, got {new}")
        new[0].unlink()
        return f"stored language de under LANG ru_RU.UTF-8, no terminal: {note!r}, language ru written"

    # A HOME of profile minimal whose fresh install answers the provider question.
    chooser = work / "provider"
    chooser_record = chooser / ".config/paseka/bootstrap.record"
    chooser_args = ("--release-dir", str(release), "--profile", "minimal", "--token-file",
                    str(bootstrap.token_file), "--owner-id", OWNER, "--bot-name", RU_NAME)

    language = "Language / "

    def choose(provider: bytes) -> Callable[[str, int], bytes | None]:
        """Types ru at the language prompt, then ``provider`` at the Russian provider question."""
        def answer(seen: str, typed: int) -> bytes | None:
            if typed == 0 and language in seen:
                return b"ru\n"
            if typed == 1 and provider_question() in seen:
                return provider
            return None
        return answer

    def provider_asked() -> str:
        """A fresh install on a terminal asks the provider after the language, in that language:
        Enter takes claude, which the record keeps by naming no provider."""
        chooser.mkdir()
        asked = bootstrap.tty(chooser, chooser_args, choose(b"\n"))
        ok(asked)
        out = asked.stdout
        if out.count(provider_question()) != 1 or out.index(language) > out.index(provider_question()):
            raise Failure(f"want the Russian provider question once after the language: {out[:1500]}")
        record = chooser_record.read_text(encoding="utf-8").splitlines()
        later = [x for x in record if not BASELINE_RECORD.fullmatch(x)]
        if "profile minimal" not in record or later:
            raise Failure(f"the record of a claude install holds {record}")
        return (f"language ru typed, then {provider_question()!r}: Enter installed claude, its "
                f"record in lines {QB_BASELINE} reads")

    def provider_kept() -> str:
        """A rerun without --provider takes the recorded one without asking, a record without a
        provider reading as claude; --provider claude is accepted, and --provider chatgpt over it
        fails naming both before any write."""
        before = snapshot(chooser)
        rerun = (*chooser_args, "--lang", "ru")
        silent = bootstrap.tty(chooser, rerun, lambda seen, typed: None)
        ok(silent)
        if provider_question() in silent.stdout or "nothing changed" not in silent.stdout:
            raise Failure(f"a rerun on a terminal asked or changed: {silent.stdout[-1500:]}")
        claude = bootstrap(chooser, (*rerun, "--provider", "claude"))
        ok(claude)
        if "nothing changed" not in claude.stdout:
            raise Failure(f"--provider claude changed: {claude.stdout[-800:]}")
        switched = refused(bootstrap(chooser, (*rerun, "--provider", "chatgpt")),
                           "provider", "claude", "chatgpt")
        if changed(before, snapshot(chooser)):
            raise Failure(f"the reruns changed {changed(before, snapshot(chooser))}")
        return (f"recorded claude kept unasked on a terminal, --provider claude accepted; "
                f"--provider chatgpt {switched!r}; nothing written")

    def provider_refused() -> str:
        """--provider of another value than claude or chatgpt, an empty one too, exits 2 with one
        line naming it and both values before any write."""
        before = snapshot(chooser)
        said = [refused(bootstrap(chooser, (*chooser_args, "--provider", value)),
                        f'"{value}"', "claude", "chatgpt", status=2) for value in ("gemini", "")]
        if changed(before, snapshot(chooser)):
            raise Failure(f"a refused --provider changed {changed(before, snapshot(chooser))}")
        return f"{said}; nothing written"

    # The HOMEs of provider chatgpt: profile minimal chosen on a terminal, profile full by flag.
    chatgpt_minimal = work / "chatgpt-minimal"
    chatgpt_full = work / "chatgpt-full"

    def chatgpt_paths(at: Path) -> tuple[Path, Path, Path, list[str]]:
        """paseka.toml, the state and bin directories of the HOME ``at`` and its record's lines."""
        record = (at / ".config/paseka/bootstrap.record").read_text(encoding="utf-8").splitlines()
        return (at / ".config/paseka/paseka.toml", at / ".local/state/paseka", at / ".local/bin",
                record)

    def chatgpt_chosen() -> str:
        """chatgpt typed at the provider question of a fresh profile minimal install: paseka.toml
        gives each route the window 128000 with a comment naming the ChatGPT models, the record
        names provider chatgpt beside lines of the baseline's grammar, the units of profile
        minimal are enabled and no line speaks of the hive. A rerun without a terminal or
        --provider takes the recorded chatgpt and changes nothing; --provider claude over it fails
        naming both before any write."""
        chatgpt_minimal.mkdir()
        calls = len(bootstrap.calls())
        done = bootstrap.tty(chatgpt_minimal, chooser_args, choose(b"chatgpt\n"))
        ok(done)
        toml_at, state_at, bin_at, record = chatgpt_paths(chatgpt_minimal)
        config = expect_config(toml_at, state_at, bin_at, full=False, window=CHATGPT_WINDOW)
        chatgpt_comment(toml_at.read_text(encoding="utf-8"))
        chatgpt_record(record, BASELINE_RECORD)
        want = ["--user daemon-reload", "--user enable --now " + " ".join(MINIMAL)]
        if recorded(chatgpt_minimal) != list(MINIMAL) or new_calls(calls) != want or \
                HIVE_SKIPPED in done.stdout:
            raise Failure(f"recorded {recorded(chatgpt_minimal)}, calls {new_calls(calls)}, want "
                          f"{want}, or a line on the hive: {done.stdout[-1500:]}")
        before, calls = snapshot(chatgpt_minimal), len(bootstrap.calls())
        rerun = (*chooser_args, "--lang", "ru")
        again = bootstrap(chatgpt_minimal, rerun)
        ok(again)
        if "nothing changed" not in again.stdout or new_calls(calls) or \
                changed(before, snapshot(chatgpt_minimal)):
            raise Failure(f"a rerun of chatgpt changed {changed(before, snapshot(chatgpt_minimal))}, "
                          f"called {new_calls(calls)}: {again.stdout[-800:]}")
        back = refused(bootstrap(chatgpt_minimal, (*rerun, "--provider", "claude")),
                       "provider", "claude", "chatgpt")
        if changed(before, snapshot(chatgpt_minimal)):
            raise Failure(f"--provider claude over chatgpt changed "
                          f"{changed(before, snapshot(chatgpt_minimal))}")
        return (f"chatgpt typed at {provider_question()!r}, profile minimal: {config}, the comment "
                f"naming {sorted(set(CHATGPT_MODELS.values()))}, the record with "
                f"{CHATGPT_RECORD!r}, {want}; a rerun changed nothing; --provider claude {back!r}")

    def chatgpt_without_hive() -> str:
        """--provider chatgpt of a fresh profile full sets no hive up and says why in one line:
        no hive.toml, hive texts, hive tokens, env files, claude-hive or Claude Code, its installer
        never fetched, paseka.toml without the hive's tables and with the window 128000; every
        other unit of profile full enabled or left out as for claude. A rerun prints the line
        again and changes nothing."""
        chatgpt_full.mkdir()
        fetched, calls = Fake.seen.count(CLAUDE_INSTALLER), len(bootstrap.calls())
        args = ("--release-dir", str(release), "--provider", "chatgpt", *answers)
        done = bootstrap(chatgpt_full, args)
        ok(done)
        lines = done.stdout.splitlines()
        if lines.count(HIVE_SKIPPED) != 1 or any(x.startswith("the hive ") for x in lines):
            raise Failure(f"want the line {HIVE_SKIPPED!r} once and none on the hive installed "
                          f"and off: {done.stdout[-1500:]}")
        toml_at, state_at, bin_at, record = chatgpt_paths(chatgpt_full)
        conf_at = toml_at.parent
        config = expect_config(toml_at, state_at, bin_at, full=True, window=CHATGPT_WINDOW)
        chatgpt_comment(toml_at.read_text(encoding="utf-8"))
        chatgpt_record(record, BASELINE_RECORD)
        parsed = tomllib.loads(toml_at.read_text(encoding="utf-8"))
        servers, mcp = parsed["engine"]["mcp_servers"], sorted(parsed["engine"].get("mcp", {}))
        if servers != "plugins" or mcp != ["plugins"] or "hive_mcp" in parsed:
            raise Failure(f"paseka.toml's mcp_servers {servers!r}, [engine.mcp] tables {mcp} or "
                          "a [hive_mcp] name the hive")
        present = [str(p) for p in (conf_at / "hive.toml", conf_at / "hive-texts", conf_at / "secrets",
                                    conf_at / "hive-scripts.env", conf_at / "hive-watchdog.env",
                                    state_at / "hive", bin_at / "claude-hive", bin_at / "claude")
                   if p.exists()]
        if present or Fake.seen.count(CLAUDE_INSTALLER) != fetched:
            raise Failure(f"chatgpt wrote the hive's {present} or fetched Claude Code's installer")
        want = ["--user daemon-reload", "--user enable --now " + " ".join(CHATGPT_FULL)]
        if new_calls(calls) != want or recorded(chatgpt_full) != list(CHATGPT_FULL):
            raise Failure(f"calls {new_calls(calls)}, want {want}; recorded {recorded(chatgpt_full)}")
        backup = skipped(done, "restic")
        lacking = unconfigured(done, NEEDS_CONFIG)
        before, calls = snapshot(chatgpt_full), len(bootstrap.calls())
        again = bootstrap(chatgpt_full, ("--release-dir", str(release)))
        ok(again)
        if "nothing changed" not in again.stdout or again.stdout.splitlines().count(HIVE_SKIPPED) != 1 \
                or new_calls(calls) or changed(before, snapshot(chatgpt_full)):
            raise Failure(f"a rerun changed {changed(before, snapshot(chatgpt_full))}, called "
                          f"{new_calls(calls)}, or lacks the hive's line: {again.stdout[-800:]}")
        return (f"--provider chatgpt, profile full: {HIVE_SKIPPED!r} once; no hive file, "
                f"claude-hive or Claude Code; {config}, mcp_servers plugins; {want}; left out "
                f"{BACKUP_TIMER} ({backup}) and {sorted(lacking)} as for claude; a rerun printed "
                "the line again and changed nothing")

    def recorded(at: Path) -> list[str]:
        lines = (at / ".config/paseka/bootstrap.record").read_text(encoding="utf-8").splitlines()
        return [line.removeprefix("enabled ") for line in lines if line.startswith("enabled ")]

    def minimal_kept() -> str:
        """--profile minimal disables the units of profile full but the hive's, which its
        hive.toml keeps, a rerun without --profile keeps the recorded minimal, and --profile full
        enables them again."""
        calls = len(bootstrap.calls())
        done = bootstrap(home, ("--release-dir", str(release), "--profile", "minimal"))
        ok(done)
        down = ["--user disable --now " + " ".join(FULL_READY)]
        record = (confdir / "bootstrap.record").read_text(encoding="utf-8").splitlines()
        if new_calls(calls) != down or recorded(home) != [*MINIMAL, *HIVE_UNITS] or \
                "profile minimal" not in record or left_out(done):
            raise Failure(f"--profile minimal: calls {new_calls(calls)}, want {down}; recorded "
                          f"{recorded(home)}; record {record}; {done.stdout[-800:]}")
        before, calls = snapshot(home), len(bootstrap.calls())
        done = bootstrap(home, ("--release-dir", str(release)))
        ok(done)
        kept = "nothing changed: the release, paseka.toml, the token file and the units of profile minimal"
        if kept not in done.stdout or new_calls(calls) or changed(before, snapshot(home)):
            raise Failure(f"a rerun without --profile over minimal changed "
                          f"{changed(before, snapshot(home))}, called {new_calls(calls)}: "
                          f"{done.stdout[-800:]}")
        calls = len(bootstrap.calls())
        done = bootstrap(home, ("--release-dir", str(release), "--profile", "full"))
        ok(done)
        up = ["--user enable --now " + " ".join(FULL_READY)]
        if new_calls(calls) != up or recorded(home) != [*MINIMAL, *HIVE_UNITS, *FULL_READY]:
            raise Failure(f"--profile full: calls {new_calls(calls)}, want {up}; recorded "
                          f"{recorded(home)}")
        line = skipped(done, "restic")
        lacking = unconfigured(done, NEEDS_CONFIG)
        return (f"--profile minimal: {down}; a rerun without --profile keeps minimal, nothing "
                f"changed; --profile full: {up}, without restic {line!r} and {sorted(lacking)}")

    def configured() -> str:
        """Without HIVE_CLI in hive-watchdog.env a rerun leaves the watchdog timer out and
        disables it, the hive.toml there keeping the run from writing the file again; HIVE_CLI
        written to it makes the next run enable the watchdog timer alone."""
        watchdog_env = confdir / "hive-watchdog.env"
        kept_env = watchdog_env.read_text(encoding="utf-8")
        watchdog_env.unlink()
        calls = len(bootstrap.calls())
        done = bootstrap(home, ("--release-dir", str(release)))
        ok(done)
        unconfigured(done, (*NEEDS_CONFIG, WATCHDOG_TIMER))
        off = [f"--user disable --now {WATCHDOG_TIMER}"]
        others = [u for u in (*HIVE_UNITS, *FULL_READY) if u != WATCHDOG_TIMER]
        if new_calls(calls) != off or recorded(home) != [*MINIMAL, *others] or watchdog_env.exists():
            raise Failure(f"without hive-watchdog.env: systemctl calls {new_calls(calls)}, want "
                          f"{off}; recorded {recorded(home)}; written again {watchdog_env.exists()}")
        watchdog_env.write_text(kept_env, encoding="utf-8")
        calls = len(bootstrap.calls())
        done = bootstrap(home, ("--release-dir", str(release)))
        ok(done)
        lacking = unconfigured(done, NEEDS_CONFIG)
        want = [f"--user enable --now {WATCHDOG_TIMER}"]
        if new_calls(calls) != want or recorded(home) != [*MINIMAL, *HIVE_UNITS, *FULL_READY]:
            raise Failure(f"systemctl calls {new_calls(calls)}, want {want}; recorded {recorded(home)}")
        return (f"without hive-watchdog.env: {off}, the file not written again; with HIVE_CLI in "
                f"it: {want}; still {sorted(lacking)}")

    def full_uninstall() -> str:
        """Uninstalled without install.sh's manifest, which an install of v0.1.0-alpha.9 lacks."""
        other = work / "home-no-restic"
        other.mkdir()
        ok(bootstrap(other, ("--release-dir", str(release), "--profile", "full", *answers)))
        (other / MANIFEST).unlink()
        calls = len(bootstrap.calls())
        done = bootstrap(other, ("--uninstall",))
        ok(done)
        want = ["--user disable --now " + " ".join(FULL_HIVE), "--user daemon-reload"]
        if new_calls(calls) != want:
            raise Failure(f"systemctl calls {new_calls(calls)}, want {want}")
        left = [str(p) for p in (other / ".config/paseka/bootstrap.record",
                                 other / ".config/paseka/bootstrap.sha256",
                                 other / ".config/paseka/bootstrap.channel", other / WRAPPER,
                                 *(other / ".local/bin" / b for b in BINS)) if p.exists()]
        if left:
            raise Failure(f"the uninstall left {left}")
        if f"/{PLUGINS}/" in done.stdout or "install.manifest" in done.stdout:
            raise Failure(f"without a manifest the uninstall named a plugin file: {done.stdout[-800:]}")
        return f"profile full without restic, then --uninstall without install.manifest: {want}"

    def hive_on() -> str:
        other = work / "home-hive"
        (other / ".config/paseka").mkdir(parents=True)
        config = hive_config(release, other / ".config/paseka/hive.toml")
        calls = len(bootstrap.calls())
        done = bootstrap(other, ("--release-dir", str(release), "--profile", "minimal", *answers))
        ok(done)
        enable = "--user enable --now " + " ".join((*MINIMAL, *HIVE_UNITS))
        if enable not in new_calls(calls):
            raise Failure(f"with hive.toml the calls {new_calls(calls)} lack {enable!r}")
        minimal = expect_config(other / ".config/paseka/paseka.toml",
                                other / ".local/state/paseka", other / ".local/bin", full=False)
        migrated = [line for line in done.stdout.splitlines() if line.startswith("migrated ")]
        if len(migrated) != 1 or not (other / ".config/paseka/data/hive.db").is_file():
            raise Failure(f"with hive.toml not one migrate line and its store: {done.stdout[-800:]}")
        calls = len(bootstrap.calls())
        done = bootstrap(other, ("--uninstall",))
        ok(done)
        want = ["--user disable --now " + " ".join((*MINIMAL, *HIVE_UNITS)), "--user daemon-reload"]
        if new_calls(calls) != want:
            raise Failure(f"the uninstall's calls {new_calls(calls)}, want {want}")
        left = [str(p) for p in (other / HIVE_LINK, other / HIVE) if p.exists() or p.is_symlink()]
        if left or not config.is_file() or f"kept {config}" not in done.stdout:
            raise Failure(f"the uninstall left {left} or did not keep and name {config}")
        return (f"--profile minimal with hive.toml: {minimal}; {enable!r} and {migrated[0]!r}; "
                "--uninstall disables them, removes the hive's releases and paseka-hive and keeps "
                "hive.toml and its store")

    def backup_tools() -> str:
        bootstrap.provide("restic")
        calls = len(bootstrap.calls())
        done = bootstrap(home, ("--release-dir", str(release)))
        ok(done)
        want = [f"--user enable --now {BACKUP_TIMER}"]
        lines = [x for x in done.stdout.splitlines() if "apt-get" in x]
        if new_calls(calls) != want or lines or recorded(home) != list(FULL_ENABLED):
            raise Failure(f"systemctl calls {new_calls(calls)}, want {want}; lines {lines}; "
                          f"recorded {recorded(home)}")
        return f"a rerun with restic and sqlite3 on PATH: {want}, recorded"

    def replication() -> str:
        """Profile full with replication off downloads no Litestream and leaves out the replicate
        unit with its watch and check timers; on, an asset of other bytes is refused with nothing
        installed, without the age key litestream is installed 0755 and recorded and the units
        left out naming init, with the key the units are enabled; off again disables them, on
        with a litestream printing v0.2.0 leaves them out naming its version, and an uninstall
        removes litestream."""
        other = work / "home-replication"
        other.mkdir()
        litestream = other / ".local/bin/litestream"
        backup_toml = other / ".config/paseka/backup.toml"
        key = other / ".local/share/paseka-backup/age-identity"
        rerun = ("--release-dir", str(release))

        def skipped_together(done: subprocess.CompletedProcess[str]) -> str:
            """What the line of left-out units says the replication units lack, together."""
            return together(done, REPLICATION_UNITS)

        def downloads() -> int:
            return Fake.seen.count(LITESTREAM_PATH)

        def backup_config(enabled: bool) -> str:
            # The home lies under /tmp, where paseka-backup refuses the default spool; plan only
            # validates the spool and never writes it.
            return (f'[backup]\nspool = "{SYNTHETIC_SPOOL}"\n\n'
                    f"[replication]\nenabled = {'true' if enabled else 'false'}\n")

        done = bootstrap(other, ("--release-dir", str(release), "--profile", "full", *answers))
        ok(done)
        off = skipped_together(done)
        if ("[replication]" not in off or downloads() or litestream.exists()
                or REPLICATE in recorded(other)):
            raise Failure(f"replication off: {off}, {downloads()} downloads, litestream "
                          f"{litestream.exists()}, recorded {recorded(other)}")
        backup_toml.write_text(backup_config(enabled=True), encoding="utf-8")
        good = Fake.routes[LITESTREAM_PATH]
        corrupt = bytearray(good)
        corrupt[len(corrupt) // 2] ^= 0xFF
        Fake.routes[LITESTREAM_PATH] = bytes(corrupt)
        calls = len(bootstrap.calls())
        try:
            done = bootstrap(other, rerun)
        finally:
            Fake.routes[LITESTREAM_PATH] = good
        mismatch = refused(done, "litestream", "sha256", "nothing was installed")
        if litestream.exists() or new_calls(calls):
            raise Failure(f"the refused asset left litestream {litestream.exists()}, calls "
                          f"{new_calls(calls)}")
        done = bootstrap(other, rerun)
        ok(done)
        keyless = skipped_together(done)
        record = (other / ".config/paseka/bootstrap.record").read_text(encoding="utf-8")
        if ("paseka-backup init" not in keyless
                or not litestream.is_file() or mode(litestream) != 0o755
                or f"file {litestream}" not in record.splitlines()
                or REPLICATE in recorded(other)):
            raise Failure(f"without the age key: {keyless}, litestream "
                          f"{litestream.is_file() and oct(mode(litestream))}, record {record!r}")
        key.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        key.write_text("AGE-SECRET-KEY-1SYNTHETICBOOTSTRAPCHECK\n", encoding="utf-8")
        key.chmod(0o600)
        fetched = downloads()
        calls = len(bootstrap.calls())
        done = bootstrap(other, rerun)
        ok(done)
        enable = ["--user enable --now " + " ".join(REPLICATION_UNITS)]
        if (new_calls(calls) != enable or not set(REPLICATION_UNITS) <= set(recorded(other))
                or downloads() != fetched):
            raise Failure(f"with the key: calls {new_calls(calls)}, want {enable}; recorded "
                          f"{recorded(other)}; downloads {fetched} then {downloads()}")
        backup_toml.write_text(backup_config(enabled=False), encoding="utf-8")
        calls = len(bootstrap.calls())
        done = bootstrap(other, rerun)
        ok(done)
        disable = ["--user disable --now " + " ".join(REPLICATION_UNITS)]
        if new_calls(calls) != disable or set(REPLICATION_UNITS) & set(recorded(other)):
            raise Failure(f"replication off again: calls {new_calls(calls)}, want {disable}")
        installed = litestream.read_bytes()
        litestream.write_text("#!/bin/sh\necho v0.2.0\n", encoding="utf-8")
        backup_toml.write_text(backup_config(enabled=True), encoding="utf-8")
        calls = len(bootstrap.calls())
        try:
            done = bootstrap(other, rerun)
        finally:
            litestream.write_bytes(installed)
        ok(done)
        old = skipped_together(done)
        if (new_calls(calls) or f"{litestream} is Litestream v0.2.0, not 0.3.14 or a later 0.3"
                not in old):
            raise Failure(f"a litestream of v0.2.0: calls {new_calls(calls)}, lines {old}")
        done = bootstrap(other, ("--uninstall",))
        ok(done)
        if litestream.exists() or f"removed {litestream}" not in done.stdout:
            raise Failure(f"the uninstall left {litestream} or did not name it")
        return (f"off: {off!r}, no download; a corrupted asset: {mismatch!r}; on without the "
                f"key: litestream 0755 recorded, {keyless!r}; with the key {enable}; off again "
                f"{disable}; v0.2.0: {old!r}; the uninstall removed litestream")

    def sandboxed() -> str:
        before, calls = snapshot(home), len(bootstrap.calls())
        done = bootstrap(home, ("--release-dir", str(release), "--system-engine", "--sandbox"))
        if done.returncode != 2 or "usage:" not in done.stderr or new_calls(calls) or \
                changed(before, snapshot(home)):
            raise Failure(f"--system-engine --sandbox: exit {done.returncode}, "
                          f"changed {changed(before, snapshot(home))}, calls {new_calls(calls)}")
        done = bootstrap(home, ("--release-dir", str(release), "--sandbox"))
        ok(done)
        dropin = sandbox_dir / "05-sandbox.conf"
        shipped = UNIT_DIR / "paseka-engine.service.d" / "05-sandbox.conf"
        if not dropin.is_file() or dropin.read_bytes() != shipped.read_bytes() or mode(dropin) != 0o644:
            raise Failure(f"{dropin} is not the shipped sandbox drop-in with mode 0644")
        if f"file {dropin}" not in (confdir / "bootstrap.record").read_text(encoding="utf-8"):
            raise Failure(f"bootstrap.record does not name {dropin}")
        diff = changed(before, snapshot(home))
        want_diff = sorted(str(p.relative_to(home)) for p in (dropin, confdir / "bootstrap.record"))
        if diff != want_diff:
            raise Failure(f"the run changed {diff}, not {want_diff}")
        want = ["--user daemon-reload", "--user restart " + " ".join(FULL_SERVICES)]
        if new_calls(calls) != want:
            raise Failure(f"systemctl calls {new_calls(calls)}, want {want}")
        return (f"--system-engine --sandbox refused with the usage; --sandbox adds only {dropin.name}, "
                f"0644, recorded; {want}")

    def corrupted() -> str:
        before, calls = snapshot(home), len(bootstrap.calls())
        done = bootstrap(home, ("--tag", CORRUPT_TAG, *answers))
        message = refused(done, "download", ASSET, ".sha256")
        if new_calls(calls) or changed(before, snapshot(home)):
            raise Failure(f"calls {new_calls(calls)}, changed {changed(before, snapshot(home))}")
        return f"{CORRUPT_TAG}: {message!r}; no file written, no systemctl call"

    def no_release() -> str:
        empty = work / "home-empty"
        empty.mkdir()
        calls = len(bootstrap.calls())
        Fake.routes[f"/repos{REPO}/releases?per_page=30"] = b"[]"
        try:
            done = bootstrap(empty, ("--github-api", base, "--channel", "nightly", *answers),
                             env={"PASEKA_GITHUB_API": "http://127.0.0.1:9"})
        finally:
            Fake.routes[f"/repos{REPO}/releases?per_page=30"] = RELEASES
        message = refused(done, "release", "--release-dir")
        if any(empty.iterdir()) or new_calls(calls):
            raise Failure("the refused run wrote into HOME or called systemctl")
        return f"an empty releases listing: {message!r}"

    def uninstall() -> str:
        listed = [line.partition("  ")[2] for line in
                  (home / MANIFEST).read_text(encoding="utf-8").splitlines()
                  if line and not line.startswith("#")]
        plugin_files = [home / PARTS / rel for rel in listed if rel.startswith("plugins/")]
        edited, own = plugin_files[0], home / PLUGINS / "owners" / "notes.md"
        edited.write_bytes(edited.read_bytes() + b"\n")
        own.parent.mkdir()
        own.write_text("the owner's own\n", encoding="utf-8")
        backups = (home / ".local/share/paseka-backup", home / ".cache/paseka-backup")
        for path in backups:
            (path / "repo").mkdir(parents=True, exist_ok=True)
        calls = len(bootstrap.calls())
        done = bootstrap(home, ("--uninstall",))
        ok(done)
        want = ["--user disable --now " + " ".join(FULL_ENABLED), "--user daemon-reload"]
        if new_calls(calls) != want:
            raise Failure(f"systemctl calls {new_calls(calls)}, want {want}")
        lines = done.stdout.splitlines()
        gone = [p for p in plugin_files[1:] if p.exists() or f"removed {p}" not in lines]
        if (gone or (home / MANIFEST).exists() or f"removed {home / MANIFEST}" not in lines
                or not own.is_file() or not edited.is_file()
                or not any(x.startswith(f"kept {edited}: ") for x in lines)):
            raise Failure(f"the uninstall left or did not name {gone}, or the manifest, or did not "
                          f"keep {edited} (edited, named) and {own}: {done.stdout[-800:]}")
        left = [b for b in BINS if (bindir / b).exists()]
        left += [u for u in UNIT_FILES if u != PRESENT_SLICE and (unitdir / u).exists()]
        if sandbox_dir.exists():
            left.append(str(sandbox_dir))
        for path in (bindir / "paseka-install.record", confdir / "bootstrap.record",
                     confdir / "bootstrap.sha256", home / MODEL):
            if path.exists():
                left.append(str(path))
        if left:
            raise Failure(f"the uninstall left {left}")
        if not (unitdir / PRESENT_SLICE).is_file():
            raise Failure(f"the uninstall removed {PRESENT_SLICE}, which was there before")
        for path in (toml, token, statedir):
            if not path.exists() or f"kept {path}" not in done.stdout:
                raise Failure(f"{path} is not kept and named")
        for path in backups:
            if not path.is_dir() or not any(x.startswith(f"kept {path}: ") for x in lines):
                raise Failure(f"{path} is not kept and named: {done.stdout[-800:]}")
        return (f"{want}; binaries, units, the sandbox drop-in, the garden's model and both records removed; {PRESENT_SLICE} of before, "
                "paseka.toml, the token file, the state directory and paseka-backup's repository "
                "and cache kept and named; "
                f"{len(plugin_files) - 1} plugin files of install.manifest and the manifest removed, "
                "an edited one kept and named, the owner's file beside them kept")

    def uninstall_again() -> str:
        before, calls = snapshot(home), len(bootstrap.calls())
        done = bootstrap(home, ("--uninstall",))
        ok(done)
        if "nothing to uninstall" not in done.stdout:
            raise Failure(f"the output does not say so: {done.stdout}")
        if new_calls(calls) or changed(before, snapshot(home)):
            raise Failure("the second uninstall called systemctl or changed a file")
        return "a second uninstall says there is nothing to uninstall and changes nothing"

    try:
        results = [
            check("bootstrap without root", without_root),
            check("bootstrap qb templates of the compatibility baseline", baseline),
            check("bootstrap fresh install", fresh),
            check("bootstrap garden in vector mode on the release's model", vector),
            check("bootstrap piped beside decoys", decoy),
            check("bootstrap outside a checkout runs the release's script", released),
            check("bootstrap idempotent", again),
            check("bootstrap changed bot name", renamed),
            check("bootstrap rerun offers the stored language", language_kept),
            check("bootstrap replaces a stored language other than ru or en", language_unknown),
            check("bootstrap asks the provider on a fresh install", provider_asked),
            check("bootstrap keeps the recorded provider", provider_kept),
            check("bootstrap refuses another provider value", provider_refused),
            check("bootstrap provider chatgpt chosen on a terminal, profile minimal", chatgpt_chosen),
            check("bootstrap provider chatgpt, profile full without the hive", chatgpt_without_hive),
            check("bootstrap --profile minimal kept by a rerun", minimal_kept),
            check("bootstrap full profile leaves out a unit until it is configured", configured),
            check("bootstrap full profile without restic uninstalled", full_uninstall),
            check("bootstrap backup timer once its tools are there", backup_tools),
            check("bootstrap replication", replication),
            check("bootstrap garden model sources", model_sources),
            check("bootstrap hive units with hive.toml", hive_on),
            check("bootstrap --sandbox", sandboxed),
            check("bootstrap keeps the owner's paseka.toml", owner_kept),
            check("bootstrap adds the keys a paseka.toml lacks and keeps set ones", keys_kept),
            check("bootstrap takes install.sh's removed files as a change", removed),
            check("bootstrap restarts the hive's services onto a switched release", hive_switched),
            check("bootstrap corrupted asset", corrupted),
            check("bootstrap no release", no_release),
            check("bootstrap uninstall", uninstall),
            check("bootstrap uninstall again", uninstall_again),
        ]
    finally:
        server.shutdown()
    return all(results)


def sudo(*command: str, stdin: bytes | None = None,
         cwd: Path | None = None) -> subprocess.CompletedProcess[str]:
    """``command`` as root, without a terminal; a Failure when its output holds a secret."""
    return decoded(subprocess.run(["sudo", "-n", *command], input=stdin, cwd=cwd,
                                  capture_output=True, check=False, timeout=300,
                                  start_new_session=True))


def sudo_tty(*command: str, answer: Callable[[str, int], bytes | None],
             cwd: Path) -> subprocess.CompletedProcess[str]:
    """``command`` as root, as ``on_tty`` runs it."""
    return on_tty(("sudo", "-n", *command), answer=answer, cwd=cwd)


def on_tty(command: tuple[str, ...], answer: Callable[[str, int], bytes | None], cwd: Path,
           env: dict[str, str] | None = None) -> subprocess.CompletedProcess[str]:
    """``command`` with a new pseudo-terminal as its controlling terminal and its only input and
    output. ``answer`` gets the output so far and how many answers it typed, and returns the bytes
    of the next answer or None to wait. A Failure when the output holds a secret."""
    master, slave = os.openpty()
    proc = subprocess.Popen(["setsid", "--ctty", "--wait", *command], stdin=slave,
                            stdout=slave, stderr=slave, cwd=cwd, env=env)
    os.close(slave)
    output = bytearray()
    typed = 0
    deadline = time.monotonic() + 300
    try:
        while True:
            if time.monotonic() > deadline:
                proc.kill()
                raise Failure(f"no end within 300 s: {bytes(output[-1500:])!r}")
            ready, _, _ = select.select([master], [], [], 1.0)
            if not ready:
                if proc.poll() is not None:
                    break
                continue
            try:
                chunk = os.read(master, 65536)
            except OSError:  # EIO: every end of the terminal is closed
                break
            if not chunk:
                break
            output += chunk
            typing = answer(output.decode("utf-8", "replace"), typed)
            if typing is not None:
                os.write(master, typing)
                typed += 1
        proc.wait(timeout=60)
    finally:
        os.close(master)
    return decoded(subprocess.CompletedProcess(proc.args, proc.returncode,
                                               bytes(output).replace(b"\r\n", b"\n"), b""))


def root_read(path: str) -> str:
    """The text of ``path`` read as root, kept out of every output check."""
    done = subprocess.run(["sudo", "-n", "cat", path], capture_output=True, encoding="utf-8",
                          check=False, timeout=30)
    if done.returncode != 0:
        raise Failure(f"sudo cat {path}: exit {done.returncode} {done.stderr.strip()}")
    return done.stdout


def entries(*paths: str) -> dict[str, str]:
    """Every entry under ``paths``, read as root, by path: owner uid, mode, type, size and mtime."""
    done = sudo("find", *paths, "-mindepth", "1", "-printf", "%p %U %m %y %s %T@\n")
    if done.returncode != 0:
        raise Failure(f"sudo find {paths}: exit {done.returncode} {done.stderr.strip()}")
    return dict(line.split(" ", 1) for line in done.stdout.splitlines())


class Vendor(http.server.BaseHTTPRequestHandler):
    """The OAuth token endpoint of a sign-in: answers every POST with the synthetic tokens, and a
    body that is no JSON, provider chatgpt's form, also with ``CHATGPT_ID_TOKEN``; records the
    ``grant_type`` and ``code`` of the JSON or form body."""

    protocol_version = "HTTP/1.1"
    grants: list[tuple[str, str]] = []

    def do_POST(self) -> None:  # noqa: N802 - the handler's name is fixed by http.server
        body = self.rfile.read(int(self.headers.get("Content-Length", "0")))
        tokens: dict[str, object] = {"access_token": QB_ACCESS, "refresh_token": QB_REFRESH,
                                     "expires_in": 31536000}
        try:
            sent = json.loads(body)
        except ValueError:
            sent = dict(urllib.parse.parse_qsl(body.decode("utf-8", "replace")))
            tokens["id_token"] = CHATGPT_ID_TOKEN
        self.grants.append((str(sent.get("grant_type")), str(sent.get("code"))))
        answer = json.dumps(tokens).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(answer)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(answer)

    def log_message(self, *_: object) -> None:
        return


def qb_pin(qb: Path) -> tuple[str, str, dict[str, bytes]]:
    """The pinned qb version, the fake GitHub's path of its artifact, and its routes of that
    artifact and of qb's source archive at the pin, both downloaded into ``qb``."""
    with (ROOT / "ecosystem.lock").open("rb") as f:
        pin = tomllib.load(f)["products"]["qb"]
    artifact = pin["artifact"].removeprefix("https://github.com")
    source = pin["repo"].removeprefix("https://github.com") + f"/archive/{pin['commit']}.tar.gz"
    routes = {artifact: (qb / "qb").read_bytes(), source: (qb / "source.tar.gz").read_bytes()}
    return pin["version"], artifact, routes


def printed_state(seen: str) -> str | None:
    """The state of the authorize URL in ``seen`` once it is printed whole."""
    found = re.search(r"[?&]state=([A-Za-z0-9_-]+)\s", seen)
    return found.group(1) if found else None


def paste(seen: str, typed: int) -> bytes | None:
    """The sign-in's paste, once, when the authorize URL with its state is printed whole."""
    state = printed_state(seen)
    return f"{QB_CODE}#{state}\n".encode() if typed == 0 and state else None


def redirect(state: str) -> str:
    """Provider chatgpt's paste of the sign-in of ``state``: the full address of the redirect the
    browser fails to load, with the code."""
    return f"{CHATGPT_REDIRECT}?code={QB_CODE}&scope=openid&state={state}"


def redirect_paste(seen: str, typed: int) -> bytes | None:
    """Provider chatgpt's paste, once, when the authorize URL with its state is printed whole."""
    state = printed_state(seen)
    return f"{redirect(state)}\n".encode() if typed == 0 and state else None


def empty_paste(seen: str, typed: int) -> bytes | None:
    """An empty line, once, when the authorize URL with its state is printed whole."""
    return b"\n" if typed == 0 and printed_state(seen) else None


def provider_question() -> str:
    """The Russian provider question of a fresh install as ``ask`` prints it, claude its default."""
    return f"{russian_text('ask_provider')} [claude]: "


def default_provider_and_name_then_paste(seen: str, typed: int) -> bytes | None:
    """Enter at the Russian provider question, which takes claude, and at the bot name prompt,
    which keeps the language's default, then the sign-in's paste."""
    if typed == 0:
        return b"\n" if provider_question() in seen else None
    if typed == 1:
        return b"\n" if f"[{RU_NAME}]: " in seen else None
    return paste(seen, typed - 2)


def russian_text(key: str) -> str:
    """The text of the line ``key`` of ``LOCALE``."""
    found = [x.split("=", 1)[1] for x in LOCALE.read_text(encoding="utf-8").splitlines()
             if x.startswith(f"{key}=")]
    if len(found) != 1:
        raise Failure(f"{LOCALE} has {len(found)} lines {key}=")
    return found[0]


def russian(key: str, prefix: str = "", **known: str) -> re.Pattern[str]:
    """The line ``key`` of ``LOCALE`` after ``prefix`` as a pattern of a whole line: each
    ``{name}`` the value ``known`` gives, else a group of that name."""
    pattern, seen = re.escape(prefix), set()
    for i, part in enumerate(re.split(r"\{(\w+)\}", russian_text(key))):
        if i % 2 == 0:
            pattern += re.escape(part)
        elif part in known:
            pattern += re.escape(known[part])
        elif part in seen:
            pattern += f"(?P={part})"
        else:
            seen.add(part)
            pattern += f"(?P<{part}>.*)"
    return re.compile(pattern)


def russian_line(lines: list[str], pattern: re.Pattern[str]) -> tuple[int, re.Match[str]]:
    """The index and match of the one line of ``lines`` that ``pattern`` matches whole."""
    found = [(i, m) for i, x in enumerate(lines) if (m := pattern.fullmatch(x))]
    if len(found) != 1:
        raise Failure(f"want one line {pattern.pattern!r}, found {len(found)}: {lines[-8:]}")
    return found[0]


def russian_summary(lines: list[str], **known: str) -> None:
    """A Failure unless the last of ``lines`` is the Russian root summary line of ``ACCOUNT``."""
    if not lines or not russian("summary", user=ACCOUNT, **known).fullmatch(lines[-1]):
        raise Failure(f"the last line is not the Russian root summary line: {lines[-3:]}")


def warned(done: subprocess.CompletedProcess[str], key: str, **known: str) -> str:
    """The Russian warning ``key`` that ends a run exiting 0 with nothing on stderr."""
    lines = done.stdout.splitlines()
    if done.returncode != 0 or done.stderr.strip() or not lines or \
            not russian(key, "warning: ", **known).fullmatch(lines[-1]):
        raise Failure(f"want exit 0 ending with the Russian warning {key}, got exit "
                      f"{done.returncode}: {done.stdout[-600:]!r} {done.stderr!r}")
    return lines[-1]


def login_command(done: subprocess.CompletedProcess[str]) -> str:
    """The root command of the one Russian warning that ``qb login`` exited 1, after the Russian
    paste instruction and before the root summary line, the last line."""
    lines = [x for x in done.stdout.splitlines() if x.strip()]
    asked, _ = russian_line(lines, russian("login_paste", login=QB_LOGIN))
    at, said = russian_line(lines, russian("login_failed", "warning: ", status="1"))
    if not asked < at < len(lines) - 1:
        raise Failure(f"the paste instruction, the warning and the summary line are out of "
                      f"order: {lines[-6:]}")
    russian_summary(lines)
    return said["command"]


# One C4G turn on the gateway socket argv[1], as the engine sends it; prints the answer's status
# line and the end of its body (an error names a class and a credential path, never a token).
TURN = """
import json, socket, sys, time
body = json.dumps({"route": "main", "max_tokens": 16, "request_id": f"doctor-{time.time_ns()}",
                   "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}]})
with socket.socket(socket.AF_UNIX) as conn:
    conn.settimeout(60)
    conn.connect(sys.argv[1])
    conn.sendall(("POST /v1/model/turn HTTP/1.1\\r\\nHost: localhost\\r\\n"
                  "Content-Type: application/json\\r\\nConnection: close\\r\\n"
                  f"Content-Length: {len(body)}\\r\\n\\r\\n{body}").encode())
    raw = b""
    while chunk := conn.recv(65536):
        raw += chunk
print(raw.split(b"\\r\\n", 1)[0].decode(errors="replace"), raw[-300:].decode(errors="replace"))
"""


# The C4G ladder of the role argv[2] on the gateway socket argv[1]: prints the answer's status
# line, then its JSON body.
LADDER = """
import socket, sys
with socket.socket(socket.AF_UNIX) as conn:
    conn.settimeout(30)
    conn.connect(sys.argv[1])
    conn.sendall((f"GET /v1/model/ladder?role={sys.argv[2]} HTTP/1.1\\r\\nHost: localhost\\r\\n"
                  "Connection: close\\r\\n\\r\\n").encode())
    raw = b""
    while chunk := conn.recv(65536):
        raw += chunk
head, _, body = raw.partition(b"\\r\\n\\r\\n")
print(head.split(b"\\r\\n", 1)[0].decode(errors="replace"))
print(body.decode(errors="replace"))
"""


def run_root(release: Path, work: Path, qb: Path) -> bool:
    work.mkdir(parents=True, exist_ok=True)
    for name in (ACCOUNT, CHATGPT_ACCOUNT):
        try:
            pwd.getpwnam(name)
        except KeyError:
            continue
        raise Failure(f"the account {name} exists before the test")
    version, artifact, qb_routes = qb_pin(qb)
    try:
        vendor = http.server.ThreadingHTTPServer(VENDOR, Vendor)
    except OSError as e:
        raise Failure(f"bind {VENDOR}: {e}; set net.ipv4.ip_unprivileged_port_start to 443") from e
    server, base = serve(release, work)
    Fake.routes.update(qb_routes)
    threading.Thread(target=vendor.serve_forever, daemon=True).start()
    api = FakeBotApi(POLL_HOLD_SECONDS)
    threading.Thread(target=api.serve_forever, daemon=True).start()
    SECRETS.update({"root bot token": BOT_TOKEN.split(":")[1], "sign-in code": QB_CODE,
                    "access token": QB_ACCESS, "refresh token": QB_REFRESH})
    token_file = work / "token"
    token_file.write_text(BOT_TOKEN + "\n", encoding="utf-8")
    seed = work / "paseka.toml"
    seed.write_text(f'[telegram]\nbase_url = "http://127.0.0.1:{api.server_port}/bot"\n',
                    encoding="utf-8")
    cwd = work / "cwd"
    cwd.mkdir()
    rrecord = Path(f"/var/lib/paseka/bootstrap.{ACCOUNT}.record")
    chatgpt_rrecord = Path(f"/var/lib/paseka/bootstrap.{CHATGPT_ACCOUNT}.record")
    rsums = Path(f"/var/lib/paseka/bootstrap.{ACCOUNT}.sha256")
    kept_locale = Path(f"/var/lib/paseka/bootstrap.{ACCOUNT}.ru.txt")
    linger = Path(f"/var/lib/systemd/linger/{ACCOUNT}")
    github = ("--github", base, "--github-api", base)
    answers = ("--lang", "en", "--token-file", str(token_file), "--owner-id", OWNER,
               "--bot-name", "Buzz")
    token_url = f"http://{VENDOR[0]}:{VENDOR[1]}/v1/oauth/token"
    # The login's base_url qb_upgrade puts into the baseline's gateway.toml, as the upgrade job's
    # install does; bootstrap.sh carries it over like the token_url.
    base_url = f"http://{VENDOR[0]}:{VENDOR[1]}"
    found: dict[str, str] = {}
    notices = Notices()
    # The PATH of the apt-get checks and the packages their apt-get installs, in a directory the
    # account can read: the account install runs on root's PATH.
    shared = Path(tempfile.mkdtemp(prefix="paseka-bootstrap-", dir="/tmp"))
    shared.chmod(0o755)
    packages = shared / "packages"
    packages.mkdir()
    packages.chmod(0o755)
    # Claude Code for the hive's heads of profile full: a stand-in on root's PATH, which the
    # account install runs on, so no run downloads the real one.
    placed_claude = not Path(CLAUDE_STAND_IN).exists()
    if placed_claude:
        stand_in = work / "claude"
        stand_in.write_text("#!/bin/sh\necho claude stand-in\n", encoding="utf-8")
        if sudo("install", "-m", "0755", str(stand_in), CLAUDE_STAND_IN).returncode != 0:
            raise Failure(f"sudo install {CLAUDE_STAND_IN} failed")
    farm = path_without(shared / "path", BACKUP_TOOLS,
                        f"{os.environ['PATH']}:/usr/local/sbin:/usr/sbin:/sbin")
    farm.chmod(0o755)
    qb_fold, system_fold = "bootstrap as root, qb and profile minimal", "bootstrap as root, profile system"
    # A notice of its own; Notices.write splits qb_fold, which passes GitHub's cut of 4096
    # characters, into notices under it.
    upgrade_fold = "bootstrap as root, qb's config on an upgrade"
    chatgpt_fold = "bootstrap as root, provider chatgpt"

    def account(name: str = ACCOUNT) -> tuple[int, Path]:
        entry = pwd.getpwnam(name)
        return entry.pw_uid, Path(entry.pw_dir)

    def qb_paths(home: Path, login: str = QB_LOGIN) -> dict[str, str]:
        creds = f"{home}/.config/qb/credentials"
        units = f"{home}/.config/systemd/user"
        return {"conf": f"{home}/.config/qb", "creds": creds, "gateway": f"{home}/.config/qb/gateway.toml",
                "bearer": f"{creds}/qbd-bearer", "cred": f"{creds}/{login}.json",
                "front": f"{creds}/hive-front.token", "usage": f"{home}/.config/qb/usage",
                "unit": f"{units}/qb-gateway.service",
                "dropin": f"{units}/qb-gateway.service.d/10-paseka-qb.conf"}

    def expect_ledger(name: str, paths: dict[str, str]) -> str:
        """The usage ledger in ``gateway.toml`` of the account ``name`` and its directory of mode
        0700, and ``api`` of its ``paseka.toml`` holding only the bearer's path."""
        uid, home = account(name)
        want = {"file": f"{paths['usage']}/usage.jsonl", "keep_days": 90}
        usage = tomllib.loads(root_read(paths["gateway"])).get("usage")
        found = entries(paths["conf"]).get(paths["usage"], "- - -").split()[:3]
        api = tomllib.loads(root_read(f"{home}/.config/paseka/paseka.toml")).get("api")
        if usage != want or found != [str(uid), "700", "d"] or api != {"qbd_bearer_file": paths["bearer"]}:
            raise Failure(f"gateway.toml's [usage] {usage}, not {want}; {paths['usage']} is {found}, "
                          f"not a directory of uid {uid} and mode 0700; or paseka.toml's [api] "
                          f"{api} does not name {paths['bearer']} alone")
        return (f"[usage] in {paths['usage']} (0700, the account's) and api.qbd_bearer_file "
                f"{paths['bearer']}")

    def as_account(*command: str, name: str = ACCOUNT) -> subprocess.CompletedProcess[str]:
        uid, home = account(name)
        return sudo("runuser", "-u", name, "--", "env", "-i", f"HOME={home}",
                    f"XDG_RUNTIME_DIR=/run/user/{uid}", "PATH=/usr/bin:/bin", *command)

    def journal(text: str) -> str:
        """The account's last journal lines of each user unit ``text`` names in a ``FAIL units``
        line, so a unit that does not stay up shows why."""
        uid, _ = account()
        found = []
        for unit in sorted(set(re.findall(r"(paseka-[a-z-]+\.service) \(", text))):
            done = sudo("journalctl", "--no-pager", "-o", "cat", "-n", "12", f"_UID={uid}",
                        f"_SYSTEMD_USER_UNIT={unit}", "+", f"USER_UNIT={unit}")
            found.append(f"{unit}: " + " | ".join(done.stdout.splitlines()[-12:]))
        return "; ".join(found)

    def su_login(command: str) -> tuple[str, ...]:
        """The argv of ``command`` in the account's login shell in its home with the environment
        of ``su - <account>``, no ``XDG_RUNTIME_DIR``; ``runuser -u`` opens no logind session,
        which would keep the account's manager up past the uninstall's linger off."""
        _, home = account()
        return ("runuser", "-u", ACCOUNT, "--", "env", "-i", f"HOME={home}", f"USER={ACCOUNT}",
                f"LOGNAME={ACCOUNT}", "SHELL=/bin/bash", "PATH=/usr/local/bin:/usr/bin:/bin",
                "bash", "-l", "-c", f"cd && {command}")

    def su_shell(command: str) -> subprocess.CompletedProcess[str]:
        """``command`` in the account's ``su -`` login shell of ``su_login``, without a terminal."""
        return sudo(*su_login(command))

    def qb_absent() -> list[str]:
        """The qb files, units and group that are there."""
        left = [str(p) for p in (QB_BIN, QB_ETC, *(SYSTEM_DIR / u for u in QBD_UNITS)) if p.exists()]
        if subprocess.run(["getent", "group", QB_GROUP], capture_output=True, check=False,
                          timeout=30).returncode == 0:
            left.append(f"group {QB_GROUP}")
        return left

    def installed_files() -> dict[str, str]:
        """The installer's files and links, without directories, whose mtime install.sh's
        temporary files change, and without the usage ledger, which the gateway writes."""
        _, home = account()
        system = [str(p) for p in (*(SYSTEM_DIR / u for u in (*SYSTEM_UNITS, *QBD_UNITS)), QB_BIN)
                  if p.exists()]
        listed = entries(f"{home}/.local/bin", f"{home}/.config", "/var/lib/paseka",
                         *(str(p) for p in (DROPIN_DIR, QB_ETC) if p.exists()))
        ledger = f"{qb_paths(home)['usage']}/"
        listed = {k: v for k, v in listed.items() if v.split()[2] != "d" and not k.startswith(ledger)}
        listed.update({path: str((Path(path).stat().st_mtime_ns, Path(path).stat().st_size))
                       for path in system})
        return listed

    def no_user() -> str:
        done = sudo("sh", str(SCRIPT), "--tag", TAG, *github, *answers)
        message = refused(done, "account", "--user")
        try:
            pwd.getpwnam(ACCOUNT)
        except KeyError:
            return f"root without --user: {message!r}"
        raise Failure("the refused run created the account")

    def corrupted_qb() -> str:
        good = Fake.routes[artifact]
        bad = bytearray(good)
        bad[len(bad) // 2] ^= 0xFF
        Fake.routes[artifact] = bytes(bad)
        try:
            done = sudo("sh", str(SCRIPT), "--user", ACCOUNT, "--tag", TAG, *github, *answers)
        finally:
            Fake.routes[artifact] = good
        message = refused(done, "qb", "sha256")
        try:
            pwd.getpwnam(ACCOUNT)
        except KeyError:
            pass
        else:
            raise Failure("the refused run created the account")
        left = qb_absent() + [str(p) for p in (rrecord, linger) if p.exists()]
        if left:
            raise Failure(f"the refused run wrote {left}")
        return f"a corrupted qb download: {message!r}; no account, qb file, group or record made"

    def apt_full(install: str, *provided: str, args: tuple[str, ...],
                 profile: tuple[str, ...] = ("--profile", "full"),
                 source: tuple[str, ...] = ("--release-dir", str(release)),
                 ) -> tuple[subprocess.CompletedProcess[str], Path]:
        """``bootstrap.sh --user ACCOUNT PROFILE SOURCE ARGS`` (by default ``--profile full`` and
        ``--release-dir``) as root on a PATH the account can read, without restic and sqlite3 but
        ``provided`` and what ``packages`` holds, and the log of its ``apt-get``, which records
        each call and runs the shell text ``install`` for ``apt-get install``."""
        tools = Path(tempfile.mkdtemp(prefix="apt-", dir=shared))
        tools.chmod(0o755)
        (tools / "apt-get").write_text(
            f'#!/bin/sh\nprintf \'%s %s\\n\' "${{DEBIAN_FRONTEND:-}}" "$*" >> {tools}/apt-get.log\n'
            f'case "$1" in install) {install} ;; esac\n', encoding="utf-8")
        for name in provided:
            (tools / name).write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
        for tool in tools.iterdir():
            tool.chmod(0o755)
        log = tools / "apt-get.log"
        log.touch()
        done = sudo("env", f"PATH={tools}:{packages}:{farm}", "sh", str(SCRIPT), "--user", ACCOUNT,
                    *profile, *source, *github, *args)
        return done, log

    def apt_calls(log: Path) -> list[str]:
        return log.read_text(encoding="utf-8").splitlines()

    def backup_packages() -> str:
        """Profile full as root asks apt-get for exactly the missing one of the backup tools, names
        the universe component when apt has no candidate for it, and with both on PATH calls no
        apt-get; the runs stop at the step after, writing nothing."""
        absent = ("--lang", "en", "--token-file", str(work / "no-token"), "--owner-id", OWNER)
        failed, log = apt_full("exit 100", "sqlite3", args=absent)
        message = refused(failed, "packages", "apt-get install", "restic")
        want = ["noninteractive update", "noninteractive install -y --no-install-recommends restic"]
        if apt_calls(log) != want or "sqlite3" in message or "universe" in message:
            raise Failure(f"apt-get calls {apt_calls(log)}, want {want}; {message!r}")
        located, _ = apt_full("echo 'E: Unable to locate package restic' >&2; exit 100", "sqlite3",
                              args=absent)
        universe = refused(located, "packages", "Unable to locate package restic", "universe",
                           "add-apt-repository universe")
        candidate, _ = apt_full("echo \"E: Package 'restic' has no installation candidate\" >&2; "
                                "exit 100", "sqlite3", args=absent)
        refused(candidate, "packages", "has no installation candidate", "add-apt-repository universe")
        done, log = apt_full("exit 100", "sqlite3", "restic", args=absent)
        both = refused(done, "answers", "token file")
        if apt_calls(log):
            raise Failure("a run with restic and sqlite3 on PATH called apt-get")
        try:
            pwd.getpwnam(ACCOUNT)
        except KeyError:
            pass
        else:
            raise Failure("a refused run created the account")
        left = qb_absent() + [str(p) for p in (rrecord, linger) if p.exists()]
        if left:
            raise Failure(f"a refused run wrote {left}")
        return (f"profile full without restic: apt-get {want}, its failure {message!r}, without "
                f"a candidate {universe!r}; with both no apt-get call, then {both!r}; nothing written")

    def garden_dense(uid: int) -> str:
        """The account's paseka-garden.service answering C7 health with the dense side ready,
        polled while the unit starts its helper."""
        answer = ""
        for _ in range(60):
            done = as_account("curl", "-sS", "--unix-socket", f"/run/user/{uid}/paseka/garden.sock",
                              "-X", "POST", "-H", "Content-Type: application/json", "-d", "{}",
                              "http://localhost/v1/health")
            answer = done.stdout.strip()
            try:
                dense = json.loads(answer).get("dense") if done.returncode == 0 else None
            except ValueError:
                dense = None
            if dense == "ready":
                return f"paseka-garden.service health dense ready: {answer}"
            time.sleep(1)
        raise Failure(f"paseka-garden.service health is not dense ready: {answer!r}; "
                      f"{journal('paseka-garden.service (')}")

    def backup_installed() -> str:
        """Profile full as root over the minimal install: an apt-get install that leaves restic
        absent is refused before the account install, and one that puts restic and sqlite3 on PATH
        lets the account install enable the backup timer. That run takes the release by tag:
        root downloads its model asset, checks it against its line and hands it to the account
        install, which installs it with [garden.embedder], so the account's garden answers with
        the dense side ready (ADR-0171)."""
        uid, home = account()

        def timer() -> str:
            return as_account("systemctl", "--user", "is-enabled", BACKUP_TIMER).stdout.strip()

        before = installed_files()
        absent, _ = apt_full(f"touch {packages}/sqlite3; chmod 0755 {packages}/sqlite3", args=())
        message = refused(absent, "packages", "restic is not on PATH after apt-get install restic")
        diff = changed(before, installed_files())
        if diff or timer() == "enabled":
            raise Failure(f"the refused run changed {diff[:5]} or enabled {BACKUP_TIMER}")
        (packages / "sqlite3").unlink()
        put = " ".join(f"touch {packages}/{c}; chmod 0755 {packages}/{c};" for c in BACKUP_TOOLS)
        done, _ = apt_full(put, args=(), source=("--tag", TAG))
        ok(done)
        model = f"{home}/{MODEL}"
        served = Fake.routes[model_path(TAG)]
        summed = sudo("sha256sum", model).stdout.split(" ", 1)[0]
        embedder = tomllib.loads(root_read(f"{home}/.config/paseka/paseka.toml")).get(
            "garden", {}).get("embedder", {})
        if (f"checked {MODEL_ASSET} of {TAG} against its .sha256" not in done.stdout
                or f"installed {model}" not in done.stdout
                or summed != hashlib.sha256(served).hexdigest()
                or embedder.get("enabled") is not True
                or embedder.get("model_dir") != str(Path(model).parent)):
            raise Failure(f"the model handed to the account: sha256 {summed}, [garden.embedder] "
                          f"{embedder}: {done.stdout[-1500:]}")
        dense = garden_dense(uid)
        line = f"installed the Ubuntu packages {' '.join(BACKUP_TOOLS)} for {BACKUP_TIMER}"
        if line not in done.stdout.splitlines() or timer() != "enabled":
            raise Failure(f"the output lacks {line!r} or {BACKUP_TIMER} is {timer()}: "
                          f"{done.stdout[-1500:]}")
        if BACKUP_TIMER in left_out(done):
            raise Failure(f"the account install left out {BACKUP_TIMER}: {done.stdout[-1500:]}")
        night = as_account("systemctl", "--user", "is-enabled", NIGHT_TIMER).stdout.strip()
        if night != "enabled":
            raise Failure(f"{NIGHT_TIMER} of profile full is {night}")
        host, plugins = "", ""
        for _ in range(20):
            host = as_account("systemctl", "--user", "is-active", "paseka-plugins.service").stdout.strip()
            listing = as_account(f"{home}/.local/bin/paseka", "plugin", "list")
            if host == "active" and listing.returncode == 0:
                plugins = plugins_off(listing)
                break
            time.sleep(0.5)
        if not plugins:
            raise Failure(f"paseka-plugins.service is {host!r}, paseka plugin list: "
                          f"{listing.stdout.strip()} {listing.stderr.strip()}")
        hive = hive_running(home)
        return (f"apt-get install leaving restic absent: {message!r}, nothing written, "
                f"{BACKUP_TIMER} not enabled; one putting both on PATH: {line!r}, "
                f"{BACKUP_TIMER} and {NIGHT_TIMER} enabled for {ACCOUNT} in {home}, "
                f"paseka-plugins.service active with {plugins}; the model asset handed over "
                f"and installed with [garden.embedder], {dense}; {hive}")

    def hive_running(home: Path) -> str:
        """The hive profile full set up over the minimal install: its dispatcher and its tools
        for the engine active, the watchdog's timer enabled, Claude Code the stand-in on root's
        PATH without a download, the front's token 0600 beside the bearer, and paseka doctor's
        hive line ok."""
        units = ("paseka-hive.service", "paseka-hive-mcp.service")
        states: dict[str, str] = {}
        for _ in range(40):
            states = {u: as_account("systemctl", "--user", "is-active", u).stdout.strip() for u in units}
            if set(states.values()) == {"active"}:
                break
            time.sleep(0.5)
        else:
            raise Failure(f"the hive's units of profile full are {states}; "
                          f"{journal(' '.join(f'{u} (' for u in units))}")
        timer = as_account("systemctl", "--user", "is-enabled", WATCHDOG_TIMER).stdout.strip()
        front = sudo("stat", "-c", "%a %U", f"{home}/{FRONT_TOKEN}").stdout.strip()
        wrapper = root_read(f"{home}/{WRAPPER}")
        lines = as_account(f"{home}/.local/bin/paseka", "doctor").stdout.splitlines()
        hive_line = [x for x in lines if x.startswith("ok hive: ")]
        # The run's PATH may reach the stand-in through a link of its own.
        execs = re.findall(r'^exec "(/[^"]+)" "\$@"$', wrapper, re.MULTILINE)
        claude = sudo("readlink", "-f", execs[0]).stdout.strip() if len(execs) == 1 else ""
        if (timer != "enabled" or front != f"600 {ACCOUNT}" or not hive_line
                or claude != CLAUDE_STAND_IN or CLAUDE_INSTALLER in Fake.seen):
            raise Failure(f"{WATCHDOG_TIMER} {timer}, the front's token {front!r}, claude-hive "
                          f"{wrapper!r}, the installer fetched {CLAUDE_INSTALLER in Fake.seen}, "
                          f"doctor {lines}")
        return (f"the hive set up: {', '.join(units)} active, {WATCHDOG_TIMER} enabled, "
                f"claude-hive on {CLAUDE_STAND_IN}, the front's token 0600, {hive_line[0]!r}")

    def default_profile() -> str:
        """Without --profile root takes profile full for an account without a record of its own,
        asking apt-get for restic, and the profile minimal the account's own bootstrap.record
        names, calling no apt-get; both stop at the missing token file, writing nothing."""
        _, home = account()
        absent = ("--lang", "en", "--token-file", str(work / "no-token"), "--owner-id", OWNER)
        failed, log = apt_full("exit 100", "sqlite3", args=absent, profile=())
        message = refused(failed, "packages", "apt-get install", "restic")
        want = ["noninteractive update", "noninteractive install -y --no-install-recommends restic"]
        if apt_calls(log) != want:
            raise Failure(f"without --profile apt-get calls {apt_calls(log)}, want {want}")
        record = f"{home}/.config/paseka/bootstrap.record"
        seed = work / "bootstrap.record"
        seed.write_text("profile minimal\n", encoding="utf-8")
        if sudo("install", "-o", ACCOUNT, "-g", ACCOUNT, "-m", "0600", str(seed),
                record).returncode != 0:
            raise Failure(f"sudo install {record} failed")
        try:
            kept, log = apt_full("exit 100", "sqlite3", args=absent, profile=())
            stopped = refused(kept, "answers", "token file")
            if apt_calls(log):
                raise Failure(f"with the account's record of profile minimal apt-get was called: "
                              f"{apt_calls(log)}")
        finally:
            sudo("rm", "-f", record)
        left = qb_absent() + [str(p) for p in (rrecord, linger) if p.exists()]
        if left:
            raise Failure(f"a refused run wrote {left}")
        return (f"without --profile: profile full, apt-get {want}, then {message!r}; with the "
                f"account's bootstrap.record of profile minimal no apt-get call, then {stopped!r}")

    def windows() -> str:
        """The account's engine logs at its start a window for every route it runs turns on:
        paseka.toml gives main, compact and small one each, as the gateway's routes pin no model;
        only the hive's routes have none."""
        uid, _ = account()
        found: list[str] = []
        for _ in range(20):
            done = sudo("journalctl", "--no-pager", "-o", "cat", f"_UID={uid}",
                        "_SYSTEMD_USER_UNIT=paseka-engine.service", "+",
                        "USER_UNIT=paseka-engine.service")
            found = [x for x in done.stdout.splitlines() if x.startswith("paseka-engine windows:")]
            if found:
                break
            time.sleep(0.5)
        want = [f"{alias} {WINDOW} (setting)" for alias in ROUTES]
        hive_only = "; without a window: " + ", ".join(sorted(HIVE_MODELS))
        if not found or not all(w in found[-1] for w in want) or \
                not found[-1].endswith(hive_only):
            raise Failure(f"no windows line of the engine naming {want} with a window for every "
                          f"route but the hive's: {found[-3:]}")
        return found[-1]

    def ladder_models() -> dict[str, tuple[int, list[str]]]:
        """The step and the models of each route in the C4G ladder of the role that the account's
        gateway answers."""
        uid, _ = account()
        done = as_account("python3", "-I", "-c", LADDER, f"/run/user/{uid}/qb-gateway/gateway.sock",
                          QB_ROLE)
        status, _, body = done.stdout.partition("\n")
        try:
            steps = json.loads(body).get("steps", [])
        except (ValueError, AttributeError):
            steps = []
        found = {route: (step.get("difficulty"), [c.get("model") for c in step.get("candidates", [])])
                 for step in steps for route in step.get("routes", [])}
        if status.split()[1:2] != ["200"]:
            raise Failure(f"the gateway's ladder of role {QB_ROLE} answered {status!r} with the "
                          f"routes (step, models) {found}: {done.stderr.strip()[-300:]}")
        return found

    def models() -> str:
        """The account's gateway runs each route on its model of ``MODELS`` and ``HIVE_MODELS``:
        its ladder names main on the step of claude-opus-5-6 and compact and small on the cheaper
        step of claude-sonnet-5-6, the hive's routes likewise, the versions qb knows as the latest
        of the two families of qbd.toml; and compaction runs on route compact."""
        _, home = account()
        found = ladder_models()
        if {alias: names for alias, (_, names) in found.items()} != \
                {alias: [model] for alias, model in {**MODELS, **HIVE_MODELS}.items()}:
            raise Failure(f"the gateway's ladder of role {QB_ROLE} has the routes (step, models) "
                          f"{found}, not {MODELS}")
        engine = tomllib.loads(root_read(f"{home}/.config/paseka/paseka.toml"))["engine"]
        route = engine.get("compression", {}).get("route")
        if route != "compact":
            raise Failure(f"paseka.toml runs compaction on route {route!r}, not compact")
        return ("the gateway's ladder of role " + QB_ROLE + ": "
                + ", ".join(f"{a} on step {found[a][0]} {MODELS[a]}" for a in ROUTES)
                + "; compaction on route compact")

    def account_files() -> str:
        made = sudo("useradd", "--create-home", "--user-group", "--shell", "/bin/bash", ACCOUNT)
        if made.returncode != 0:
            raise Failure(f"useradd {ACCOUNT}: {made.stderr.strip()}")
        _, home = account()
        confdir = f"{home}/.config/paseka"
        toml, token = f"{confdir}/paseka.toml", f"{confdir}/telegram.token"
        owned = ("-o", ACCOUNT, "-g", ACCOUNT)
        for step in (("install", "-d", *owned, "-m", "0700", f"{home}/.config", confdir),
                     ("install", *owned, "-m", "0600", str(seed), toml),
                     ("ln", "-s", "/etc/hostname", token)):
            if sudo(*step).returncode != 0:
                raise Failure(f"sudo {step} failed")
        messages = [refused(sudo("sh", str(SCRIPT), "--user", ACCOUNT, "--tag", TAG, *github, *answers),
                            "account", token, "symbolic link")]
        for step in (("rm", token), ("install", "-m", "0600", str(seed), toml)):
            if sudo(*step).returncode != 0:
                raise Failure(f"sudo {step} failed")
        messages.append(refused(sudo("sh", str(SCRIPT), "--user", ACCOUNT, "--tag", TAG, *github,
                                     *answers), "account", toml, "uid 0"))
        if sudo("install", *owned, "-m", "0600", str(seed), toml).returncode != 0:
            raise Failure(f"sudo install {toml} failed")
        left = qb_absent() + [str(p) for p in (rrecord, linger) if p.exists()]
        if left:
            raise Failure(f"a refused run wrote {left}")
        return (f"{ACCOUNT} made by the test with a paseka.toml naming the fake Bot API: "
                f"{messages}; nothing written")

    def qb_minimal() -> str:
        grants = len(Vendor.grants)
        done = sudo_tty("sh", str(SCRIPT), "--user", ACCOUNT, "--profile", "minimal", "--tag", TAG,
                        *github, "--qb-token-url", token_url, "--lang", "ru", "--token-file",
                        str(token_file), "--owner-id", OWNER, answer=default_provider_and_name_then_paste,
                        cwd=cwd)
        ok(done)
        uid, home = account()
        paths = qb_paths(home)
        if not {f'bot_name = "{RU_NAME}"', 'language = "ru"'} <= set(
                root_read(f"{home}/.config/paseka/paseka.toml").splitlines()):
            raise Failure(f"paseka.toml lacks language ru or the bot {RU_NAME}, the default of --lang ru")
        if done.stdout.count(provider_question()) != 1:
            raise Failure(f"want the Russian provider question once: {done.stdout[:1500]}")
        lines = [x for x in done.stdout.splitlines() if x.strip()]
        russian_line(lines, russian("login_paste", login=QB_LOGIN))
        russian_summary(lines, profile="minimal", where="", gateway=paths["gateway"])
        for line in (f"checked qb {version} against the sha256 of ecosystem.lock",
                     f"installed qb {version} at {QB_BIN}", f"created the group {QB_GROUP}",
                     f"took the account {ACCOUNT}"):
            if line not in done.stdout:
                raise Failure(f"the output lacks {line!r}: {done.stdout[-1500:]}")
        if Vendor.grants[grants:] != [("authorization_code", QB_CODE)]:
            raise Failure(f"the fake vendor got {Vendor.grants[grants:]}")
        bearer = root_read(paths["bearer"])
        if len(bearer) != 64 or bearer in done.stdout:
            raise Failure("the bearer is not 64 hex digits or the output holds it")
        SECRETS["qbd bearer"] = bearer
        credential = json.loads(root_read(paths["cred"]))
        if credential.get("type") != "oauth_anthropic" or credential.get("access_token") != QB_ACCESS:
            raise Failure(f"the credential holds the fields {sorted(credential)} of another sign-in")
        listed = entries(str(home))
        modes = {paths["conf"]: "700", paths["creds"]: "700", paths["bearer"]: "600",
                 paths["gateway"]: "600", paths["cred"]: "600", paths["unit"]: "644",
                 paths["dropin"]: "644"}
        wrong = {p: listed.get(p, "missing") for p, m in modes.items()
                 if listed.get(p, "- -").split()[:2] != [str(uid), m]}
        if wrong:
            raise Failure(f"want uid {uid} and the modes {modes}, found (uid mode type size mtime) {wrong}")
        ledger = expect_ledger(ACCOUNT, paths)
        system = entries(str(QB_ETC))
        if system.get(f"{QB_ETC}/qbd.toml", "- -").split()[:2] != ["0", "644"] or \
                mode(QB_BIN) != 0o755 or not all((SYSTEM_DIR / u).is_file() for u in QBD_UNITS):
            raise Failure(f"qbd.toml {system}, qb mode {mode(QB_BIN):o} or qbd's units not in place")
        state = subprocess.run(["systemctl", "is-enabled", "qbd.socket"], capture_output=True,
                               text=True, check=False, timeout=30).stdout.strip()
        group = subprocess.run(["getent", "group", QB_GROUP], capture_output=True, text=True,
                               check=False, timeout=30).stdout.strip()
        gateway = as_account("systemctl", "--user", "is-active", "qb-gateway.service").stdout.strip()
        if state != "enabled" or ACCOUNT not in group.rsplit(":", 1)[-1].split(",") or gateway != "active":
            raise Failure(f"qbd.socket {state}, group {group!r}, qb-gateway.service {gateway}")
        return (f"qb {version} checked and installed, qbd.socket enabled with /etc/qb/qbd.toml 0644, "
                f"{ACCOUNT} in {QB_GROUP}, its gateway.toml, bearer and credential directory 0600/0700 "
                f"and qb-gateway.service active, {ledger}, language ru, provider claude after Enter at the "
                f"Russian question, bot_name the ru default {RU_NAME} after Enter at its prompt; "
                "the paste instruction and the summary line those of the Russian locale; "
                "qb login on a pseudo-terminal sent the pasted code to "
                "the fake vendor and wrote the credential 0600; no output holds the code, a token or "
                "the bearer")

    def signed_in() -> list[str]:
        """paseka doctor's lines as the account once its qb line is ok with route main ready and
        the login's credential present; a Failure after 10 s."""
        uid, home = account()
        socket = f"/run/user/{uid}/qb-gateway/gateway.sock"
        present = f", credential of login {QB_LOGIN} present"
        lines: list[str] = []
        for _ in range(20):
            lines = as_account(f"{home}/.local/bin/paseka", "doctor").stdout.splitlines()
            if any(x.startswith("ok qb: health ") and socket in x and ", route main ready" in x
                   and x.endswith(present) for x in lines):
                return lines
            time.sleep(0.5)
        raise Failure(f"paseka doctor as {ACCOUNT} prints no ok qb line at {socket} with "
                      f"route main ready and the credential present: {lines}")

    def doctor() -> str:
        """``ok qb`` with route main ready and the login's credential present once signed in, and
        every line ok in a login shell of the account without XDG_RUNTIME_DIR; in that shell,
        with the credential moved away and no turn sent, the fresh install's state before
        ``qb login``, qb 0.2.0 still reads route main ``ready`` and doctor fails the qb check
        saying the model is not connected and naming ``qb login`` (ADR-0121); after one turn
        qbd marks the login auth_dead and the route reads ``unavailable``, still naming
        ``qb login``; the command that line prints, pasted into that shell with the sign-in's
        paste typed, signs the gateway in and reloads it: ok again."""
        uid, home = account()
        socket = f"/run/user/{uid}/qb-gateway/gateway.sock"
        cred = qb_paths(home)["cred"]
        run_doctor = f"{home}/.local/bin/paseka doctor"
        grants = len(Vendor.grants)

        def qb_fail(done: subprocess.CompletedProcess[str], *words: str) -> str:
            lines = done.stdout.splitlines()
            failed = [x for x in lines if x.startswith("FAIL qb: ")]
            if done.returncode != 1 or not failed or \
                    "qb login --config $HOME/.config/qb/gateway.toml" not in failed[0] or \
                    "run as this account: " not in failed[0] or \
                    not all(word in failed[0] for word in words):
                raise Failure(f"paseka doctor exited {done.returncode} without a FAIL qb line "
                              f"naming {words} and qb login: {lines}")
            return failed[0]

        before = signed_in()
        su = su_shell(run_doctor)
        unset = su.stdout.splitlines()
        if su.returncode != 0 or \
                [x.split(" ", 1)[0] for x in unset] != ["ok"] * len(DOCTOR_CHECKS):
            raise Failure(f"paseka doctor in a login shell of {ACCOUNT} without XDG_RUNTIME_DIR "
                          f"exited {su.returncode} with {unset} {su.stderr.strip()} "
                          f"{journal(su.stdout)}")
        away = f"{cred}.doctor-away"
        if sudo("mv", cred, away).returncode != 0:
            raise Failure(f"sudo mv {cred} failed")
        try:
            fresh = qb_fail(su_shell(run_doctor), ", route main ready",
                            f"but the model is not connected: login {QB_LOGIN} has no "
                            f"credential at {cred} (qb login not done)")
            turn = as_account("python3", "-c", TURN, socket)
            try:
                dead = qb_fail(su_shell(run_doctor), "route main is unavailable")
            except Failure as e:
                raise Failure(f"after a turn answered {turn.stdout.strip()[:400]!r}: {e}") from e
            command = dead.split("run as this account: ", 1)[1]
            sudo_tty(*su_login(command), answer=paste, cwd=cwd)
            if Vendor.grants[grants:] != [("authorization_code", QB_CODE)]:
                raise Failure(f"after {command!r} the fake vendor got {Vendor.grants[grants:]}")
            after = signed_in()
        finally:
            if sudo("test", "-e", cred).returncode == 0:
                sudo("rm", "-f", away)
            else:
                sudo("mv", away, cred)
        return (f"paseka doctor as {ACCOUNT}: " + "; ".join(before)
                + " | in a login shell without XDG_RUNTIME_DIR, exit 0: " + "; ".join(unset)
                + f" | there without the credential and no turn sent, as a fresh install before "
                f"qb login, exit 1: {fresh}"
                + f" | after one turn, exit 1: {dead}"
                + f" | {command!r} pasted there with the sign-in's paste, exit 0: "
                + next(x for x in after if x.startswith("ok qb: ")))

    def skipped_login() -> str:
        """Without the credential, after a turn left route main unavailable, every line below in
        the Russian of the account's language: a run without a terminal ends with exit 0 and the
        root summary line after one line saying the model is not signed in that points to the
        sign-in without a browser and names ``--qb-code-file -`` of the root record's copy of the
        script, and the authorize URL on the next line; the root record keeps the locale file
        beside that copy; the paste piped into that command signs the account's gateway in
        through the waiting login and reloads it, and the same command again, with no login
        waiting, a missing code file or an empty input, ends with exit 0 and a warning naming the
        root command to run next. Then a run on a pseudo-terminal whose qb login exits 1 ends with
        exit 0 and the root summary line after the paste instruction and a warning with the root
        command, which, run as root without XDG_RUNTIME_DIR on a pseudo-terminal that types the
        paste, signs the gateway in and reloads it: doctor's qb line is ok again each time. Neither
        run prints provider chatgpt's warning that qb signs in as the vendor's own client."""
        uid, home = account()
        paths = qb_paths(home)
        cred = paths["cred"]
        away, real = f"{cred}.login-away", f"{QB_BIN}.real"
        kept = f"/var/lib/paseka/bootstrap.{ACCOUNT}.sh"
        finish = f"sh {kept} --user {ACCOUNT} --qb-code-file -"
        missing = f"{kept}.no-code"
        terms = russian("login_terms_chatgpt", "warning: ")
        grants = len(Vendor.grants)
        if sudo("mv", cred, away).returncode != 0:
            raise Failure(f"sudo mv {cred} failed")
        try:
            as_account("python3", "-c", TURN, f"/run/user/{uid}/qb-gateway/gateway.sock")
            plain = sudo("sh", str(SCRIPT), "--user", ACCOUNT, "--release-dir", str(release))
            ok(plain)
            lines = [x for x in plain.stdout.splitlines() if x.strip()]
            at, said = russian_line(lines, russian("login_no_terminal_wait", login=QB_LOGIN,
                                                   minutes="30", command=finish))
            if not russian("login_headless", doc=HEADLESS_DOC).fullmatch(said["headless"]) or \
                    at != len(lines) - 3:
                raise Failure(f"want the line naming {finish!r} and {HEADLESS_DOC}, the URL and "
                              f"the summary line last: {lines[-4:]}")
            russian_summary(lines, profile="minimal", where="", gateway=paths["gateway"])
            state = re.fullmatch(r"https://\S*[?&]state=([A-Za-z0-9_-]+)\S*", lines[-2])
            if not state:
                raise Failure(f"the line after it is no authorize URL with a state: {lines[-2]!r}")
            if any(terms.fullmatch(x) for x in lines):
                raise Failure(f"a claude install warns about qb's client: {lines[-5:]}")
            if root_read(str(kept_locale)) != \
                    LOCALE.read_text(encoding="utf-8"):
                raise Failure(f"the root record keeps no copy of {LOCALE.name} beside {kept}")
            code = sudo("sh", "-c", finish, stdin=f"{QB_CODE}#{state.group(1)}\n".encode())
            ok(code)
            if not russian("code_signed", user=ACCOUNT).fullmatch(code.stdout.rstrip().splitlines()[-1]):
                raise Failure(f"{finish!r} said {code.stdout!r}")
            if Vendor.grants[grants:] != [("authorization_code", QB_CODE)]:
                raise Failure(f"after {finish!r} the fake vendor got {Vendor.grants[grants:]}")
            waited = next(x for x in signed_in() if x.startswith("ok qb: "))
            none = warned(sudo("sh", "-c", finish, stdin=f"{QB_CODE}#x\n".encode()), "code_no_wait",
                          user=ACCOUNT, minutes="30", command=f"sh {kept} --user {ACCOUNT}")
            unread = warned(sudo("sh", kept, "--user", ACCOUNT, "--qb-code-file", missing),
                            "code_unreadable", file=missing,
                            command=f"sh {kept} --user {ACCOUNT} --qb-code-file {missing}")
            empty = warned(sudo("sh", "-c", finish, stdin=b"\n"), "code_empty_input", command=finish)
            if sudo("rm", "-f", cred).returncode != 0:
                raise Failure(f"sudo rm {cred} failed")
            grants = len(Vendor.grants)
            fake = f'#!/bin/sh\ncase "${{1:-}}" in login) exit 1 ;; esac\nexec {real} "$@"\n'
            if sudo("sh", "-c", f'mv "$1" "$2" && cat > "$1" && chmod 0755 "$1"', "sh",
                    str(QB_BIN), real, stdin=fake.encode()).returncode != 0:
                raise Failure(f"cannot put a qb whose login exits 1 at {QB_BIN}")
            skipped = sudo_tty("sh", str(SCRIPT), "--user", ACCOUNT, "--release-dir", str(release),
                               "--lang", "ru", "--token-file", str(token_file), "--owner-id", OWNER,
                               "--bot-name", RU_NAME, answer=lambda seen, typed: None, cwd=cwd)
            ok(skipped)
            command = login_command(skipped)
            if any(terms.fullmatch(x) for x in skipped.stdout.splitlines()):
                raise Failure(f"a claude install on a terminal warns about qb's client: "
                              f"{skipped.stdout[-800:]}")
            if sudo("mv", real, str(QB_BIN)).returncode != 0:
                raise Failure(f"sudo mv {real} {QB_BIN} failed")
            sudo_tty("env", "-u", "XDG_RUNTIME_DIR", "sh", "-c", command, answer=paste, cwd=cwd)
            if Vendor.grants[grants:] != [("authorization_code", QB_CODE)]:
                raise Failure(f"after {command!r} the fake vendor got {Vendor.grants[grants:]}")
            ready = next(x for x in signed_in() if x.startswith("ok qb: "))
        finally:
            if Path(real).exists():
                sudo("mv", real, str(QB_BIN))
            if sudo("test", "-e", cred).returncode == 0:
                sudo("rm", "-f", away)
            else:
                sudo("mv", away, cred)
        return (f"in Russian, without the credential and a terminal, exit 0, the summary line last "
                f"after the line naming {HEADLESS_DOC} and {finish!r} and the URL, the locale file "
                f"kept beside the copy; the paste piped into it signed in through the waiting login "
                f"and reloaded the gateway: {waited}; again, exit 0: {none}; a missing code file, "
                f"exit 0: {unread}; an empty input, exit 0: {empty}; on a terminal whose qb login "
                f"exits 1, the root command {command!r}, run as root without XDG_RUNTIME_DIR, "
                f"signed in and reloaded the gateway: {ready}")

    def qb_again() -> str:
        _, home = account()
        before = installed_files()
        done = sudo("sh", str(SCRIPT), "--user", ACCOUNT, "--release-dir", str(release))
        ok(done)
        for line in (f"kept qb {version} at {QB_BIN}",
                     f"kept the qb credential {qb_paths(home)['cred']}; qb login skipped",
                     "nothing changed: "):
            if line not in done.stdout:
                raise Failure(f"the rerun does not say {line!r}: {done.stdout[-1500:]}")
        russian_summary(done.stdout.splitlines(), calls=russian_text("summary_no_call"))
        after = installed_files()
        diff = sorted(k for k in before.keys() | after.keys() if before.get(k) != after.get(k))
        if diff:
            raise Failure(f"the rerun changed {diff[:5]}")
        return ("a rerun without a terminal: qb kept, the login skipped, no file written, no "
                "systemctl call, which its Russian summary line says")

    def root_provider() -> str:
        """The root record of the claude install names no provider and reads as claude: a rerun
        with --provider chatgpt fails naming both before any write, and --provider claude, which
        root passes to the account install, changes nothing."""
        before = installed_files()
        record = root_read(str(rrecord)).splitlines()
        if any(x.startswith("provider") for x in record):
            raise Failure(f"the root record of a claude install names a provider: {record}")
        rerun = ("sh", str(SCRIPT), "--user", ACCOUNT, "--release-dir", str(release))
        switched = refused(sudo(*rerun, "--provider", "chatgpt"), "provider", "claude", "chatgpt")
        kept = sudo(*rerun, "--provider", "claude")
        ok(kept)
        if "nothing changed: " not in kept.stdout:
            raise Failure(f"--provider claude does not say nothing changed: {kept.stdout[-1500:]}")
        after = installed_files()
        diff = sorted(k for k in before.keys() | after.keys() if before.get(k) != after.get(k))
        if diff:
            raise Failure(f"the reruns changed {diff[:5]}")
        return (f"a root record without a provider line: --provider chatgpt {switched!r}; "
                "--provider claude passed to the account install, nothing changed")

    def later_template(name: str, step: int) -> str:
        """The qb template ``name`` of a later release: this checkout's with ``step`` more lines."""
        text = (ROOT / "deploy/qb" / name).read_text(encoding="utf-8")
        return text + "".join(f"# a later release, change {n}\n" for n in range(1, step + 1))

    def later_release(step: int) -> Path:
        """The bootstrap.sh of a checkout of a later release: this deploy/ and ecosystem.lock with
        the qb templates of ``later_template``."""
        source = work / "later"
        shutil.rmtree(source, ignore_errors=True)
        shutil.copytree(ROOT / "deploy", source / "deploy")
        shutil.copy2(ROOT / "ecosystem.lock", source / "ecosystem.lock")
        for name in QB_TEMPLATES:
            (source / "deploy/qb" / name).write_text(later_template(name, step), encoding="utf-8")
        return source / "deploy/bootstrap.sh"

    def host_values() -> tuple[dict[str, str], dict[str, str]]:
        """This host's values of gateway.toml and of qbd.toml, as the fresh install filled them."""
        uid, home = account()
        paths = qb_paths(home)
        return ({"RUNTIME_DIR": f"/run/user/{uid}", "CREDENTIALS": paths["creds"], "LOGIN": QB_LOGIN,
                 "TOKEN_URL": token_url, "USAGE": paths["usage"]},
                {"LOGIN": QB_LOGIN, "BEARER_SHA256": digest(root_read(paths["bearer"])),
                 "SMALL_MODEL": 'family = "sonnet", version = "latest"',
                 "MAIN_MODEL": 'family = "opus", version = "latest"'})

    def gateway_of(template: str, gateway: dict[str, str]) -> str:
        """gateway.toml filled from ``template`` with this host's values ``gateway`` and the
        login's base_url line right after its kind line, as bootstrap.sh's with_base puts it."""
        kind = 'kind = "oauth_anthropic"\n'
        return fill(template, ("token_url",), **gateway).replace(kind, f'{kind}base_url = "{base_url}"\n')

    def put_as(path: str, text: str, owner: str, file_mode: str) -> None:
        """Puts ``text`` at ``path`` as root, owned by ``owner`` with ``file_mode``."""
        source = work / "put"
        source.write_text(text, encoding="utf-8")
        done = sudo("install", "-o", owner, "-g", owner, "-m", file_mode, str(source), path)
        if done.returncode != 0:
            raise Failure(f"sudo install {path}: {done.stderr.strip()}")

    def unit_times(unit: str, user: bool) -> dict[str, str]:
        """The state and the monotonic timestamps of ``unit``, a unit of the account's manager
        when ``user``."""
        keys = ("ActiveState", "ActiveEnterTimestampMonotonic", "ActiveExitTimestampMonotonic",
                "InactiveEnterTimestampMonotonic", "InactiveExitTimestampMonotonic")
        command = ("systemctl", *(("--user",) if user else ()), "show", "-p", ",".join(keys), unit)
        done = as_account(*command) if user else sudo(*command)
        return dict(x.split("=", 1) for x in done.stdout.splitlines() if "=" in x)

    def drained_around_qb(since: int, gateway: bool = True) -> str:
        """The account's engine stopped after ``since`` (CLOCK_MONOTONIC, µs), before the restart
        of its qb gateway and, when it was restarted, of qbd began, and started again only once
        they were up; it runs. Without ``gateway``, for a run that changed only qbd.toml, qbd was
        restarted and the gateway was not."""
        engine = unit_times("paseka-engine.service", True)
        stopped = int(engine.get("InactiveEnterTimestampMonotonic", "0"))
        started = int(engine.get("InactiveExitTimestampMonotonic", "0"))
        if engine.get("ActiveState") != "active" or not since < stopped <= started:
            raise Failure(f"the engine did not stop and start again in the run: {engine}")
        own = unit_times("qb-gateway.service", True)
        restarted = {"qb-gateway.service": own} if gateway else {}
        if not gateway and int(own.get("ActiveExitTimestampMonotonic", "0")) > since:
            raise Failure(f"the run that changed only qbd.toml restarted the gateway: {own}")
        qbd = unit_times("qbd.service", False)
        if not gateway or int(qbd.get("ActiveExitTimestampMonotonic", "0")) > since:
            restarted["qbd.service"] = qbd
        for unit, times in restarted.items():
            down = int(times.get("ActiveExitTimestampMonotonic", "0"))
            up = int(times.get("ActiveEnterTimestampMonotonic", "0"))
            if not stopped <= down < up <= started:
                raise Failure(f"{unit} went down at {down} and up at {up} µs, not between the "
                              f"engine's stop at {stopped} and its start at {started}")
        return (f"the engine stopped at {stopped} µs, then {' and '.join(sorted(restarted))} "
                f"restarted, then the engine started at {started} µs")

    def lines_of(done: subprocess.CompletedProcess[str], *want: str) -> None:
        missing = [x for x in want if x not in done.stdout.splitlines()]
        if missing:
            raise Failure(f"the output lacks the lines {missing}: {done.stdout[-1500:]}")

    def qb_upgrade() -> str:
        """An install of the baseline: its qb files are that release's templates filled with this
        host's values, a login's base_url put into gateway.toml, its records hold no line of a
        later release and there is no sums file. The bootstrap.sh of a later release whose qb
        templates differ, run without --qb-token-url, reads those records, replaces both files
        with its own templates filled with this host's values, the login's token_url and base_url
        among them, makes the usage ledger's directory the baseline lacks, keeps the bearer and the
        credential, records the sha256 of both files, and stops the engine before qb restarts and
        starts it after."""
        _, home = account()
        paths = qb_paths(home)
        gateway, qbd = host_values()
        conf = f"{QB_ETC}/qbd.toml"
        baseline = ROOT / "deploy/qb" / QB_BASELINE
        put_as(paths["gateway"], gateway_of((baseline / "gateway.toml.in").read_text(encoding="utf-8"),
                                            gateway), ACCOUNT, "0600")
        put_as(conf, fill((baseline / "qbd.toml.in").read_text(encoding="utf-8"), (), **qbd), "root", "0644")
        if sudo("rm", "-f", str(rsums), f"{home}/.config/paseka/bootstrap.sha256").returncode != 0:
            raise Failure("cannot remove the sums files")
        if sudo("rm", "-rf", paths["usage"]).returncode != 0:
            raise Failure(f"cannot remove {paths['usage']}")
        for record, grammar in ((str(rrecord), BASELINE_ROOT_RECORD),
                                (f"{home}/.config/paseka/bootstrap.record", BASELINE_RECORD)):
            later = [x for x in root_read(record).splitlines() if not grammar.fullmatch(x)]
            if later:
                raise Failure(f"{record} holds lines the reader of {QB_BASELINE} refuses: {later}")
        credentials = entries(paths["creds"])
        script = later_release(1)
        since = time.monotonic_ns() // 1000
        done = sudo("sh", str(script), "--user", ACCOUNT, "--release-dir", str(release), *github)
        ok(done)
        lines_of(done, *(f"upgraded {path} to this release's file for this host: it was as "
                         "bootstrap.sh wrote it" for path in (conf, paths["gateway"])))
        want_gateway = gateway_of(later_template("gateway.toml.in", 1), gateway)
        want_qbd = fill(later_template("qbd.toml.in", 1), (), **qbd)
        if not {f'token_url = "{token_url}"', f'base_url = "{base_url}"'} <= set(want_gateway.splitlines()) or \
                root_read(paths["gateway"]) != want_gateway or root_read(conf) != want_qbd:
            raise Failure("gateway.toml or qbd.toml is not the later release's template with this "
                          "host's values and the login's token_url and base_url")
        if entries(paths["creds"]) != credentials:
            raise Failure(f"the bearer or the credential changed: {credentials}")
        ledger = expect_ledger(ACCOUNT, paths)
        recorded = sums(root_read(str(rsums)))
        want = {paths["gateway"]: digest(want_gateway), conf: digest(want_qbd)}
        if recorded != want:
            raise Failure(f"{rsums} holds {recorded}, not {want}")
        order = drained_around_qb(since)
        return (f"baseline-shaped qb files, the login's base_url put in, and records without sums: "
                f"both files upgraded to the later templates with this host's values, the token_url "
                f"and the base_url, {ledger}, the bearer and the credential kept, {rsums} with their "
                f"sha256; {order}")

    def qb_edited() -> str:
        """Over qb_upgrade's install, gateway.toml edited by the owner: a later release that
        changes the templates again keeps it with one line naming gateway.toml.new, its file for
        this host, keeps qbd.toml as it is, the pair changing together, and restarts no qb. Once
        the owner merged gateway.toml.new and removed it, a rerun takes the file as merged and
        upgrades qbd.toml, restarting qb. With the owner's edit undone, this checkout's script
        tells both files as it wrote them by their recorded sha256 alone and upgrades them."""
        _, home = account()
        paths = qb_paths(home)
        gw, new = paths["gateway"], f"{paths['gateway']}.new"
        conf = f"{QB_ETC}/qbd.toml"
        gateway, qbd = host_values()
        edit = "# an edit of the owner\n"
        put_as(gw, root_read(gw) + edit, ACCOUNT, "0600")
        before = {path: root_read(path) for path in (gw, conf)}
        kept_sums = sums(root_read(str(rsums)))
        done = sudo("sh", str(later_release(2)), "--user", ACCOUNT, "--release-dir", str(release), *github)
        ok(done)
        notice = (f"kept {gw}, edited since bootstrap.sh wrote it: merge {new}, this release's file "
                  f"for this host, into it by hand, then remove {new} and run bootstrap.sh again")
        lines_of(done, notice, f"kept {conf} as bootstrap.sh wrote it until {gw} is merged: the two "
                 "change together")
        offered = gateway_of(later_template("gateway.toml.in", 2), gateway)
        if {path: root_read(path) for path in (gw, conf)} != before or root_read(new) != offered:
            raise Failure(f"the edited pair changed, or {new} is not the release's file for this host")
        if entries(paths["conf"]).get(new, "- -").split()[1] != "600":
            raise Failure(f"{new} is not of mode 0600")
        restarts = [x for x in ("stopped paseka-engine.service", "restarted qbd.service",
                                "restarted qb-gateway") if x in done.stdout]
        if restarts:
            raise Failure(f"the run that kept qb's files made {restarts}")
        if sums(root_read(str(rsums))) != {**kept_sums, new: digest(offered)}:
            raise Failure(f"{rsums} holds {sums(root_read(str(rsums)))}")

        merged = root_read(new) + edit
        put_as(gw, merged, ACCOUNT, "0600")
        if sudo("rm", new).returncode != 0:
            raise Failure(f"sudo rm {new} failed")
        since = time.monotonic_ns() // 1000
        done = sudo("sh", str(later_release(2)), "--user", ACCOUNT, "--release-dir", str(release), *github)
        ok(done)
        lines_of(done, f"took {gw} as merged by hand since bootstrap.sh wrote it; qb restarts to read it",
                 f"upgraded {conf} to this release's file for this host: it was as bootstrap.sh wrote it")
        want_qbd = fill(later_template("qbd.toml.in", 2), (), **qbd)
        if root_read(gw) != merged or root_read(conf) != want_qbd or sudo("test", "-e", new).returncode == 0:
            raise Failure("the merged gateway.toml changed, qbd.toml is not the release's, or "
                          f"{new} is left")
        if sums(root_read(str(rsums))) != {gw: digest(offered), conf: digest(want_qbd)}:
            raise Failure(f"{rsums} holds {sums(root_read(str(rsums)))}")
        merge_order = drained_around_qb(since)

        put_as(gw, offered, ACCOUNT, "0600")
        since = time.monotonic_ns() // 1000
        done = sudo("sh", str(SCRIPT), "--user", ACCOUNT, "--release-dir", str(release), *github)
        ok(done)
        current = {gw: gateway_of((ROOT / "deploy/qb/gateway.toml.in").read_text(encoding="utf-8"), gateway),
                   conf: fill((ROOT / "deploy/qb/qbd.toml.in").read_text(encoding="utf-8"), (), **qbd)}
        lines_of(done, *(f"upgraded {path} to this release's file for this host: it was as "
                         "bootstrap.sh wrote it" for path in (conf, gw)))
        if {path: root_read(path) for path in current} != current or \
                sums(root_read(str(rsums))) != {path: digest(text) for path, text in current.items()}:
            raise Failure("this checkout's run did not upgrade both files by their recorded sha256")
        drained_around_qb(since)
        return (f"the owner's edit of gateway.toml kept with {notice!r}, qbd.toml kept, no qb restart; "
                f"once merged and {new} removed, qbd.toml upgraded and qb restarted ({merge_order}); "
                "with the edit undone, both upgraded by their recorded sha256 alone")

    def qb_models_kept() -> str:
        """Over qb_edited's install, a qbd.toml of an earlier release that the owner edited: a
        rerun moves that release's two default models to the latest of their families in place,
        says that a model id is a pin from then on, keeps every other byte and the file before as
        a backup, and restarts qbd. ``--claude-opus ID`` pins that model in the edited file, the
        gateway's ladder names it and a rerun without the flag keeps it. In a file as the script
        wrote it the flag gives the release's file with that pin, and ``latest`` undoes it. The 5.6
        ids the release before this one wrote move in a file it wrote and stay in an edited one."""
        _, home = account()
        _, qbd = host_values()
        conf = f"{QB_ETC}/qbd.toml"
        template = (ROOT / "deploy/qb/qbd.toml.in").read_text(encoding="utf-8")
        current = root_read(conf)
        if current != fill(template, (), **qbd):
            raise Failure(f"{conf} is not this checkout's before the check")
        pin = {"MAIN_MODEL": 'model = "claude-opus-5-5"'}
        notes = [x for x in template.splitlines(keepends=True)
                 if x.startswith(("# `family` with version", '# A model = "<id>"'))]
        baseline = fill((ROOT / "deploy/qb" / QB_BASELINE / "qbd.toml.in").read_text(encoding="utf-8"),
                        (), **qbd)
        edited = baseline + "# an edit of the owner\n"
        moved = edited.replace("[[roles]]\n", "".join(notes) + "[[roles]]\n", 1)
        for family in ("sonnet", "opus"):
            old = f'model = "claude-{family}-5-5"'
            if moved.count(old) != 1 or len(notes) != 2:
                raise Failure(f"the template of {QB_BASELINE} names {old} {moved.count(old)} times, or "
                              f"this checkout's has the notes {notes}")
            moved = moved.replace(old, f'family = "{family}", version = "latest"')

        def rerun(*flags: str) -> subprocess.CompletedProcess[str]:
            done = sudo("sh", str(SCRIPT), "--user", ACCOUNT, "--release-dir", str(release), *flags, *github)
            ok(done)
            return done

        def expect(what: str, want: str) -> None:
            if root_read(conf) != want:
                raise Failure(f"{what}: {conf} holds\n{root_read(conf)}\nnot\n{want}")

        said = f"set the models of the role paseka in {conf} in place, the rest of it as it was"
        put_as(conf, edited, "root", "0644")
        since = time.monotonic_ns() // 1000
        done = rerun()
        expect("the default models of an earlier release", moved)
        backups = [p for p in entries(str(QB_ETC)) if p.startswith(f"{conf}.bak.")]
        if not any(root_read(p) == edited for p in backups) or \
                not any(x.startswith(f"{said}; the file before is {conf}.bak.") for x in done.stdout.splitlines()):
            raise Failure(f"no backup of the edited file among {backups}, or no line on it: {done.stdout[-1500:]}")
        order = drained_around_qb(since, gateway=False)

        rerun("--claude-opus", "claude-opus-5-5")
        pinned = moved.replace('family = "opus", version = "latest"', pin["MAIN_MODEL"])
        expect("--claude-opus in an edited file", pinned)
        if ladder_models()["main"][1] != ["claude-opus-5-5"]:
            raise Failure(f"the gateway's ladder names {ladder_models()}, not the pin")
        done = rerun()
        expect("a rerun over the pin", pinned)
        told = f"{conf} pins claude-opus-5-5 (--claude-opus latest undoes it); a pinned model does not follow new versions"
        lines_of(done, told)
        if said in done.stdout:
            raise Failure("the rerun over the pin set the models again")

        # The release before this one wrote 5.6 by default: its file moves, an edited one keeps 5.6.
        written = current
        for note in notes:
            written = written.replace(note, "")
        for family in ("sonnet", "opus"):
            written = written.replace(f'family = "{family}", version = "latest"',
                                      f'model = "claude-{family}-5-6"')
        by_hand = written + "# an edit of the owner\n"
        put_as(conf, by_hand, "root", "0644")
        done = rerun()
        expect("5.6 in an edited file", by_hand)
        lines_of(done, f"{conf} pins claude-sonnet-5-6 (--claude-sonnet latest undoes it), claude-opus-5-6 "
                 "(--claude-opus latest undoes it); a pinned model does not follow new versions")
        put_as(conf, written, "root", "0644")
        recorded = {**sums(root_read(str(rsums))), conf: digest(written)}
        put_as(str(rsums), "".join(f"{v}  {k}\n" for k, v in recorded.items()), "root", "0600")
        rerun()
        expect("5.6 as the release before wrote it", current)

        rerun("--claude-opus", "claude-opus-5-5")
        expect("--claude-opus in an untouched file", fill(template, (), **{**qbd, **pin}))
        rerun("--claude-opus", "latest")
        expect("--claude-opus latest", current)
        if sums(root_read(str(rsums))).get(conf) != digest(current):
            raise Failure(f"{rsums} does not hold the sha256 of {conf}")
        if sudo("rm", "-f", *[p for p in entries(str(QB_ETC)) if p.startswith(f"{conf}.bak.")]).returncode != 0:
            raise Failure("cannot remove the backups")
        return (f"the default models of {QB_BASELINE} in an edited {conf} moved to the latest in place, "
                f"every other byte kept and backed up ({order}); a pinned claude-opus-5-5 kept by a "
                "rerun and run by the gateway; 5.6 moved in a file the script wrote and kept in an "
                "edited one; the pin set and undone in an untouched file")

    def qb_uninstall() -> str:
        _, home = account()
        paths = qb_paths(home)
        done = sudo("sh", str(SCRIPT), "--user", ACCOUNT, "--uninstall")
        ok(done)
        lines_of(done, f"removed {paths['usage']}")
        listed = entries(str(home))
        left = qb_absent() + [p for p in (paths["gateway"], paths["unit"], paths["dropin"], paths["usage"])
                              if p in listed]
        left += [str(p) for p in (rrecord, rsums, kept_locale) if p.exists()]
        if left:
            raise Failure(f"the uninstall left {left}")
        for path in (paths["bearer"], paths["cred"]):
            if f"kept the qb credential {path}" not in done.stdout or path not in listed:
                raise Failure(f"{path} is not kept and named")
        if account()[1] != home or linger.exists():
            raise Failure("the uninstall changed the account or kept the linger it turned on")
        return (f"{QB_BIN}, qbd's units and config, the group, gateway.toml, the gateway's unit, "
                f"{paths['usage']} and the root record with its sums file removed; the bearer, the "
                "credential and "
                f"{ACCOUNT} kept and named")

    def system() -> str:
        done = sudo("sh", "-s", "--", "--user", ACCOUNT, "--profile", "system", "--sandbox", "--deny", DENY,
                    *github, *answers, stdin=SCRIPT.read_bytes(), cwd=cwd)
        ok(done)
        unit = SYSTEM_DIR / "paseka-engine.service"
        lines = done.stdout.splitlines()
        misleading = [x for x in lines if "profile minimal" in x or x.startswith("the engine's user unit ")]
        if misleading:
            raise Failure(f"profile system printed {misleading}")
        for start in (f"installed for the account {ACCOUNT}, profile system with the engine's system "
                      f"unit {unit}, ", f"the engine runs from the system unit {unit}"):
            if not any(x.startswith(start) for x in lines):
                raise Failure(f"the output lacks a line starting {start!r}: {done.stdout[-1500:]}")
        if not any(re.match(r"installed paseka \S+, profile system, bot Buzz ", x) for x in lines):
            raise Failure(f"the account install does not name profile system: {done.stdout[-1500:]}")
        uid, home = account()
        paths = qb_paths(home)
        if 'bot_name = "Buzz"' not in root_read(f"{home}/.config/paseka/paseka.toml").splitlines():
            raise Failure("paseka.toml does not name the bot Buzz, as --bot-name passes it")
        if f"kept the qb credential {paths['cred']}; qb login skipped" not in done.stdout:
            raise Failure(f"the output does not say the login was skipped: {done.stdout[-1500:]}")
        if not home.is_dir() or not linger.exists():
            raise Failure(f"no home {home} or linger off")
        active = subprocess.run(["systemctl", "is-active", f"user@{uid}.service"],
                                capture_output=True, text=True, check=False, timeout=30)
        if active.stdout.strip() != "active":
            raise Failure(f"user@{uid}.service is {active.stdout.strip()}")
        listed = entries(str(home))
        foreign = sorted(p for p, v in listed.items() if v.split()[0] != str(uid))
        if foreign:
            raise Failure(f"not owned by {ACCOUNT}: {foreign[:5]}")
        modes = {f"{home}/.local/bin/{b}": "755" for b in BINS}
        modes.update({f"{home}/.config/systemd/user/{u}": "644" for u in UNIT_FILES})
        modes.update({f"{home}/.config/systemd/user/{d}": "644" for d in CLIENT_DROPINS})
        modes[f"{home}/.config/systemd/user/paseka-engine.service.d/90-system-unit.conf"] = "644"
        modes[f"{home}/.config/paseka/paseka.toml"] = "600"
        modes[f"{home}/.config/paseka/telegram.token"] = "600"
        modes.update({paths[k]: "600" for k in ("gateway", "bearer", "cred")})
        modes.update({paths[k]: "644" for k in ("unit", "dropin")})
        wrong = sorted(p for p, m in modes.items() if listed.get(p, "- -").split()[1] != m)
        if wrong:
            raise Failure(f"missing or of another mode than the installer's: {wrong[:5]}")
        client = CLIENT_SOURCE.read_text(encoding="utf-8")
        unlike = [d for d in CLIENT_DROPINS
                  if root_read(f"{home}/.config/systemd/user/{d}") != client]
        if unlike:
            raise Failure(f"not the bytes of {CLIENT_SOURCE.name}: {unlike}")
        units = as_account("systemctl", "--user", "is-enabled", *MINIMAL).stdout.split()
        if units != ["disabled"] + ["enabled"] * (len(MINIMAL) - 1):
            raise Failure(f"systemctl --user is-enabled {MINIMAL}: {units}")
        gateway = as_account("systemctl", "--user", "is-active", "qb-gateway.service").stdout.strip()
        if gateway != "active":
            raise Failure(f"qb-gateway.service is {gateway}")
        dropins = sorted(p.name for p in DROPIN_DIR.iterdir())
        if not all((SYSTEM_DIR / u).is_file() for u in SYSTEM_UNITS) or \
                dropins != ["05-sandbox.conf", "10-host.conf", "20-home-allowlist.conf"]:
            raise Failure(f"system units {SYSTEM_UNITS} not all in place, drop-ins {dropins}")
        verified = sudo("systemd-analyze", "verify", str(SYSTEM_DIR / "paseka-engine.service"),
                        str(SYSTEM_DIR / "paseka-qb-proxy.service"))
        named = [x for x in (verified.stdout + verified.stderr).splitlines() if "paseka-" in x]
        if verified.returncode != 0 or named:
            raise Failure(f"systemd-analyze verify: exit {verified.returncode}: {named}")
        enabled = subprocess.run(["systemctl", "is-enabled", "paseka-engine.service"],
                                 capture_output=True, text=True, check=False, timeout=30)
        if enabled.stdout.strip() != "enabled":
            raise Failure(f"the system paseka-engine.service is {enabled.stdout.strip()}")
        found.update(installed_files())
        return (f"from a pipe, --profile system on {ACCOUNT} (uid {uid}): bot_name Buzz of --bot-name, linger on, "
                f"user@{uid}.service active, {len(listed)} entries of the home its own, binaries "
                f"0755, units and drop-ins 0644, the {len(CLIENT_DROPINS)} clients' "
                "90-system-engine.conf, paseka-backup's among them, the bytes of "
                f"{CLIENT_SOURCE.name}; paseka.toml, the token and the qb files 0600; user "
                f"units {dict(zip(MINIMAL, units))}, qb-gateway.service active with the kept "
                f"credential; system units with drop-ins {dropins} accepted by systemd-analyze "
                "verify, paseka-engine.service enabled")

    def reloads() -> str:
        """What keeps the system manager's daemon-reloads safe under a live sshd: no unit file or
        drop-in the bootstrap put under /etc/systemd/system is a link or names an ``Alias=``, so
        no reload turns a name systemd had loaded into an alias of a running unit (systemd 255
        then loses that unit's state, and PID 1 aborts when its main process exits); and no
        service of the system manager reads inactive or failed while it holds a main process."""
        files = [SYSTEM_DIR / u for u in (*SYSTEM_UNITS, *QBD_UNITS)] + sorted(DROPIN_DIR.iterdir())
        aliased = [str(p) for p in files if p.is_symlink() or
                   re.search(r"(?m)^\s*Alias\s*=", p.read_text(encoding="utf-8"))]
        if aliased:
            raise Failure(f"a link or an Alias= among the system files: {aliased}")
        listed = subprocess.run(["systemctl", "list-units", "--type=service", "--all", "--plain",
                                 "--no-legend", "--no-pager"], capture_output=True, text=True,
                                check=True, timeout=30).stdout
        units = [t for t in (next((w for w in x.split() if w.endswith(".service")), "")
                             for x in listed.splitlines()) if t]
        shown = subprocess.run(["systemctl", "show", "--property=Id,ActiveState,MainPID", *units],
                               capture_output=True, text=True, check=True, timeout=60).stdout
        lost = []
        for block in shown.split("\n\n"):
            props = dict(x.split("=", 1) for x in block.splitlines() if "=" in x)
            if props.get("ActiveState") in ("inactive", "failed") and props.get("MainPID", "0") != "0":
                lost.append(f"{props.get('Id')} {props['ActiveState']} MainPID={props['MainPID']}")
        if lost:
            raise Failure(f"services the manager lost while their main process runs: {lost}")
        return (f"{len(files)} system files of the bootstrap, no link or Alias= among them; "
                f"{len(units)} services of the system manager, none inactive or failed with a main process")

    def system_doctor() -> str:
        """The system engine stopped: doctor fails the units check naming it as a system unit
        with its system journal; a socket file at engine.c6_socket that nobody listens on fails
        the sockets check; the engine is started again after."""
        _, home = account()
        c6 = tomllib.loads(root_read(f"{home}/.config/paseka/paseka.toml"))["engine"]["c6_socket"]
        paseka = f"{home}/.local/bin/paseka"
        if sudo("systemctl", "stop", "paseka-engine.service").returncode != 0:
            raise Failure("sudo systemctl stop paseka-engine.service failed")
        try:
            done = as_account(paseka, "doctor")
            units = [x for x in done.stdout.splitlines() if x.startswith(("ok units:", "FAIL units:"))]
            if done.returncode != 1 or not units or \
                    not re.search(r"^FAIL units: .*system paseka-engine\.service \((inactive|failed)\)",
                                  units[0]) or \
                    "journalctl -u paseka-engine.service" not in units[0]:
                raise Failure(f"with the system engine stopped paseka doctor exited {done.returncode} "
                              f"with {done.stdout.splitlines()}")
            if sudo("test", "-S", c6).returncode != 0:
                bound = as_account("python3", "-c",
                                   "import socket, sys; socket.socket(socket.AF_UNIX).bind(sys.argv[1])", c6)
                if bound.returncode != 0:
                    raise Failure(f"binding a socket file at {c6}: {bound.stderr.strip()}")
            stale = as_account(paseka, "doctor")
            sockets = [x for x in stale.stdout.splitlines() if x.startswith("FAIL sockets: ")]
            if stale.returncode != 1 or not sockets or \
                    f"engine.c6_socket {c6}: connect: Connection refused" not in sockets[0]:
                raise Failure(f"with a socket file nobody listens on at {c6} paseka doctor exited "
                              f"{stale.returncode} with {stale.stdout.splitlines()}")
        finally:
            as_account("rm", "-f", c6)
            sudo("systemctl", "start", "paseka-engine.service")
        return (f"the system engine stopped: {units[0]}; a socket file left at {c6}: {sockets[0]}; "
                "the engine started again")

    def again() -> str:
        done = sudo("sh", str(SCRIPT), "--user", ACCOUNT, "--release-dir", str(release))
        ok(done)
        for line in ("nothing changed in /etc/systemd/system", "nothing changed: ",
                     "the units of profile system are as they were", "systemctl as root: no call"):
            if line not in done.stdout:
                raise Failure(f"the rerun does not say {line!r}: {done.stdout[-1500:]}")
        if "profile minimal" in done.stdout:
            raise Failure(f"the rerun of profile system names profile minimal: {done.stdout[-1500:]}")
        after = installed_files()
        diff = sorted(k for k in found.keys() | after.keys() if found.get(k) != after.get(k))
        if diff:
            raise Failure(f"the rerun changed {diff[:5]}")
        return "a rerun without answers from --release-dir: no file written, no systemctl call, says so"

    def uninstall() -> str:
        uid, home = account()
        paths = qb_paths(home)
        done = sudo("sh", str(SCRIPT), "--user", ACCOUNT, "--uninstall")
        ok(done)
        left = [str(SYSTEM_DIR / u) for u in SYSTEM_UNITS if (SYSTEM_DIR / u).exists()]
        left += [str(p) for p in (DROPIN_DIR, linger, rrecord) if p.exists()]
        left += qb_absent()
        listed = entries(str(home))
        units = (f"{home}/.config/systemd/user/paseka", f"{home}/.config/systemd/user/qb-gateway")
        left += sorted(p for p in listed if p.startswith(f"{home}/.local/bin/paseka") or (
            p.startswith(units) and listed[p].split()[2] == "f") or p == paths["usage"])
        if left:
            raise Failure(f"the uninstall left {left[:5]}")
        keep = (f"{home}/.config/paseka/paseka.toml", f"{home}/.config/paseka/telegram.token",
                f"{home}/.local/state/paseka")
        for path in keep:
            if path not in listed or f"kept {path}" not in done.stdout:
                raise Failure(f"{path} is not kept and named")
        for path in (paths["bearer"], paths["cred"]):
            if path not in listed or f"kept the qb credential {path}" not in done.stdout:
                raise Failure(f"{path} is not kept and named")
        named = f"kept the account {ACCOUNT} and its home {home}"
        if named not in done.stdout or "turned linger off" not in done.stdout:
            raise Failure(f"the output lacks {named!r} or the linger: {done.stdout[-1500:]}")
        if account() != (uid, home) or not home.is_dir():
            raise Failure("the uninstall changed the account or its home")
        return ("system units, drop-ins, qb and qbd, the usage ledger, the account install, the root "
                "record and the linger it turned on removed; the account, its home, paseka.toml, the token, the "
                "state and the qb credentials kept and named")

    def chatgpt_files() -> tuple[dict[str, str], str, str]:
        """The qb paths of the chatgpt account, its paseka.toml and its bootstrap.record."""
        _, home = account(CHATGPT_ACCOUNT)
        return (qb_paths(home, CHATGPT_LOGIN), f"{home}/.config/paseka/paseka.toml",
                f"{home}/.config/paseka/bootstrap.record")

    def chatgpt_root() -> str:
        """Once the claude install is gone, a fresh root install with --provider chatgpt and
        --qb-token-url on a throwaway account the test makes with a paseka.toml naming the fake Bot
        API: qbd.toml of vendor openai with the windows of the claude vendor, login chatgpt-1, the
        role's two steps of the ChatGPT models and the gateway as client by bearer; gateway.toml
        with the chatgpt_oauth login, its credential and token_url, the routes main, compact and
        small only, the usage ledger in a directory of the account of mode 0700 and no front;
        no hive-front.token; paseka.toml, merged into the test's seed and so without the
        template's comments, with the window 128000 and the bearer's path; both records naming
        provider chatgpt besides lines of the baseline's grammar. The gateway runs, its ladder of the role
        naming main on gpt-6-sol and compact and small on gpt-6-luna. Before the summary line the
        English sign-in without a terminal: the warning that qb signs in as the Codex CLI, the line
        naming the ChatGPT account, the Codex CLI import and --qb-code-file -, the authorize URL."""
        left = qb_absent()
        if left:
            raise Failure(f"the claude install left {left}, which a fresh qb install would refuse")
        made = sudo("useradd", "--create-home", "--user-group", "--shell", "/bin/bash", CHATGPT_ACCOUNT)
        if made.returncode != 0:
            raise Failure(f"useradd {CHATGPT_ACCOUNT}: {made.stderr.strip()}")
        uid, home = account(CHATGPT_ACCOUNT)
        paths, toml, record = chatgpt_files()
        owned = ("-o", CHATGPT_ACCOUNT, "-g", CHATGPT_ACCOUNT)
        for step in (("install", "-d", *owned, "-m", "0700", f"{home}/.config", f"{home}/.config/paseka"),
                     ("install", *owned, "-m", "0600", str(seed), toml)):
            if sudo(*step).returncode != 0:
                raise Failure(f"sudo {step} failed")
        done = sudo("sh", str(SCRIPT), "--user", CHATGPT_ACCOUNT, "--profile", "minimal", "--provider",
                    "chatgpt", "--tag", TAG, *github, "--qb-token-url", token_url, *answers, cwd=cwd)
        ok(done)
        finish = (f"sh /var/lib/paseka/bootstrap.{CHATGPT_ACCOUNT}.sh --user {CHATGPT_ACCOUNT} "
                  "--qb-code-file -")
        terms, wait, url = [x for x in done.stdout.splitlines() if x.strip()][-4:-1]
        if not terms.startswith("warning: qb signs in as the vendor's own CLI client (the Codex CLI)") or \
                not all(word in wait for word in ("sign in with the ChatGPT account", "Codex CLI",
                                                   HEADLESS_CHATGPT_DOC, "localhost")) or \
                not wait.endswith(finish) or not re.fullmatch(r"https://\S*[?&]state=\S+", url):
            raise Failure(f"want the warning, the ChatGPT sign-in naming {finish!r} and the URL "
                          f"before the summary line: {[terms, wait, url]}")
        bearer = root_read(paths["bearer"])
        if len(bearer) != 64 or bearer in done.stdout:
            raise Failure("the bearer is not 64 hex digits or the output holds it")
        SECRETS["chatgpt qbd bearer"] = bearer
        cheap = [{"vendor": CHATGPT_VENDOR, "model": CHATGPT_MODELS["compact"], "effort": "medium",
                  "tier": 1}]
        top = [{"vendor": CHATGPT_VENDOR, "model": CHATGPT_MODELS["main"], "effort": "low", "tier": 1}]
        want_qbd = {"journal": {"mode": "off"},
                    "vendors": [{"name": CHATGPT_VENDOR, "windows": QB_WINDOWS}],
                    "logins": [{"name": CHATGPT_LOGIN, "vendor": CHATGPT_VENDOR}],
                    "roles": [{"name": QB_ROLE, "ladder": [{"difficulty": 0, "candidates": cheap},
                                                           {"difficulty": 1, "candidates": top}]}],
                    "clients": [{"name": "gateway", "bearer_sha256": digest(bearer), "role": QB_ROLE}]}
        qbd = tomllib.loads(root_read(f"{QB_ETC}/qbd.toml"))
        if qbd != want_qbd:
            raise Failure(f"qbd.toml holds {qbd}, not {want_qbd}")
        want_gateway = {
            "socket": f"/run/user/{uid}/qb-gateway/gateway.sock", "qbd_socket": "/run/qb/qb.sock",
            "qbd_bearer_file": paths["bearer"],
            "logins": [{"name": CHATGPT_LOGIN, "kind": "chatgpt_oauth", "credentials": paths["cred"],
                        "token_url": token_url}],
            "routes": [{"alias": alias, "role": QB_ROLE, "difficulty": int(alias == "main")}
                       for alias in ROUTES],
            "usage": {"file": f"{paths['usage']}/usage.jsonl", "keep_days": 90}}
        gateway = tomllib.loads(root_read(paths["gateway"]))
        if gateway != want_gateway:
            raise Failure(f"gateway.toml holds {gateway}, not {want_gateway}")
        ledger = expect_ledger(CHATGPT_ACCOUNT, paths)
        if paths["front"] in entries(paths["conf"]):
            raise Failure(f"a chatgpt install has {paths['front']}")
        windows = tomllib.loads(root_read(toml))["engine"]["routes"]
        if {a: windows.get(a, {}).get("context_length") for a in ROUTES} != \
                dict.fromkeys(ROUTES, CHATGPT_WINDOW):
            raise Failure(f"paseka.toml has the windows {windows}, not {CHATGPT_WINDOW} for each of {ROUTES}")
        chatgpt_record(root_read(record).splitlines(), BASELINE_RECORD)
        chatgpt_record(root_read(str(chatgpt_rrecord)).splitlines(), BASELINE_ROOT_RECORD)
        found_steps: dict[str, list[str | None]] = {}
        status = ""
        for _ in range(20):
            asked = as_account("python3", "-I", "-c", LADDER, want_gateway["socket"], QB_ROLE,
                               name=CHATGPT_ACCOUNT)
            status, _, body = asked.stdout.partition("\n")
            try:
                steps = json.loads(body).get("steps", [])
            except (ValueError, AttributeError):
                steps = []
            found_steps = {route: [c.get("model") for c in step.get("candidates", [])]
                           for step in steps for route in step.get("routes", [])}
            if found_steps == {alias: [model] for alias, model in CHATGPT_MODELS.items()}:
                break
            time.sleep(0.5)
        else:
            raise Failure(f"the gateway's ladder of role {QB_ROLE} answered {status!r} with the "
                          f"routes' models {found_steps}, not {CHATGPT_MODELS}")
        return (f"on {CHATGPT_ACCOUNT}, --provider chatgpt --profile minimal: qbd.toml of vendor "
                f"{CHATGPT_VENDOR} with the claude vendor's windows, login {CHATGPT_LOGIN} and the "
                f"ladder {CHATGPT_MODELS} with efforts medium and low; gateway.toml with the "
                f"chatgpt_oauth login, its token_url, the routes {', '.join(ROUTES)} only and "
                f"{ledger}, no front or its token; "
                f"paseka.toml's window {CHATGPT_WINDOW}; both records with {CHATGPT_RECORD!r}; "
                f"the gateway's ladder answers {status!r} with those models; the English warning "
                f"and ChatGPT sign-in naming {finish!r} before the URL")

    def chatgpt_again() -> str:
        """A rerun of the chatgpt install takes the recorded provider and leaves qbd.toml,
        gateway.toml, paseka.toml, the records and the usage directory as they were, each file
        named unchanged; an owner's edit of gateway.toml is kept as for claude, and a base_url line
        the owner put after the login's kind line is carried over and taken as merged, the gateway
        running on it."""
        paths, toml, record = chatgpt_files()
        gw, conf = paths["gateway"], f"{QB_ETC}/qbd.toml"
        watched = (gw, conf, toml, record, str(chatgpt_rrecord))
        before = {path: root_read(path) for path in watched}
        usage = entries(paths["conf"]).get(paths["usage"])
        rerun = ("sh", str(SCRIPT), "--user", CHATGPT_ACCOUNT, "--release-dir", str(release))
        done = sudo(*rerun)
        ok(done)
        lines_of(done, *(f"unchanged {path}" for path in (conf, gw, toml)))
        if "nothing changed: " not in done.stdout or \
                {path: root_read(path) for path in watched} != before or \
                entries(paths["conf"]).get(paths["usage"]) != usage:
            raise Failure(f"the rerun changed a file or the usage directory: {done.stdout[-1500:]}")
        put_as(gw, before[gw] + "# an edit of the owner\n", CHATGPT_ACCOUNT, "0600")
        edited = sudo(*rerun)
        ok(edited)
        lines_of(edited, f"kept {gw}, edited since bootstrap.sh wrote it; this release has no change for it",
                 f"unchanged {conf}")
        if root_read(gw) != before[gw] + "# an edit of the owner\n" or \
                sudo("test", "-e", f"{gw}.new").returncode == 0:
            raise Failure(f"the edited {gw} changed or a {gw}.new was offered")
        kind = 'kind = "chatgpt_oauth"\n'
        based = before[gw].replace(kind, f'{kind}base_url = "{base_url}"\n')
        put_as(gw, based, CHATGPT_ACCOUNT, "0600")
        merged = sudo(*rerun)
        ok(merged)
        lines_of(merged, f"took {gw} as merged by hand since bootstrap.sh wrote it; qb restarts to read it")
        recorded_sums = sums(root_read(f"/var/lib/paseka/bootstrap.{CHATGPT_ACCOUNT}.sha256"))
        if root_read(gw) != based or recorded_sums.get(gw) != digest(based):
            raise Failure(f"{gw} with the base_url is not kept and recorded as written")
        state = as_account("systemctl", "--user", "is-active", "qb-gateway.service",
                           name=CHATGPT_ACCOUNT).stdout.strip()
        if state != "active" or root_read(conf) != before[conf]:
            raise Failure(f"qb-gateway.service is {state} on the base_url, or qbd.toml changed")
        return (f"a rerun: unchanged {conf}, {gw} and {toml}, the records and {paths['usage']} as "
                f"they were; an owner's edit of {gw} kept with its line; a base_url line after the "
                "chatgpt_oauth kind taken as merged and the gateway active on it")

    def chatgpt_signin() -> str:
        """Provider chatgpt's sign-in in Russian, without the credential: a run without a terminal
        exits 0 with the root summary line last after the warning that qb signs in as the vendor's
        own client, the line naming the Codex CLI import and --qb-code-file - with the ChatGPT
        wording, and the authorize URL; a synthetic redirect address piped into that command signs
        the gateway in through the waiting login with a chatgpt_oauth credential; a missing code
        file and an empty input end with the ChatGPT warnings. On a pseudo-terminal, after the
        warning and the ChatGPT paste instruction, an empty paste ends with the ChatGPT failure
        warning, whose root command, run with the redirect address typed, signs the gateway in."""
        paths, _, _ = chatgpt_files()
        cred = paths["cred"]
        kept = f"/var/lib/paseka/bootstrap.{CHATGPT_ACCOUNT}.sh"
        finish = f"sh {kept} --user {CHATGPT_ACCOUNT} --qb-code-file -"
        missing = f"{kept}.no-code"
        terms = russian("login_terms_chatgpt", "warning: ")
        summary = russian("summary", user=CHATGPT_ACCOUNT)

        def signed(grants: int, after: str) -> None:
            credential = json.loads(root_read(cred))
            if Vendor.grants[grants:] != [("authorization_code", QB_CODE)] or \
                    credential.get("type") != "chatgpt_oauth" or credential.get("access_token") != QB_ACCESS \
                    or credential.get("account_id") != "acct-synthetic":
                raise Failure(f"after {after} the fake vendor got {Vendor.grants[grants:]} and the "
                              f"credential holds the fields {sorted(credential)}")

        if sudo("test", "-e", cred).returncode == 0:
            raise Failure(f"{cred} exists before the sign-in")
        grants = len(Vendor.grants)
        plain = sudo("sh", str(SCRIPT), "--user", CHATGPT_ACCOUNT, "--release-dir", str(release),
                     "--lang", "ru")
        ok(plain)
        lines = [x for x in plain.stdout.splitlines() if x.strip()]
        warned_at, _ = russian_line(lines, terms)
        at, said = russian_line(lines, russian("login_no_terminal_wait_chatgpt", login=CHATGPT_LOGIN,
                                               minutes="30", command=finish))
        state = re.fullmatch(r"https://\S*[?&]state=([A-Za-z0-9_-]+)\S*", lines[-2])
        if not russian("login_headless_chatgpt", doc=HEADLESS_CHATGPT_DOC).fullmatch(said["headless"]) \
                or (warned_at, at) != (len(lines) - 4, len(lines) - 3) or not state \
                or not summary.fullmatch(lines[-1]):
            raise Failure(f"want the warning, the line naming {finish!r} and {HEADLESS_CHATGPT_DOC}, "
                          f"the authorize URL and the summary line last: {lines[-5:]}")
        code = sudo("sh", "-c", finish, stdin=f"{redirect(state.group(1))}\n".encode())
        ok(code)
        if not russian("code_signed", user=CHATGPT_ACCOUNT).fullmatch(code.stdout.rstrip().splitlines()[-1]):
            raise Failure(f"{finish!r} said {code.stdout!r}")
        signed(grants, repr(finish))
        unread = warned(sudo("sh", kept, "--user", CHATGPT_ACCOUNT, "--qb-code-file", missing),
                        "code_unreadable_chatgpt", file=missing,
                        command=f"sh {kept} --user {CHATGPT_ACCOUNT} --qb-code-file {missing}")
        empty = warned(sudo("sh", "-c", finish, stdin=b"\n"), "code_empty_input_chatgpt", command=finish)
        if sudo("rm", "-f", cred).returncode != 0:
            raise Failure(f"sudo rm {cred} failed")
        grants = len(Vendor.grants)
        skipped = sudo_tty("sh", str(SCRIPT), "--user", CHATGPT_ACCOUNT, "--release-dir", str(release),
                           *answers[2:], "--lang", "ru", answer=empty_paste, cwd=cwd)
        ok(skipped)
        lines = [x for x in skipped.stdout.splitlines() if x.strip()]
        warned_at, _ = russian_line(lines, terms)
        asked, _ = russian_line(lines, russian("login_paste_chatgpt", login=CHATGPT_LOGIN))
        failed, said = russian_line(lines, russian("login_failed_chatgpt", "warning: "))
        if not warned_at < asked < failed < len(lines) - 1 or not summary.fullmatch(lines[-1]):
            raise Failure(f"the warning, the paste instruction, the failure and the summary line "
                          f"are out of order: {lines[-8:]}")
        if Vendor.grants[grants:]:
            raise Failure(f"an empty paste reached the fake vendor: {Vendor.grants[grants:]}")
        sudo_tty("env", "-u", "XDG_RUNTIME_DIR", "sh", "-c", said["command"], answer=redirect_paste,
                 cwd=cwd)
        signed(grants, repr(said["command"]))
        return (f"in Russian, without the credential and a terminal, exit 0: {lines[warned_at]!r}, "
                f"then the line naming {HEADLESS_CHATGPT_DOC} and {finish!r}, the URL and the summary "
                f"line; a synthetic redirect address piped into it wrote the chatgpt_oauth credential "
                f"with the account of the id_token; a missing code file: {unread}; an empty input: "
                f"{empty}; on a terminal the warning, the ChatGPT paste instruction and, after an "
                f"empty paste, the failure warning with status {said['status']}, whose command signed "
                "in with the redirect address typed")

    def chatgpt_uninstall() -> str:
        """The uninstall of the chatgpt install removes the usage directory with qb, qbd, the
        gateway's files and the root record, and keeps the bearer, naming it."""
        _, home = account(CHATGPT_ACCOUNT)
        paths, _, _ = chatgpt_files()
        done = sudo("sh", str(SCRIPT), "--user", CHATGPT_ACCOUNT, "--uninstall")
        ok(done)
        lines_of(done, f"removed {paths['usage']}", f"kept the qb credential {paths['bearer']}")
        listed = entries(str(home))
        left = qb_absent() + [p for p in (paths["usage"], paths["gateway"]) if p in listed]
        left += [str(chatgpt_rrecord)] if chatgpt_rrecord.exists() else []
        if left or paths["bearer"] not in listed:
            raise Failure(f"the uninstall left {left} or removed {paths['bearer']}")
        return (f"{paths['usage']}, qb, qbd, gateway.toml and the root record removed; the bearer "
                "kept and named")

    def uninstall_again() -> str:
        _, home = account()
        before = entries(str(home))
        done = sudo("sh", str(SCRIPT), "--user", ACCOUNT, "--uninstall")
        ok(done)
        if "nothing to uninstall" not in done.stdout or entries(str(home)) != before:
            raise Failure(f"the second uninstall changed the home or does not say so: {done.stdout}")
        return "a second uninstall says there is nothing to uninstall and changes nothing"

    try:
        results = [notices.check(qb_fold, "root without --user", no_user),
                   notices.check(qb_fold, "corrupted qb download", corrupted_qb),
                   notices.check(qb_fold, "backup packages", backup_packages)]
        made = notices.check(qb_fold, "symbolic link and foreign owner refused", account_files)
        results.append(made)
        if made:
            results.append(notices.check(qb_fold, "profile full by default, the account's kept",
                                         default_profile))
        if made and notices.check(qb_fold, "qb, qbd, the gateway and qb login", qb_minimal):
            results += [
                notices.check(qb_fold, "the engine's window of every route", windows),
                notices.check(qb_fold, "the gateway's model of every route", models),
                notices.check(qb_fold, "paseka doctor", doctor),
                notices.check(qb_fold, "qb login skipped or failed", skipped_login),
                notices.check(qb_fold, "idempotent", qb_again),
                notices.check(qb_fold, "the recorded provider", root_provider),
            ]
            upgraded = notices.check(upgrade_fold, "qb's config of the baseline upgraded around a drained engine",
                                     qb_upgrade)
            results.append(upgraded)
            if upgraded:
                results.append(notices.check(upgrade_fold, "an edited qb config kept, then merged by hand",
                                             qb_edited))
                if results[-1]:
                    results.append(notices.check(upgrade_fold, "qb's models moved to the latest, a pin kept",
                                                 qb_models_kept))
            results += [
                notices.check(qb_fold, "profile full installs the backup packages", backup_installed),
                notices.check(qb_fold, "uninstall", qb_uninstall),
            ]
        else:
            results.append(False)
        if results[-1] and notices.check(system_fold, "profile system", system):
            results += [
                notices.check(system_fold, "the system manager's reloads under sshd", reloads),
                notices.check(system_fold, "paseka doctor of the system engine", system_doctor),
                notices.check(system_fold, "idempotent", again),
                notices.check(system_fold, "uninstall", uninstall),
                notices.check(system_fold, "uninstall again", uninstall_again),
            ]
        else:
            results.append(False)
        if notices.check(chatgpt_fold, "a fresh install of provider chatgpt", chatgpt_root):
            results += [
                notices.check(chatgpt_fold, "a rerun of provider chatgpt", chatgpt_again),
                notices.check(chatgpt_fold, "the sign-in of provider chatgpt", chatgpt_signin),
                notices.check(chatgpt_fold, "uninstall of provider chatgpt", chatgpt_uninstall),
            ]
        else:
            results.append(False)
    finally:
        if rrecord.exists():
            sudo("sh", str(SCRIPT), "--user", ACCOUNT, "--uninstall")
        if chatgpt_rrecord.exists():
            sudo("sh", str(SCRIPT), "--user", CHATGPT_ACCOUNT, "--uninstall")
        shutil.rmtree(shared, ignore_errors=True)
        if placed_claude:
            sudo("rm", "-f", CLAUDE_STAND_IN)
        server.shutdown()
        vendor.shutdown()
        api.shutdown()
        notices.write()
    return all(results)


def main(argv: list[str]) -> int:
    if not ((len(argv) == 3 and argv[0] == "account") or (len(argv) == 4 and argv[0] == "root")):
        print("usage: bootstrap_run.py account RELEASE_DIR WORKDIR | root RELEASE_DIR WORKDIR QB_DIR",
              file=sys.stderr)
        return 2
    try:
        if argv[0] == "account":
            passed = run(Path(argv[1]).resolve(), Path(argv[2]).resolve())
        else:
            passed = run_root(Path(argv[1]).resolve(), Path(argv[2]).resolve(), Path(argv[3]).resolve())
    except Failure as e:
        annotate("error", f"bootstrap {argv[0]} setup", str(e))
        return 1
    return 0 if passed else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
